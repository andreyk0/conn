//! The nudge `conn hook` adds at a prompt when the session's last reply promised something for
//! later and the session registered nothing for it.
//!
//! A session that writes "I'll re-check after 22:00" and ends its turn leaves nothing that
//! brings the check back. The gist (see [`crate::gist`]) reads the reply for that, and `conn
//! serve` writes it asynchronously; the hook only reads it, so the nudge costs no model call.
//! It comes at the next prompt, once: the gist must be the one written for the turn this
//! prompt answers, and the session must have done nothing in that turn that would have
//! registered it.

use super::{Act, Ledger, Timing, WaitOn};
use crate::events::Turn;
use crate::gist::{Later, Written};
use crate::types::{Instant, SessionId};

/// What the session is nudged to register. Witnesses that the gist written for the turn just
/// ended read the reply as leaving this for later, and that the ledger holds nothing from that
/// turn that registers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nudge {
    /// Something will be checked or done at a later time: `conn remind`.
    Check,
    /// The next step waits on a release someone else runs: `conn wait rollout:<name>`.
    Release,
}

impl Nudge {
    /// The nudge for `session`'s prompt at `now`, or none.
    ///
    /// `written` is the latest gist stored for the session and `turn` finds the turn it ended
    /// before this prompt, called only once the gist asks for a nudge (finding it reads the
    /// event log). Nothing is said when either is missing, when the gist is not of this turn's
    /// final reply, when it was never classified or classified `none`, when the session waits
    /// (the hook speaks about that wait) or still holds an open reminder or deferral, or when
    /// the session registered the matching act between its prompt and its end.
    pub fn of(
        ledger: &Ledger,
        session: &SessionId,
        written: Option<&Written>,
        turn: impl FnOnce() -> Option<Turn>,
        now: Instant,
    ) -> Option<Self> {
        let written = written?;
        let kind = match written.gist.later? {
            Later::Nothing => return None,
            Later::Check => Self::Check,
            Later::Release => Self::Release,
        };
        let turn = turn()?;
        if !turn.ends_with(written.covers) {
            return None;
        }
        if ledger.wait_of(session, now).is_some() || kind.held_open(ledger, session, now) {
            return None;
        }
        let registered = ledger
            .entries()
            .iter()
            .filter(|entry| entry.session == *session)
            .filter(|entry| turn.spans(entry.at))
            .any(|entry| kind.registered_by(&entry.act));
        (!registered).then_some(kind)
    }

    /// Whether `session` still holds a check for later from an earlier turn: a reminder or a
    /// deferral whose time has not come. A reply that restates it is no new promise. The
    /// trade: while one is pending, a genuinely new promise of the session is not nudged
    /// either, since the gist cannot tell the two apart; once its time comes it is the
    /// Follow-ups page's, and the nudge speaks again. A rollout wait is the standing wait
    /// [`Self::of`] already reads.
    fn held_open(self, ledger: &Ledger, session: &SessionId, now: Instant) -> bool {
        match self {
            Self::Check => {
                ledger.reminders().iter().any(|reminder| {
                    reminder.by == *session && reminder.timing(now) == Timing::NotYet
                }) || ledger
                    .deferred(now)
                    .iter()
                    .any(|(_, deferral)| deferral.by == *session)
            }
            Self::Release => false,
        }
    }

    /// Whether `act` is the session registering what this nudge asks for.
    fn registered_by(self, act: &Act) -> bool {
        match self {
            Self::Check => matches!(
                act,
                Act::Remind { .. } | Act::Defer { .. } | Act::Wait { .. }
            ),
            Self::Release => matches!(
                act,
                Act::Wait {
                    on: WaitOn::Rollout(_),
                    ..
                } | Act::RolloutStart { .. }
            ),
        }
    }

