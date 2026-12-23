//! The human's questions to their sessions and the answers they got, kept apart from the rest
//! of a session's output so they can be found after the terminal has scrolled past them.
//!
//! Nobody asks a session to keep them. When a turn ends, [`capture`] pairs what the human typed
//! with the reply that ended the turn (an [`Exchange`](capture::Exchange)), and a small model
//! run judges whether that pair is a question and its answer. The session's page lists the ones
//! that are; they place no card and notify no one.
//!
//! `answers.jsonl` in the state directory holds one [`Entry`] per line, appended by the running
//! server alone. An exchange judged to hold no question is written down too, so that no
//! restart judges it again. Each append is one write under an exclusive `flock`, and a reader
//! needs no lock (see [`crate::util::jsonl`]).

pub mod capture;

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::ledger::Note;
use crate::types::{Instant, SessionId};
use crate::util::jsonl::{self, BadLine};

/// The answers file, inside the state directory.
pub const FILE_NAME: &str = "answers.jsonl";

/// The largest answers file read. An answer is a few kilobytes and a busy day keeps a few
/// dozen, so this is years; a file past it is not this tool's.
const BYTES_MAX: u64 = 64 * 1024 * 1024;

/// One line of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Wire", into = "Wire")]
pub enum Entry {
    /// A question of the human's and the session's answer.
    Answer(Answer),
    /// The exchange whose last prompt was typed at `asked` holds no question worth keeping.
    NoQuestion { session: SessionId, asked: Instant },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub session: SessionId,
    pub at: Instant,
    /// The question in a few words: a title.
    pub question: Note,
    pub answer: AnswerText,
    pub source: AnswerSource,
}

/// How an answer came into the file, which decides where the human's own words are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerSource {
    /// Taken from the transcript: what the human typed, the last of it at `asked`.
    Captured { asked: Instant, prompt: String },
    /// Pinned by the session itself, at a moment within the turn. No session writes these; the
    /// files that hold them keep them, and the prompt is looked up in the transcript.
    Pinned,
}

/// A line as stored. `asked` tells a judged exchange from a pinned answer, which has none; a
/// judged exchange without a question has no `at`, `prompt` or `answer` either.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Wire {
    session: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asked: Option<Instant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    at: Option<Instant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    question: Option<Note>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answer: Option<AnswerText>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("neither an answer nor an exchange without a question")]
struct NoSuchEntry;

impl TryFrom<Wire> for Entry {
    type Error = NoSuchEntry;

    fn try_from(wire: Wire) -> Result<Self, NoSuchEntry> {
        let Wire {
            session,
            asked,
            at,
            question,
            prompt,
            answer,
        } = wire;
        let source = match (asked, prompt) {
            (Some(asked), Some(prompt)) => AnswerSource::Captured { asked, prompt },
            (None, None) => AnswerSource::Pinned,
            (Some(asked), None) => {
                return match (at, question, answer) {
                    (None, None, None) => Ok(Self::NoQuestion { session, asked }),
                    _ => Err(NoSuchEntry),
                };
            }
            (None, Some(_)) => return Err(NoSuchEntry),
        };
        match (at, question, answer) {
            (Some(at), Some(question), Some(answer)) => Ok(Self::Answer(Answer {
                session,
                at,
                question,
                answer,
                source,
            })),
            _ => Err(NoSuchEntry),
        }
    }
}

impl From<Entry> for Wire {
    fn from(entry: Entry) -> Self {
        match entry {
            Entry::NoQuestion { session, asked } => Self {
                session,
                asked: Some(asked),
                at: None,
                question: None,
                prompt: None,
                answer: None,
            },
            Entry::Answer(answer) => {
                let (asked, prompt) = match answer.source {
                    AnswerSource::Captured { asked, prompt } => (Some(asked), Some(prompt)),
                    AnswerSource::Pinned => (None, None),
                };
                Self {
                    session: answer.session,
                    asked,
                    at: Some(answer.at),
                    question: Some(answer.question),
                    prompt,
                    answer: Some(answer.answer),
                }
            }
        }
    }
}

impl Entry {
    const fn session(&self) -> &SessionId {
        match self {
            Self::Answer(answer) => &answer.session,
            Self::NoQuestion { session, .. } => session,
        }
    }

    /// A moment inside the turn the entry is about, which tells which exchange it covers: when
    /// the last prompt was typed, or when the session pinned the answer.
    const fn moment(&self) -> Instant {
        match self {
            Self::NoQuestion { asked, .. }
            | Self::Answer(Answer {
                source: AnswerSource::Captured { asked, .. },
                ..
            }) => *asked,
            Self::Answer(Answer {
                source: AnswerSource::Pinned,
                at,
                ..
            }) => *at,
        }
    }
}

