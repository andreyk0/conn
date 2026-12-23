//! The coordination ledger as the map page lists it under its drawing, and the line a card or
//! session row carries about its session's claims and wait.
//!
//! Everything here is what the sessions declared with `conn claim`, `conn wait` and `conn
//! rollout`; whether an owner still runs is the model's own view of its sessions.

use std::collections::BTreeMap;

use maud::{Html, html};

use super::Ctx;
use super::fmt::{external_link, redact};
use crate::gh::PullRequestRef;
use crate::ledger::Held;
use crate::ledger::command::local_time;
use crate::ledger::shared::{OwnerThen, Shared, SharedWrite};
use crate::ledger::{
    Act, CloseCheck, Entry, Finish, Outcome, Release, Reminder, ReminderAnswer, Slug, Subject,
    Timing, WaitOn, WaitState,
};
use crate::model::naming::session_name;
use crate::model::{SourceState, Titles};
use crate::types::outward::Target;
use crate::types::{JiraKey, Link, SessionId};
use crate::util::redact::Redacted;

/// How many of the ledger's latest entries the page lists.
const RECENT_ENTRIES: usize = 30;

/// Whether a session the ledger names still runs, as far as the model knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Presence {
    /// Live, parked or unclassified: a process the registry vouches for.
    Running,
    /// Dormant: a transcript and no process.
    Ended,
    /// Not in the model at all.
    Unknown,
}

fn presence(ctx: &Ctx<'_>, id: &SessionId) -> Presence {
    if ctx.model.sessions.iter().any(|view| view.session.id == *id) {
        Presence::Running
    } else if ctx.model.dormant.iter().any(|view| view.session.id == *id) {
        Presence::Ended
    } else {
        Presence::Unknown
    }
}

/// Who owns `subject`, as a muted "owned by <session>"; nothing when no one does. For the pages
/// that show a ticket or a rollout: the work items, the map's anchors.
pub(super) fn owned_by(ctx: &Ctx<'_>, subject: &Subject) -> Html {
    html! {
        @if let Some(held) = ctx.model.coordination.ledger.owner(subject) {
            span.owned-by { "owned by " (who(ctx, &held.session)) }
        }
    }
}

/// The session's own part of the ledger, for its page: its line, then what it declared, newest
/// first, and the way to the whole picture. Nothing when it declared nothing.
pub(super) fn session_section(ctx: &Ctx<'_>, id: &SessionId) -> Html {
    let ledger = &ctx.model.coordination.ledger;
    let mine: Vec<&Entry> = ledger
        .entries()
        .iter()
        .rev()
        .filter(|entry| entry.session == *id)
        .take(RECENT_ENTRIES)
        .collect();
    let reminders: Vec<&Reminder> = ledger
        .reminders()
        .into_iter()
        .filter(|reminder| reminder.by == *id)
        .collect();
    html! {
        @if !mine.is_empty() || ledger.wait_of(id, ctx.now).is_some() || !ledger.claims_of(id).is_empty() {
            h2 { "Coordination" }
            (session_line(ctx, id))
            @if !reminders.is_empty() { (reminders_list(ctx, &reminders)) }
            @if !mine.is_empty() {
                ol.ledger-log reversed {
                    @for entry in &mine {
                        li { span.muted { (when(ctx, entry.at)) } " " (act_words(ctx, entry)) }
                    }
                }
            }
            p.muted { "Every session's claims, rollouts and waits: " a href=(crate::web::route::Page::Map.to_string()) { "the map" } "." }
        }
    }
}

/// The [`session_name`] of a session the ledger names, on one line; it may be one the model
/// does not have.
pub(super) fn name(ctx: &Ctx<'_>, id: &SessionId) -> Redacted<String> {
    let unknown = Titles::default();
    let titles = ctx.model.session(id).map_or(&unknown, |view| &view.titles);
    session_name(ctx.model, titles, id).label()
}

