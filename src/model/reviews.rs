//! Review requests as the inbox shows them: one card per pull request waiting on the user.
//!
//! "Not configured", "never read", "could not read" and "read and these wait" are four
//! values of [`ReviewsView`]; a failed read never replaces a good list, it is shown beside it.

use super::SourceState;
use crate::gh::PullRequestRef;
use crate::reviews::classify::{FlaggedBy, Verdict};
use crate::reviews::github::CommitSha;
use crate::reviews::journal::Entry as JournalEntry;
use crate::reviews::watch::{Reading, Watch};
use crate::reviews::{Ask, Request};
use crate::types::{Instant, Link, LinkTargets, SafeUrl};
use crate::util::redact::Redacted;

/// What the model knows of the review requests.
#[derive(Debug, Clone)]
pub enum ReviewsView {
    /// The config listens to no channel.
    Off,
    NeverRead,
    /// No read has worked; this is why.
    Failed {
        at: Instant,
        reason: Redacted<String>,
    },
    /// The cards, newest request first. `dismissed` counts the requests the user left out;
    /// `problems` are channels and pull requests that one read could not see; `failure` is a
    /// later read that did not work at all.
    Listed {
        read_at: Instant,
        cards: Vec<ReviewCard>,
        dismissed: usize,
        problems: Vec<Redacted<String>>,
        failure: Option<(Instant, Redacted<String>)>,
    },
}

/// One pull request waiting on the user, with the message that asked.
#[derive(Debug, Clone)]
pub struct ReviewCard {
    /// The pull request and the message that asked; what Dismiss posts back.
    pub ask: Ask,
    /// Absent when the pull request's parts do not form a link.
    pub pr_url: Option<SafeUrl>,
    pub title: Redacted<String>,
    pub author: Redacted<String>,
    pub head: CommitSha,
    pub additions: u64,
    pub deletions: u64,
    pub files: usize,
    pub requester: Redacted<String>,
    /// The request as written, links bare.
    pub request: Redacted<String>,
    pub requested_at: Option<Instant>,
    /// The message in Slack; absent when it does not form a link.
    pub message_url: Option<SafeUrl>,
    pub verdict: CardVerdict,
}

/// What the classifier said about the card's commit, as the card shows it.
#[derive(Debug, Clone)]
pub enum CardVerdict {
    /// Not classified yet: the classifier runs after each read.
    Pending,
    Routine,
    Look(Vec<CardFlag>),
    Unclassified(Redacted<String>),
}

/// One reason to look, with who raised it.
#[derive(Debug, Clone)]
pub struct CardFlag {
    pub by: FlaggedBy,
    pub file: Option<Redacted<String>>,
    pub why: Redacted<String>,
}

impl ReviewsView {
    /// `watch` is `None` where the config listens to no channel.
    pub fn of(watch: Option<&Watch>, targets: &LinkTargets) -> Self {
        let Some(watch) = watch else {
            return Self::Off;
        };
        match watch.reading() {
            Reading::Unread => Self::NeverRead,
            Reading::Failed { at, reason } => Self::Failed {
                at: *at,
                reason: Redacted::of(reason),
            },
            Reading::Read { queue, failure } => Self::Listed {
                read_at: queue.read_at,
                cards: watch
                    .waiting()
                    .map(|request| {
                        let verdict = watch.verdict(&request.pr, &request.facts.head);
                        card(request, verdict, targets)
                    })
                    .collect(),
                dismissed: watch.dismissed_count(),
                problems: queue
                    .problems
                    .iter()
                    .map(|problem| Redacted::of(&problem.to_string()))
                    .collect(),
                failure: failure
                    .as_ref()
                    .map(|(at, reason)| (*at, Redacted::of(reason))),
            },
        }
    }

    /// The cards there are; none unless listed.
    pub fn cards(&self) -> &[ReviewCard] {
        match self {
            Self::Listed { cards, .. } => cards,
            Self::Off | Self::NeverRead | Self::Failed { .. } => &[],
        }
    }
}

fn card_verdict(verdict: Option<&Verdict>) -> CardVerdict {
    match verdict {
        None => CardVerdict::Pending,
        Some(Verdict::Routine) => CardVerdict::Routine,
        Some(Verdict::Look(flags)) => CardVerdict::Look(
            flags
                .iter()
                .map(|flag| CardFlag {
                    by: flag.by,
                    file: flag.file.as_deref().map(Redacted::of),
                    why: Redacted::of(&flag.why),
                })
                .collect(),
        ),
        Some(Verdict::Unclassified { reason }) => CardVerdict::Unclassified(Redacted::of(reason)),
    }
}

