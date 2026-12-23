//! What is due, and who is best placed to act on it: the Follow-ups page.
//!
//! Everything due is found by a rule over facts conn already holds, never a model's reading: a
//! comment on a work item after the user's latest one, a session's wait that is over while the
//! session sits still, a release sessions wait on that nobody runs, a claim whose owner is gone,
//! the work items in a status the user named as waiting for their close check, a reminder whose
//! time has come. What is due of one session is one follow-up, which names who acts (the session
//! that holds the context, a new session, or the user) and the prompt to hand it; the page only
//! shows them, and the human's own paste or Enter starts anything.
//!
//! The close checks are one thing due, a sweep, because one session checking each item's exit
//! criteria in turn costs less than a session per item. An item not ready for its check stays
//! out of it: one a running rollout ships, one a session that may be running owns, and one
//! whose check a session put off with `conn defer` until a time not yet come. Checking those
//! only finds out again that it is too soon, or bounces off their owner.

use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::path::PathBuf;

use crate::config::FollowUpsConfig;
use crate::gh::PullRequestEnd;
use crate::jira::WorkItemKey;
use crate::jira::comments::Unseen;
use crate::ledger::{
    CloseCheck, Deferral, Ledger, Note, Outcome, Release, Reminder, Run, Slug, Subject, Timing,
    WaitOn, WaitState,
};
use crate::model::{SessionView, StatusSection, WorkItemRow, WorkItemsView};
use crate::types::{ActivityKind, Instant, JiraKey, SafeUrl, SessionId};
use crate::util::redact::Redacted;

/// The page's content: off without its config section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowUpsView {
    Off,
    On {
        /// The most pressing first, by the most pressing thing in each.
        due: Vec<FollowUp>,
        /// Items waiting for their close check that are not ready for it: the soonest due
        /// first, then those with no date.
        not_yet: Vec<NotYet>,
        /// Reminders whose time has not come (`conn remind`): the soonest first.
        reminders: Vec<Reminder>,
    },
}

/// A work item in a close status that is not ready for its check, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotYet {
    pub item: ClosingItem,
    pub hold: Hold,
}

/// Why an item is not ready for its close check, the first that holds of these.
///
/// `deferred` on the first two is a check also put off until a time not yet come, so the
/// reader is told when it is due even while something else holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    /// A running rollout said it ships it: it is still going out.
    RollingOut {
        rollout: Slug,
        run: Run,
        deferred: Option<Deferral>,
    },
    /// A session that may be running owns it: it holds the context and closes it itself, and
    /// the guard would refuse another session's writes to it.
    WithOwner {
        owner: SessionId,
        presence: Presence,
        deferred: Option<Deferral>,
    },
    /// A session put its check off until a time not yet come.
    Deferred(Deferral),
}

impl Hold {
    /// The check put off, when it was.
    pub const fn deferral(&self) -> Option<&Deferral> {
        match self {
            Self::RollingOut { deferred, .. } | Self::WithOwner { deferred, .. } => {
                deferred.as_ref()
            }
            Self::Deferred(deferral) => Some(deferral),
        }
    }

    /// The list's order: by the time it is put off until, the soonest first; then the undated,
    /// rolling out before with the owner.
    fn rank(&self) -> (Undated, Option<Instant>, u8) {
        let group = match self {
            Self::RollingOut { .. } => 0,
            Self::WithOwner { .. } => 1,
            Self::Deferred(_) => 2,
        };
        match self.deferral() {
            Some(deferral) => (Undated::No, Some(deferral.until), group),
            None => (Undated::Yes, None, group),
        }
    }
}

/// Whether a held item has no date it is due: those sort after every dated one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Undated {
    No,
    Yes,
}

/// A listed work item in a status the user named as shipped and waiting for its close check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosingItem {
    pub key: WorkItemKey,
    pub url: Option<SafeUrl>,
    pub summary: Redacted<String>,
    pub status: Redacted<String>,
}

/// An item due its close check, and what to check when a session put it off until now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseCheckDue {
    pub item: ClosingItem,
    pub reached: Option<Deferral>,
}

/// Everything due that one hand-over covers: the things that go to one session, running or
/// gone, together, since it takes them in one prompt; each other thing by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowUp {
    pub handler: Handler,
    /// The most pressing first; never empty.
    first: DueItem,
    rest: Vec<DueItem>,
}

/// One thing due, and since when (when known).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueItem {
    pub due: Due,
    pub since: Option<Instant>,
}

/// One thing due and who should act on it: what a rule finds, before the things of one session
/// are put together.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    item: DueItem,
    handler: Handler,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Due {
    /// One of the user's open work items, with every reason it is due; never without one.
    Ticket {
        key: WorkItemKey,
        url: Option<SafeUrl>,
        summary: Redacted<String>,
        reasons: Vec<TicketReason>,
        /// The sessions whose text names it, active first.
        mentioned_in: Vec<SessionId>,
    },
    /// A topic whose owner is gone.
    Topic { subject: Subject, owner: SessionId },
    /// A session's wait is over and the session is not at work on it.
    Wait {
        session: SessionId,
        on: WaitOn,
        then: Note,
        over: Over,
    },
    /// Sessions wait on the next finish of a rollout that nobody is running.
    Release {
        rollout: Slug,
        waiting: Vec<SessionId>,
    },
    /// Work items whose close check can be done now, for one session to sweep; never empty.
    CloseChecks { items: Vec<CloseCheckDue> },
    /// A reminder's time has come and nobody has ended it.
    Reminder(Reminder),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TicketReason {
    /// Someone wrote `count` comments after the user's latest, the newest at `newest`.
    Asked {
        count: NonZeroUsize,
        newest: Instant,
    },
    /// The session that owns it is gone: nothing is left to resume. Not said of an item
    /// waiting for its close check, which the check takes over.
    OwnerGone { owner: SessionId },
}

/// How a wait ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Over {
    Rollout {
        outcome: Outcome,
        at: Instant,
    },
    Time {
        at: Instant,
    },
    Released {
        by: SessionId,
        at: Instant,
    },
    /// Jira resolved the ticket the wait was on or about, with `resolution`, at `at` (when
    /// Jira gave no time, when it was found closed).
    TicketClosed {
        ticket: JiraKey,
        resolution: String,
        at: Instant,
    },
    /// The pull request the wait was on was merged or closed.
    PullRequest(PullRequestEnd),
}

/// Who should act.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handler {
    /// The session that owns the thing or whose wait it is: it holds the context.
    Session { id: SessionId, presence: Presence },
    /// No session can pick it up: a new one, in `dir`. That is the directory of `after`, the gone
    /// session whose work it is, or else of a session that named it, when either is known.
    NewSession {
        dir: Option<PathBuf>,
        after: Option<SessionId>,
    },
    /// Only the user can: a release is started by a person or the session they ask.
    You,
}

/// Where a handling session is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// A turn or its background work is running.
    Working,
    /// A process, with nothing running.
    Live,
    /// No process; its transcript can be resumed.
    Dormant,
    /// Its process could not be told; it may be running, so it is not resumed.
    Unknown,
}

/// How pressing a row is: a person waiting on the user first, housekeeping last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Asked,
    WaitOver,
    Release,
    OwnerGone,
    Closing,
}

