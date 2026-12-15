//! The read model the pages render: everything the tool knows, derived, at one moment.
//!
//! Nothing here is a store. The poller ([`crate::state`]) rebuilds the whole model from the
//! event log, the transcripts, the supervisor's listing, the process table and `gh`, and
//! swaps it in; the only file the model reads back that the user's actions wrote is
//! `seen.json`.
//!
//! **Calm is never shown by default.** An empty [`Model::inbox`] means nothing waits on you
//! only if [`Health`] says every source was read: a source that failed is
//! [`SourceState::Failed`], a source not yet read is [`SourceState::NeverRead`], a file nothing
//! has written is [`SourceState::NeverWritten`], and a transcript set still being scanned is
//! [`ScanProgress::InProgress`]. A page that shows an empty inbox while any of these holds shows
//! calm it has not observed.
//!
//! **A blocked session is a card.** A session stopped on a question, a permission prompt or any
//! other wait the harness owns has a [`PendingCard::Blocked`] or [`PendingCard::Asked`] card, and
//! the inbox shows it whatever its gist or its declared wait says, until it is marked done; a
//! quota hold, which nothing the human does ends, is counted instead.

pub mod followups;
mod reviews;
mod search;
mod work_items;

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;

pub use reviews::{
    CardFlag, CardVerdict, Dismissal, Reaction, ReviewCard, ReviewLogRow, ReviewOutcome,
    ReviewsView, review_log, source_state as reviews_state,
};
pub use search::{
    CONTEXT_CHARS, Found, Hit, Matched, QUERY_CHARS_MAX, Query, QueryError, RESULTS_MAX, Results,
    Snippet, search,
};
pub use work_items::{
    Blocker, Children, CommentMarks, DESCRIPTION_CHARS, Entry, EpicRef, Head, ItemRelations,
    RowKind, StatusSection, Teaser, WorkItemRow, WorkItemsFailure, WorkItemsFault, WorkItemsView,
    source_state as work_items_state,
};

use crate::gh::Reading;
use crate::gist::{Ask, GistView};
use crate::ledger::Slug;
use crate::map::WorkMap;
use crate::types::{
    ActivityKind, Instant, Link, PendingCard, ResumeCommand, ResumeUnavailable, SafeUrl, Session,
    SessionId, TurnEnd, WaitingFor,
};
use crate::util::redact::Redacted;

/// The model at one moment.
#[derive(Debug, Clone)]
pub struct Model {
    pub generated_at: Instant,
    pub health: Health,
    /// One entry per pending card, the one waiting longest first; [`Model::inbox`] is those
    /// on the human.
    pub cards: Vec<CardEntry>,
    /// Live, parked and unclassifiable sessions in a fixed order: pinned first, in pin order,
    /// then in the order their processes started, so a session keeps its place while it
    /// lives and a new one joins at the end.
    pub sessions: Vec<SessionView>,
    /// Sessions with a transcript and no process, the most recent first.
    pub dormant: Vec<SessionView>,
    /// Sessions whose activity is `Unknown`, which no page may leave out of its summary: a
    /// session this code could not classify is not calm.
    pub unknown_sessions: u32,
    /// The human prompts each session holds, oldest first, for search; a session with none
    /// has no entry.
    pub prompts: HashMap<SessionId, Arc<[HeldPrompt]>>,
    /// The user's open Jira work items, joined to the sessions that mention them.
    pub work_items: WorkItemsView,
    /// Pull requests someone asked the user to approve; they are cards in the inbox.
    pub reviews: ReviewsView,
    /// What was done from review cards, newest first; `None` where no channel is configured.
    pub review_log: Option<Vec<ReviewLogRow>>,
    /// The sessions of the last week with what each is doing, and where the tickets and pull
    /// requests they link stand.
    pub map: WorkMap,
    /// The plan's rate-limit windows. Their failure is not something the inbox's calm depends
    /// on, so the header does not list it; the gauges say it themselves.
    pub usage: crate::usage::Reading,
    /// Who owns which ticket, rollout and topic, and what each session waits for, as the
    /// sessions declared it.
    pub coordination: Coordination,
    /// What is due and who should act on it; off without the config's `[followups]`.
    pub followups: followups::FollowUpsView,
    /// The saved sets of open sessions, to resume after a crash or a reboot.
    pub saves: crate::saves::SavesView,
    /// The PAM entitlements and grants as last read; `None` without the config's `[pam]`.
    /// Their failures are the PAM page's own, like the usage gauges'.
    pub pam: Option<crate::pam::Reading>,
}