fn card(request: &Request, verdict: Option<&Verdict>, targets: &LinkTargets) -> ReviewCard {
    let facts = &request.facts;
    ReviewCard {
        ask: request.ask(),
        pr_url: pr_link(&request.pr).url(targets).ok(),
        title: Redacted::of(&facts.title),
        author: Redacted::of(&facts.author),
        head: facts.head.clone(),
        additions: facts.additions,
        deletions: facts.deletions,
        files: facts.files.len(),
        requester: Redacted::of(&request.message.author),
        request: Redacted::of(&request.message.text),
        requested_at: request.message.ts.posted_at(),
        message_url: message_url(
            request.message.channel.as_str(),
            request.message.ts.as_str(),
            targets,
        ),
        verdict: card_verdict(verdict),
    }
}

/// One thing done from a review card, as the review log shows it.
#[derive(Debug, Clone)]
pub struct ReviewLogRow {
    pub at: Instant,
    /// `owner/repo#n`, as recorded; also what a retry posts back.
    pub pr: String,
    pub pr_url: Option<SafeUrl>,
    pub title: Redacted<String>,
    pub author: Redacted<String>,
    pub requester: Redacted<String>,
    pub message_url: Option<SafeUrl>,
    pub outcome: ReviewOutcome,
}

/// What was done from the card, and where that stands.
#[derive(Debug, Clone)]
pub enum ReviewOutcome {
    Approved {
        head: String,
        verdict: Redacted<String>,
        flags: Vec<Redacted<String>>,
        reaction: Reaction,
    },
    Dismissed(Dismissal),
}

/// Where a dismissal stands.
#[derive(Debug, Clone)]
pub enum Dismissal {
    /// The card is out of the inbox; Restore posts this ask.
    Standing(Ask),
    Restored(Instant),
    /// Holds no card back any more: asked again since, past the lookback, or no longer
    /// waiting.
    Lapsed,
    /// The journal's line names no ask, so where it stands cannot be told.
    Unreadable,
}

/// Where the 👍 of an approval stands.
#[derive(Debug, Clone)]
pub enum Reaction {
    /// Asked for; no outcome recorded yet.
    Pending,
    Added {
        at: Instant,
    },
    Failed {
        at: Instant,
        reason: Redacted<String>,
    },
}

/// The journal as rows, newest first: each approval with the latest outcome of its 👍, each
/// dismissal with where it stands. `holds_back` says whether a dismissal still holds a card
/// back; it is the watch's to say, so the log and the inbox never disagree.
pub fn review_log(
    entries: &[JournalEntry],
    holds_back: impl Fn(&Ask) -> bool,
    targets: &LinkTargets,
) -> Vec<ReviewLogRow> {
    let mut rows: Vec<ReviewLogRow> = Vec::new();
    for entry in entries {
        match entry {
            JournalEntry::Approved {
                at,
                pr,
                head,
                title,
                author,
                requester,
                channel,
                ts,
                verdict,
                flags,
            } => rows.push(ReviewLogRow {
                at: *at,
                pr_url: pr_url(pr, targets),
                pr: pr.clone(),
                title: Redacted::of(title),
                author: Redacted::of(author),
                requester: Redacted::of(requester),
                message_url: message_url(channel, ts, targets),
                outcome: ReviewOutcome::Approved {
                    head: head.clone(),
                    verdict: Redacted::of(verdict),
                    flags: flags.iter().map(|flag| Redacted::of(flag)).collect(),
                    reaction: Reaction::Pending,
                },
            }),
            JournalEntry::Reacted { at, pr, head } => {
                if let Some(reaction) = latest_reaction(&mut rows, pr, head) {
                    *reaction = Reaction::Added { at: *at };
                }
            }
            JournalEntry::ReactionFailed {
                at,
                pr,
                head,
                reason,
            } => {
                if let Some(reaction) = latest_reaction(&mut rows, pr, head) {
                    *reaction = Reaction::Failed {
                        at: *at,
                        reason: Redacted::of(reason),
                    };
                }
            }
            JournalEntry::Dismissed {
                at,
                pr,
                title,
                author,
                requester,
                channel,
                ts,
            } => rows.push(ReviewLogRow {
                at: *at,
                pr_url: pr_url(pr, targets),
                pr: pr.clone(),
                title: Redacted::of(title),
                author: Redacted::of(author),
                requester: Redacted::of(requester),
                message_url: message_url(channel, ts, targets),
                outcome: ReviewOutcome::Dismissed(
                    entry
                        .ask()
                        .map_or(Dismissal::Unreadable, Dismissal::Standing),
                ),
            }),
            JournalEntry::Restored { at, .. } => {
                let Some(restored) = entry.ask() else {
                    continue;
                };
                for row in &mut rows {
                    if let ReviewOutcome::Dismissed(dismissal) = &mut row.outcome
                        && matches!(dismissal, Dismissal::Standing(ask) if *ask == restored)
                    {
                        *dismissal = Dismissal::Restored(*at);
                    }
                }
            }
        }
    }
    for row in &mut rows {
        if let ReviewOutcome::Dismissed(dismissal) = &mut row.outcome
            && matches!(dismissal, Dismissal::Standing(ask) if !holds_back(ask))
        {
            *dismissal = Dismissal::Lapsed;
        }
    }
    rows.reverse();
    rows
}