/// A session as a link under its [`name`], marked when it no longer runs.
pub(super) fn who(ctx: &Ctx<'_>, id: &SessionId) -> Html {
    let presence = presence(ctx, id);
    html! {
        span class={ "who " (presence_class(presence)) } {
            (super::fmt::local_link(&crate::web::route::Page::Session(id.clone()), &name(ctx, id)))
            @match presence {
                Presence::Running => {}
                Presence::Ended => { " " span.muted { "(ended)" } }
                Presence::Unknown => { " " span.muted { "(not seen)" } }
            }
        }
    }
}

const fn presence_class(presence: Presence) -> &'static str {
    match presence {
        Presence::Running => "running",
        Presence::Ended => "ended",
        Presence::Unknown => "unseen",
    }
}

/// A subject as written, a ticket linked to Jira where one is configured.
pub(super) fn subject(ctx: &Ctx<'_>, subject: &Subject) -> Html {
    let text = redact(&subject.to_string());
    let url = subject
        .ticket()
        .and_then(|key| Link::Jira { key: key.clone() }.url(ctx.targets).ok());
    let badge = subject
        .ticket()
        .map(|key| super::comments::badge(ctx, &key.to_string()));
    html! {
        @if let Some(url) = url {
            (external_link(&url, &html! { (text) }))
        } @else {
            code { (text) }
        }
        @if let Some(badge) = badge { (badge) }
    }
}

/// A pull request as `owner/repo#123`, linked to its page.
fn pull_request(ctx: &Ctx<'_>, pr: &PullRequestRef) -> Html {
    let text = redact(&pr.to_string());
    html! {
        @if let Ok(url) = Link::from(pr).url(ctx.targets) {
            (external_link(&url, &html! { (text) }))
        } @else {
            code { (text) }
        }
    }
}

fn subjects(ctx: &Ctx<'_>, list: &[&Subject]) -> Html {
    html! {
        @for (i, item) in list.iter().enumerate() {
            @if i > 0 { ", " }
            (subject(ctx, item))
        }
    }
}

fn when(ctx: &Ctx<'_>, at: crate::types::Instant) -> String {
    local_time(at, ctx.zone)
}

fn wait_on(on: &WaitOn, ctx: &Ctx<'_>) -> Html {
    match on {
        WaitOn::Rollout(name) => html! { code { "rollout:" (name.as_str()) } },
        WaitOn::Subject(waited) => subject(ctx, waited),
        WaitOn::PullRequest(pr) => pull_request(ctx, pr),
        WaitOn::Until(at) => html! { "until " (when(ctx, *at)) },
        WaitOn::For(what) => html! { (redact(what.as_str())) },
    }
}

fn finish_words(ctx: &Ctx<'_>, finish: &Finish) -> Html {
    html! {
        span class={ "outcome " (outcome_class(finish.outcome)) } { (finish.outcome.words()) }
        " " (when(ctx, finish.at)) " by " (who(ctx, &finish.session))
        @if let Some(note) = &finish.note { " (" (redact(note.as_str())) ")" }
    }
}

const fn outcome_class(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Shipped => "shipped",
        Outcome::RolledBack => "rolled-back",
        Outcome::Abandoned => "abandoned",
    }
}