/// The coordination ledger as last read. Its failure is shown on its own page and the health
/// page; the inbox's calm does not depend on it, since no card comes from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coordination {
    pub state: SourceState,
    /// The latest good read; empty before one.
    pub ledger: crate::ledger::Ledger,
    /// Lines of the file that held no entry.
    pub bad_lines: Vec<crate::ledger::store::BadLine>,
    /// What the transcripts say slipped: tickets and threads several sessions wrote to, or a
    /// non-owner did, over [`SHARED_WINDOW`]; the most recent first.
    pub shared: Vec<crate::ledger::shared::Shared>,
    /// The open dependencies of the map's tickets and of the work items with a blocking link,
    /// read from their Jira links; the map draws those with an end on it.
    pub dependencies: Vec<crate::jira::links::Dependency>,
    /// Where those reads stand; `None` where no Jira is configured.
    pub links: Option<SourceState>,
}

/// How far back the writes of [`Coordination::shared`] are compared: the week the map shows.
pub const SHARED_WINDOW: jiff::SignedDuration = jiff::SignedDuration::from_hours(7 * 24);

impl Coordination {
    pub fn unread() -> Self {
        Self {
            state: SourceState::NeverRead,
            ledger: crate::ledger::Ledger::default(),
            bad_lines: Vec::new(),
            shared: Vec::new(),
            dependencies: Vec::new(),
            links: None,
        }
    }
}

/// A prompt the human typed, redacted where the model took it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldPrompt {
    pub at: Instant,
    pub text: Redacted<String>,
}

/// Where every source stands. Each failure is here with its time; none is only logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Health {
    /// `claude agents --json --all`.
    pub listing: SourceState,
    /// `~/.claude/sessions` and the process table.
    pub registry: SourceState,
    pub event_log: SourceState,
    /// Log lines that carried no usable event, over the whole log.
    pub event_log_line_errors: u64,
    pub transcripts: Scanned,
    /// Followed transcripts whose latest read failed.
    pub follow_faults: FollowFaults,
    pub gh: GhHealth,
    /// `seen.json`; a corrupt file is `Failed` and is never replaced.
    pub seen: SourceState,
    /// Links that were extracted but could not be rendered as a URL.
    pub links_unrenderable: u32,
    /// Sessions the listing shows that have no session id yet (just launched).
    pub unidentified_listed: u32,
    /// The desktop notification when cards need the human.
    pub notifications: Notifications,
    /// `acli jira workitem search`, the source of the work items page; `None` where there is
    /// no Jira. Its failure is not something the inbox's calm depends on, so the header does
    /// not list it.
    pub work_items: Option<SourceState>,
    /// `acli jira workitem search` and `view`, the source of the comment badges; `None` where
    /// there is no Jira.
    pub work_item_comments: Option<SourceState>,
    /// `acli jira workitem search` of the work items with a blocking link, whose links are
    /// then read; `None` where there is no Jira.
    pub work_items_linked: Option<SourceState>,
    /// `acli jira workitem search` of each open epic's children; `None` where there is no Jira.
    pub epic_children: Option<SourceState>,
    /// The Slack channels and `gh` reads behind the review cards; `None` where no channel is
    /// configured.
    pub reviews: Option<SourceState>,
    /// The runs that write the cards' gists, and `gists.json`.
    pub gists: SourceState,
    /// `answers.jsonl`, the answers the sessions pinned.
    pub answers: StoreHealth,
    /// `names.jsonl`, the names the human gave sessions.
    pub names: StoreHealth,
}

/// Where an append-only JSONL store stands: its latest read, and how many of its lines held
/// nothing usable (counted only from a read that succeeded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreHealth {
    pub state: SourceState,
    pub bad_lines: usize,
}

impl StoreHealth {
    pub const NEVER_READ: Self = Self {
        state: SourceState::NeverRead,
        bad_lines: 0,
    };
}

/// The followed transcripts that could not be read on their latest poll: their sessions are
/// `Unknown`, since what was appended since is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowFaults {
    /// How many transcripts are at fault now.
    pub transcripts: usize,
    /// The most recent failure among them.
    pub latest: Option<FollowFault>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowFault {
    pub at: Instant,
    pub reason: String,
}

/// What sending a desktop notification has done so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notifications {
    /// None has been needed yet.
    Untried,
    /// The latest one was sent at `at`.
    Sent { at: Instant },
    /// `notify-send` is not installed; no further attempt is made.
    Missing { at: Instant },
    /// The latest attempt failed at `at`.
    Failed { at: Instant, reason: String },
}