/// The 👍 of the latest approval of `pr` at `head`.
fn latest_reaction<'r>(
    rows: &'r mut [ReviewLogRow],
    pr: &str,
    head: &str,
) -> Option<&'r mut Reaction> {
    rows.iter_mut()
        .rev()
        .find_map(|row| match &mut row.outcome {
            ReviewOutcome::Approved {
                head: approved,
                reaction,
                ..
            } if row.pr == pr && approved == head => Some(reaction),
            ReviewOutcome::Approved { .. } | ReviewOutcome::Dismissed(_) => None,
        })
}

/// The link of an `owner/repo#n` the journal recorded.
fn pr_url(pr: &str, targets: &LinkTargets) -> Option<SafeUrl> {
    pr_link(&pr.parse().ok()?).url(targets).ok()
}

fn pr_link(pr: &PullRequestRef) -> Link {
    Link::PullRequest {
        owner: pr.owner().to_owned(),
        repo: pr.repo().to_owned(),
        number: pr.number().get(),
    }
}

/// The link of the Slack message at `ts` in `channel`.
fn message_url(channel: &str, ts: &str, targets: &LinkTargets) -> Option<SafeUrl> {
    Link::SlackThread {
        channel: channel.to_owned(),
        ts: ts.to_owned(),
    }
    .url(targets)
    .ok()
}