/// A wait, as a card or a table says it: what it is on, where that stands, and what follows.
fn wait_words(ctx: &Ctx<'_>, state: WaitState<'_>) -> Html {
    let wait = state.wait();
    html! {
        @match state {
            WaitState::Waiting { running, .. } => {
                "waiting " @if wait.on.is_thing() { "on " } (wait_on(&wait.on, ctx))
                @if let WaitOn::Rollout(_) = wait.on {
                    @match running {
                        Some(run) => { " (running in " (who(ctx, &run.session)) ")" }
                        None => { " (not started)" }
                    }
                }
                @if let WaitOn::Subject(waited) = &wait.on {
                    @match ctx.model.coordination.ledger.owner(waited) {
                        Some(held) => { " (" (who(ctx, &held.session)) " has it)" }
                        None => { " (no owner)" }
                    }
                }
                " → then: " (redact(wait.then.as_str()))
            }
            WaitState::Released { by, at, .. } => {
                strong.over { "wait over" } ": " (wait_on(&wait.on, ctx)) " released " (when(ctx, at))
                " by " (who(ctx, by))
                " → next: " (redact(wait.then.as_str()))
            }
            WaitState::RolloutFinished { finish, .. } => {
                strong.over { "wait over" } ": " (wait_on(&wait.on, ctx)) " " (finish_words(ctx, finish))
                " → next: " (redact(wait.then.as_str()))
            }
            WaitState::TimeReached { .. } => {
                strong.over { "wait over" } ": " (wait_on(&wait.on, ctx))
                " → next: " (redact(wait.then.as_str()))
            }
            WaitState::TicketClosed { ticket, closed, .. } => {
                strong.over { "wait over" } ": " (subject(ctx, &Subject::Ticket(ticket.clone())))
                " closed (" (redact(&closed.resolution))
                @if let Some(at) = closed.at { ", " (when(ctx, at)) }
                ") → next: " (redact(wait.then.as_str()))
            }
            WaitState::PullRequestEnded { ended, .. } => {
                strong.over { "wait over" } ": " (wait_on(&wait.on, ctx))
                " " (ended.words()) " " (when(ctx, ended.at()))
                " → next: " (redact(wait.then.as_str()))
            }
        }
    }
}

/// How recent a collision has to be for a session's line to warn about it; older ones stay in
/// the map's list of collisions.
const CLASH_WARNS_FOR: jiff::SignedDuration = jiff::SignedDuration::from_hours(24);

/// What a card or a session row says about its session in the ledger, and any recent
/// collision its writes were part of; nothing when there is none of that.
pub(super) fn session_line(ctx: &Ctx<'_>, id: &SessionId) -> Html {
    let ledger = &ctx.model.coordination.ledger;
    let owned = ledger.claims_of(id);
    let wait = ledger.wait_of(id, ctx.now);
    let clashes = clashes_of(ctx, id);
    html! {
        @if !owned.is_empty() || wait.is_some() || !clashes.is_empty() {
            p.coord {
                @if !owned.is_empty() { "owns " (subjects(ctx, &owned)) }
                @if !owned.is_empty() && wait.is_some() { " · " }
                @if let Some(state) = wait { (wait_words(ctx, state)) }
                @for shared in &clashes {
                    " " (clash_words(ctx, id, shared))
                }
            }
        }
    }
}

/// The recent shared targets this session wrote to.
fn clashes_of<'c>(ctx: &'c Ctx<'_>, id: &SessionId) -> Vec<&'c Shared> {
    ctx.model
        .coordination
        .shared
        .iter()
        .filter(|shared| {
            shared
                .latest()
                .is_some_and(|at| at >= ctx.now - CLASH_WARNS_FOR)
        })
        .filter(|shared| shared.writes.iter().any(|write| write.session == *id))
        .collect()
}

/// `⚠ ABC-1 also written by <other>`, or `⚠ wrote ABC-1 while <owner> owned it`.
fn clash_words(ctx: &Ctx<'_>, id: &SessionId, shared: &Shared) -> Html {
    let foreign_owner = shared
        .writes
        .iter()
        .filter(|write| write.session == *id)
        .find_map(|write| match &write.owner_then {
            OwnerThen::Other(owner) => Some(owner),
            OwnerThen::Unowned | OwnerThen::Writer => None,
        });
    let others: Vec<&SessionId> = shared
        .writers()
        .into_iter()
        .filter(|writer| *writer != id)
        .collect();
    html! {
        span.clash {
            "⚠ "
            @if let Some(owner) = foreign_owner {
                "wrote " (target(ctx, &shared.target)) " while " (who(ctx, owner)) " owned it"
            } @else {
                (target(ctx, &shared.target)) " also written by "
                @for (i, other) in others.iter().enumerate() {
                    @if i > 0 { ", " }
                    (who(ctx, other))
                }
            }
        }
    }
}

