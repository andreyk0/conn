//! The pages that are not a page of their own: the inbox, the session lists, one session
//! and health.

use std::collections::BTreeMap;

use maud::{Markup, html};

use super::card::{
    Fold, inbox_card, kept_card, live_card, post_form, session_about, session_name, session_row,
};
use super::fmt::{Kind, ago, clock, questions, redact, trigger_phrase};
use super::reply::waiting_turn;
use super::{Ctx, NO_HOOK_YET, NotFound, everything_read, link_note, problem_list, problems};
use crate::model::{
    AnswerRead, CardEntry, Elsewhere, FollowFaults, Notifications, Place, ScanProgress,
    SessionView, SourceState, StoreHealth,
};
use crate::names::GivenName;
use crate::types::{SessionId, TurnEnd};
use crate::util::redact::Redacted;
use crate::web::route::{Page, PostRoute};

/// The most dormant sessions the page lists; the rest are counted, not drawn.
const DORMANT_SHOWN_MAX: usize = 500;

/// What an empty list says, which is calm only if every source was read and every session
/// classified.
fn nothing_here(ctx: &Ctx<'_>, calm: &str) -> Markup {
    html! {
        @if everything_read(ctx.model) {
            p.empty { (calm) }
        } @else {
            p.empty {
                "Nothing is listed, but that is not the same as nothing waiting: "
                (problem_list(&problems(ctx.model))) ". See the health page."
            }
        }
    }
}

// --- the inbox ---

/// The queue of what waits on the human: the cards on them, the one waiting longest first,
/// then the review requests; then what it leaves to the Sessions page, counted, so a card that
/// is not here is never simply missing.
pub(super) fn inbox(ctx: &Ctx<'_>) -> Markup {
    let on_you = ctx.model.inbox().next().is_some();
    html! {
        (since_looked())
        @if !on_you && ctx.model.reviews.cards().is_empty() {
            (nothing_here(ctx, "Nothing needs you."))
        }
        @for entry in &ctx.model.cards {
            @match entry.place() {
                Place::Inbox => (inbox_card(ctx, entry)),
                Place::Elsewhere(why) => (held_card(ctx, entry, why)),
                Place::Done => {},
            }
        }
        (super::reviews::section(ctx))
        (left_to_sessions(&ctx.model.cards))
    }
}

/// A card that left the inbox without the human doing anything, its gist or its session's wait
/// having moved it: drawn hidden in its place in the queue, so that the page script can keep it
/// showing while it is the card the human is on (the one they clicked last), until they look
/// away or press its Done. Nothing they are reading is taken from under them; any other such
/// card is simply gone.
fn held_card(ctx: &Ctx<'_>, entry: &CardEntry, why: Elsewhere) -> Markup {
    html! {
        div.held data-held hidden {
            p.muted.held-note {
                "No longer needs you (" (Left::Elsewhere(why).words()) "): kept here while you are on it."
            }
            (kept_card(ctx, entry))
        }
    }
}

/// The line the page script fills in with what changed since the human last looked away.
fn since_looked() -> Markup {
    html! { p #since-looked.since-looked hidden {} }
}

/// How many cards are on the Sessions page and not in the inbox, by why; nothing when none.
fn left_to_sessions(cards: &[CardEntry]) -> Markup {
    let mut counts: BTreeMap<Left, usize> = BTreeMap::new();
    for entry in cards {
        let left = match entry.place() {
            Place::Inbox => continue,
            Place::Elsewhere(why) => Left::Elsewhere(why),
            Place::Done => Left::Done,
        };
        *counts.entry(left).or_insert(0) += 1;
    }
    let parts: Vec<String> = counts
        .into_iter()
        .map(|(left, count)| format!("{count} {}", left.words()))
        .collect();
    html! {
        @if !parts.is_empty() {
            p.muted.left {
                "Also on the " a href=(Page::Sessions.to_string()) { "Sessions page" } ": "
                (parts.join(", ")) "."
            }
        }
    }
}

/// Why a card is on the Sessions page and not in the inbox, in the order the inbox counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Left {
    Elsewhere(Elsewhere),
    Done,
}

impl Left {
    const fn words(self) -> &'static str {
        match self {
            Self::Elsewhere(Elsewhere::Release) => "waiting for your release",
            Self::Elsewhere(Elsewhere::Others) => "waiting on others",
            Self::Elsewhere(Elsewhere::Report) => "FYI",
            Self::Elsewhere(Elsewhere::QuotaHold) => "on a quota hold",
            Self::Done => "marked done",
        }
    }
}

// --- sessions ---

/// The box that hides the rows whose `data-filter` text does not contain what is typed (the
/// page script reads it); kept in the URL, so the page's reloads keep it. `placeholder` says
/// what a row's text holds.
pub(super) fn filter_box(placeholder: &str) -> Markup {
    html! {
        p {
            input #filter type="search" placeholder=(placeholder) size="40";
        }
    }
}