impl TicketReason {
    const fn tier(&self) -> Tier {
        match self {
            Self::Asked { .. } => Tier::Asked,
            Self::OwnerGone { .. } => Tier::OwnerGone,
        }
    }
}

impl DueItem {
    /// The rows' order: the most pressing first, then the longest due, then those with no date.
    fn rank(&self) -> (Tier, bool, Option<Instant>) {
        (self.tier(), self.since.is_none(), self.since)
    }

    fn tier(&self) -> Tier {
        match &self.due {
            Due::Ticket { reasons, .. } => reasons
                .iter()
                .map(TicketReason::tier)
                .min()
                .unwrap_or(Tier::OwnerGone),
            Due::Topic { .. } => Tier::OwnerGone,
            Due::Wait { .. } | Due::Reminder(_) => Tier::WaitOver,
            Due::Release { .. } => Tier::Release,
            Due::CloseChecks { .. } => Tier::Closing,
        }
    }
}

/// Where a session is, or `None` when it is gone: no process and nothing to resume, or older
/// than anything the model lists.
fn presence(views: &[&SessionView], id: &SessionId) -> Option<Presence> {
    let view = views.iter().find(|view| view.session.id == *id)?;
    match view.session.activity.kind() {
        ActivityKind::Running | ActivityKind::Watching => Some(Presence::Working),
        ActivityKind::Blocked | ActivityKind::Idle => Some(Presence::Live),
        ActivityKind::Dormant => Some(Presence::Dormant),
        ActivityKind::Unknown => Some(Presence::Unknown),
        ActivityKind::Gone => None,
    }
}

/// The directory of the first of `sessions` that worked in one.
fn dir_of(views: &[&SessionView], sessions: &[SessionId]) -> Option<PathBuf> {
    sessions.iter().find_map(|id| {
        views
            .iter()
            .find(|view| view.session.id == *id)
            .and_then(|view| view.session.cwd.clone())
    })
}

/// What is due at `now`, the most pressing first, then the longest due, and the items waiting
/// for a close check they are not ready for.
pub fn build(
    config: &FollowUpsConfig,
    work_items: &WorkItemsView,
    ledger: &Ledger,
    sessions: &[SessionView],
    dormant: &[SessionView],
    now: Instant,
) -> FollowUpsView {
    let views: Vec<&SessionView> = sessions.iter().chain(dormant).collect();
    let listed = match work_items {
        WorkItemsView::Listed { sections, .. } => sections.as_slice(),
        WorkItemsView::NoJira | WorkItemsView::NeverRead | WorkItemsView::Failed(_) => &[],
    };
    let closing = Closing::sort(config, listed, ledger, &views, now);
    let (reminders_due, reminders) = reminders(ledger, &views, now);
    let mut rows: Vec<Row> = tickets(config, listed, ledger, &views)
        .into_iter()
        .chain(close_checks(closing.due, &views))
        .chain(topics(ledger, &views))
        .chain(waits(ledger, &views, now))
        .chain(releases(ledger, now))
        .chain(reminders_due)
        .collect();
    rows.sort_by_key(|row| row.item.rank());
    FollowUpsView::On {
        due: by_session(rows),
        not_yet: closing.not_yet,
        reminders,
    }
}

/// `rows` in their order, each session's put together at its first.
fn by_session(rows: Vec<Row>) -> Vec<FollowUp> {
    let mut follow_ups: Vec<FollowUp> = Vec::new();
    for Row { item, handler } in rows {
        let whose = handler.whose();
        let same = follow_ups
            .iter_mut()
            .find(|follow_up| whose.is_some() && follow_up.handler.whose() == whose);
        match same {
            Some(follow_up) => {
                // A gone session's directory may be known from one of its things only.
                if let (Handler::NewSession { dir, .. }, Handler::NewSession { dir: known, .. }) =
                    (&mut follow_up.handler, handler)
                {
                    *dir = dir.take().or(known);
                }
                follow_up.rest.push(item);
            }
            None => follow_ups.push(FollowUp::new(handler, item, Vec::new())),
        }
    }
    follow_ups
}

/// Where a listed work item is, by the status the user's config names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Being worked on.
    Open,
    /// Shipped and waiting for its close check.
    Closing,
}

fn stage(config: &FollowUpsConfig, section: &StatusSection) -> Stage {
    if config
        .close_statuses
        .iter()
        .any(|status| status == section.status.as_str())
    {
        Stage::Closing
    } else {
        Stage::Open
    }
}

/// The listed items waiting for their close check, by whether they are ready for it.
struct Closing<'w> {
    /// Each with the sessions whose text names it.
    due: Vec<(CloseCheckDue, &'w [SessionId])>,
    not_yet: Vec<NotYet>,
}

/// Whether an item waiting for its close check can have it now.
enum Readiness {
    /// It can; `reached` is the deferral whose time has come, if it was put off.
    Ready {
        reached: Option<Deferral>,
    },
    Held(Hold),
}

/// An item is held while a running rollout ships it, while a session that may be running owns
/// it, and while its deferral's time has not come; else it is ready. Only a configured key is
/// in the ledger.
fn readiness(
    key: &WorkItemKey,
    ledger: &Ledger,
    views: &[&SessionView],
    now: Instant,
) -> Readiness {
    let WorkItemKey::Configured(key) = key else {
        return Readiness::Ready { reached: None };
    };
    let subject = Subject::Ticket(key.clone());
    let (reached, deferred) = match ledger.close_check(key, now) {
        CloseCheck::Open => (None, None),
        CloseCheck::Reached(deferral) => (Some(deferral.clone()), None),
        CloseCheck::Deferred(deferral) => (None, Some(deferral.clone())),
    };
    if let Some((rollout, run)) = ledger.shipping(&subject) {
        return Readiness::Held(Hold::RollingOut {
            rollout: rollout.clone(),
            run: run.clone(),
            deferred,
        });
    }
    if let Some(held) = ledger.owner(&subject) {
        match presence(views, &held.session) {
            Some(presence @ (Presence::Working | Presence::Live | Presence::Unknown)) => {
                return Readiness::Held(Hold::WithOwner {
                    owner: held.session.clone(),
                    presence,
                    deferred,
                });
            }
            Some(Presence::Dormant) | None => {}
        }
    }
    match deferred {
        Some(deferral) => Readiness::Held(Hold::Deferred(deferral)),
        None => Readiness::Ready { reached },
    }
}

impl<'w> Closing<'w> {
    fn sort(
        config: &FollowUpsConfig,
        sections: &'w [StatusSection],
        ledger: &Ledger,
        views: &[&SessionView],
        now: Instant,
    ) -> Self {
        let mut closing = Self {
            due: Vec::new(),
            not_yet: Vec::new(),
        };
        for section in sections
            .iter()
            .filter(|section| stage(config, section) == Stage::Closing)
        {
            for row in section.rows() {
                let item = ClosingItem {
                    key: row.key.clone(),
                    url: row.url.clone(),
                    summary: row.summary.clone(),
                    status: section.status.clone(),
                };
                match readiness(&row.key, ledger, views, now) {
                    Readiness::Ready { reached } => closing
                        .due
                        .push((CloseCheckDue { item, reached }, &row.sessions)),
                    Readiness::Held(hold) => closing.not_yet.push(NotYet { item, hold }),
                }
            }
        }
        closing.not_yet.sort_by_key(|not_yet| not_yet.hold.rank());
        closing
    }
}