/// Where a write landed: a ticket as [`subject`] draws it, a Slack thread as a link to it.
pub(super) fn target(ctx: &Ctx<'_>, target: &Target) -> Html {
    match target {
        Target::Ticket(key) => subject(ctx, &Subject::Ticket(key.clone())),
        Target::Slack { channel, thread } => {
            let url = thread.as_ref().and_then(|ts| {
                Link::SlackThread {
                    channel: channel.clone(),
                    ts: ts.clone(),
                }
                .url(ctx.targets)
                .ok()
            });
            let label = redact(&format!("Slack thread in {channel}"));
            if let Some(url) = url {
                external_link(&url, &html! { (label) })
            } else {
                html! { code { (label) } }
            }
        }
    }
}

pub(super) fn writes_table(ctx: &Ctx<'_>, writes: &[SharedWrite]) -> Html {
    html! {
        table.writes {
            @for write in writes {
                tr class=[matches!(write.owner_then, OwnerThen::Other(_)).then_some("foreign")] {
                    td.muted { (when(ctx, write.at)) }
                    td { (who(ctx, &write.session)) }
                    td { (write.kind.words()) }
                    td {
                        @if let Some(excerpt) = &write.excerpt { span.excerpt { (redact(excerpt)) } }
                        @if let OwnerThen::Other(owner) = &write.owner_then {
                            " " span.clash { "while " (who(ctx, owner)) " owned it" }
                        }
                    }
                }
            }
        }
    }
}

/// Where the work collided over the last week, a line each, for under the map's drawing (which
/// draws only the last day's): what was written to, by whom, and when last; the writes fold
/// beneath.
pub(super) fn collisions(ctx: &Ctx<'_>) -> Html {
    let shared = &ctx.model.coordination.shared;
    html! {
        @if !shared.is_empty() {
            h2 { "Where the work collided" }
            p.muted {
                "From the sessions' transcripts over the last week: tickets and Slack threads more \
                 than one session wrote to, and tickets written to by a session that did not own \
                 them. Claiming a ticket (conn claim) keeps the next write with its owner."
            }
            ul.collisions {
                @for item in shared {
                    li.collision {
                        (target(ctx, &item.target)) " by "
                        @for (i, writer) in item.writers().iter().enumerate() {
                            @if i > 0 { ", " }
                            (who(ctx, writer))
                        }
                        @let foreign = item.foreign().count();
                        @if foreign > 0 { " " span.clash { (foreign) " write(s) by a non-owner" } }
                        @if let Some(at) = item.latest() { " " span.muted { "last " (when(ctx, at)) } }
                        @if let Target::Ticket(key) = &item.target { " " (owned_by(ctx, &Subject::Ticket(key.clone()))) }
                        details.collision-writes {
                            summary { (item.writes.len()) @if item.writes.len() == 1 { " write" } @else { " writes" } }
                            (writes_table(ctx, &item.writes))
                        }
                    }
                }
            }
        }
    }
}

/// Whether the ledger could be read: the map's drawing and lists are only as good as it.
pub(super) fn ledger_health(ctx: &Ctx<'_>) -> Html {
    let coordination = &ctx.model.coordination;
    html! {
        @match &coordination.state {
            SourceState::Failed { reason, .. } => p.error { "The ledger could not be read: " (redact(reason)) },
            SourceState::NeverRead => p.muted { "The ledger is not read yet." },
            SourceState::Ok { .. } | SourceState::NeverWritten { .. } => {}
        }
        @if !coordination.bad_lines.is_empty() {
            p.error { (coordination.bad_lines.len()) " ledger line(s) could not be read; see the health page." }
        }
    }
}