const SESSION_FILTER: &str = "filter by title, directory or gist";

/// Every live session as a card, in the model's fixed order, so a session is where it was
/// last time; what each is doing is on its card, and counted above them.
pub(super) fn sessions(ctx: &Ctx<'_>) -> Markup {
    let sessions = &ctx.model.sessions;
    let counts: Vec<String> = Kind::LIVE
        .into_iter()
        .filter_map(|kind| {
            let count = sessions
                .iter()
                .filter(|view| Kind::of(&view.session.activity) == kind)
                .count();
            (count > 0).then(|| format!("{count} {}", kind.label().to_lowercase()))
        })
        .collect();
    html! {
        (super::saves::panel(ctx))
        @if sessions.is_empty() {
            (nothing_here(ctx, "No live sessions."))
        } @else {
            (filter_box(SESSION_FILTER))
            p.muted { (counts.join(" · ")) }
        }
        (since_looked())
        @for view in sessions { (live_card(ctx, view, Fold::Folded)) }
    }
}

/// The dormant sessions: the pinned ones under their own heading, all of them, in pin order;
/// then the rest, newest first, at most [`DORMANT_SHOWN_MAX`].
pub(super) fn dormant(ctx: &Ctx<'_>) -> Markup {
    let all = &ctx.model.dormant;
    let (pinned, rest): (Vec<&SessionView>, Vec<&SessionView>) = all
        .iter()
        .partition(|view| matches!(view.pin, crate::model::Pin::Pinned(_)));
    html! {
        @if all.is_empty() {
            (nothing_here(ctx, "No dormant sessions."))
        } @else {
            (filter_box(SESSION_FILTER))
            @if !pinned.is_empty() {
                h2 { "Pinned (" (pinned.len()) ")" }
                @for view in &pinned { (session_row(ctx, view)) }
                h2 { "Others (" (rest.len()) ")" }
            }
            @if rest.len() > DORMANT_SHOWN_MAX {
                p.muted {
                    "Showing the newest " (DORMANT_SHOWN_MAX) " of " (rest.len())
                    " dormant sessions."
                }
            }
            @for view in rest.iter().take(DORMANT_SHOWN_MAX) { (session_row(ctx, view)) }
        }
    }
}

// --- one session ---

/// Names the session: the name it was given, to change, or an empty field to give one. Sent
/// empty, it takes the given name away and the session is named by what it is about again.
/// Its terminal's title follows at its next prompt.
fn rename_form(view: &SessionView) -> Markup {
    let given = view.titles.given.as_ref().map(Redacted::as_str);
    post_form(
        PostRoute::Rename,
        &[("session", view.session.id.as_str())],
        &html! {
            input.rename type="text" name="name" value=[given]
                maxlength=(GivenName::CHARS_MAX)
                placeholder="Name this session"
                aria-label="Session name";
            " "
            button type="submit" { "Rename" }
        },
    )
}

/// The answers the session pinned (`conn answer`), newest first: the session's words for the
/// question, the human's prompt it answered, and the answer; the unread ones are marked new.
/// Nothing when it pinned none. While the newest is unread the section says through when, and
/// the page script marks them read once the page is looked at: a page rendered in a tab nobody
/// looks at (the reload after a build) reads nothing.
fn answers(ctx: &Ctx<'_>, view: &SessionView) -> Markup {
    let unread_through = view
        .answers
        .first()
        .filter(|answer| answer.read == AnswerRead::Unread)
        .map(|answer| answer.at.to_string());
    html! {
        @if !view.answers.is_empty() {
            section.answers id="answers" {
                h2 { "Questions & answers (" (view.answers.len()) ")" }
                @if let Some(through) = &unread_through {
                    // Sent by the page script, never by a button.
                    form.read-answers hidden method="post" action=(PostRoute::Seen.path()) {
                        input type="hidden" name="session" value=(view.session.id.as_str());
                        input type="hidden" name="answers" value=(through);
                    }
                }
                @for answer in &view.answers {
                    article class={ "answer" @if answer.read == AnswerRead::Unread { " unread" } } {
                        div.answer-head {
                            @if answer.read == AnswerRead::Unread { span.tag.new { "new" } }
                            strong { (answer.question.as_str()) }
                            span.muted { (ago(answer.at, ctx.now)) }
                        }
                        @if let Some(asked) = &answer.asked {
                            p.asked.muted title=(asked.text.as_str()) {
                                "You, " (ago(asked.at, ctx.now)) ": " (asked.text.as_str())
                            }
                        }
                        div.answer-body { (ctx.markdown(&answer.answer)) }
                    }
                }
            }
        }
    }
}