/// What reading one source last did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceState {
    /// Read completely at `at`.
    Ok { at: Instant },
    /// The latest read failed, or was partial, at `at`.
    Failed { at: Instant, reason: String },
    /// The file at `path` does not exist as of `at`: nothing has written it yet. A source whose
    /// writer has not run is not broken, and is still not read.
    NeverWritten { at: Instant, path: PathBuf },
    /// Not read yet.
    NeverRead,
}

/// What the transcript scan has covered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scanned {
    /// Transcripts discovered on disk.
    pub files: usize,
    /// Entries of the projects directory passed over, with a reason each.
    pub skipped: usize,
    /// Lines of all transcripts that yielded no record.
    pub line_errors: u64,
    /// Transcripts that could not be read; their sessions are `Unknown`.
    pub unreadable: usize,
    /// Whether the projects directory could be walked.
    pub discovery: SourceState,
    pub progress: ScanProgress,
}

/// Whether the transcripts discovered have all been read once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanProgress {
    Complete,
    /// Pages say "still scanning", never an empty inbox.
    InProgress {
        scanned: usize,
        total: usize,
    },
}

/// How current the pull-request states in the links are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GhHealth {
    /// The latest read succeeded with a state.
    pub fresh: usize,
    /// The latest read succeeded: GitHub has no such pull request, or the account cannot see
    /// it. An answer, so it never stops a page from saying calm.
    pub not_found: usize,
    /// A good value is shown beside a later failed read.
    pub stale: usize,
    /// No read has ever succeeded.
    pub failed: usize,
    /// Not asked yet.
    pub unread: usize,
    /// Mentioned past the bound of how many are kept fresh: not read again, so shown as last
    /// read or not read.
    pub beyond: usize,
}

/// What a session has been called, by whoever called it. A page names a session by these and
/// by the tickets it owns, in the order `web::view::card::session_name` sets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Titles {
    /// The name the person gave it.
    pub given: Option<Redacted<String>>,
    /// The topic Claude Code derived from the conversation.
    pub ai: Option<Redacted<String>>,
}

impl Titles {
    /// The one title where no ticket is consulted: the given name, else the AI title.
    pub fn preferred(&self) -> Option<&Redacted<String>> {
        self.given.as_ref().or(self.ai.as_ref())
    }
}

/// A session with everything a page shows about it.
#[derive(Debug, Clone)]
pub struct SessionView {
    pub session: Session,
    pub titles: Titles,
    pub pending: Option<PendingCard>,
    pub links: Vec<LinkView>,
    /// Absent when the command cannot be formed; the reason is the error.
    pub resume: Result<ResumeCommand, ResumeUnavailable>,
    /// Newest first, at most [`LAST_TURN_ENDS`].
    pub last_turn_ends: Vec<TurnEnd>,
    /// The latest sign of life in any source.
    pub last_activity: Option<Instant>,
    /// When its process started, from the listing or the registry; `None` when neither says.
    pub started_at: Option<Instant>,
    pub pin: Pin,
    /// The latest gist written for the session, whichever of its cards it was for.
    pub gist: Option<Redacted<String>>,
    /// The answers the session pinned for the human, newest first.
    pub answers: Vec<PinnedAnswer>,
}

/// An answer a session pinned, with the human's prompt it answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedAnswer {
    pub at: Instant,
    /// The session's few words for what was asked.
    pub question: Redacted<String>,
    /// Markdown.
    pub answer: Redacted<String>,
    /// The human's latest prompt before the answer: the question in their own words, when
    /// the transcript holds one.
    pub asked: Option<HeldPrompt>,
    pub read: AnswerRead,
}

/// Whether the session's page has shown the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerRead {
    Read,
    Unread,
}

/// Whether a session pinned answers its page has not shown: while it has, its card is in the
/// inbox whatever else it says, since an answer is something the human asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewAnswers {
    AllRead,
    /// `newest` is the latest answer's time, what reading them marks through.
    Unread {
        newest: Instant,
    },
}

impl NewAnswers {
    /// From the session's answers, newest first: a read mark covers every answer up to it, so
    /// some are unread exactly when the newest is.
    pub fn of(answers: &[PinnedAnswer]) -> Self {
        match answers.first() {
            Some(newest) if newest.read == AnswerRead::Unread => Self::Unread { newest: newest.at },
            Some(_) | None => Self::AllRead,
        }
    }
}

impl SessionView {
    /// How many of its pinned answers its page has not shown.
    pub fn unread_answers(&self) -> usize {
        self.answers
            .iter()
            .filter(|answer| answer.read == AnswerRead::Unread)
            .count()
    }
}