/// The ledger in full, for under the map's drawing: every wait, rollout, claim and deferred
/// close check, then the latest entries.
pub(super) fn ledger(ctx: &Ctx<'_>) -> Html {
    let ledger = &ctx.model.coordination.ledger;
    let claims = ledger.claims();
    let releases = ledger.releases(ctx.now);
    let waits = ledger.waits(ctx.now);
    let deferred = ledger.deferred(ctx.now);
    let reminders = ledger.reminders();
    let empty = claims.is_empty()
        && releases.is_empty()
        && waits.is_empty()
        && deferred.is_empty()
        && reminders.is_empty();
    html! {
        h2 #ledger { "What the sessions declared" }
        p.muted {
            "Who owns each shared ticket, rollout and topic (conn claim), what each idle session \
             waits for and will do next (conn wait), the rollouts (conn rollout), the shipped \
             tickets whose close check cannot be done yet (conn defer), and what sessions asked \
             to be reminded of (conn remind). A Jira write to a ticket another running session \
             owns is refused by the guard."
        }
        @if empty {
            p.empty { "Nothing is owned, rolling out, waited on, deferred or to be reminded of." }
        }
        @if !waits.is_empty() {
            h3 { "Waiting" }
            ul.waits {
                @for (session, state) in &waits {
                    li class=@if state.is_over() { "over" } @else { "waiting" } {
                        (who(ctx, session)) ": " (wait_words(ctx, *state))
                        span.muted { " since " (when(ctx, state.wait().since)) }
                    }
                }
            }
        }
        @if !releases.is_empty() {
            h3 { "Rollouts" }
            (rollouts_table(ctx, &releases.iter().map(|(name, _)| *name).collect::<Vec<_>>()))
        }
        @if !claims.is_empty() {
            h3 { "Owned" }
            (owned(ctx, &claims))
        }
        @if !deferred.is_empty() {
            h3 { "Close checks deferred" }
            ul.deferrals {
                @for (ticket, deferral) in &deferred {
                    li {
                        (subject(ctx, &Subject::Ticket((*ticket).clone()))) " until " (when(ctx, deferral.until))
                        ": " (redact(deferral.check.as_str()))
                        span.muted { " (" (who(ctx, &deferral.by)) ")" }
                    }
                }
            }
        }
        @if !reminders.is_empty() {
            h3 { "Reminders" }
            (reminders_list(ctx, &reminders))
        }
        @if !ledger.entries().is_empty() {
            h3 { "Recent" }
            ol.ledger-log reversed {
                @for entry in ledger.entries().iter().rev().take(RECENT_ENTRIES) {
                    li { span.muted { (when(ctx, entry.at)) } " " (who(ctx, &entry.session)) " " (act_words(ctx, entry)) }
                }
            }
        }
    }
}

/// The claims as one block per owner, what it owns as chips: owners still running first, the
/// one that claimed most recently first; then, dimmed, the owners that ended, whose claims pass
/// to the next session to claim them. An owner's wait is only marked here, since "Waiting"
/// above words it in full.
fn owned(ctx: &Ctx<'_>, claims: &[(&Subject, &Held)]) -> Html {
    let mut by_owner: BTreeMap<&SessionId, Vec<(&Subject, &Held)>> = BTreeMap::new();
    for (owned, held) in claims {
        by_owner
            .entry(&held.session)
            .or_default()
            .push((owned, held));
    }
    let mut owners: Vec<(&SessionId, Vec<(&Subject, &Held)>)> = by_owner.into_iter().collect();
    owners.sort_by_cached_key(|(session, held)| {
        let latest = held.iter().map(|(_, held)| held.since).max();
        (
            presence(ctx, session) != Presence::Running,
            std::cmp::Reverse(latest),
        )
    });
    let (running, ended): (Vec<_>, Vec<_>) = owners
        .iter()
        .partition(|(session, _)| presence(ctx, session) == Presence::Running);
    html! {
        div.owner-groups {
            @for (session, held) in &running { (owner_block(ctx, session, held)) }
        }
        @if !ended.is_empty() {
            p.muted.owners-ended { "Owned by sessions that ended: the next session to claim one takes it over." }
            div.owner-groups.ended {
                @for (session, held) in &ended { (owner_block(ctx, session, held)) }
            }
        }
    }
}

