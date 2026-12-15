//! The review journal: what the user did from a review card — approved it, and whether the 👍
//! landed, or dismissed it, and whether that was undone.
//!
//! An append-only file of JSON lines in the state directory, written before the outcome is
//! shown, so a crash after `gh` approved leaves the approval on record. Each line is one
//! [`Entry`]; a line that does not parse is skipped and counted, never dropped silently.
//! The dismissals it holds are what a restarted `conn serve` keeps out of the inbox.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::slack::{ChannelId, SlackTs};
use super::{Ask, within_lookback};
use crate::gh::PullRequestRef;
use crate::types::Instant;
use crate::util::fs::{FILE_MODE, ensure_private_dir, open_regular};

pub const FILE: &str = "reviews-journal.jsonl";

/// The most entries held in memory and shown; the file keeps every one.
const SHOWN_MAX: usize = 500;

/// One thing the user did from a review card, or that happened to an approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Entry {
    Approved {
        at: Instant,
        /// `owner/repo#n`.
        pr: String,
        head: String,
        title: String,
        author: String,
        requester: String,
        channel: String,
        ts: String,
        /// `routine`, `look`, `unclassified` or `pending`: what the card said when approved.
        verdict: String,
        flags: Vec<String>,
    },
    Reacted {
        at: Instant,
        pr: String,
        head: String,
    },
    ReactionFailed {
        at: Instant,
        pr: String,
        head: String,
        reason: String,
    },
    /// The card of the ask in `channel` at `ts` was dismissed: it is decided elsewhere.
    Dismissed {
        at: Instant,
        /// `owner/repo#n`.
        pr: String,
        title: String,
        author: String,
        requester: String,
        channel: String,
        ts: String,
    },
    /// A dismissal of the same ask was undone.
    Restored {
        at: Instant,
        pr: String,
        channel: String,
        ts: String,
    },
}

impl Entry {
    /// The ask a dismissal or its undoing names, parsed from the text the journal wrote;
    /// `None` for an approval's entries and for text that names no ask.
    pub fn ask(&self) -> Option<Ask> {
        match self {
            Self::Dismissed {
                pr, channel, ts, ..
            }
            | Self::Restored {
                pr, channel, ts, ..
            } => Some(Ask {
                pr: pr.parse::<PullRequestRef>().ok()?,
                channel: ChannelId::parse(channel).ok()?,
                ts: SlackTs::parse(ts).ok()?,
            }),
            Self::Approved { .. } | Self::Reacted { .. } | Self::ReactionFailed { .. } => None,
        }
    }
}

/// Applies `entry` to the asks standing dismissed. A dismissal or undoing whose ask does not
/// parse changes nothing, with a warning.
fn fold_dismissal(asks: &mut HashSet<Ask>, entry: &Entry) {
    let dismisses = match entry {
        Entry::Dismissed { .. } => true,
        Entry::Restored { .. } => false,
        Entry::Approved { .. } | Entry::Reacted { .. } | Entry::ReactionFailed { .. } => return,
    };
    let Some(ask) = entry.ask() else {
        tracing::warn!(?entry, "a review journal entry names no ask; skipped");
        return;
    };
    if dismisses {
        asks.insert(ask);
    } else {
        asks.remove(&ask);
    }
}

/// What loading the journal gave.
#[derive(Debug)]
pub struct Loaded {
    pub journal: Journal,
    /// The asks standing dismissed at `now`, folded over every line of the file, not only
    /// the entries held for display: each dismissal not undone after it, and still within the
    /// lookback.
    pub dismissed: HashSet<Ask>,
    /// Why the file could not be read; the journal then starts empty.
    pub problem: Option<String>,
}

#[derive(Debug, thiserror::Error)]
#[error("cannot write the review journal {}: {source}", path.display())]
pub struct JournalError {
    pub path: PathBuf,
    pub source: std::io::Error,
}

/// The journal's file and its newest entries, oldest first.
#[derive(Debug, Clone)]
pub struct Journal {
    path: PathBuf,
    entries: Vec<Entry>,
    /// Lines of the file that did not parse.
    pub unreadable: usize,
}