/// The one sweep over the items whose close check can be done now, in a new session in the
/// directory of the first session that named one of them; nothing when none can.
fn close_checks(due: Vec<(CloseCheckDue, &[SessionId])>, views: &[&SessionView]) -> Option<Row> {
    if due.is_empty() {
        return None;
    }
    let mentions: Vec<SessionId> = due
        .iter()
        .flat_map(|(_, mentions)| mentions.iter().cloned())
        .collect();
    let items: Vec<CloseCheckDue> = due.into_iter().map(|(item, _)| item).collect();
    Some(Row {
        item: DueItem {
            since: items
                .iter()
                .filter_map(|item| item.reached.as_ref().map(|deferral| deferral.until))
                .min(),
            due: Due::CloseChecks { items },
        },
        handler: Handler::NewSession {
            dir: dir_of(views, &mentions),
            after: None,
        },
    })
}

/// The follow-ups of the listed items for anything but their close check.
fn tickets(
    config: &FollowUpsConfig,
    sections: &[StatusSection],
    ledger: &Ledger,
    views: &[&SessionView],
) -> Vec<Row> {
    sections
        .iter()
        .flat_map(|section| {
            let stage = stage(config, section);
            section
                .rows()
                .filter_map(move |row| ticket(row, stage, ledger, views))
        })
        .collect()
}

/// The row's follow-up, when anything about it besides its close check is due.
fn ticket(row: &WorkItemRow, stage: Stage, ledger: &Ledger, views: &[&SessionView]) -> Option<Row> {
    let owner = match &row.key {
        WorkItemKey::Configured(key) => ledger
            .owner(&Subject::Ticket(key.clone()))
            .map(|held| held.session.clone()),
        WorkItemKey::Other(_) => None,
    };
    let owner_presence = owner.as_ref().map(|id| (id, presence(views, id)));
    let mut reasons = Vec::new();
    let mut since = None;
    if let Some(Unseen::New { count, newest }) = row.unanswered {
        reasons.push(TicketReason::Asked { count, newest });
        since = Some(newest);
    }
    if let (Some((id, None)), Stage::Open) = (owner_presence, stage) {
        reasons.push(TicketReason::OwnerGone { owner: id.clone() });
    }
    if reasons.is_empty() {
        return None;
    }
    let handler = match owner_presence {
        Some((id, Some(presence))) => Handler::Session {
            id: id.clone(),
            presence,
        },
        // The gone owner's own directory, when known: what else is due of it starts there too.
        Some((id, None)) => Handler::NewSession {
            dir: dir_of(views, std::slice::from_ref(id)).or_else(|| dir_of(views, &row.sessions)),
            after: Some(id.clone()),
        },
        None => Handler::NewSession {
            dir: dir_of(views, &row.sessions),
            after: None,
        },
    };
    Some(Row {
        item: DueItem {
            due: Due::Ticket {
                key: row.key.clone(),
                url: row.url.clone(),
                summary: row.summary.clone(),
                reasons,
                mentioned_in: row.sessions.clone(),
            },
            since,
        },
        handler,
    })
}

/// Topics whose owner is gone. A ticket's is a reason on the ticket's own row, and a rollout's
/// claim says nothing once it is not running.
fn topics(ledger: &Ledger, views: &[&SessionView]) -> Vec<Row> {
    ledger
        .claims()
        .into_iter()
        .filter(|(subject, held)| {
            matches!(subject, Subject::Topic(_)) && presence(views, &held.session).is_none()
        })
        .map(|(subject, held)| Row {
            item: DueItem {
                due: Due::Topic {
                    subject: subject.clone(),
                    owner: held.session.clone(),
                },
                since: Some(held.since),
            },
            handler: handler_of(views, &held.session),
        })
        .collect()
}

/// Waits that are over while their session is not at work.
fn waits(ledger: &Ledger, views: &[&SessionView], now: Instant) -> Vec<Row> {
    ledger
        .waits(now)
        .into_iter()
        .filter_map(|(session, state)| {
            let over = match state {
                WaitState::Waiting { .. } => return None,
                WaitState::RolloutFinished { finish, .. } => Over::Rollout {
                    outcome: finish.outcome,
                    at: finish.at,
                },
                WaitState::TimeReached { at, .. } => Over::Time { at },
                WaitState::Released { by, at, .. } => Over::Released { by: by.clone(), at },
                WaitState::TicketClosed { ticket, closed, .. } => Over::TicketClosed {
                    ticket: ticket.clone(),
                    resolution: closed.resolution.clone(),
                    at: closed.at.unwrap_or(now),
                },
                WaitState::PullRequestEnded { ended, .. } => Over::PullRequest(ended),
            };
            let handler = handler_of(views, session);
            if let Handler::Session {
                presence: Presence::Working,
                ..
            } = handler
            {
                return None;
            }
            let wait = state.wait();
            Some(Row {
                item: DueItem {
                    since: Some(over.at()),
                    due: Due::Wait {
                        session: session.clone(),
                        on: wait.on.clone(),
                        then: wait.then.clone(),
                        over,
                    },
                },
                handler,
            })
        })
        .collect()
}

/// The open reminders at `now`: those whose time has come as rows, handed to the session that
/// set them while it can be picked up, else to a new one in its directory; and those whose
/// time has not, soonest first. A session at work is handed its reminder too: unlike a wait,
/// no hook tells it.
fn reminders(ledger: &Ledger, views: &[&SessionView], now: Instant) -> (Vec<Row>, Vec<Reminder>) {
    let mut due = Vec::new();
    let mut not_yet = Vec::new();
    for reminder in ledger.reminders() {
        match reminder.timing(now) {
            Timing::NotYet => not_yet.push(reminder.clone()),
            Timing::Due => due.push(Row {
                item: DueItem {
                    since: Some(reminder.at),
                    due: Due::Reminder(reminder.clone()),
                },
                handler: handler_of(views, &reminder.by),
            }),
        }
    }
    (due, not_yet)
}

/// Who takes a row that belongs to `session`: the session itself while it can be picked up,
/// else a new session in its directory.
fn handler_of(views: &[&SessionView], session: &SessionId) -> Handler {
    match presence(views, session) {
        Some(presence) => Handler::Session {
            id: session.clone(),
            presence,
        },
        None => Handler::NewSession {
            dir: dir_of(views, std::slice::from_ref(session)),
            after: Some(session.clone()),
        },
    }
}

/// Releases sessions wait on that nobody runs.
fn releases(ledger: &Ledger, now: Instant) -> Vec<Row> {
    ledger
        .releases(now)
        .into_iter()
        .filter_map(|(name, release)| match release {
            Release::Pending { .. } => Some(Row {
                item: DueItem {
                    since: release
                        .waiting()
                        .first()
                        .and_then(|first| ledger.wait_of(first, now))
                        .map(|state| state.wait().since),
                    due: Due::Release {
                        rollout: name.clone(),
                        waiting: release.waiting().into_iter().cloned().collect(),
                    },
                },
                handler: Handler::You,
            }),
            Release::Running { .. } | Release::Quiet { .. } => None,
        })
        .collect()
}

impl Over {
    pub const fn at(&self) -> Instant {
        match self {
            Self::Rollout { at, .. }
            | Self::Time { at }
            | Self::Released { at, .. }
            | Self::TicketClosed { at, .. } => *at,
            Self::PullRequest(ended) => ended.at(),
        }
    }
}

