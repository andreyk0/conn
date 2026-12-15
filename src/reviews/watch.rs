//! When the review queue is read, and what the last reads gave.
//!
//! A read costs model runs, so it happens only while someone looks: at most every
//! [`READ_EVERY`], and only while a page was viewed in the last [`VIEWED_WITHIN`]. A failed
//! read never replaces a good queue; it is held beside it. A pull request is classified once
//! per commit: a verdict is kept while its pull request is in the queue at that commit.
//!
//! The queue is held whole; the asks the user dismissed are held beside it and left out of
//! everything that reads it ([`Watch::waiting`]), so a dismissal and its undoing both show at
//! once, without a read.

use std::collections::{HashMap, HashSet};

use jiff::SignedDuration;

use super::classify::Verdict;
use super::github::CommitSha;
use super::{Ask, NoLogin, Queue, Request, within_lookback};
use crate::gh::PullRequestRef;
use crate::types::Instant;

/// How old the queue may get while someone is looking. A review request waits on a person
/// for minutes at least; five is well inside that.
pub const READ_EVERY: SignedDuration = SignedDuration::from_mins(5);

/// How long after the last page view reads go on.
pub const VIEWED_WITHIN: SignedDuration = SignedDuration::from_hours(1);

/// What the reads have given.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Reading {
    #[default]
    Unread,
    /// No read has worked; this is the latest failure.
    Failed { at: Instant, reason: String },
    /// The latest good queue, and a later failure if there was one.
    Read {
        queue: Queue,
        failure: Option<(Instant, String)>,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Watch {
    reading: Reading,
    /// When the last read was started, whatever it gave.
    tried: Option<Instant>,
    viewed: Option<Instant>,
    /// The classifier's verdicts, by pull request and the commit they were reached on; only
    /// those still in the queue are kept.
    verdicts: HashMap<(PullRequestRef, CommitSha), Verdict>,
    /// The asks the user dismissed and has not restored. One past the lookback of the queue
    /// held is dropped, as it asks nothing; the one place that says whether a dismissal stands.
    dismissed: HashSet<Ask>,
}

impl Watch {
    /// A watch that has read nothing, with the asks the journal says stand dismissed.
    pub fn new(dismissed: HashSet<Ask>) -> Self {
        Self {
            dismissed,
            ..Self::default()
        }
    }

    pub const fn reading(&self) -> &Reading {
        &self.reading
    }

    /// Every request of the current queue, dismissed or not; none before a good read.
    fn requests(&self) -> &[Request] {
        match &self.reading {
            Reading::Read { queue, .. } => &queue.requests,
            Reading::Unread | Reading::Failed { .. } => &[],
        }
    }

    /// The requests of the current queue that still wait on the user: all but the dismissed.
    pub fn waiting(&self) -> impl Iterator<Item = &Request> {
        self.requests()
            .iter()
            .filter(|request| !self.dismissed.contains(&request.ask()))
    }

    /// How many requests of the current queue are dismissed.
    pub fn dismissed_count(&self) -> usize {
        self.requests().len().saturating_sub(self.waiting().count())
    }

    /// Leaves `ask` out of the queue until it is restored or a newer message asks again.
    pub fn dismiss(&mut self, ask: Ask) {
        self.dismissed.insert(ask);
    }

    /// Puts a dismissed `ask` back; its card shows again while the queue holds it.
    pub fn restore(&mut self, ask: &Ask) {
        self.dismissed.remove(ask);
    }

    /// Whether a dismissal of `ask` holds a card back: dismissed, not restored, and still what
    /// the held queue's request for its pull request asks. One superseded by a newer message,
    /// past the lookback, or of a request no longer waiting holds nothing back, so restoring it
    /// would show nothing.
    pub fn holds_back(&self, ask: &Ask) -> bool {
        self.dismissed.contains(ask) && self.requests().iter().any(|request| request.ask() == *ask)
    }

    /// The verdict on `pr` at `head`, once the classifier has reached one.
    pub fn verdict(&self, pr: &PullRequestRef, head: &CommitSha) -> Option<&Verdict> {
        self.verdicts.get(&(pr.clone(), head.clone()))
    }

    /// A waiting request the classifier has not seen at its head. Dismissed requests are not
    /// classified: a model run for a card nobody sees is wasted. Asked again before each run,
    /// so a card dismissed while others are classified is not run.
    pub fn next_unclassified(&self) -> Option<Request> {
        self.waiting()
            .find(|request| self.verdict(&request.pr, &request.facts.head).is_none())
            .cloned()
    }

    /// The waiting request for `pr`, and the login it waits on.
    pub fn request(&self, pr: &PullRequestRef) -> Option<(Request, String)> {
        let Reading::Read { queue, .. } = &self.reading else {
            return None;
        };
        self.waiting()
            .find(|request| request.pr == *pr)
            .map(|request| (request.clone(), queue.me.clone()))
    }

    /// Takes `pr` out of the queue: it was approved, or no longer waits. The next read
    /// confirms it.
    pub fn resolved(&mut self, pr: &PullRequestRef) {
        if let Reading::Read { queue, .. } = &mut self.reading {
            queue.requests.retain(|request| request.pr != *pr);
        }
    }

    pub fn classified(&mut self, request: &Request, verdict: Verdict) {
        self.verdicts
            .insert((request.pr.clone(), request.facts.head.clone()), verdict);
    }

    /// Records a page view at `now`; true when that makes a read due, so the reader is woken.
    pub fn viewed(&mut self, now: Instant) -> bool {
        self.viewed = Some(now);
        self.is_due(now)
    }

    /// A page was viewed within [`VIEWED_WITHIN`] and no read started within [`READ_EVERY`].
    pub fn is_due(&self, now: Instant) -> bool {
        let watched = self
            .viewed
            .is_some_and(|at| now.duration_since(at) <= VIEWED_WITHIN);
        let stale = self
            .tried
            .is_none_or(|at| now.duration_since(at) >= READ_EVERY);
        watched && stale
    }

    pub const fn started(&mut self, now: Instant) {
        self.tried = Some(now);
    }

    pub fn record(&mut self, outcome: Result<Queue, NoLogin>, now: Instant) {
        if let Ok(queue) = &outcome {
            let current: HashSet<(PullRequestRef, CommitSha)> = queue
                .requests
                .iter()
                .map(|request| (request.pr.clone(), request.facts.head.clone()))
                .collect();
            self.verdicts.retain(|key, _| current.contains(key));
        }
        self.reading = match (outcome, std::mem::take(&mut self.reading)) {
            (Ok(queue), _) => Reading::Read {
                queue,
                failure: None,
            },
            (Err(error), Reading::Read { queue, .. }) => Reading::Read {
                queue,
                failure: Some((now, error.to_string())),
            },
            (Err(error), Reading::Unread | Reading::Failed { .. }) => Reading::Failed {
                at: now,
                reason: error.to_string(),
            },
        };
        // By age against the queue held, not by presence in a read (a pull request one read
        // could not see is back in the next) nor against the clock (a read that ends, or
        // fails, past the lookback still holds a queue that asks). Every ask in the held queue
        // is within the lookback of its read, so its dismissal is kept.
        if let Reading::Read { queue, .. } = &self.reading {
            let read_at = queue.read_at;
            self.dismissed
                .retain(|ask| within_lookback(&ask.ts, read_at));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gh::GhError;
    use crate::testutil::at;

    fn queue(at: Instant) -> Queue {
        Queue {
            read_at: at,
            me: "ada".to_owned(),
            requests: Vec::new(),
            problems: Vec::new(),
        }
    }

    /// Nothing is read until a page is viewed, then at most every five minutes, and not an
    /// hour after the last view. Mutation: drop the view check (due before any view), or the
    /// staleness check (due right after a read).
    #[test]
    fn a_read_is_due_only_while_someone_looks_and_the_queue_is_stale() {
        let start = at("2026-10-29T10:00:00Z");
        let mut watch = Watch::default();
        assert!(!watch.is_due(start), "nobody has looked");
        assert!(watch.viewed(start));
        watch.started(start);
        assert!(!watch.is_due(at("2026-10-29T10:04:59Z")));
        assert!(watch.is_due(at("2026-10-29T10:05:00Z")));
        assert!(
            !watch.is_due(at("2026-10-29T11:00:01Z")),
            "nobody looked for an hour"
        );
    }

    fn request(head: &str) -> Request {
        Request {
            pr: PullRequestRef::new("example-org", "a", 1).unwrap(),
            message: super::super::slack::Message {
                channel: super::super::slack::ChannelId::parse("D0ABC123").unwrap(),
                ts: super::super::slack::SlackTs::parse("1.000001").unwrap(),
                author: "Ada".to_owned(),
                author_id: "U1".to_owned(),
                text: String::new(),
            },
            facts: super::super::github::PrFacts {
                life: super::super::github::PrLife::Open,
                author: "bo".to_owned(),
                title: "t".to_owned(),
                head: CommitSha::parse(head).unwrap(),
                approved: Vec::new(),
                additions: 1,
                deletions: 0,
                files: Vec::new(),
            },
        }
    }

    /// A verdict holds for its commit: a new commit is unclassified again, and the old verdict
    /// is dropped. Mutation: keep verdicts across reads (the old one is still there), or key
    /// them by pull request alone (the new commit reads as classified).
    #[test]
    fn a_new_commit_is_classified_again() {
        let mut watch = Watch::default();
        let now = at("2026-10-29T10:00:00Z");
        let first = request("aaaaaaa");
        watch.record(
            Ok(Queue {
                read_at: now,
                me: "ada".to_owned(),
                requests: vec![first.clone()],
                problems: Vec::new(),
            }),
            now,
        );
        assert_eq!(watch.next_unclassified(), Some(first.clone()));
        watch.classified(&first, Verdict::Routine);
        assert_eq!(watch.next_unclassified(), None);

        let pushed = request("bbbbbbb");
        watch.record(
            Ok(Queue {
                read_at: now,
                me: "ada".to_owned(),
                requests: vec![pushed.clone()],
                problems: Vec::new(),
            }),
            now,
        );
        assert_eq!(watch.next_unclassified(), Some(pushed));
        assert_eq!(watch.verdict(&first.pr, &first.facts.head), None);
    }

    fn read(watch: &mut Watch, requests: Vec<Request>, now: Instant) {
        watch.record(
            Ok(Queue {
                read_at: now,
                me: "ada".to_owned(),
                requests,
                problems: Vec::new(),
            }),
            now,
        );
    }

    fn asked_at(ts: &str) -> Request {
        let mut request = request("aaaaaaa");
        request.message.ts = super::super::slack::SlackTs::parse(ts).unwrap();
        request
    }

    /// A dismissed ask is left out of the cards, the classifier's work and an approval's
    /// lookup, through reads; a newer message asking for the same pull request is a new ask
    /// and shows; a restore shows the old one again at once. Mutation: key the dismissal by
    /// pull request alone (the new ask stays hidden), or filter only the view (`request` still
    /// finds it), drop the restore, or let `holds_back` ignore the queue (the superseded
    /// dismissal still holds).
    #[test]
    fn a_dismissed_ask_stays_out_until_asked_again_or_restored() {
        let now = at("2023-11-14T22:30:00Z");
        let first = asked_at("1700000000.000001");
        let mut watch = Watch::default();
        read(&mut watch, vec![first.clone()], now);
        watch.dismiss(first.ask());
        let shown = |watch: &Watch| watch.waiting().cloned().collect::<Vec<_>>();
        assert_eq!(shown(&watch), []);
        assert_eq!(watch.next_unclassified(), None);
        assert_eq!(watch.request(&first.pr), None);
        assert_eq!(watch.dismissed_count(), 1);

        read(&mut watch, vec![first.clone()], now);
        assert_eq!(shown(&watch), [], "a later read keeps it out");
        assert!(watch.holds_back(&first.ask()));

        let again = asked_at("1700000100.000001");
        read(&mut watch, vec![again.clone()], now);
        assert_eq!(shown(&watch), [again], "asked again");
        assert_eq!(watch.dismissed_count(), 0);
        assert!(
            !watch.holds_back(&first.ask()),
            "a superseded dismissal holds nothing back"
        );

        read(&mut watch, vec![first.clone()], now);
        watch.restore(&first.ask());
        assert_eq!(shown(&watch), [first]);
    }

    /// A dismissal is forgotten once its message is past the lookback of the queue held, and
    /// only then: a read that could not see the pull request keeps it, and so does a read
    /// started inside the lookback that ends, or fails, after it — that queue still holds the
    /// ask. Mutation: forget dismissals absent from a read (back after a read without it),
    /// prune against `record`'s clock (back after the late read or the failure), or never
    /// forget (still counted past the lookback).
    #[test]
    fn a_dismissal_lasts_until_its_message_is_past_the_lookback() {
        let posted = at("2023-11-14T22:13:20Z");
        let request = asked_at("1700000000.000001");
        let mut watch = Watch::new(HashSet::from([request.ask()]));
        read(&mut watch, Vec::new(), posted);
        read(&mut watch, vec![request.clone()], posted);
        assert_eq!(watch.dismissed_count(), 1, "kept through a read without it");

        let within = at("2023-11-16T22:13:20Z");
        let ended_past = at("2023-11-16T22:14:00Z");
        watch.record(
            Ok(Queue {
                read_at: within,
                me: "ada".to_owned(),
                requests: vec![request.clone()],
                problems: Vec::new(),
            }),
            ended_past,
        );
        assert_eq!(
            watch.dismissed_count(),
            1,
            "a read started exactly two days on still asks, however late it ends"
        );
        watch.record(Err(NoLogin(GhError::AuthRequired)), ended_past);
        assert_eq!(watch.dismissed_count(), 1, "kept through a failed read");

        let past = at("2023-11-16T22:13:21Z");
        read(&mut watch, vec![request.clone()], past);
        assert_eq!(watch.dismissed_count(), 0, "forgotten past the lookback");
        assert!(!watch.holds_back(&request.ask()));
    }

    /// Mutation: let a failure replace the good queue.
    #[test]
    fn a_failure_is_held_beside_the_last_good_queue() {
        let mut watch = Watch::default();
        let no_login = || Err(NoLogin(GhError::AuthRequired));
        watch.record(no_login(), at("2026-10-29T10:00:00Z"));
        assert!(matches!(watch.reading(), Reading::Failed { .. }));
        watch.record(
            Ok(queue(at("2026-10-29T10:05:00Z"))),
            at("2026-10-29T10:05:00Z"),
        );
        watch.record(no_login(), at("2026-10-29T10:10:00Z"));
        assert!(matches!(
            watch.reading(),
            Reading::Read { queue, failure: Some(_) } if queue.read_at == at("2026-10-29T10:05:00Z")
        ));
    }
}