impl Journal {
    /// The journal in `state_dir`, and the asks it leaves dismissed at `now`; a missing file
    /// is an empty journal, an unreadable one is empty with the reason.
    pub fn load(state_dir: &Path, now: Instant) -> Loaded {
        let path = state_dir.join(FILE);
        let mut journal = Self {
            path,
            entries: Vec::new(),
            unreadable: 0,
        };
        let mut dismissed = HashSet::new();
        let file = match std::fs::File::open(&journal.path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Loaded {
                    journal,
                    dismissed,
                    problem: None,
                };
            }
            Err(error) => {
                let reason = format!("cannot read {}: {error}", journal.path.display());
                return Loaded {
                    journal,
                    dismissed,
                    problem: Some(reason),
                };
            }
        };
        for line in BufReader::new(file).lines() {
            match line.map(|line| serde_json::from_str::<Entry>(&line)) {
                Ok(Ok(entry)) => {
                    fold_dismissal(&mut dismissed, &entry);
                    journal.push(entry);
                }
                Ok(Err(_)) | Err(_) => journal.unreadable = journal.unreadable.saturating_add(1),
            }
        }
        if journal.unreadable > 0 {
            tracing::warn!(lines = journal.unreadable, path = %journal.path.display(), "review journal lines that do not parse are skipped");
        }
        dismissed.retain(|ask| within_lookback(&ask.ts, now));
        Loaded {
            journal,
            dismissed,
            problem: None,
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Writes `entry` as one line, then holds it.
    pub fn append(&mut self, entry: Entry) -> Result<(), JournalError> {
        let error = |source| JournalError {
            path: self.path.clone(),
            source,
        };
        let mut line = serde_json::to_vec(&entry).map_err(|e| error(e.into()))?;
        line.push(b'\n');
        if let Some(dir) = self.path.parent() {
            ensure_private_dir(dir).map_err(error)?;
        }
        let mut file = open_regular(
            OpenOptions::new().append(true).create(true).mode(FILE_MODE),
            &self.path,
        )
        .map_err(|e| error(std::io::Error::other(e.to_string())))?;
        // One write on an `O_APPEND` descriptor: a line is never torn.
        file.write_all(&line).map_err(error)?;
        self.push(entry);
        Ok(())
    }

    fn push(&mut self, entry: Entry) {
        self.entries.push(entry);
        let excess = self.entries.len().saturating_sub(SHOWN_MAX);
        if excess > 0 {
            self.entries.drain(..excess);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Scratch, at};

    fn reacted(pr: &str) -> Entry {
        Entry::Reacted {
            at: at("2026-10-29T10:00:00Z"),
            pr: pr.to_owned(),
            head: "aaaaaaa".to_owned(),
        }
    }

    /// What is appended is what a later load reads, and a line that does not parse is
    /// counted, not fatal. Mutation: write without the newline (two entries read as one bad
    /// line), or stop at the first bad line.
    #[test]
    fn appended_entries_load_back_and_bad_lines_are_counted() {
        let dir = Scratch::new("roundtrip");
        let Loaded {
            mut journal,
            problem,
            ..
        } = Journal::load(&dir, at("2026-10-29T10:00:00Z"));
        assert_eq!(problem, None);
        journal.append(reacted("o/a#1")).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join(FILE))
            .unwrap()
            .write_all(b"not json\n")
            .unwrap();
        journal.append(reacted("o/b#2")).unwrap();
        let loaded = Journal::load(&dir, at("2026-10-29T10:00:00Z"));
        assert_eq!(loaded.problem, None);
        assert_eq!(
            loaded.journal.entries(),
            [reacted("o/a#1"), reacted("o/b#2")]
        );
        assert_eq!(loaded.journal.unreadable, 1);
    }

    fn dismissal(pr: &str, ts: &str) -> Entry {
        Entry::Dismissed {
            at: at("2026-10-29T10:00:00Z"),
            pr: pr.to_owned(),
            title: "t".to_owned(),
            author: "bo".to_owned(),
            requester: "Ada".to_owned(),
            channel: "C0123ABCD".to_owned(),
            ts: ts.to_owned(),
        }
    }

    fn restore(pr: &str, ts: &str) -> Entry {
        Entry::Restored {
            at: at("2026-10-29T10:01:00Z"),
            pr: pr.to_owned(),
            channel: "C0123ABCD".to_owned(),
            ts: ts.to_owned(),
        }
    }

    /// The asks a restarted server keeps out: each dismissal not undone after it, folded over
    /// every line of the file — more lines after it than are held for display included —
    /// and only those still within the lookback; a dismissal after its undoing stands again,
    /// and one naming no ask is skipped. Mutation: fold the held entries only (`o/a#1` at
    /// `.000002` is lost behind the filler), ignore restores (`o/b#2` stays), apply a restore
    /// to every dismissal of the pull request (`o/a#1` at `.000002` goes), apply restores
    /// before dismissals (`o/c#3` goes), or drop the lookback (`o/d#4` stays).
    #[test]
    fn dismissals_fold_over_the_whole_file_into_the_asks_still_dismissed() {
        let dir = Scratch::new("dismissals");
        let mut journal = Journal::load(&dir, at("2023-11-14T22:20:00Z")).journal;
        for entry in [
            dismissal("o/d#4", "1699000000.000001"),
            dismissal("o/a#1", "1700000000.000001"),
            dismissal("o/a#1", "1700000000.000002"),
            restore("o/a#1", "1700000000.000001"),
            dismissal("o/b#2", "1700000000.000003"),
            restore("o/b#2", "1700000000.000003"),
            restore("o/c#3", "1700000000.000004"),
            dismissal("o/c#3", "1700000000.000004"),
            dismissal("not a pr", "1700000000.000005"),
        ] {
            journal.append(entry).unwrap();
        }
        for _ in 0..=SHOWN_MAX {
            journal.append(reacted("o/z#9")).unwrap();
        }
        let loaded = Journal::load(&dir, at("2023-11-14T22:20:00Z"));
        let mut got: Vec<String> = loaded
            .dismissed
            .into_iter()
            .map(|ask| format!("{} {}", ask.pr, ask.ts))
            .collect();
        got.sort();
        assert_eq!(got, ["o/a#1 1700000000.000002", "o/c#3 1700000000.000004"]);
    }

    #[test]
    fn the_json_names_the_event() {
        let line = serde_json::to_string(&reacted("o/a#1")).unwrap();
        assert!(line.starts_with(r#"{"event":"reacted","#), "{line}");
    }
}