/// Whether the human pinned the session. Pinned sessions sort first, in the order they were
/// pinned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pin {
    Pinned(PinRank),
    Unpinned,
}

/// A pin's place in the order pins were made: the earliest pin is rank 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PinRank(usize);

impl PinRank {
    /// The pin at `index` in pin order.
    pub const fn at(index: usize) -> Self {
        Self(index)
    }
}

/// How many turn ends a [`SessionView`] keeps.
pub const LAST_TURN_ENDS: NonZeroUsize = NonZeroUsize::new(5).unwrap();

/// A link a card shows: where it goes, and what GitHub says about it when it is a pull request.
#[derive(Debug, Clone)]
pub struct LinkView {
    pub link: Link,
    pub url: SafeUrl,
    pub pr: Option<Reading>,
}

/// Whether the human has marked the card done since it appeared (stored as "seen").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Seen {
    Unseen,
    Seen,
}

/// Where a card's session stands in the coordination ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitStanding {
    /// It declared no wait.
    None,
    /// It waits on something that has not come.
    Waiting(Waiting),
    /// What it waited on has come: it has something to do.
    Over,
}

/// What a session waits on while the wait lasts, as its own `conn wait` declared it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waiting {
    /// The next finish of a rollout: a release, the user's to run and often not today.
    Release { rollout: Slug, run: ReleaseRun },
    /// Another session's ticket or topic, or a time, in the ledger's words: conn sees it end.
    Other { on: String },
    /// What `--for` described, in the session's words. Nothing tells conn whose move it is (a
    /// session often declares one on the human), so it places no card: the turn's gist does.
    Described { on: String },
}

/// Whether the release a session waits on is being run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseRun {
    /// Nobody runs it: the work is held until someone does.
    NotStarted,
    Running,
}

/// Whether the ledger places a card: a wait the session declared places only a finished turn,
/// since a question or a block is on the human, or the quota, whatever the session waits on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// The ledger does not place it: a question or a block, a session with no wait, or a ledger
    /// not read yet.
    Normal,
    /// A finished turn whose session's wait is over: it has something to do.
    Over,
    /// A finished turn of a session that waits on something other than the human now.
    Waiting(Waiting),
}

impl Standing {
    pub fn of(card: &PendingCard, wait: WaitStanding) -> Self {
        match (Decider::of(card), wait) {
            (Decider::Kind(_), _) | (Decider::Turn, WaitStanding::None) => Self::Normal,
            (Decider::Turn, WaitStanding::Over) => Self::Over,
            (Decider::Turn, WaitStanding::Waiting(on)) => Self::Waiting(on),
        }
    }

    /// What the session waits on, when its card is placed by the wait.
    pub const fn waiting(&self) -> Option<&Waiting> {
        match self {
            Self::Waiting(on) => Some(on),
            Self::Over | Self::Normal => None,
        }
    }
}

/// What decides where a card goes: its kind alone, or, for a finished turn that ends on no
/// question, the session's declared wait and then the gist. The one statement of which cards a
/// declared wait can place, read by both [`Standing::of`] and [`Claim::of`].
enum Decider {
    Kind(Claim),
    Turn,
}

impl Decider {
    /// A quota hold is nobody's to end; a question, open or ending a turn, and any other block
    /// are the human's whatever the session declared it waits on.
    const fn of(card: &PendingCard) -> Self {
        match card {
            PendingCard::Blocked {
                on: WaitingFor::QuotaHold,
                ..
            } => Self::Kind(Claim::Elsewhere(Elsewhere::QuotaHold)),
            PendingCard::Asked { .. }
            | PendingCard::Blocked { .. }
            | PendingCard::Turn {
                turn: TurnEnd { asked: Some(_), .. },
                ..
            } => Self::Kind(Claim::OnYou),
            PendingCard::Turn { .. } => Self::Turn,
        }
    }
}

/// Whether a card asks the human for something now, which is what puts it in the inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claim {
    /// Blocked on the human or asking them a question; a finished turn whose declared wait is
    /// over; or, with no declared wait, a turn whose gist names a decision or a move or is not
    /// written yet: a summariser that has not read the card, or misreads it, errs towards
    /// showing it.
    OnYou,
    /// Nothing the human does now moves it; the Sessions page shows it, the inbox counts it.
    Elsewhere(Elsewhere),
}

