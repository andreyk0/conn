//! The names the human gave sessions, kept by conn rather than by Claude Code.
//!
//! `conn hook` sets every session's title, so "Open terminal" can find its window by the
//! ` · <id block>` the title ends with; a name given with `/rename` would be replaced at the
//! next prompt. So a given name lives here, and the hook puts it in front of the id block
//! instead of the gist's headline. A name arrives two ways: from the session's page (Rename),
//! and from `/rename` in the terminal, which the hook finds in Claude Code's registry and
//! records here before it replaces the title.
//!
//! `names.jsonl` in the state directory, one [`Naming`] per line, appended under an exclusive
//! `flock` (see [`crate::util::jsonl`]): the server and every session's hook write it, and an
//! append never loses another writer's name. A session's latest line decides.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::sessions::windows::pinned_suffix;
use crate::types::{Instant, SessionId};
use crate::util::jsonl::{self, BadLine};

/// The names file, inside the state directory.
pub const FILE_NAME: &str = "names.jsonl";

/// The largest names file read. A line is about two hundred bytes and a session is renamed a
/// handful of times, so this is many thousands of renames; a file past it is not this tool's.
const BYTES_MAX: u64 = 4 * 1024 * 1024;

/// A name the human gave a session.
///
/// Witnesses one line of text, trimmed, not blank, of at most [`GivenName::CHARS_MAX`]
/// characters, with no control characters: it is shown as a title and in a terminal's tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct GivenName(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GivenNameError {
    #[error("the name is empty")]
    Blank,
    #[error("the name is {chars} characters; at most {} fit", GivenName::CHARS_MAX)]
    TooLong { chars: usize },
    #[error("the name is one line, with no control characters")]
    Control,
}

impl GivenName {
    /// A title, not a description: a terminal tab shows less.
    pub const CHARS_MAX: usize = 80;