/// An answer's text, markdown as the session wrote it.
///
/// Witnesses non-blank text of at most [`AnswerText::CHARS_MAX`] characters, trimmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AnswerText(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AnswerTextError {
    #[error("the answer is empty")]
    Blank,
    #[error(
        "the answer is {chars} characters; at most {} fit",
        AnswerText::CHARS_MAX
    )]
    TooLong { chars: usize },
}

impl AnswerText {
    /// A long explanation, not a document: a page of text.
    pub const CHARS_MAX: usize = 20_000;

    pub fn parse(text: &str) -> Result<Self, AnswerTextError> {
        let text = text.trim();
        let chars = text.chars().count();
        if chars == 0 {
            Err(AnswerTextError::Blank)
        } else if chars > Self::CHARS_MAX {
            Err(AnswerTextError::TooLong { chars })
        } else {
            Ok(Self(text.to_owned()))
        }
    }

    /// The start of `text`, as much as fits; `None` when it is blank.
    pub fn starting(text: &str) -> Option<Self> {
        let fitting: String = text.trim().chars().take(Self::CHARS_MAX).collect();
        Self::parse(&fitting).ok()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AnswerText {
    type Error = AnswerTextError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl From<AnswerText> for String {
    fn from(text: AnswerText) -> Self {
        text.0
    }
}

#[derive(Debug, thiserror::Error)]
#[error("the answers: {0}")]
pub struct AnswersError(#[from] jsonl::FileError);

/// The answers file as read: its entries in file order, and every line that held none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loaded {
    pub entries: Vec<Entry>,
    pub bad_lines: Vec<BadLine>,
}

impl jsonl::Store for Loaded {
    fn bad_lines(&self) -> &[BadLine] {
        &self.bad_lines
    }
}

impl Loaded {
    /// `session`'s answers, in file order.
    pub fn of<'a>(&'a self, session: &'a SessionId) -> impl Iterator<Item = &'a Answer> + 'a {
        self.entries.iter().filter_map(move |entry| match entry {
            Entry::Answer(answer) if answer.session == *session => Some(answer),
            Entry::Answer(_) | Entry::NoQuestion { .. } => None,
        })
    }

    /// Whether an entry covers the turn of `session` that ran after `after` (from the start of
    /// the transcript, with none) up to `until`: it was judged, or the session pinned an
    /// answer during it.
    pub fn covers(&self, session: &SessionId, after: Option<Instant>, until: Instant) -> bool {
        self.entries.iter().any(|entry| {
            let moment = entry.moment();
            entry.session() == session
                && moment <= until
                && after.is_none_or(|after| moment > after)
        })
    }
}

/// Reads the answers at `path`. A missing file holds none: nothing was judged yet.
pub fn read(path: &Path) -> Result<Loaded, AnswersError> {
    let (entries, bad_lines) = jsonl::read_file(path, BYTES_MAX)?;
    Ok(Loaded { entries, bad_lines })
}

/// Appends `entry` to the file at `path`, creating it and its directory, private, when
/// missing.
pub fn append(path: &Path, entry: &Entry) -> Result<(), AnswersError> {
    Ok(jsonl::append(path, entry)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Scratch;

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";

    fn id(text: &str) -> SessionId {
        SessionId::parse(text).unwrap()
    }

    fn at(text: &str) -> Instant {
        text.parse().unwrap()
    }

    fn captured(session: &str, asked: &str, ended: &str) -> Entry {
        Entry::Answer(Answer {
            session: id(session),
            at: at(ended),
            question: Note::parse("Why two locks").unwrap(),
            answer: AnswerText::parse("Because **two** writers.").unwrap(),
            source: AnswerSource::Captured {
                asked: at(asked),
                prompt: "why two locks?".to_owned(),
            },
        })
    }

    /// Each kind of line reads back as it was written, by session; a missing file holds none;
    /// a torn line is named and the rest still read. The bytes are written out: they outlive
    /// this build.
    /// Mutation: append without the newline, filter `of` by the wrong session, or rename a
    /// key of `Wire` (red).
    #[test]
    fn entries_are_stored_as_lines_and_read_back_by_session() {
        let scratch = Scratch::new("answers");
        let path = scratch.join("state").join(FILE_NAME);
        assert_eq!(read(&path).unwrap(), Loaded::default());
        let answer = captured(A, "2026-12-03T10:00:00Z", "2026-12-03T10:01:00Z");
        let nothing = Entry::NoQuestion {
            session: id(A),
            asked: at("2026-12-03T10:05:00Z"),
        };
        let elsewhere = captured(B, "2026-12-03T10:06:00Z", "2026-12-03T10:07:00Z");
        for entry in [&answer, &nothing, &elsewhere] {
            append(&path, entry).unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[..2],
            [
                format!(
                    r#"{{"session":"{A}","asked":"2026-12-03T10:00:00Z","at":"2026-12-03T10:01:00Z","question":"Why two locks","prompt":"why two locks?","answer":"Because **two** writers."}}"#
                ),
                format!(r#"{{"session":"{A}","asked":"2026-12-03T10:05:00Z"}}"#),
            ]
        );
        std::fs::write(&path, format!("{text}{{\"session\":")).unwrap();
        let loaded = read(&path).unwrap();
        assert_eq!(loaded.entries, [answer, nothing, elsewhere]);
        assert_eq!(loaded.bad_lines.len(), 1);
        assert_eq!(loaded.of(&id(A)).count(), 1);
    }

    /// A line a session pinned (no `asked`, no `prompt`) still reads; a line that is part of
    /// one kind and part of another is refused, never read as the nearest kind.
    /// Mutation: refuse a line without `asked`; read a judged line with a stray answer as
    /// `NoQuestion` (red).
    #[test]
    fn a_pinned_line_reads_and_a_mixed_one_is_refused() {
        let line =
            |rest: &str| serde_json::from_str::<Entry>(&format!(r#"{{"session":"{A}",{rest}}}"#));
        let pinned =
            line(r#""at":"2026-12-03T10:00:00Z","question":"q","answer":"because""#).unwrap();
        assert!(matches!(
            pinned,
            Entry::Answer(Answer {
                source: AnswerSource::Pinned,
                ..
            })
        ));
        for mixed in [
            r#""at":"2026-12-03T10:00:00Z","question":"q""#,
            r#""at":"2026-12-03T10:00:00Z","question":"q","answer":"  ""#,
            r#""at":"2026-12-03T10:00:00Z","question":"q","answer":"a","prompt":"p""#,
            r#""asked":"2026-12-03T10:00:00Z","answer":"a""#,
            r#""asked":"2026-12-03T10:00:00Z","prompt":"p""#,
        ] {
            assert!(line(mixed).is_err(), "{mixed}");
        }
    }

    /// A turn is covered by an entry of its own session inside it: after the turn before it
    /// ended, up to its own end.
    /// Mutation: compare `after` with `>=`; ignore the session; use a pin's or a judged
    /// entry's other time (red).
    #[test]
    fn an_entry_covers_the_turn_it_falls_in() {
        let asked = "2026-12-03T10:00:00Z";
        let ended = "2026-12-03T10:10:00Z";
        let loaded = Loaded {
            entries: vec![captured(A, asked, ended)],
            bad_lines: Vec::new(),
        };
        let covers = |session: &str, after: Option<&str>, until: &str| {
            loaded.covers(&id(session), after.map(at), at(until))
        };
        assert!(covers(A, None, asked));
        assert!(covers(A, Some("2026-12-03T09:00:00Z"), ended));
        assert!(!covers(A, Some(asked), "2026-12-03T10:20:00Z"));
        assert!(!covers(A, None, "2026-12-03T09:59:59Z"));
        assert!(!covers(B, None, ended));
        let pinned = Loaded {
            entries: vec![Entry::Answer(Answer {
                session: id(A),
                at: at("2026-12-03T10:05:00Z"),
                question: Note::parse("q").unwrap(),
                answer: AnswerText::parse("a").unwrap(),
                source: AnswerSource::Pinned,
            })],
            bad_lines: Vec::new(),
        };
        assert!(pinned.covers(&id(A), Some(at(asked)), at(ended)));
    }

    /// Mutation: stop trimming, let a blank or over-long answer through, or cut `starting`
    /// one character long (red).
    #[test]
    fn an_answer_is_trimmed_non_blank_and_bounded() {
        assert_eq!(AnswerText::parse("  yes \n").unwrap().as_str(), "yes");
        assert_eq!(AnswerText::parse(" \n\t"), Err(AnswerTextError::Blank));
        let long = "x".repeat(AnswerText::CHARS_MAX + 1);
        assert_eq!(
            AnswerText::parse(&long),
            Err(AnswerTextError::TooLong {
                chars: AnswerText::CHARS_MAX + 1
            })
        );
        let whole = "x".repeat(AnswerText::CHARS_MAX);
        assert_eq!(AnswerText::parse(&whole).unwrap().as_str(), whole);
        assert_eq!(AnswerText::starting(&long).unwrap().as_str(), whole);
        assert_eq!(AnswerText::starting("  "), None);
    }
}