/// Why a card is not the human's to act on now. Declared in the order the inbox counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Elsewhere {
    /// The session waits for a release only the human runs, and nobody runs it yet: the
    /// human's, but often not today.
    Release,
    /// The session waits on other people, a running release, another session or a time, as
    /// its gist reads it or as the wait it declared says.
    Others,
    /// The card only reports.
    Report,
    /// The session waits for the usage quota to reset.
    QuotaHold,
}

impl Claim {
    /// The card's kind decides first: a quota hold is nobody's to end, and a question, open or
    /// ending a turn, or any other block is the human's whatever the session declared it waits
    /// on. For any other finished turn the ledger's placement decides next, since the session
    /// declared its wait itself; then what its gist asks.
    pub const fn of(card: &PendingCard, standing: &Standing, ask: Option<Ask>) -> Self {
        match Decider::of(card) {
            Decider::Kind(claim) => claim,
            Decider::Turn => Self::of_turn(standing, ask),
        }
    }

    const fn of_turn(standing: &Standing, ask: Option<Ask>) -> Self {
        match (standing, ask) {
            (Standing::Over, _)
            | (
                Standing::Normal | Standing::Waiting(Waiting::Described { .. }),
                None | Some(Ask::Decide | Ask::Act),
            ) => Self::OnYou,
            (
                Standing::Waiting(Waiting::Release {
                    run: ReleaseRun::NotStarted,
                    ..
                }),
                _,
            ) => Self::Elsewhere(Elsewhere::Release),
            (
                Standing::Waiting(
                    Waiting::Release {
                        run: ReleaseRun::Running,
                        ..
                    }
                    | Waiting::Other { .. },
                ),
                _,
            )
            | (
                Standing::Normal | Standing::Waiting(Waiting::Described { .. }),
                Some(Ask::Others),
            ) => Self::Elsewhere(Elsewhere::Others),
            (
                Standing::Normal | Standing::Waiting(Waiting::Described { .. }),
                Some(Ask::Nothing),
            ) => Self::Elsewhere(Elsewhere::Report),
        }
    }
}

/// Which way [`Model::walk`] goes through the inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// Towards the newer cards, from the longest waiting.
    Next,
    /// Towards the longer waiting cards, from the newest.
    Previous,
}

/// What [`Model::walk`] found.
#[derive(Debug, Clone, Copy)]
pub enum Walk<'m> {
    /// The inbox holds no card on the human.
    Empty,
    /// `of` cards are in the inbox, and none of their sessions runs in a terminal.
    NoTerminal { of: usize },
    /// The card to raise: the `ordinal`th of the inbox's `of`, counted from 1.
    Card {
        entry: &'m CardEntry,
        ordinal: usize,
        of: usize,
    },
}

/// One pending card: a session's turn end, question or wait that no later prompt answered.
#[derive(Debug, Clone)]
pub struct CardEntry {
    pub session: SessionId,
    pub titles: Titles,
    pub card: PendingCard,
    /// Set from the ledger once it is read; [`Standing::Normal`] before.
    pub standing: Standing,
    /// Marked done by the human: whatever it asked, the inbox no longer shows it.
    pub seen: Seen,
    /// The turn end before the pending one (for a question: the latest turn end), redacted
    /// and then cut to [`NOW_LINE_CHARS`], as context for what the card is about.
    pub now_line: Option<Redacted<String>>,
    pub links: Vec<LinkView>,
    /// What the session is about, as its gist says.
    pub gist: GistView,
    /// What the card waits for; `None` until the card or its gist says.
    pub ask: Option<Ask>,
    /// Whether its session pinned answers the human has not read.
    pub answers: NewAnswers,
}

impl CardEntry {
    pub const fn claim(&self) -> Claim {
        Claim::of(&self.card, &self.standing, self.ask)
    }

    /// Where it is shown: in the inbox while it is the human's now and not marked done, or
    /// while its session has answers the human has not read, whatever the card says.
    pub const fn place(&self) -> Place {
        match (self.claim(), self.seen, self.answers) {
            (_, _, NewAnswers::Unread { .. })
            | (Claim::OnYou, Seen::Unseen, NewAnswers::AllRead) => Place::Inbox,
            (Claim::OnYou, Seen::Seen, NewAnswers::AllRead) => Place::Done,
            (Claim::Elsewhere(why), _, NewAnswers::AllRead) => Place::Elsewhere(why),
        }
    }

    /// What "Done" marks: the card while it is the human's, and the answers that hold it in the
    /// inbox. A card that is not theirs is left unmarked, so that its wait ending still brings
    /// it back.
    pub const fn done_marks(&self) -> DoneMarks {
        DoneMarks {
            card: match self.claim() {
                Claim::OnYou => Some(self.card.since()),
                Claim::Elsewhere(_) => None,
            },
            answers: match self.answers {
                NewAnswers::Unread { newest } => Some(newest),
                NewAnswers::AllRead => None,
            },
        }
    }
}