pub(super) fn session(ctx: &Ctx<'_>, id: &SessionId) -> Result<Markup, NotFound> {
    let view = ctx
        .model
        .session(id)
        .ok_or_else(|| NotFound::Session(id.clone()))?;
    let name = session_name(ctx, &view.titles, id);
    // The card draws the turn the session waits on, the one a reply answers; the list below
    // holds the turn ends before it.
    let on_card = waiting_turn(view);
    let earlier: Vec<&TurnEnd> = view
        .last_turn_ends
        .iter()
        .filter(|end| Some(end.at) != on_card)
        .collect();
    Ok(html! {
        // The name uncut, with what tells it apart; the card under it carries the mark.
        h2 { (name.heading()) }
        (rename_form(view))
        (live_card(ctx, view, Fold::Whole))
        (answers(ctx, view))
        (session_about(ctx, &view.titles, &name, id))
        (super::coordination::session_section(ctx, id))
        h2 { "Earlier turn ends" }
        @if earlier.is_empty() { p.empty { "No earlier turn has ended." } }
        // Shown whole: a session's own page is read at length, and these are not cards.
        @for end in earlier {
            @let (text, withheld) = ctx.counting_withheld(|| {
                html! {
                    (ctx.markdown(end.text.redacted()))
                    @if let Some(asked) = &end.asked { (questions(ctx, asked)) }
                }
            });
            article.panel {
                p.muted { "Ended " (ago(end.at, ctx.now)) " " (trigger_phrase(&end.trigger)) " (" (clock(ctx.zone, end.at)) ")" }
                (text)
                (link_note(withheld))
            }
        }
    })
}

// --- health ---

pub(super) fn health(ctx: &Ctx<'_>) -> Markup {
    let health = &ctx.model.health;
    html! {
        p.muted { "Model built " (clock(ctx.zone, ctx.built)) " (" (ago(ctx.built, ctx.now)) ")." }
        table {
            tr { th { "Source" } th { "State" } th { "When" } th { "Detail" } }
            (source_row(ctx, "listing (claude agents)", &health.listing, ""))
            (source_row(ctx, "registry and process table", &health.registry, ""))
            (source_row(ctx, "event log", &health.event_log,
                &format!("{} lines without a usable event", health.event_log_line_errors)))
            (source_row(ctx, "transcript discovery", &health.transcripts.discovery, ""))
            (count_row("transcripts found", &health.transcripts.files.to_string(), false))
            (count_row("transcript entries passed over", &health.transcripts.skipped.to_string(), false))
            (count_row("transcript lines without a record", &health.transcripts.line_errors.to_string(), false))
            (count_row("transcripts unreadable", &health.transcripts.unreadable.to_string(), health.transcripts.unreadable > 0))
            (tail_faults_row(ctx, &health.follow_faults))
            (unclassified_row(ctx.model.unknown_sessions))
            (scan_row(&health.transcripts.progress))
            (count_row("pull requests read", &health.gh.fresh.to_string(), false))
            (count_row("pull requests not found", &health.gh.not_found.to_string(), false))
            (count_row("pull requests stale", &health.gh.stale.to_string(), health.gh.stale > 0))
            (count_row("pull requests failed", &health.gh.failed.to_string(), health.gh.failed > 0))
            (count_row("pull requests not asked yet", &health.gh.unread.to_string(), false))
            (count_row("pull requests past the bound, read only when asked", &health.gh.beyond.to_string(), health.gh.beyond > 0))
            (source_row(ctx, "seen.json", &health.seen, ""))
            @match &health.work_items {
                Some(state) => (source_row(ctx, "Jira work items (acli)", state, "")),
                None => tr { td { "Jira work items (acli)" } td { "not configured" } td {} td { "no [jira] section in the config" } },
            }
            @if let Some(state) = &health.work_item_comments {
                (source_row(ctx, "Jira comments of the work items (acli)", state, "changed items asked every two minutes, and read, while a page was viewed in the last hour"))
            }
            @match &health.reviews {
                Some(state) => (source_row(ctx, "review requests (Slack, gh)", state, "read while a page was viewed in the last hour")),
                None => tr { td { "review requests (Slack, gh)" } td { "not configured" } td {} td { "no [reviews] section in the config" } },
            }
            (source_row(ctx, "card gists (claude haiku)", &health.gists, "written while a page was viewed in the last hour"))
            (source_row(ctx, "plan usage (curl)", ctx.model.usage.state(), "read once a minute while a page was viewed in the last hour, slower after a refusal as too frequent"))
            (source_row(ctx, "coordination ledger", &ctx.model.coordination.state, "written by the sessions' conn claim, wait and rollout"))
            @if let Some(linked) = &health.work_items_linked {
                (source_row(ctx, "Jira work items with a blocking link (acli)", linked, "asked every ten minutes while a page was viewed in the last hour"))
            }
            @if let Some(links) = &ctx.model.coordination.links {
                (source_row(ctx, "Jira links of the map's tickets and the linked work items (acli)", links, "each read every ten minutes while a page was viewed in the last hour"))
            }
            @if let Some(children) = &health.epic_children {
                (source_row(ctx, "Jira children of the open epics (acli)", children, "each epic read every ten minutes while a page was viewed in the last hour"))
            }
            (count_row("coordination ledger lines that could not be read", &ctx.model.coordination.bad_lines.len().to_string(), !ctx.model.coordination.bad_lines.is_empty()))
            (store_rows(ctx, "pinned answers", &health.answers, "written by the sessions' conn answer"))
            (store_rows(ctx, "session names", &health.names, "written by Rename on a session's page and from a /rename the hook sees"))
            (count_row("links that cannot be rendered", &health.links_unrenderable.to_string(), health.links_unrenderable > 0))
            (count_row("listed sessions without an id yet", &health.unidentified_listed.to_string(), false))
            (notifications_row(ctx, &health.notifications))
        }
    }
}

