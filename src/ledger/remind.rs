//! What `conn hook` tells a session about its place in the ledger.
//!
//! Text a `SessionStart` or `UserPromptSubmit` hook prints is added to the session's context,
//! so this is how a session learns the ledger exists, what it owns after a compaction, and
//! that the rollout it waited on has landed: nobody has to relay it.

use std::fmt::Write as _;

use super::Ledger;
use super::command::{Context, wait_state_words};
use super::nudge::Nudge;
use crate::types::SessionId;

/// When the hook speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// A session starts, resumes, or comes back from a compaction or a clear.
    Start,
    /// The human typed a prompt.
    Prompt,
}

/// How the ledger and pinned answers are used, said once at each start (and after a compaction).
/// Kept short: every session reads it. Each line opens with the moment it applies to, since a
/// session meets the moment many turns after reading this.
const HOW: &str = "\
conn: sessions on this machine coordinate through the `conn` ledger. Each line names a moment, \
then what to run at it.
- Before you act on a ticket, rollout or follow-up another session may also touch: `conn who \
<it>`. If no one owns it, `conn claim <it>` (ABC-123, rollout:<name>, topic:<name>); if someone \
does, send them what you have (SendMessage) instead of acting on it. Jira writes to a ticket \
another running session owns are refused.
- Before you run a release or a deploy: `conn rollout start <name> --ships <ticket>...`; after \
it: `conn rollout finish <name> --outcome shipped|rolled-back|abandoned`. Report to each shipped \
ticket's owner; leave the ticket to it.
- When you stop to wait for a rollout, another session's ticket or topic, a time or someone other \
than the user: `conn wait rollout:<name> | ABC-123 | topic:<name> | --until <time> | --for \
\"<what>\" --then \"<what you will do>\"`; `conn wait --clear` once you pick the work back up. A \
release, including one only the user can run, is a rollout: `conn wait rollout:<name>`, never \
`--for`. A time or `--for` wait that is about a ticket takes `--ticket ABC-123`: the wait is over \
once Jira resolves it, whoever closes it.
- When the next step is the user's (an answer, a review, a merge, an approval): declare no wait; \
end your turn, and its card reaches the user's inbox, which a wait would take it out of.
- When you say something will be checked later (in two hours, tomorrow, after a job runs) and \
you are not waiting on it, as when the user's answer comes first: `conn remind --at <time> \
--check \"<what to check>\"`, at the time the job will have run. The card stays in the inbox; the \
reminder reaches the user's Follow-ups page when it is due. A check promised only in words is \
never done.
- A <time> is local, as 2026-11-06T09:00, or an RFC 3339 timestamp.
- When a shipped ticket's exit criteria can only be checked after a date or a period: `conn defer \
ABC-123 --until <time> --check \"<what to check then>\"`, so nobody checks it before then.
- When your part of a ticket or topic others wait on is done: `conn release` it; that ends their \
wait.
- When you answer something the user asked you to explain, clarify or justify (not a decision \
you asked them for), also pin it: `conn answer --question \"<what was asked, in a few words>\"` \
with the answer on stdin, written to stand on its own, before you give it; then end your turn \
with the answer itself, never with a note that you pinned it, since the card the user replies from \
shows only your last message. The user finds the pin on this session's page after the terminal \
has scrolled past it. Pin answers only, never status or progress.";

/// The text for `session` at this moment, or nothing to say. `nudge` is what its last reply
/// left unregistered, if the hook found one; only a prompt has one.
pub fn text(
    moment: Moment,
    ledger: &Ledger,
    session: &SessionId,
    context: &Context<'_>,
    nudge: Option<Nudge>,
) -> Option<String> {
    let mut out = String::new();
    if moment == Moment::Start {
        out.push_str(HOW);
        let owned = ledger.claims_of(session);
        if !owned.is_empty() {
            let names: Vec<String> = owned.iter().map(ToString::to_string).collect();
            let _ = write!(out, "\nThis session owns: {}.", names.join(", "));
        }
    }
    if let Some(state) = ledger.wait_of(session, context.now) {
        let words = wait_state_words(state, context);
        if state.is_over() {
            let _ = write!(
                out,
                "\nconn: {words}. Run `conn wait --clear` once you have picked it up."
            );
        } else {
            let _ = write!(
                out,
                "\nconn: this session is {words}. If this prompt changes that, run `conn wait \
                 --clear` or a new `conn wait`."
            );
        }
    }
    if let Some(nudge) = nudge {
        let _ = write!(out, "\n{}", nudge.words());
    }
    let out = out.trim_start().to_owned();
    (!out.is_empty()).then_some(out)
}