impl Handler {
    /// The session whose things these are, running or gone; `None` when they are nobody's.
    const fn whose(&self) -> Option<&SessionId> {
        match self {
            Self::Session { id, .. } => Some(id),
            Self::NewSession { after, .. } => after.as_ref(),
            Self::You => None,
        }
    }
}

impl FollowUp {
    pub const fn new(handler: Handler, first: DueItem, rest: Vec<DueItem>) -> Self {
        Self {
            handler,
            first,
            rest,
        }
    }

    /// The things due, the most pressing first; at least one.
    pub fn items(&self) -> impl Iterator<Item = &DueItem> {
        std::iter::once(&self.first).chain(&self.rest)
    }

    /// What to tell the session that acts, every thing due in one message, numbered when there
    /// are several. `None` for what only the user does.
    pub fn prompt(&self) -> Option<String> {
        let fresh = matches!(self.handler, Handler::NewSession { .. });
        let prompts: Vec<String> = self.items().filter_map(|item| item.prompt(fresh)).collect();
        match prompts.as_slice() {
            [] => None,
            [only] => Some(only.clone()),
            several => {
                let mut message = format!("{} things are due. Take them in turn.", several.len());
                for (number, prompt) in (1..).zip(several) {
                    let _ = write!(message, "\n\n{number}. {prompt}");
                }
                Some(message)
            }
        }
    }
}

impl DueItem {
    /// What to tell the session that acts on this one thing: the owner, which knows the work,
    /// or, when `fresh`, a new one, which is told to claim it first.
    fn prompt(&self, fresh: bool) -> Option<String> {
        match &self.due {
            Due::Ticket { key, reasons, .. } => {
                let mut lines = Vec::new();
                if fresh {
                    lines.push(format!(
                        "Take over {key}: run `conn claim {key}` first, then read the ticket and what earlier sessions did on it."
                    ));
                }
                for reason in reasons {
                    lines.push(match reason {
                        TicketReason::Asked { count, .. } => format!(
                            "{count} comment(s) on {key} came after my latest one. Read them and draft a reply for me to approve before you post it."
                        ),
                        TicketReason::OwnerGone { .. } => format!(
                            "The session that owned {key} is gone. Find out where it stands and tell me what is left."
                        ),
                    });
                }
                Some(lines.join("\n\n"))
            }
            Due::Topic { subject, .. } => Some(format!(
                "Take over {subject}: run `conn claim {subject}` first. The session that owned it is gone; find out from the ledger (`conn who`) and the work it names where it stands, and tell me what is left."
            )),
            Due::Wait { on, then, over, .. } => {
                let what = on.words();
                // The next step was planned for a merge, so a close puts it in question.
                let (how, doubt) = match over {
                    Over::PullRequest(PullRequestEnd::Closed { .. }) => (
                        ": it was closed without merging",
                        Some("Check whether that still makes sense, and tell me before you do it."),
                    ),
                    Over::PullRequest(PullRequestEnd::Merged { .. }) => (": it was merged", None),
                    Over::Rollout { .. }
                    | Over::Time { .. }
                    | Over::Released { .. }
                    | Over::TicketClosed { .. } => ("", None),
                };
                let then = then.as_str();
                Some(if fresh {
                    let go_on = doubt.unwrap_or("Do it, and tell me what you did.");
                    format!(
                        "A session that has ended was waiting on {what}, which is over now{how}. It meant to do this next: {then}. {go_on}"
                    )
                } else {
                    let go_on = doubt.unwrap_or("Go ahead.");
                    format!(
                        "Your wait on {what} is over{how}. You said you would then: {then}. {go_on}"
                    )
                })
            }
            Due::Release { .. } => None,
            Due::CloseChecks { items } => Some(sweep_prompt(items)),
            Due::Reminder(reminder) => Some(reminder_prompt(reminder, fresh)),
        }
    }
}

/// One session checks each item's exit criteria in turn: it closes what holds, records with
/// `conn defer` what can only be checked later, and leaves an item another running session owns
/// to that session.
fn sweep_prompt(items: &[CloseCheckDue]) -> String {
    let list: Vec<String> = items
        .iter()
        .map(|due| {
            let mut line = format!("- {} ({})", due.item.key, due.item.status.as_str());
            if let Some(deferral) = &due.reached {
                let _ = write!(
                    line,
                    ": deferred until {}, to check then: {}",
                    deferral.until,
                    deferral.check.as_str()
                );
            }
            line
        })
        .collect();
    format!(
        "Close-check sweep. These work items are shipped and waiting for their close check:\n{}\n\n\
         For each one, in turn: run `conn claim <key>` first; if a running session owns it, send that session what you find (SendMessage) and leave the ticket to it. \
         Read the ticket and check whether its exit criteria hold in production. If they hold, close it. \
         If one can only be checked after a date or a period (\"a week after the deploy\"), run `conn defer <key> --until <time> --check \"<what to check then>\"`, which keeps it out of this sweep until then. \
         Otherwise, find what is missing. `conn release <key>` when you are done with it.\n\n\
         End with one line per item: closed, deferred until when, or what is missing.",
        list.join("\n")
    )
}

/// The check a session asked to be reminded of, and the command that ends the reminder, last.
fn reminder_prompt(reminder: &Reminder, fresh: bool) -> String {
    let Reminder { id, check, .. } = reminder;
    let opening = if fresh {
        "A session that has ended asked to be reminded of this. It is time"
    } else {
        "You asked to be reminded of this, and it is time"
    };
    format!(
        "{opening}: {}\n\nDo it, and tell me what you found. Then end the reminder: `conn remind --done {id}`",
        check.as_str()
    )
}

#[cfg(test)]
mod tests {
    //! Goal: each rule lists what it should and nothing else, names the right handler, and the
    //! rows come most pressing first.
    //!
    //! Method: a hand-written ledger, work item list and set of sessions at fixed instants;
    //! every expected row is written out from the rules.

    use std::num::NonZeroU32;

    use super::*;
    use crate::jira::comments::Unseen;
    use crate::ledger::{Act, Entry, ReminderId};
    use crate::model::StatusSection;
    use crate::testutil::{secs, session_id as sid, session_view};
    use crate::types::{Activity, JiraKey, JiraPrefix, ListingStatus};

    fn key(n: u32) -> JiraKey {
        JiraKey::new(
            JiraPrefix::parse("ABC").unwrap(),
            NonZeroU32::new(n).unwrap(),
        )
    }

    fn row(n: u32, unanswered: Option<Unseen>, mentioned_in: Vec<SessionId>) -> WorkItemRow {
        WorkItemRow {
            key: WorkItemKey::Configured(key(n)),
            url: None,
            summary: Redacted::of("a ticket"),
            creator: None,
            description: None,
            sessions: mentioned_in,
            comments: None,
            unanswered,
            kind: crate::model::RowKind::Item,
            waits_on: Vec::new(),
            epic: None,
        }
    }

    fn section(status: &str, rows: Vec<WorkItemRow>) -> StatusSection {
        StatusSection::new(Redacted::of(status), rows)
    }

    fn entry(session: u8, at: i64, act: Act) -> Entry {
        Entry {
            at: secs(at),
            session: sid(session),
            act,
        }
    }