fn owner_block(ctx: &Ctx<'_>, session: &SessionId, held: &[(&Subject, &Held)]) -> Html {
    let ledger = &ctx.model.coordination.ledger;
    html! {
        div class={ "owner-group " (presence_class(presence(ctx, session))) } {
            div.owner-head {
                (who(ctx, session))
                @if let Some(state) = ledger.wait_of(session, ctx.now) {
                    " "
                    @if state.is_over() {
                        span.badge.over { "wait over" }
                    } @else {
                        span.badge.waits-on { "waiting" }
                    }
                }
            }
            ul.owned-chips {
                @for (owned, held) in held {
                    li title={ "claimed " (when(ctx, held.since)) } { (subject(ctx, owned)) }
                }
            }
        }
    }
}

/// What a pending release with `waiting` sessions held on it says.
pub(super) fn pending_words(waiting: usize) -> String {
    let sessions = if waiting == 1 {
        "session waits"
    } else {
        "sessions wait"
    };
    format!("Release pending: {waiting} {sessions} on its next finish, and nobody is running it.")
}

/// One deployable's rollouts as a block, for the map's detail card: the release its waiters
/// are held on, or the run under way; how it last ended; and every session that waits on it.
pub(super) fn rollout_block(ctx: &Ctx<'_>, name: &Slug) -> Html {
    let ledger = &ctx.model.coordination.ledger;
    let last = ledger.rollout(name).and_then(|r| r.last_finish.as_ref());
    html! {
        section.rollout {
            h3 { code { "rollout:" (name.as_str()) } }
            (rollout_now(ctx, name))
            @if let Some(finish) = last {
                p { "Last: " (finish_words(ctx, finish)) }
            }
            (rollout_waiting(ctx, name))
        }
    }
}

/// Every deployable's rollouts as one table, a row each, for the ledger's list: most are a
/// name and how they last ended, which a block per rollout spreads over a screen.
fn rollouts_table(ctx: &Ctx<'_>, names: &[&Slug]) -> Html {
    let ledger = &ctx.model.coordination.ledger;
    html! {
        table.rollouts {
            tr { th { "Rollout" } th { "Now" } th { "Last" } }
            @for name in names {
                @let last = ledger.rollout(name).and_then(|r| r.last_finish.as_ref());
                tr {
                    td.rollout-name { code { (name.as_str()) } }
                    td.now { (rollout_now(ctx, name)) (rollout_waiting(ctx, name)) }
                    td.last { @if let Some(finish) = last { (finish_words(ctx, finish)) } }
                }
            }
        }
    }
}