/// What one "Done" marks: the card that appeared at `card`, and the session's answers through
/// `answers`. The action refuses one that marks neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoneMarks {
    pub card: Option<Instant>,
    pub answers: Option<Instant>,
}

/// Where a card is shown: the inbox, or only the Sessions page and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Inbox,
    /// The human's, and marked done.
    Done,
    Elsewhere(Elsewhere),
}

/// How much of the earlier turn end the inbox shows.
pub const NOW_LINE_CHARS: usize = 200;

impl Model {
    /// The model before anything has been read: every source `NeverRead`, the scan not
    /// begun. It shows no calm, because [`Health`] says nothing was observed.
    pub fn unread(now: Instant) -> Self {
        Self {
            generated_at: now,
            health: Health {
                listing: SourceState::NeverRead,
                registry: SourceState::NeverRead,
                event_log: SourceState::NeverRead,
                event_log_line_errors: 0,
                transcripts: Scanned {
                    files: 0,
                    skipped: 0,
                    line_errors: 0,
                    unreadable: 0,
                    discovery: SourceState::NeverRead,
                    progress: ScanProgress::InProgress {
                        scanned: 0,
                        total: 0,
                    },
                },
                gh: GhHealth::default(),
                seen: SourceState::NeverRead,
                links_unrenderable: 0,
                unidentified_listed: 0,
                notifications: Notifications::Untried,
                follow_faults: FollowFaults {
                    transcripts: 0,
                    latest: None,
                },
                work_items: Some(SourceState::NeverRead),
                work_item_comments: None,
                work_items_linked: None,
                epic_children: None,
                reviews: None,
                gists: SourceState::NeverRead,
                answers: StoreHealth::NEVER_READ,
                names: StoreHealth::NEVER_READ,
            },
            cards: Vec::new(),
            sessions: Vec::new(),
            dormant: Vec::new(),
            unknown_sessions: 0,
            prompts: HashMap::new(),
            work_items: WorkItemsView::NeverRead,
            reviews: ReviewsView::Off,
            review_log: None,
            map: WorkMap::default(),
            usage: crate::usage::Reading::default(),
            coordination: Coordination::unread(),
            followups: followups::FollowUpsView::Off,
            saves: crate::saves::SavesView::default(),
            pam: None,
        }
    }

    /// The cards on the human, the one waiting longest first: the inbox.
    pub fn inbox(&self) -> impl Iterator<Item = &CardEntry> {
        self.cards
            .iter()
            .filter(|entry| entry.place() == Place::Inbox)
    }

    /// The inbox card `conn next` and `conn prev` raise: among the cards whose session runs in
    /// a terminal, the first beside `focused`'s card in the inbox's order, the `way` given,
    /// wrapping round at the end; when `focused` has no card there, the longest waiting
    /// ([`Way::Next`]) or the newest ([`Way::Previous`]). The caller passes the terminal focused
    /// last, so pressing it again, from the terminal it raised or from the browser after it,
    /// moves on. Review requests are not sessions and have no terminal.
    pub fn walk(&self, focused: Option<&SessionId>, way: Way) -> Walk<'_> {
        let inbox: Vec<&CardEntry> = self.inbox().collect();
        let of = inbox.len();
        let Some(last) = of.checked_sub(1) else {
            return Walk::Empty;
        };
        let in_terminal = |entry: &CardEntry| {
            self.session(&entry.session)
                .is_some_and(|view| view.session.runs_in_terminal())
        };
        let at = focused.and_then(|id| inbox.iter().position(|entry| entry.session == *id));
        // Every index once, from the first one the way gives on, wrapping round.
        let order: Vec<usize> = match way {
            Way::Next => {
                let start = at.map_or(0, |index| (index + 1) % of);
                (0..of).map(|step| (start + step) % of).collect()
            }
            Way::Previous => {
                let start = at.map_or(last, |index| (index + last) % of);
                (0..of).map(|step| (start + of - step) % of).collect()
            }
        };
        order
            .into_iter()
            .find_map(|index| {
                let entry = *inbox.get(index)?;
                in_terminal(entry).then_some(Walk::Card {
                    entry,
                    ordinal: index + 1,
                    of,
                })
            })
            .unwrap_or(Walk::NoTerminal { of })
    }

    /// How many things the inbox holds: the cards on the human and the review requests.
    pub fn inbox_count(&self) -> usize {
        self.inbox().count() + self.reviews.cards().len()
    }

    /// The pending card of `id`, if it has one.
    pub fn card(&self, id: &SessionId) -> Option<&CardEntry> {
        self.cards.iter().find(|entry| entry.session == *id)
    }

    pub fn session(&self, id: &SessionId) -> Option<&SessionView> {
        self.sessions
            .iter()
            .chain(&self.dormant)
            .find(|view| view.session.id == *id)
    }

    /// Sessions by the kind of their activity, most urgent kind first, for a page's counts.
    pub fn activity_counts(&self) -> BTreeMap<ActivityKind, usize> {
        let mut counts = BTreeMap::new();
        for view in self.sessions.iter().chain(&self.dormant) {
            *counts.entry(view.session.activity.kind()).or_insert(0) += 1;
        }
        counts
    }
}