    fn idle() -> Activity {
        Activity::Idle {
            ended_at: secs(0),
            listing: ListingStatus::Seen,
        }
    }

    fn dormant() -> Activity {
        Activity::Dormant {
            last_seen: secs(0),
            background: None,
        }
    }

    fn asked(count: usize, newest: i64) -> Unseen {
        Unseen::New {
            count: NonZeroUsize::new(count).unwrap(),
            newest: secs(newest),
        }
    }

    /// Sessions: 1 idle, 2 dormant, 3 working; 9 is in no list, so gone.
    fn sessions() -> Vec<SessionView> {
        vec![
            session_view(1, None, idle()),
            session_view(2, None, dormant()),
            session_view(3, None, Activity::Running { since: secs(0) }),
        ]
    }

    fn ledger() -> Ledger {
        let checkout = Slug::parse("checkout").unwrap();
        let ticket = |n| Subject::Ticket(key(n));
        Ledger::fold(
            vec![
                // ABC-1 owned by the idle session; ABC-3 by a gone one; ABC-4 by the dormant one.
                entry(
                    1,
                    10,
                    Act::Claim {
                        subject: ticket(1),
                        took_from: None,
                    },
                ),
                entry(
                    9,
                    11,
                    Act::Claim {
                        subject: ticket(3),
                        took_from: None,
                    },
                ),
                entry(
                    2,
                    12,
                    Act::Claim {
                        subject: ticket(4),
                        took_from: None,
                    },
                ),
                entry(
                    9,
                    13,
                    Act::Claim {
                        subject: Subject::parse("topic:handover").unwrap(),
                        took_from: None,
                    },
                ),
                entry(
                    2,
                    14,
                    Act::Claim {
                        subject: Subject::parse("topic:parked").unwrap(),
                        took_from: None,
                    },
                ),
                // The dormant session and the working one wait on checkout, which then ships.
                entry(
                    2,
                    20,
                    Act::Wait {
                        on: WaitOn::Rollout(checkout.clone()),
                        then: Note::parse("re-run the pilot").unwrap(),
                        ticket: None,
                    },
                ),
                entry(
                    3,
                    21,
                    Act::Wait {
                        on: WaitOn::Rollout(checkout.clone()),
                        then: Note::parse("check it").unwrap(),
                        ticket: None,
                    },
                ),
                entry(
                    4,
                    22,
                    Act::RolloutStart {
                        rollout: checkout.clone(),
                        ships: Vec::new(),
                    },
                ),
                entry(
                    4,
                    30,
                    Act::RolloutFinish {
                        rollout: checkout,
                        outcome: Outcome::Shipped,
                        note: None,
                    },
                ),
                // The idle session waits on portal, which nobody runs.
                entry(
                    1,
                    40,
                    Act::Wait {
                        on: WaitOn::Rollout(Slug::parse("portal").unwrap()),
                        then: Note::parse("verify").unwrap(),
                        ticket: None,
                    },
                ),
            ]
            .into_iter()
            .chain(closing_entries()),
        )
    }

    /// ABC-7's close check was put off until 50, which has come; ABC-8's until 200; ABC-9's
    /// owner is gone, ABC-10's is the idle session, ABC-11's the dormant one; the nightly
    /// rollout, under way, ships ABC-12.
    fn closing_entries() -> Vec<Entry> {
        vec![
            entry(
                1,
                41,
                Act::Defer {
                    ticket: key(7),
                    until: secs(50),
                    check: Note::parse("a week of clean error rates").unwrap(),
                },
            ),
            entry(
                1,
                42,
                Act::Defer {
                    ticket: key(8),
                    until: secs(200),
                    check: Note::parse("the November invoices match").unwrap(),
                },
            ),
            entry(
                9,
                43,
                Act::Claim {
                    subject: Subject::Ticket(key(9)),
                    took_from: None,
                },
            ),
            entry(
                1,
                44,
                Act::Claim {
                    subject: Subject::Ticket(key(10)),
                    took_from: None,
                },
            ),
            entry(
                2,
                45,
                Act::Claim {
                    subject: Subject::Ticket(key(11)),
                    took_from: None,
                },
            ),
            entry(
                4,
                46,
                Act::RolloutStart {
                    rollout: Slug::parse("nightly").unwrap(),
                    ships: vec![Subject::Ticket(key(12))],
                },
            ),
            entry(
                1,
                47,
                Act::Defer {
                    ticket: key(10),
                    until: secs(300),
                    check: Note::parse("the export ran twice").unwrap(),
                },
            ),
        ]
    }

    fn work_items() -> WorkItemsView {
        WorkItemsView::Listed {
            read_at: secs(0),
            sections: vec![
                section(
                    "In Progress",
                    vec![
                        row(1, Some(asked(2, 50)), vec![sid(1)]),
                        row(3, None, Vec::new()),
                        row(4, None, vec![sid(2)]),
                        row(6, Some(Unseen::Caught), vec![sid(2)]),
                    ],
                ),
                section(
                    "Prod",
                    vec![
                        row(5, None, vec![sid(2), sid(1)]),
                        row(7, None, vec![sid(1)]),
                        row(8, None, Vec::new()),
                        row(9, None, Vec::new()),
                        row(10, None, Vec::new()),
                        row(11, None, Vec::new()),
                        row(12, None, Vec::new()),
                    ],
                ),
            ],
            failure: None,
        }
    }

    fn view_now() -> FollowUpsView {
        let config = FollowUpsConfig {
            close_statuses: vec!["Prod".to_owned()],
        };
        build(
            &config,
            &work_items(),
            &ledger(),
            &sessions(),
            &[],
            secs(100),
        )
    }

    fn build_now() -> Vec<FollowUp> {
        match view_now() {
            FollowUpsView::On { due, .. } => due,
            FollowUpsView::Off => panic!("the config turns the page on"),
        }
    }

    /// Each thing due as a follow-up of its own, for a test of one rule.
    fn apart(due: &[FollowUp]) -> Vec<FollowUp> {
        due.iter()
            .flat_map(|follow_up| {
                follow_up
                    .items()
                    .map(|item| FollowUp::new(follow_up.handler.clone(), item.clone(), Vec::new()))
            })
            .collect()
    }

    /// The labels of each follow-up's things.
    fn labels(due: &[FollowUp]) -> Vec<Vec<String>> {
        due.iter()
            .map(|follow_up| follow_up.items().map(item_label).collect())
            .collect()
    }

    /// The label of a follow-up of one thing.
    fn label(follow_up: &FollowUp) -> String {
        item_label(&follow_up.first)
    }

    fn item_label(item: &DueItem) -> String {
        match &item.due {
            Due::Ticket { key, .. } => key.to_string(),
            Due::Topic { subject, .. } => subject.to_string(),
            Due::Wait { session, .. } => format!(
                "wait of {}",
                session.as_str().rsplit('-').next().unwrap_or_default()
            ),
            Due::Release { rollout, .. } => format!("release {}", rollout.as_str()),
            Due::Reminder(reminder) => format!("reminder {}", reminder.id),
            Due::CloseChecks { items } => {
                let keys: Vec<String> = items.iter().map(|due| due.item.key.to_string()).collect();
                format!("close checks {}", keys.join(" "))
            }
        }
    }