    pub fn parse(text: &str) -> Result<Self, GivenNameError> {
        let text = text.trim();
        let chars = text.chars().count();
        if chars == 0 {
            Err(GivenNameError::Blank)
        } else if chars > Self::CHARS_MAX {
            Err(GivenNameError::TooLong { chars })
        } else if text.chars().any(char::is_control) {
            Err(GivenNameError::Control)
        } else {
            Ok(Self(text.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for GivenName {
    type Error = GivenNameError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl From<GivenName> for String {
    fn from(name: GivenName) -> Self {
        name.0
    }
}

/// One rename: `session` is called `name` from `at` on; `None` takes the given name away, and
/// the session is named by what it is about again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Naming {
    pub session: SessionId,
    pub at: Instant,
    pub name: Option<GivenName>,
}

#[derive(Debug, thiserror::Error)]
#[error("the session names: {0}")]
pub struct NamesError(#[from] jsonl::FileError);

/// The names file as read: its renames oldest first, and every line that held none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loaded {
    pub namings: Vec<Naming>,
    pub bad_lines: Vec<BadLine>,
}

impl jsonl::Store for Loaded {
    fn bad_lines(&self) -> &[BadLine] {
        &self.bad_lines
    }
}

impl Loaded {
    /// The name `session` was given last, unless it was taken away since.
    pub fn of(&self, session: &SessionId) -> Option<&GivenName> {
        self.latest(session).and_then(|naming| naming.name.as_ref())
    }

    /// The session's latest naming, a name or a taking away, or `None` when it has none.
    pub fn latest(&self, session: &SessionId) -> Option<&Naming> {
        self.namings
            .iter()
            .rev()
            .find(|naming| naming.session == *session)
    }
}

/// `name`, a session's name as Claude Code has it, when a person typed it; `None` when it is
/// the title conn's hook set, which ends with the session's [`pinned_suffix`].
///
/// Claude Code's own mark of who set a name does not tell them apart: a resumed session comes
/// back under its last title, conn's, marked as the person's. Taken for a rename, a headline of
/// some past day would name the session for good.
pub fn typed<'n>(session: &SessionId, name: &'n str) -> Option<&'n str> {
    (!name.ends_with(&pinned_suffix(session))).then_some(name)
}

/// What a session's name in Claude Code's registry, set by the human (`/rename`, `-n`) at
/// `since`, adds to the names: a rename to record, or `None` when it adds nothing.
///
/// It adds a rename when it is newer than the session's latest one here and names it
/// differently: a rename on the session's page after the `/rename` wins, as the later of the
/// two. Without `since`, it adds one only when it differs from the name here. A name that was
/// not [`typed`], or is not a [`GivenName`], adds nothing.
pub fn typed_rename(
    loaded: &Loaded,
    session: &SessionId,
    name: &str,
    since: Option<Instant>,
    now: Instant,
) -> Option<Naming> {
    let name = GivenName::parse(typed(session, name)?).ok()?;
    let latest = loaded.latest(session);
    // Only a time on both sides can say the typed name is the older one.
    let newer = since
        .zip(latest)
        .is_none_or(|(since, latest)| since > latest.at);
    let differs = latest.and_then(|latest| latest.name.as_ref()) != Some(&name);
    (newer && differs).then(|| Naming {
        session: session.clone(),
        at: since.unwrap_or(now),
        name: Some(name),
    })
}

/// Reads the names at `path`. A missing file holds none: nothing was renamed yet.
pub fn read(path: &Path) -> Result<Loaded, NamesError> {
    let (namings, bad_lines) = jsonl::read_file(path, BYTES_MAX)?;
    Ok(Loaded { namings, bad_lines })
}

/// Appends `naming` to the file at `path`, creating it and its directory, private, when
/// missing.
pub fn append(path: &Path, naming: &Naming) -> Result<(), NamesError> {
    Ok(jsonl::append(path, naming)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Scratch;

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";

    fn naming(session: &str, at: &str, name: Option<&str>) -> Naming {
        Naming {
            session: SessionId::parse(session).unwrap(),
            at: at.parse().unwrap(),
            name: name.map(|name| GivenName::parse(name).unwrap()),
        }
    }

    /// A session's latest rename decides, a later one taking the name away included, and
    /// another session's renames do not touch it; a missing file names nobody.
    /// Mutation, each ran red: take the first rename instead of the latest; skip a taking-away
    /// to the name before it; ignore the session in `of`.
    #[test]
    fn the_latest_rename_of_a_session_decides() {
        let scratch = Scratch::new("names");
        let path = scratch.join("state").join(FILE_NAME);
        let a = SessionId::parse(A).unwrap();
        assert_eq!(read(&path).unwrap().of(&a), None);
        append(&path, &naming(A, "2026-12-04T10:00:00Z", Some("first"))).unwrap();
        append(&path, &naming(A, "2026-12-04T10:05:00Z", Some("conn"))).unwrap();
        append(&path, &naming(B, "2026-12-04T10:06:00Z", Some("other"))).unwrap();
        let loaded = read(&path).unwrap();
        assert_eq!(loaded.bad_lines, []);
        assert_eq!(loaded.of(&a).map(GivenName::as_str), Some("conn"));
        append(&path, &naming(A, "2026-12-04T10:10:00Z", None)).unwrap();
        assert_eq!(read(&path).unwrap().of(&a), None);
    }

    /// A `/rename` is recorded once, and only while it is newer than the session's latest
    /// rename here: a rename on the page after it, a taking-away included, is not undone by the
    /// older `/rename` the registry still shows. The title conn set, which a resumed session
    /// carries as the person's, is no rename; another session's id block is.
    /// Mutation, each ran red: record whatever differs (the page's later rename is undone);
    /// record whatever is newer (the same name again); take conn's title for a typed name.
    #[test]
    fn a_typed_rename_is_recorded_only_while_it_is_the_latest() {
        let a = SessionId::parse(A).unwrap();
        let at = |time: &str| time.parse::<Instant>().unwrap();
        let now = at("2026-12-04T12:00:00Z");
        let empty = Loaded::default();
        let first =
            typed_rename(&empty, &a, "conn", Some(at("2026-12-04T10:00:00Z")), now).unwrap();
        assert_eq!(first, naming(A, "2026-12-04T10:00:00Z", Some("conn")));
        let resumed = |title| typed_rename(&empty, &a, title, None, now);
        assert_eq!(resumed("batch 2 done · 11111111"), None);
        assert_eq!(
            resumed("after · 22222222").and_then(|naming| naming.name),
            Some(GivenName::parse("after · 22222222").unwrap())
        );

        let recorded = Loaded {
            namings: vec![first],
            bad_lines: Vec::new(),
        };
        let again = Some(at("2026-12-04T10:30:00Z"));
        assert_eq!(typed_rename(&recorded, &a, "conn", again, now), None);

        let page_later = Loaded {
            namings: vec![
                naming(A, "2026-12-04T10:00:00Z", Some("conn")),
                naming(A, "2026-12-04T11:00:00Z", None),
            ],
            bad_lines: Vec::new(),
        };
        let older = Some(at("2026-12-04T10:00:00Z"));
        assert_eq!(typed_rename(&page_later, &a, "conn", older, now), None);
        let newer = Some(at("2026-12-04T11:30:00Z"));
        assert_eq!(
            typed_rename(&page_later, &a, "inbox", newer, now),
            Some(naming(A, "2026-12-04T11:30:00Z", Some("inbox")))
        );
    }

    /// Mutation, each ran red: stop trimming; let a blank, an over-long or a two-line name
    /// through.
    #[test]
    fn a_given_name_is_one_trimmed_bounded_line() {
        assert_eq!(GivenName::parse("  conn \n").unwrap().as_str(), "conn");
        assert_eq!(GivenName::parse(" \t"), Err(GivenNameError::Blank));
        assert_eq!(GivenName::parse("two\nlines"), Err(GivenNameError::Control));
        let long = "x".repeat(GivenName::CHARS_MAX + 1);
        assert_eq!(
            GivenName::parse(&long),
            Err(GivenNameError::TooLong {
                chars: GivenName::CHARS_MAX + 1
            })
        );
        assert!(GivenName::parse(&"x".repeat(GivenName::CHARS_MAX)).is_ok());
        let stored = r#"{"session":"11111111-1111-4111-8111-111111111111","at":"2026-12-04T10:00:00Z","name":" "}"#;
        assert!(serde_json::from_str::<Naming>(stored).is_err());
    }
}
