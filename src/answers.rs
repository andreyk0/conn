//! Answers a session pinned for the human: what it said in reply to something the human asked
//! it to explain, clarify or justify, kept apart from the rest of the session's output so it
//! can be found after the terminal has scrolled past it.
//!
//! A session writes one with `conn answer --question "<a few words>"`, the answer on stdin;
//! only the session knows which of its words answer a question, so nothing here guesses it
//! from a transcript. The session's page lists them under its card, and the card counts the
//! ones the human has not read: those newer than the page's last view (the seen store).
//!
//! `answers.jsonl` in the state directory, one [`Answer`] per line. Each append is one write
//! under an exclusive `flock`, so two sessions answering at once leave two whole lines, and the
//! server reads without a lock (see [`crate::util::jsonl`]).

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};

use crate::ledger::Note;
use crate::types::{Instant, SessionId};
use crate::util::fs::{FILE_MODE, NonRegular, OpenRegularError, ensure_private_dir, open_regular};
use crate::util::jsonl::{self, BadLine, BoundedError};

/// The answers file, inside the state directory.
pub const FILE_NAME: &str = "answers.jsonl";

/// The largest answers file read. An answer is a few kilobytes at most and a busy day pins a
/// few dozen, so this is years; a file past it is not this tool's.
const BYTES_MAX: u64 = 64 * 1024 * 1024;

/// One pinned answer. `question` is the session's few words for what was asked; the human's
/// own prompt is found beside it from the transcript, not stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub session: SessionId,
    pub at: Instant,
    pub question: Note,
    pub answer: AnswerText,
}

/// An answer's text, markdown as the session wrote it.
///
/// Witnesses non-blank text of at most [`AnswerText::CHARS_MAX`] characters, trimmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AnswerText(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AnswerTextError {
    #[error("the answer is empty: write it on stdin")]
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
pub enum AnswersError {
    #[error("cannot read the answers {}: {source}", path.display())]
    Unreadable { path: PathBuf, source: io::Error },
    #[error("the answers {} is not a regular file: it is {kind}", path.display())]
    NotRegular { path: PathBuf, kind: NonRegular },
    #[error("the answers {} is over {BYTES_MAX} bytes; it was not read", path.display())]
    TooLarge { path: PathBuf },
    #[error("cannot lock the answers {}: {source}", path.display())]
    Lock { path: PathBuf, source: io::Error },
    #[error("cannot write the answers {}: {source}", path.display())]
    Unwritable { path: PathBuf, source: io::Error },
    #[error("cannot encode an answer: {0}")]
    Encode(serde_json::Error),
}

/// The answers file as read: its answers oldest first, and every line that held none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loaded {
    pub answers: Vec<Answer>,
    pub bad_lines: Vec<BadLine>,
}

impl Loaded {
    /// `session`'s answers, oldest first.
    pub fn of<'a>(&'a self, session: &'a SessionId) -> impl Iterator<Item = &'a Answer> + 'a {
        self.answers
            .iter()
            .filter(move |answer| answer.session == *session)
    }
}

/// Reads the answers at `path`. A missing file holds none: nothing was pinned yet.
pub fn read(path: &Path) -> Result<Loaded, AnswersError> {
    let mut file = match open_regular(OpenOptions::new().read(true), path) {
        Ok(file) => file,
        Err(OpenRegularError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Loaded::default());
        }
        Err(error) => return Err(open_error(path, error)),
    };
    let bytes = jsonl::read_bounded(&mut file, BYTES_MAX).map_err(|error| match error {
        BoundedError::Io(source) => AnswersError::Unreadable {
            path: path.to_path_buf(),
            source,
        },
        BoundedError::TooLarge { .. } => AnswersError::TooLarge {
            path: path.to_path_buf(),
        },
    })?;
    let (answers, bad_lines) = jsonl::parse(&bytes);
    Ok(Loaded { answers, bad_lines })
}

/// Appends `answer` to the file at `path`, creating it and its directory, private, when
/// missing.
pub fn append(path: &Path, answer: &Answer) -> Result<(), AnswersError> {
    let unwritable = |source| AnswersError::Unwritable {
        path: path.to_path_buf(),
        source,
    };
    if let Some(dir) = path.parent() {
        ensure_private_dir(dir).map_err(unwritable)?;
    }
    let mut line = serde_json::to_vec(answer).map_err(AnswersError::Encode)?;
    line.push(b'\n');
    let mut file = open_regular(
        OpenOptions::new().append(true).create(true).mode(FILE_MODE),
        path,
    )
    .map_err(|error| open_error(path, error))?;
    flock(&file, FlockOperation::LockExclusive).map_err(|errno| AnswersError::Lock {
        path: path.to_path_buf(),
        source: errno.into(),
    })?;
    file.write_all(&line).map_err(unwritable)
}

fn open_error(path: &Path, error: OpenRegularError) -> AnswersError {
    match error {
        OpenRegularError::Io(source) => AnswersError::Unreadable {
            path: path.to_path_buf(),
            source,
        },
        OpenRegularError::NotRegular(kind) => AnswersError::NotRegular {
            path: path.to_path_buf(),
            kind,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Scratch;

    fn answer(session: &str, at: &str, question: &str, text: &str) -> Answer {
        Answer {
            session: SessionId::parse(session).unwrap(),
            at: at.parse().unwrap(),
            question: Note::parse(question).unwrap(),
            answer: AnswerText::parse(text).unwrap(),
        }
    }

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";

    /// Appended answers read back in order, by session; a missing file holds none; a torn line
    /// is named and the rest still read.
    /// Mutation: append without the newline (the second answer reads as a bad line), or
    /// filter `of` by the wrong session (red).
    #[test]
    fn appended_answers_read_back_by_session() {
        let scratch = Scratch::new("answers");
        let path = scratch.join("state").join(FILE_NAME);
        assert_eq!(read(&path).unwrap(), Loaded::default());
        let first = answer(
            A,
            "2026-12-03T10:00:00Z",
            "why two locks",
            "Because **two** writers.",
        );
        let second = answer(B, "2026-12-03T10:05:00Z", "what ships", "The parser.");
        let third = answer(A, "2026-12-03T10:10:00Z", "and the order", "Oldest first.");
        for each in [&first, &second, &third] {
            append(&path, each).unwrap();
        }
        let loaded = read(&path).unwrap();
        assert_eq!(loaded.bad_lines, []);
        let a = SessionId::parse(A).unwrap();
        let of_a: Vec<&Answer> = loaded.of(&a).collect();
        assert_eq!(of_a, [&first, &third]);

        let mut torn = std::fs::read(&path).unwrap();
        torn.extend_from_slice(br#"{"session":"#);
        std::fs::write(&path, torn).unwrap();
        let loaded = read(&path).unwrap();
        assert_eq!(loaded.answers.len(), 3);
        assert_eq!(loaded.bad_lines.len(), 1);
    }

    /// Mutation: stop trimming, or let a blank or over-long answer through (red).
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
        assert!(AnswerText::parse(&"x".repeat(AnswerText::CHARS_MAX)).is_ok());
        let stored = r#"{"session":"11111111-1111-4111-8111-111111111111","at":"2026-12-03T10:00:00Z","question":"q","answer":"  "}"#;
        assert!(
            serde_json::from_str::<Answer>(stored).is_err(),
            "a blank answer read back"
        );
    }
}