    /// An idle session's time wait about a ticket is due as soon as the ticket closes, before
    /// its time, and says the ticket closed; without the closed ticket it is not due yet.
    /// Mutation: map `TicketClosed` to `Over::Time` (red, the row says the time).
    #[test]
    fn a_wait_about_a_closed_ticket_is_due_as_closed() {
        use crate::jira::resolution::{Closed, Resolution};
        use crate::ledger::endings::{ClosedTickets, KnownEndings};
        let ledger = Ledger::fold([entry(
            1,
            10,
            Act::Wait {
                on: WaitOn::Until(secs(5000)),
                then: Note::parse("re-check the reaper; close ABC-20").unwrap(),
                ticket: Some(key(20)),
            },
        )]);
        let views = sessions();
        let views: Vec<&SessionView> = views.iter().collect();
        assert_eq!(waits(&ledger, &views, secs(100)), []);
        let mut closed = ClosedTickets::default();
        closed.record(
            key(20),
            Resolution::Closed(Closed {
                resolution: "Done".to_owned(),
                status: "Done".to_owned(),
                at: Some(secs(90)),
            }),
        );
        let rows = waits(
            &ledger.knowing(KnownEndings {
                tickets: closed,
                ..KnownEndings::default()
            }),
            &views,
            secs(100),
        );
        let [row] = rows.as_slice() else {
            panic!("one row: {rows:?}")
        };
        assert!(
            matches!(
                &row.item.due,
                Due::Wait { over: Over::TicketClosed { ticket, resolution, at }, .. }
                    if *ticket == key(20) && resolution == "Done" && *at == secs(90)
            ),
            "{row:?}"
        );
    }

    /// An idle session's wait on a pull request is due once it has ended, since then, with the
    /// prompt to go on, or, when it was closed without merging, to check first; a session at
    /// work (3) is not handed it, since its hook tells it.
    /// Mutation: map `PullRequestEnded` to `Over::Time` (red); tell a closed one to go ahead
    /// (red).
    #[test]
    fn a_wait_on_an_ended_pull_request_is_due_with_the_prompt_to_go_on() {
        use crate::gh::PullRequestRef;
        use crate::ledger::endings::{EndedPullRequests, KnownEndings};
        let pr = PullRequestRef::new("example-org", "infra", 42).unwrap();
        let ledger = Ledger::fold([1, 3, 9].map(|session| {
            entry(
                session,
                10,
                Act::Wait {
                    on: WaitOn::PullRequest(pr.clone()),
                    then: Note::parse("apply it").unwrap(),
                    ticket: None,
                },
            )
        }));
        let views = sessions();
        let views: Vec<&SessionView> = views.iter().collect();
        assert_eq!(waits(&ledger, &views, secs(100)), []);
        for (ended, prompt, prompt_to_new) in [
            (
                PullRequestEnd::Merged { at: secs(90) },
                "Your wait on pr:example-org/infra#42 is over: it was merged. You said you would \
                 then: apply it. Go ahead.",
                "A session that has ended was waiting on pr:example-org/infra#42, which is over \
                 now: it was merged. It meant to do this next: apply it. Do it, and tell me what \
                 you did.",
            ),
            (
                PullRequestEnd::Closed {
                    at: secs(90),
                    read_at: secs(95),
                },
                "Your wait on pr:example-org/infra#42 is over: it was closed without merging. You \
                 said you would then: apply it. Check whether that still makes sense, and tell me \
                 before you do it.",
                "A session that has ended was waiting on pr:example-org/infra#42, which is over \
                 now: it was closed without merging. It meant to do this next: apply it. Check \
                 whether that still makes sense, and tell me before you do it.",
            ),
        ] {
            let mut pull_requests = EndedPullRequests::default();
            pull_requests.record(pr.clone(), Some(ended));
            let ledger = ledger.clone().knowing(KnownEndings {
                pull_requests,
                ..KnownEndings::default()
            });
            let follow_ups = by_session(waits(&ledger, &views, secs(100)));
            assert_eq!(follow_ups.len(), 2, "{follow_ups:?}");
            let of = |n| {
                let whose = |entry: &&FollowUp| entry.handler.whose() == Some(&sid(n));
                follow_ups.iter().find(whose).unwrap()
            };
            let (idle, gone) = (of(1), of(9));
            assert_eq!(idle.first.since, Some(secs(90)));
            assert_eq!(idle.prompt().as_deref(), Some(prompt));
            assert_eq!(gone.prompt().as_deref(), Some(prompt_to_new));
        }
    }

    /// The rows and their order: a question first, then a wait that is over, the release
    /// nobody runs, what a gone owner left, and the one sweep over the close checks that can be
    /// done now. Nothing else is due: ABC-4's owner is dormant and nobody asked; ABC-6's
    /// comments are answered; the working session's wait is over but it is at work; the
    /// dormant session's topic can be resumed; ABC-8, ABC-10 and ABC-12 are not ready for their
    /// check; ABC-9's gone owner is the sweep's to take over, not a row of its own. ABC-11's
    /// owner is dormant, so its claim passes to the sweep.
    /// What the one gone session left, a topic and a ticket, is one follow-up.
    /// Mutation: list a working session's wait (red, "wait of 000000000003" appears); call a
    /// dormant owner gone (red, ABC-4 appears); sort by kind of row in reverse (red, order);
    /// sweep a deferred item (red, ABC-8 in the sweep); say a closing item's gone owner (red,
    /// ABC-9 row); hold an item with a dormant owner (red, ABC-11 missing).
    #[test]
    fn each_rule_lists_its_rows_most_pressing_first() {
        assert_eq!(
            labels(&build_now()),
            [
                &["ABC-1"][..],
                &["wait of 000000000002"],
                &["release portal"],
                &["topic:handover", "ABC-3"],
                &["close checks ABC-5 ABC-7 ABC-9 ABC-11"],
            ]
        );
    }

    /// An item not ready for its close check is listed apart, with why: a running rollout
    /// ships it, an owner that may be running holds it, or its check is put off past now. One
    /// whose deferral's time has come is in the sweep, with what to check. One held by its
    /// owner and also put off keeps its deferral. The list runs by date, the soonest first,
    /// the undated last.
    /// Mutation: sweep an item a running rollout ships (red, ABC-12 moves); sweep an item whose
    /// owner is idle (red, ABC-10 moves); drop the not-yet list (red); sweep a reached item
    /// without its deferral (red); drop the deferral of an item its owner holds (red); sort
    /// by why before when (red).
    #[test]
    fn an_item_not_ready_waits_with_why_and_a_reached_one_says_what_to_check() {
        let FollowUpsView::On { due, not_yet, .. } = view_now() else {
            panic!("the config turns the page on");
        };
        let held: Vec<(String, Hold)> = not_yet
            .into_iter()
            .map(|not_yet| (not_yet.item.key.to_string(), not_yet.hold))
            .collect();
        let deferral = Deferral {
            until: secs(200),
            check: Note::parse("the November invoices match").unwrap(),
            by: sid(1),
            since: secs(42),
        };
        assert_eq!(
            held,
            [
                ("ABC-8".to_owned(), Hold::Deferred(deferral)),
                (
                    "ABC-10".to_owned(),
                    Hold::WithOwner {
                        owner: sid(1),
                        presence: Presence::Live,
                        deferred: Some(Deferral {
                            until: secs(300),
                            check: Note::parse("the export ran twice").unwrap(),
                            by: sid(1),
                            since: secs(47),
                        }),
                    }
                ),
                (
                    "ABC-12".to_owned(),
                    Hold::RollingOut {
                        rollout: Slug::parse("nightly").unwrap(),
                        run: crate::ledger::Run {
                            session: sid(4),
                            since: secs(46),
                            ships: vec![Subject::Ticket(key(12))],
                        },
                        deferred: None,
                    }
                ),
            ]
        );
        let Some(Due::CloseChecks { items }) = due.last().map(|row| &row.first.due) else {
            panic!("the sweep is the last row");
        };
        let reached: Vec<Option<&str>> = items
            .iter()
            .map(|due| due.reached.as_ref().map(|d| d.check.as_str()))
            .collect();
        assert_eq!(
            reached,
            [None, Some("a week of clean error rates"), None, None]
        );
    }