fn source_row(ctx: &Ctx<'_>, name: &str, state: &SourceState, extra: &str) -> Markup {
    let (word, bad, when, detail) = match state {
        SourceState::Ok { at } => ("ok", false, Some(*at), String::new()),
        SourceState::Failed { at, reason } => ("failed", true, Some(*at), reason.clone()),
        SourceState::NeverRead => ("not read yet", true, None, String::new()),
        SourceState::NeverWritten { at, path } => (
            "never written",
            true,
            Some(*at),
            format!("no file at {}: {NO_HOOK_YET}", path.display()),
        ),
    };
    let detail = [detail.as_str(), extra]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    html! {
        tr {
            td { (name) }
            td class=[bad.then_some("bad")] { (word) }
            td.when {
                @if let Some(at) = when { (clock(ctx.zone, at)) " (" (ago(at, ctx.now)) ")" }
            }
            td { (redact(&detail)) }
        }
    }
}

/// The transcripts that could not be followed on the latest poll, with the latest reason.
fn tail_faults_row(ctx: &Ctx<'_>, faults: &FollowFaults) -> Markup {
    html! {
        tr {
            td { "transcript tails not followed" }
            td class=[(faults.transcripts > 0).then_some("bad")] { (faults.transcripts) }
            td {
                @if let Some(fault) = &faults.latest { (clock(ctx.zone, fault.at)) " (" (ago(fault.at, ctx.now)) ")" }
            }
            td { @if let Some(fault) = &faults.latest { (redact(&fault.reason)) } }
        }
    }
}

/// The sessions whose activity could not be told, each listed with its reason on the sessions
/// page.
fn unclassified_row(sessions: u32) -> Markup {
    html! {
        tr {
            td { "sessions that could not be classified" }
            td class=[(sessions > 0).then_some("bad")] { (sessions) }
            td {}
            td { @if sessions > 0 { a href=(Page::Sessions.to_string()) { "see each one's reason" } } }
        }
    }
}

/// An append-only store's two rows: its latest read, and its lines that held nothing usable.
fn store_rows(ctx: &Ctx<'_>, name: &str, store: &StoreHealth, writer: &str) -> Markup {
    html! {
        (source_row(ctx, name, &store.state, writer))
        (count_row(&format!("{name}: lines that could not be read"), &store.bad_lines.to_string(), store.bad_lines > 0))
    }
}

fn count_row(name: &str, value: &str, bad: bool) -> Markup {
    html! {
        tr {
            td { (name) }
            td class=[bad.then_some("bad")] { (value) }
            td {}
            td {}
        }
    }
}

fn scan_row(progress: &ScanProgress) -> Markup {
    let (text, bad) = match progress {
        ScanProgress::Complete => ("complete".to_owned(), false),
        ScanProgress::InProgress { scanned, total } => {
            (format!("still scanning: {scanned} of {total}"), true)
        }
    };
    html! {
        tr { td { "transcript scan" } td class=[bad.then_some("bad")] { (text) } td {} td {} }
    }
}

fn notifications_row(ctx: &Ctx<'_>, state: &Notifications) -> Markup {
    let (word, bad, when, detail) = match state {
        Notifications::Untried => ("none needed yet", false, None, String::new()),
        Notifications::Sent { at } => ("sent", false, Some(*at), String::new()),
        Notifications::Missing { at } => (
            "notify-send is not installed",
            true,
            Some(*at),
            "desktop notifications are off".to_owned(),
        ),
        Notifications::Failed { at, reason } => ("failed", true, Some(*at), reason.clone()),
    };
    html! {
        tr {
            td { "desktop notification" }
            td class=[bad.then_some("bad")] { (word) }
            td { @if let Some(at) = when { (clock(ctx.zone, at)) " (" (ago(at, ctx.now)) ")" } }
            td { (redact(&detail)) }
        }
    }
}