/// What reading the review queue last did, as the health page states it; `None` where no
/// channel is configured.
pub fn source_state(reading: Option<&Reading>) -> Option<SourceState> {
    reading.map(|reading| match reading {
        Reading::Unread => SourceState::NeverRead,
        Reading::Failed { at, reason }
        | Reading::Read {
            failure: Some((at, reason)),
            ..
        } => SourceState::Failed {
            at: *at,
            reason: reason.clone(),
        },
        Reading::Read {
            queue,
            failure: None,
        } if !queue.problems.is_empty() => SourceState::Failed {
            at: queue.read_at,
            reason: queue
                .problems
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; "),
        },
        Reading::Read {
            queue,
            failure: None,
        } => SourceState::Ok { at: queue.read_at },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{at, link_targets};

    fn approved(pr: &str, head: &str, at_text: &str) -> JournalEntry {
        JournalEntry::Approved {
            at: at(at_text),
            pr: pr.to_owned(),
            head: head.to_owned(),
            title: "t".to_owned(),
            author: "bo".to_owned(),
            requester: "Ada".to_owned(),
            channel: "C0123ABCD".to_owned(),
            ts: "1700000000.000100".to_owned(),
            verdict: "routine".to_owned(),
            flags: Vec::new(),
        }
    }

    /// Rows are newest first, each with the latest outcome of its own 👍: a retry that worked
    /// after a failure reads as added, and an outcome for another commit touches nothing.
    /// Mutation: attach outcomes to the first row instead of the matching one, or keep the
    /// first outcome instead of the latest.
    #[test]
    fn the_journal_folds_into_rows_with_the_latest_reaction() {
        let entries = vec![
            approved("o/a#1", "aaaaaaa", "2026-10-29T10:00:00Z"),
            approved("o/b#2", "bbbbbbb", "2026-10-29T10:05:00Z"),
            JournalEntry::ReactionFailed {
                at: at("2026-10-29T10:00:05Z"),
                pr: "o/a#1".to_owned(),
                head: "aaaaaaa".to_owned(),
                reason: "connector signed out".to_owned(),
            },
            JournalEntry::Reacted {
                at: at("2026-10-29T10:06:00Z"),
                pr: "o/a#1".to_owned(),
                head: "aaaaaaa".to_owned(),
            },
            JournalEntry::ReactionFailed {
                at: at("2026-10-29T10:07:00Z"),
                pr: "o/b#2".to_owned(),
                head: "ccccccc".to_owned(),
                reason: "for another commit".to_owned(),
            },
        ];
        let rows = review_log(&entries, |_| true, &link_targets());
        assert_eq!(shown(&rows), [("o/b#2", "pending"), ("o/a#1", "added")]);
        assert_eq!(
            rows.first()
                .and_then(|row| row.pr_url.as_ref())
                .map(SafeUrl::as_str),
            Some("https://github.com/o/b/pull/2")
        );
    }

    /// Each row's pull request and what became of it, in a word.
    fn shown(rows: &[ReviewLogRow]) -> Vec<(&str, &str)> {
        rows.iter()
            .map(|row| {
                let outcome = match &row.outcome {
                    ReviewOutcome::Approved { reaction, .. } => match reaction {
                        Reaction::Pending => "pending",
                        Reaction::Added { .. } => "added",
                        Reaction::Failed { .. } => "failed",
                    },
                    ReviewOutcome::Dismissed(Dismissal::Standing(_)) => "dismissed",
                    ReviewOutcome::Dismissed(Dismissal::Restored(_)) => "restored",
                    ReviewOutcome::Dismissed(Dismissal::Lapsed) => "lapsed",
                    ReviewOutcome::Dismissed(Dismissal::Unreadable) => "unreadable",
                };
                (row.pr.as_str(), outcome)
            })
            .collect()
    }

    fn dismissed(pr: &str, ts: &str, at_text: &str) -> JournalEntry {
        JournalEntry::Dismissed {
            at: at(at_text),
            pr: pr.to_owned(),
            title: "t".to_owned(),
            author: "bo".to_owned(),
            requester: "Ada".to_owned(),
            channel: "C0123ABCD".to_owned(),
            ts: ts.to_owned(),
        }
    }

    fn restored(pr: &str, ts: &str, at_text: &str) -> JournalEntry {
        JournalEntry::Restored {
            at: at(at_text),
            pr: pr.to_owned(),
            channel: "C0123ABCD".to_owned(),
            ts: ts.to_owned(),
        }
    }

    /// A dismissal is its own row, restored only by an undoing of the same ask — every row of
    /// it, so no Restore is left on a duplicate — while one of another message of the same
    /// pull request leaves it standing; a dismissal that holds no card back has lapsed, and
    /// one whose line names no ask is unreadable; a 👍 outcome never lands on a dismissal.
    /// Mutation: match a restore by pull request alone (`o/a#1` reads restored), restore only
    /// the latest row (the older `o/c#3` stays dismissed), ignore `holds_back` (`o/d#4` reads
    /// dismissed), or let a reaction land on any row of the pull request (the approval stays
    /// pending).
    #[test]
    fn a_dismissal_is_a_row_that_stands_until_restored_or_lapsed() {
        let entries = vec![
            approved("o/a#1", "aaaaaaa", "2026-10-29T10:00:00Z"),
            dismissed("o/a#1", "1700000000.000200", "2026-10-29T10:01:00Z"),
            dismissed("o/c#3", "1700000000.000300", "2026-10-29T10:02:00Z"),
            dismissed("o/c#3", "1700000000.000300", "2026-10-29T10:02:01Z"),
            dismissed("o/d#4", "1690000000.000400", "2026-10-29T10:02:02Z"),
            dismissed("nope", "1700000000.000500", "2026-10-29T10:02:03Z"),
            restored("o/a#1", "1700000000.000999", "2026-10-29T10:03:00Z"),
            restored("o/c#3", "1700000000.000300", "2026-10-29T10:04:00Z"),
            JournalEntry::Reacted {
                at: at("2026-10-29T10:05:00Z"),
                pr: "o/a#1".to_owned(),
                head: "aaaaaaa".to_owned(),
            },
        ];
        let holds_back = |ask: &Ask| ask.pr.to_string() != "o/d#4";
        let rows = review_log(&entries, holds_back, &link_targets());
        assert_eq!(
            shown(&rows),
            [
                ("nope", "unreadable"),
                ("o/d#4", "lapsed"),
                ("o/c#3", "restored"),
                ("o/c#3", "restored"),
                ("o/a#1", "dismissed"),
                ("o/a#1", "added")
            ]
        );
    }
}