    /// No item waits for its close check, or every one is put off: no sweep row.
    /// Mutation: return the sweep row when it has no items (red).
    #[test]
    fn no_sweep_without_an_item_to_check() {
        let config = FollowUpsConfig {
            close_statuses: vec!["Done-ish".to_owned()],
        };
        let FollowUpsView::On { due, not_yet, .. } = build(
            &config,
            &work_items(),
            &ledger(),
            &sessions(),
            &[],
            secs(100),
        ) else {
            panic!("the config turns the page on");
        };
        assert_eq!(not_yet, []);
        assert!(
            !due.iter()
                .any(|row| matches!(row.first.due, Due::CloseChecks { .. }))
        );
    }

    /// Who acts: the owner that holds the context while it can be reached, a new session in a
    /// directory a session that named the ticket worked in otherwise, the user for a release.
    /// Mutation: hand an owned ticket to a new session (red, ABC-1's handler); take the
    /// directory from the last mention instead of the first (red, proj-2).
    #[test]
    fn the_owner_acts_while_it_can_else_a_new_session_or_the_user() {
        let rows = apart(&build_now());
        let handler = |label_text: &str| {
            rows.iter()
                .find(|row| label(row) == label_text)
                .map(|row| row.handler.clone())
                .unwrap()
        };
        assert_eq!(
            handler("ABC-1"),
            Handler::Session {
                id: sid(1),
                presence: Presence::Live
            }
        );
        assert_eq!(
            handler("wait of 000000000002"),
            Handler::Session {
                id: sid(2),
                presence: Presence::Dormant
            }
        );
        assert_eq!(handler("release portal"), Handler::You);
        assert_eq!(
            handler("ABC-3"),
            Handler::NewSession {
                dir: None,
                after: Some(sid(9))
            }
        );
        assert_eq!(
            handler("close checks ABC-5 ABC-7 ABC-9 ABC-11"),
            Handler::NewSession {
                dir: Some(PathBuf::from("/home/dev/proj-2")),
                after: None
            }
        );
    }

    /// A new session is told to claim what it takes over; the owner is not. The wait's own
    /// words are carried to the session that said them. The sweep lists every item, says what
    /// to check for the one whose deferral is over, and says how to put off one that is early.
    /// Mutation: drop the claim line (red); word the owner's prompt as a new session's (red);
    /// drop the reached deferral from the sweep's list (red).
    #[test]
    fn a_new_session_claims_first_and_the_owner_hears_its_own_plan() {
        let rows = apart(&build_now());
        let prompt = |label_text: &str| {
            rows.iter()
                .find(|row| label(row) == label_text)
                .and_then(FollowUp::prompt)
                .unwrap()
        };
        assert_eq!(
            prompt("ABC-1"),
            "2 comment(s) on ABC-1 came after my latest one. Read them and draft a reply for me to approve before you post it."
        );
        assert!(prompt("ABC-3").starts_with("Take over ABC-3: run `conn claim ABC-3` first,"));
        assert_eq!(
            prompt("close checks ABC-5 ABC-7 ABC-9 ABC-11"),
            "Close-check sweep. These work items are shipped and waiting for their close check:\n\
             - ABC-5 (Prod)\n\
             - ABC-7 (Prod): deferred until 2027-01-15T08:00:50Z, to check then: a week of clean error rates\n\
             - ABC-9 (Prod)\n\
             - ABC-11 (Prod)\n\n\
             For each one, in turn: run `conn claim <key>` first; if a running session owns it, send that session what you find (SendMessage) and leave the ticket to it. \
             Read the ticket and check whether its exit criteria hold in production. If they hold, close it. \
             If one can only be checked after a date or a period (\"a week after the deploy\"), run `conn defer <key> --until <time> --check \"<what to check then>\"`, which keeps it out of this sweep until then. \
             Otherwise, find what is missing. `conn release <key>` when you are done with it.\n\n\
             End with one line per item: closed, deferred until when, or what is missing."
        );
        assert_eq!(
            prompt("wait of 000000000002"),
            "Your wait on rollout:checkout is over. You said you would then: re-run the pilot. Go ahead."
        );
        assert!(
            rows.iter()
                .any(|row| label(row) == "release portal" && row.prompt().is_none())
        );
    }

    // Reminders. Goal: a reminder is listed apart until its time, then is a row for the session
    // that set it (a new one when it is gone), sorted among the rows by its time; one ended is
    // nowhere. Method: the ledger above, plus reminders written out below, built at instant 100.

    fn remind(session: u8, written: i64, id: &str, at: i64, check: &str) -> Entry {
        entry(
            session,
            written,
            Act::Remind {
                id: ReminderId::parse(id).unwrap(),
                at: secs(at),
                check: Note::parse(check).unwrap(),
            },
        )
    }

    /// Session 1 (idle) holds r1 and r2, both to come; 2 (dormant) r3, 9 (gone) r4, 3 (working)
    /// r5 and 8 (gone, in the model) r7, all due; 1's r6 was due and ended by 3.
    fn ledger_with_reminders() -> Ledger {
        let mut entries = ledger().entries().to_vec();
        entries.extend([
            remind(1, 80, "r1", 150, "look at the canary graphs"),
            remind(1, 81, "r2", 120, "re-read the vendor's reply"),
            remind(2, 82, "r3", 60, "compare the two exports"),
            remind(9, 83, "r4", 40, "ask whether the key rotated"),
            remind(3, 84, "r5", 70, "see if the job finished"),
            remind(1, 85, "r6", 90, "a stale one"),
            entry(
                3,
                86,
                Act::RemindDone {
                    id: ReminderId::parse("r6").unwrap(),
                },
            ),
            remind(8, 87, "r7", 95, "look at the dashboard"),
        ]);
        Ledger::fold(entries)
    }

    fn build_with_reminders() -> (Vec<FollowUp>, Vec<Reminder>) {
        let config = FollowUpsConfig {
            close_statuses: vec!["Prod".to_owned()],
        };
        let gone = [session_view(8, None, Activity::Gone { background: None })];
        match build(
            &config,
            &work_items(),
            &ledger_with_reminders(),
            &sessions(),
            &gone,
            secs(100),
        ) {
            FollowUpsView::On { due, reminders, .. } => (due, reminders),
            FollowUpsView::Off => panic!("the config turns the page on"),
        }
    }

    fn reminder_row(label_text: &str) -> FollowUp {
        apart(&build_with_reminders().0)
            .into_iter()
            .find(|row| label(row) == label_text)
            .unwrap()
    }