#[cfg(test)]
mod tests {
    //! Which cards are the human's: tables over every kind of card, ledger placement and ask,
    //! each expected placement written out by hand.

    use super::*;
    use crate::testutil::{asked as the_question, secs as at, session_id as id};
    use crate::types::{AssistantText, BackgroundTasks, TurnTrigger};

    fn turn(n: u8, trigger: TurnTrigger, secs: i64) -> PendingCard {
        PendingCard::Turn {
            session: id(n),
            turn: TurnEnd {
                at: at(secs),
                trigger,
                text: AssistantText::of(""),
                background_tasks: BackgroundTasks::Unknown,
                asked: None,
            },
            since: at(secs),
        }
    }

    /// A finished turn that ends on a structured question.
    fn turn_asking(n: u8) -> PendingCard {
        let mut card = turn(n, TurnTrigger::Human, 0);
        if let PendingCard::Turn { turn, .. } = &mut card {
            turn.asked = Some(the_question());
        }
        card
    }

    fn asked(n: u8, secs: i64) -> PendingCard {
        PendingCard::Asked {
            session: id(n),
            asked: the_question(),
            since: at(secs),
        }
    }

    fn blocked(n: u8, on: WaitingFor) -> PendingCard {
        PendingCard::Blocked {
            session: id(n),
            on,
            since: at(1),
        }
    }

    fn release(run: ReleaseRun) -> Waiting {
        Waiting::Release {
            rollout: Slug::parse("web").unwrap(),
            run,
        }
    }

    fn other() -> Waiting {
        Waiting::Other { on: "ABC-1".into() }
    }

    /// A wait places only a finished turn that asks no question: a question or a block, a
    /// quota hold among them, is placed by nothing the session declared.
    /// Mutation, each ran red on its row: let a wait place a blocked card, or a turn that ends
    /// on a question; let `Over` leave a turn `Normal`.
    #[test]
    fn a_wait_places_only_a_finished_turn() {
        let turn = turn(1, TurnTrigger::Human, 0);
        let permission = blocked(2, WaitingFor::PermissionPrompt);
        let quota = blocked(3, WaitingFor::QuotaHold);
        let waiting = || WaitStanding::Waiting(other());
        for (card, wait, expected) in [
            (&turn, WaitStanding::None, Standing::Normal),
            (&turn, WaitStanding::Over, Standing::Over),
            (&turn, waiting(), Standing::Waiting(other())),
            (&permission, WaitStanding::None, Standing::Normal),
            (&permission, waiting(), Standing::Normal),
            (&asked(4, 0), waiting(), Standing::Normal),
            (&turn_asking(5), waiting(), Standing::Normal),
            (&quota, WaitStanding::Over, Standing::Normal),
            (&quota, waiting(), Standing::Normal),
        ] {
            assert_eq!(
                Standing::of(card, wait.clone()),
                expected,
                "{card:?} {wait:?}"
            );
        }
    }