    /// The sentence the session reads.
    pub const fn words(self) -> &'static str {
        match self {
            Self::Check => {
                "conn: your last reply says something will be checked later, and this session \
                 registered nothing for it. If that still holds, run `conn remind --at <time> \
                 --check \"<what to check>\"` before you go on with this prompt."
            }
            Self::Release => {
                "conn: your last reply says its next step waits on a release, and this session \
                 registered nothing for it. If that still holds, run `conn wait \
                 rollout:<name> --then \"<what you will do>\"` before you go on with this \
                 prompt."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! The nudge decision as a table over one session's turn (prompt at 100, end at 200), with
    //! hand-picked instants, and the words it says. Each row is one fact differing from the
    //! first row, which nudges.

    use std::cell::Cell;

    use super::*;
    use crate::gist::Gist;
    use crate::ledger::{Entry, Note, Slug};
    use crate::testutil::{secs as at, session_id as id};
    use crate::util::redact::Redacted;

    /// Prompt at 100, an earlier stop at 120, the final stop at 200.
    fn turn() -> Turn {
        Turn {
            began: at(100),
            resumed: at(120),
            ended: at(200),
        }
    }

    fn written(covers: i64, later: Option<Later>) -> Written {
        Written {
            covers: at(covers),
            at: at(covers + 5),
            gist: Gist {
                text: Redacted::of("g"),
                ask: crate::gist::Ask::Nothing,
                later,
            },
        }
    }

    fn note() -> Note {
        Note::parse("x").unwrap()
    }

    fn slug() -> Slug {
        Slug::parse("checkout").unwrap()
    }

    fn remind(session: u8, secs: i64) -> Entry {
        Entry {
            at: at(secs),
            session: id(session),
            act: Act::Remind {
                id: crate::ledger::ReminderId::FIRST,
                at: at(secs + 3600),
                check: note(),
            },
        }
    }

    /// A reminder of session 1 written at `secs`, due at `due`.
    fn remind_due(secs: i64, due: i64) -> Entry {
        act(
            secs,
            Act::Remind {
                id: crate::ledger::ReminderId::FIRST,
                at: at(due),
                check: note(),
            },
        )
    }

    fn defer(secs: i64) -> Entry {
        defer_until(secs, secs + 3600)
    }

    fn defer_until(secs: i64, until: i64) -> Entry {
        act(
            secs,
            Act::Defer {
                ticket: crate::types::JiraKey::parse("ABC-1").unwrap(),
                until: at(until),
                check: note(),
            },
        )
    }

    fn remind_done(secs: i64) -> Entry {
        act(
            secs,
            Act::RemindDone {
                id: crate::ledger::ReminderId::FIRST,
            },
        )
    }

    fn act(secs: i64, act: Act) -> Entry {
        Entry {
            at: at(secs),
            session: id(1),
            act,
        }
    }

    fn wait(secs: i64, on: WaitOn) -> Entry {
        act(
            secs,
            Act::Wait {
                on,
                then: note(),
                ticket: None,
            },
        )
    }

    fn unwait(secs: i64) -> Entry {
        act(secs, Act::Unwait)
    }

    fn rollout_start(secs: i64) -> Entry {
        act(
            secs,
            Act::RolloutStart {
                rollout: slug(),
                ships: Vec::new(),
            },
        )
    }

    /// The nudge at a prompt at 300 for session 1, whose gist is `written` and whose latest turn
    /// is `turn`, with `entries` in the ledger.
    fn nudge(written: &Written, turn: Option<Turn>, entries: Vec<Entry>) -> Option<Nudge> {
        Nudge::of(
            &Ledger::fold(entries),
            &id(1),
            Some(written),
            || turn,
            at(300),
        )
    }

    /// What the gist and the turn decide before the ledger is read. Mutation, each ran red on
    /// its row: ignore the gist's `later` (the unclassified and `none` rows nudge); compare
    /// `covers` to the turn's end for equality (the row a few instants before the Stop is
    /// missed, as the transcript's time always is); bound the reply by the prompt instead of
    /// the earlier stop (the earlier-stop row nudges), or include the earlier stop itself (its
    /// row nudges); drop the upper bound (the later-turn row nudges); drop the missing-turn
    /// guard; drop the standing-wait check.
    #[test]
    fn a_session_is_nudged_only_for_a_classified_gist_of_the_turn_just_ended() {
        let check = || written(200, Some(Later::Check));
        let rows = [
            (
                "check, nothing registered",
                check(),
                Some(turn()),
                Some(Nudge::Check),
            ),
            (
                "release, nothing registered",
                written(200, Some(Later::Release)),
                Some(turn()),
                Some(Nudge::Release),
            ),
            ("unclassified", written(200, None), Some(turn()), None),
            (
                "classified none",
                written(200, Some(Later::Nothing)),
                Some(turn()),
                None,
            ),
            (
                "gist covering the transcript's turn end, just before the Stop",
                written(199, Some(Later::Check)),
                Some(turn()),
                Some(Nudge::Check),
            ),
            (
                "gist of an earlier turn",
                written(50, Some(Later::Check)),
                Some(turn()),
                None,
            ),
            (
                "gist of an earlier stop in this turn",
                written(110, Some(Later::Check)),
                Some(turn()),
                None,
            ),
            (
                "gist at the earlier stop itself",
                written(120, Some(Later::Check)),
                Some(turn()),
                None,
            ),
            (
                "gist of a later turn",
                written(250, Some(Later::Check)),
                Some(turn()),
                None,
            ),
            ("no turn found", check(), None, None),
        ];
        for (row, written, found, expected) in rows {
            assert_eq!(nudge(&written, found, vec![]), expected, "{row}");
        }
        let standing = vec![wait(50, WaitOn::Until(at(9_999)))];
        assert_eq!(
            nudge(&check(), Some(turn()), standing),
            None,
            "a wait standing since before the turn"
        );
    }

    /// What registers a check: a remind, a defer or any wait, written by this session during the
    /// turn (prompt at 100, end at 200), or a remind or defer of this session from before it
    /// whose time has not come. Mutation, each ran red on its row: count any session's act;
    /// drop `Wait` from the kinds that register a check; invert the match; make the turn's
    /// window exclusive (the start and end rows nudge); drop the open-remind or the open-defer
    /// check, or count a done, due or reached one.
    #[test]
    fn a_check_is_registered_by_a_remind_defer_or_wait_of_this_turn() {
        let until = || WaitOn::Until(at(9_999));
        let rows = [
            ("remind in the turn", vec![remind(1, 150)], None),
            ("defer in the turn", vec![defer(150)], None),
            (
                "a wait in the turn, ended since",
                vec![wait(150, until()), unwait(160)],
                None,
            ),
            (
                "a wait before the turn, ended since",
                vec![wait(50, until()), unwait(60)],
                Some(Nudge::Check),
            ),
            (
                "remind at the turn's end, done since",
                vec![remind(1, 200), remind_done(250)],
                None,
            ),
            (
                "remind at the turn's start, done since",
                vec![remind(1, 100), remind_done(250)],
                None,
            ),
            (
                "a remind from before the turn, due since",
                vec![remind_due(10, 250)],
                Some(Nudge::Check),
            ),
            (
                "an open remind from before the turn",
                vec![remind(1, 50)],
                None,
            ),
            ("an open defer from before the turn", vec![defer(50)], None),
            (
                "a remind from before the turn, done since",
                vec![remind(1, 50), remind_done(60)],
                Some(Nudge::Check),
            ),
            (
                "a defer from before the turn, reached",
                vec![defer_until(10, 250)],
                Some(Nudge::Check),
            ),
            (
                "another session's open remind",
                vec![remind(2, 50)],
                Some(Nudge::Check),
            ),
            (
                "another session's remind",
                vec![remind(2, 150)],
                Some(Nudge::Check),
            ),
            (
                "a rollout start is no check",
                vec![rollout_start(150)],
                Some(Nudge::Check),
            ),
        ];
        let check = written(200, Some(Later::Check));
        for (row, entries, expected) in rows {
            assert_eq!(nudge(&check, Some(turn()), entries), expected, "{row}");
        }
    }

    /// What registers a release: a wait on a rollout or a rollout start, by this session during
    /// the turn. Mutation, each ran red on its row: let any wait register it (the time-wait row
    /// goes quiet), drop the rollout start, or count a wait that was already standing.
    #[test]
    fn a_release_is_registered_by_a_rollout_wait_or_start_of_this_turn() {
        let rollout = || WaitOn::Rollout(slug());
        let rows = [
            (
                "a rollout wait in the turn, ended since",
                vec![wait(150, rollout()), unwait(160)],
                None,
            ),
            (
                "a rollout start in the turn",
                vec![rollout_start(150)],
                None,
            ),
            (
                "a time wait is no release",
                vec![wait(150, WaitOn::Until(at(9_999))), unwait(160)],
                Some(Nudge::Release),
            ),
            (
                "a remind is no release",
                vec![remind(1, 150)],
                Some(Nudge::Release),
            ),
            (
                "a rollout wait before the turn, ended",
                vec![wait(50, rollout()), unwait(60)],
                Some(Nudge::Release),
            ),
            (
                "a rollout wait standing now",
                vec![wait(50, rollout())],
                None,
            ),
        ];
        let release = written(200, Some(Later::Release));
        for (row, entries, expected) in rows {
            assert_eq!(nudge(&release, Some(turn()), entries), expected, "{row}");
        }
    }

    /// The turn is looked up only when the gist asks for a nudge: finding it reads the event
    /// log, which most prompts need not pay for.
    /// Mutation: look the turn up before reading `later` (the flag is set in the `none` row).
    #[test]
    fn the_event_log_is_read_only_for_a_gist_that_asks_for_a_nudge() {
        let looked = Cell::new(false);
        let lookup = || {
            looked.set(true);
            Some(turn())
        };
        for later in [None, Some(Later::Nothing)] {
            let none = written(200, later);
            let said = Nudge::of(&Ledger::default(), &id(1), Some(&none), lookup, at(300));
            assert_eq!((said, looked.get()), (None, false), "{later:?}");
        }
    }

    /// Mutation: swap the two texts, or change a command name.
    #[test]
    fn each_nudge_names_the_command_to_run() {
        assert_eq!(
            Nudge::Check.words(),
            "conn: your last reply says something will be checked later, and this session \
             registered nothing for it. If that still holds, run `conn remind --at <time> \
             --check \"<what to check>\"` before you go on with this prompt."
        );
        assert_eq!(
            Nudge::Release.words(),
            "conn: your last reply says its next step waits on a release, and this session \
             registered nothing for it. If that still holds, run `conn wait rollout:<name> \
             --then \"<what you will do>\"` before you go on with this prompt."
        );
    }
}