    /// A reminder whose time is after 100 is listed apart, the soonest first, with its session;
    /// one at or before it is a row; an ended one is neither.
    /// Mutation: swap the two timings (red); leave an ended reminder in the fold's map (red, r6
    /// appears as a row).
    #[test]
    fn a_reminder_waits_until_its_time_and_an_ended_one_is_nowhere() {
        let (due, not_yet) = build_with_reminders();
        let waiting: Vec<(String, Instant, SessionId)> = not_yet
            .iter()
            .map(|r| (r.id.to_string(), r.at, r.by.clone()))
            .collect();
        assert_eq!(
            waiting,
            [
                ("r2".to_owned(), secs(120), sid(1)),
                ("r1".to_owned(), secs(150), sid(1)),
            ]
        );
        let rows: Vec<String> = apart(&due)
            .iter()
            .map(label)
            .filter(|label| label.starts_with("reminder"))
            .collect();
        assert_eq!(
            rows,
            ["reminder r3", "reminder r4", "reminder r5", "reminder r7"]
        );
    }

    /// A due reminder sorts among the other rows by its time, with the waits that are over:
    /// after the wait over since 30, before the release.
    /// Mutation: give it its own tier after every other (red, it moves to the end); drop its
    /// time as the row's `since` (red, the order among reminders and waits).
    #[test]
    fn due_reminders_sort_with_the_other_rows_by_their_time() {
        assert_eq!(
            labels(&build_with_reminders().0),
            [
                &["ABC-1"][..],
                &["wait of 000000000002", "reminder r3"],
                &["reminder r4", "topic:handover", "ABC-3"],
                &["reminder r5"],
                &["reminder r7"],
                &["release portal"],
                &["close checks ABC-5 ABC-7 ABC-9 ABC-11"],
            ]
        );
        assert_eq!(reminder_row("reminder r4").first.since, Some(secs(40)));
    }

    /// A gone owner's ticket is taken over in the owner's directory, though another session
    /// named the ticket first; the first that named it serves only when the owner's is unknown.
    /// Mutation: take the directory of the first that named it (red, proj-1).
    #[test]
    fn a_gone_owners_ticket_is_taken_over_in_the_owners_directory() {
        let due_dir = |owner: u8| {
            let ledger = Ledger::fold([entry(
                owner,
                10,
                Act::Claim {
                    subject: Subject::Ticket(key(1)),
                    took_from: None,
                },
            )]);
            let work_items = WorkItemsView::Listed {
                read_at: secs(0),
                sections: vec![section(
                    "In Progress",
                    vec![row(1, Some(asked(2, 50)), vec![sid(1)])],
                )],
                failure: None,
            };
            let mut views = sessions();
            views.push(session_view(8, None, Activity::Gone { background: None }));
            let config = FollowUpsConfig {
                close_statuses: Vec::new(),
            };
            let FollowUpsView::On { due, .. } =
                build(&config, &work_items, &ledger, &views, &[], secs(100))
            else {
                panic!("the config turns the page on")
            };
            due.first().unwrap().handler.clone()
        };
        for (owner, dir) in [(8, "/home/dev/proj-8"), (9, "/home/dev/proj-1")] {
            assert_eq!(
                due_dir(owner),
                Handler::NewSession {
                    dir: Some(PathBuf::from(dir)),
                    after: Some(sid(owner))
                }
            );
        }
    }

    /// One prompt hands a session everything due of it, numbered in the page's order, each
    /// part as it would read alone. The new session that takes over from a gone one starts in
    /// the directory any of its things names; two gone sessions stay two follow-ups, and so do
    /// two things that are nobody's.
    /// Mutation: keep only the first thing's prompt (red); take the directory of the first
    /// thing alone (red, `None`); group every new session's things (red, the last two join).
    #[test]
    fn what_is_due_of_one_session_is_one_prompt() {
        let due = build_with_reminders().0;
        let of_two = due.iter().find(|f| label(f) == "wait of 000000000002");
        assert_eq!(
            of_two.and_then(FollowUp::prompt).unwrap(),
            "2 things are due. Take them in turn.\n\n\
             1. Your wait on rollout:checkout is over. You said you would then: re-run the pilot. Go ahead.\n\n\
             2. You asked to be reminded of this, and it is time: compare the two exports\n\n\
             Do it, and tell me what you found. Then end the reminder: `conn remind --done r3`"
        );

        let row = |after: Option<u8>, dir: Option<&str>, id: &str| Row {
            item: DueItem {
                due: Due::Topic {
                    subject: Subject::parse(&format!("topic:{id}")).unwrap(),
                    owner: sid(9),
                },
                since: None,
            },
            handler: Handler::NewSession {
                dir: dir.map(PathBuf::from),
                after: after.map(sid),
            },
        };
        let grouped = by_session(vec![
            row(Some(9), None, "a"),
            row(Some(8), Some("/home/dev/other"), "b"),
            row(Some(9), Some("/home/dev/proj"), "c"),
            row(None, None, "d"),
            row(None, None, "e"),
        ]);
        assert_eq!(
            labels(&grouped),
            [
                &["topic:a", "topic:c"][..],
                &["topic:b"],
                &["topic:d"],
                &["topic:e"],
            ]
        );
        assert_eq!(
            grouped.first().unwrap().handler,
            Handler::NewSession {
                dir: Some(PathBuf::from("/home/dev/proj")),
                after: Some(sid(9)),
            }
        );
    }

    /// The session that set it, whatever it is doing; a new session, in its directory when a
    /// session of that id is still known, when it is gone.
    /// Mutation: hand a dormant session's reminder to a new session (red); drop the directory
    /// (red, r7); hide a working session's reminder (red, r5 missing).
    #[test]
    fn a_reminder_goes_to_its_session_else_a_new_one() {
        assert_eq!(
            reminder_row("reminder r3").handler,
            Handler::Session {
                id: sid(2),
                presence: Presence::Dormant
            }
        );
        assert_eq!(
            reminder_row("reminder r5").handler,
            Handler::Session {
                id: sid(3),
                presence: Presence::Working
            }
        );
        assert_eq!(
            reminder_row("reminder r4").handler,
            Handler::NewSession {
                dir: None,
                after: Some(sid(9))
            }
        );
        assert_eq!(
            reminder_row("reminder r7").handler,
            Handler::NewSession {
                dir: Some(PathBuf::from("/home/dev/proj-8")),
                after: Some(sid(8))
            }
        );
    }

    /// The prompt says what to check and ends with the exact command that ends the reminder;
    /// a new session is told the one who asked has ended.
    /// Mutation: drop the id from the command (red); put the command before the check (red);
    /// word the owner's prompt as a new session's (red).
    #[test]
    fn a_reminder_prompt_says_what_to_check_and_ends_with_the_done_command() {
        assert_eq!(
            reminder_row("reminder r3").prompt().unwrap(),
            "You asked to be reminded of this, and it is time: compare the two exports\n\n\
             Do it, and tell me what you found. Then end the reminder: `conn remind --done r3`"
        );
        assert_eq!(
            reminder_row("reminder r4").prompt().unwrap(),
            "A session that has ended asked to be reminded of this. It is time: ask whether the key rotated\n\n\
             Do it, and tell me what you found. Then end the reminder: `conn remind --done r4`"
        );
    }
}