    /// The inbox's rule: what is on the human, and why the rest is not. A question or a block
    /// is on the human whatever its gist says, a quota hold never; for a finished turn, one
    /// with no gist yet is on the human, and a wait conn sees end outranks the gist, while a
    /// described one (`--for`) leaves the turn to it.
    /// Mutation, each ran red on its row: send an unread gist (`None`) elsewhere; read the
    /// gist before the wait; drop the quota check; read a block's gist; let a wait hide a turn
    /// that ends on a question; file a running release
    /// as `Release`; swap `Others` and `Report`; let a described wait place as `Others`.
    #[test]
    fn the_inbox_holds_what_waits_on_the_human() {
        use Elsewhere::{Others, QuotaHold, Release, Report};
        let turn = turn(1, TurnTrigger::Human, 0);
        let quota = blocked(2, WaitingFor::QuotaHold);
        let not_started = Standing::Waiting(release(ReleaseRun::NotStarted));
        let running = Standing::Waiting(release(ReleaseRun::Running));
        let on_other = Standing::Waiting(other());
        let described = Standing::Waiting(Waiting::Described {
            on: "the user to merge #42".into(),
        });
        for (card, standing, ask, expected) in [
            (&turn, &Standing::Normal, None, Claim::OnYou),
            (&turn, &Standing::Normal, Some(Ask::Decide), Claim::OnYou),
            (&turn, &Standing::Normal, Some(Ask::Act), Claim::OnYou),
            (
                &turn,
                &Standing::Normal,
                Some(Ask::Others),
                Claim::Elsewhere(Others),
            ),
            (
                &turn,
                &Standing::Normal,
                Some(Ask::Nothing),
                Claim::Elsewhere(Report),
            ),
            (&turn, &Standing::Over, Some(Ask::Nothing), Claim::OnYou),
            (
                &blocked(3, WaitingFor::PermissionPrompt),
                &Standing::Normal,
                Some(Ask::Nothing),
                Claim::OnYou,
            ),
            (
                &asked(4, 0),
                &Standing::Normal,
                Some(Ask::Others),
                Claim::OnYou,
            ),
            (&turn_asking(5), &on_other, Some(Ask::Decide), Claim::OnYou),
            (
                &turn,
                &not_started,
                Some(Ask::Decide),
                Claim::Elsewhere(Release),
            ),
            (&turn, &running, None, Claim::Elsewhere(Others)),
            (&turn, &on_other, Some(Ask::Act), Claim::Elsewhere(Others)),
            // A described wait places nothing: the gist does, as with no wait.
            (&turn, &described, None, Claim::OnYou),
            (&turn, &described, Some(Ask::Decide), Claim::OnYou),
            (
                &turn,
                &described,
                Some(Ask::Others),
                Claim::Elsewhere(Others),
            ),
            (
                &turn,
                &described,
                Some(Ask::Nothing),
                Claim::Elsewhere(Report),
            ),
            (
                &quota,
                &Standing::Normal,
                Some(Ask::Nothing),
                Claim::Elsewhere(QuotaHold),
            ),
            (&quota, &Standing::Normal, None, Claim::Elsewhere(QuotaHold)),
        ] {
            assert_eq!(
                Claim::of(card, standing, ask),
                expected,
                "{standing:?} {ask:?}"
            );
        }
    }

    /// A card the human marked done leaves the inbox; one that is not theirs never enters it.
    /// Mutation, each ran red: ignore `seen`; let a seen elsewhere card count as done.
    #[test]
    fn a_card_marked_done_leaves_the_inbox() {
        let mut entry = crate::testutil::card_entry(1, turn(1, TurnTrigger::Human, 0));
        assert_eq!(entry.place(), Place::Inbox);
        entry.seen = Seen::Seen;
        assert_eq!(entry.place(), Place::Done);
        entry.ask = Some(Ask::Nothing);
        assert_eq!(entry.place(), Place::Elsewhere(Elsewhere::Report));
    }

    /// Unread answers hold any card in the inbox, one the human marked done or one that is not
    /// theirs; Done then marks the answers, and the card only when it is theirs.
    /// Mutation, each ran red: drop the unread-answers arm of `place`; mark the card whatever
    /// its claim; leave the answers out of the marks.
    #[test]
    fn unread_answers_hold_a_card_in_the_inbox_until_read() {
        let since = at(0);
        let newest = at(30);
        let mut entry = crate::testutil::card_entry(1, turn(1, TurnTrigger::Human, 0));
        entry.ask = Some(Ask::Others);
        entry.answers = NewAnswers::Unread { newest };
        assert_eq!(entry.place(), Place::Inbox);
        assert_eq!(
            entry.done_marks(),
            DoneMarks {
                card: None,
                answers: Some(newest)
            },
            "a card that is not the human's stays unmarked, so its wait ending brings it back"
        );
        entry.ask = Some(Ask::Decide);
        entry.seen = Seen::Seen;
        assert_eq!(entry.place(), Place::Inbox, "done before the answer came");
        assert_eq!(
            entry.done_marks(),
            DoneMarks {
                card: Some(since),
                answers: Some(newest)
            }
        );
        entry.answers = NewAnswers::AllRead;
        assert_eq!(entry.place(), Place::Done);
        entry.ask = Some(Ask::Others);
        assert_eq!(entry.place(), Place::Elsewhere(Elsewhere::Others));
    }
}