/// Where a deployable's release stands now: pending with sessions held on it, or running and
/// what it ships; nothing when neither.
fn rollout_now(ctx: &Ctx<'_>, name: &Slug) -> Html {
    let ledger = &ctx.model.coordination.ledger;
    let release = ledger.release(name, ctx.now);
    html! {
        @if let Release::Pending { .. } = release {
            p.clash { (pending_words(release.waiting().len())) }
        }
        @if let Release::Running { run, .. } = release {
            p {
                span.outcome.running { "running" } " in " (who(ctx, &run.session)) " since " (when(ctx, run.since))
            }
            @if !run.ships.is_empty() {
                ul.ships {
                    @for shipped in &run.ships {
                        li {
                            (subject(ctx, shipped))
                            @if let Some(held) = ledger.owner(shipped) {
                                " owned by " (who(ctx, &held.session)) ": the rollout reports to it"
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The sessions waiting on a deployable's next finish, each with what it will do then.
fn rollout_waiting(ctx: &Ctx<'_>, name: &Slug) -> Html {
    let waiting = ctx.model.coordination.ledger.waiting_on(name, ctx.now);
    html! {
        @if !waiting.is_empty() {
            ul.waits {
                @for (session, state) in &waiting {
                    li { (who(ctx, session)) ": " (wait_words(ctx, *state)) }
                }
            }
        }
    }
}

fn act_words(ctx: &Ctx<'_>, entry: &Entry) -> Html {
    match &entry.act {
        Act::Claim {
            subject: s,
            took_from,
        } => html! {
            "claimed " (subject(ctx, s))
            @if let Some(from) = took_from { " from " (who(ctx, from)) }
        },
        Act::Release { subject: s } => html! { "released " (subject(ctx, s)) },
        Act::Wait { on, then, ticket } => html! {
            "waits " @if on.is_thing() { "on " } (wait_on(on, ctx))
            @if let Some(ticket) = ticket { " about " (subject(ctx, &Subject::Ticket(ticket.clone()))) }
            " → then: " (redact(then.as_str()))
        },
        Act::Unwait => html! { "stopped waiting" },
        Act::RolloutStart { rollout, ships } => {
            let shipped: Vec<&Subject> = ships.iter().collect();
            html! {
                "started " code { "rollout:" (rollout.as_str()) }
                @if !shipped.is_empty() { " shipping " (subjects(ctx, &shipped)) }
            }
        }
        Act::RolloutFinish {
            rollout,
            outcome,
            note,
        } => html! {
            "finished " code { "rollout:" (rollout.as_str()) } ": "
            span class={ "outcome " (outcome_class(*outcome)) } { (outcome.words()) }
            @if let Some(note) = note { " (" (redact(note.as_str())) ")" }
        },
        Act::Defer {
            ticket,
            until,
            check,
        } => html! {
            "deferred the close check of " (subject(ctx, &Subject::Ticket(ticket.clone())))
            " until " (when(ctx, *until)) ": " (redact(check.as_str()))
        },
        Act::Remind { id, at, check } => html! {
            "set reminder " code { (id) } " for " (when(ctx, *at)) ": " (redact(check.as_str()))
        },
        Act::RemindDone { id } => html! { "ended reminder " code { (id) } },
        Act::RemindAnswer { id, answer } => html! {
            "reminder " code { (id) } ": you "
            @match answer {
                ReminderAnswer::Done => { "marked it done" }
                ReminderAnswer::SnoozedUntil(until) => { "snoozed it until " (when(ctx, *until)) }
            }
        },
    }
}

/// The reminders not yet ended, each with its time, what to check and who set it; the one
/// list for the map's ledger and a session's page.
fn reminders_list(ctx: &Ctx<'_>, reminders: &[&Reminder]) -> Html {
    html! {
        ul.reminders {
            @for reminder in reminders {
                li class=@match reminder.timing(ctx.now) { Timing::Due => "over", Timing::NotYet => "waiting" } {
                    code { (reminder.id) } " " (when(ctx, reminder.at))
                    @if reminder.timing(ctx.now) == Timing::Due { " (due)" }
                    ": " (redact(reminder.check.as_str()))
                    span.muted { " (" (who(ctx, &reminder.by)) ")" }
                }
            }
        }
    }
}

/// "Close check deferred until <when>: <check>" for a ticket whose check is put off; nothing
/// otherwise. For the pages that show a ticket: the work items, the map's ticket card.
pub(super) fn deferral(ctx: &Ctx<'_>, ticket: &JiraKey) -> Html {
    html! {
        @if let CloseCheck::Deferred(deferral) = ctx.model.coordination.ledger.close_check(ticket, ctx.now) {
            span.deferred title=(redact(deferral.check.as_str())) {
                "close check deferred until " (when(ctx, deferral.until)) ": " (redact(deferral.check.as_str()))
            }
        }
    }
}
