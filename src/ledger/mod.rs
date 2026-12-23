//! The coordination ledger: who owns which shared thing, what each idle session waits for,
//! which rollouts are running, which shipped tickets cannot have their close check yet, and
//! what sessions asked to be reminded of.
//!
//! Sessions write it themselves through `conn claim`, `conn wait`, `conn rollout`, `conn defer`
//! and `conn remind`, because none of it can be read back out of a transcript: whether a
//! session waits on a rollout, and what it means to do once the rollout lands, is prose. The
//! pages, the hooks and `conn who` read it.
//!
//! `ledger.jsonl` in the state directory, one [`Entry`] per line, appended under a lock by the
//! commands that check the ledger before they write (see [`store`]).

pub mod command;
pub mod endings;
pub mod fold;
pub mod guard;
pub mod nudge;
pub mod remind;
pub mod shared;
pub mod store;

#[cfg(test)]
mod tests;

use std::fmt;
use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

use crate::gh::PullRequestRef;
use crate::types::{Instant, JiraKey, SessionId};

pub use fold::{
    CloseCheck, Deferral, Finish, Held, Ledger, Release, Reminder, Rollout, Run, Timing, Wait,
    WaitState,
};

/// The ledger file, inside the state directory.
pub const LEDGER_FILE: &str = "ledger.jsonl";

/// A thing one session owns at a time: a ticket, a rollout of one deployable, or a named piece
/// of follow-up work with no ticket of its own.
///
/// Written `ABC-123`, `rollout:<slug>` or `topic:<slug>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Subject {
    Ticket(JiraKey),
    Rollout(Slug),
    Topic(Slug),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{0:?} is not something to own: write a ticket key (ABC-123), rollout:<name> or topic:<name>, \
     a name being lowercase letters, digits, '-', '_' or '.'"
)]
pub struct SubjectError(String);

const ROLLOUT_PREFIX: &str = "rollout:";
const TOPIC_PREFIX: &str = "topic:";

impl Subject {
    pub fn parse(text: &str) -> Result<Self, SubjectError> {
        let refuse = || SubjectError(text.to_owned());
        if let Some(name) = text.strip_prefix(ROLLOUT_PREFIX) {
            return Slug::parse(name).map(Self::Rollout).map_err(|_| refuse());
        }
        if let Some(name) = text.strip_prefix(TOPIC_PREFIX) {
            return Slug::parse(name).map(Self::Topic).map_err(|_| refuse());
        }
        JiraKey::parse(text).map(Self::Ticket).ok_or_else(refuse)
    }

    /// The ticket, when this is one.
    pub const fn ticket(&self) -> Option<&JiraKey> {
        match self {
            Self::Ticket(key) => Some(key),
            Self::Rollout(_) | Self::Topic(_) => None,
        }
    }
}

impl fmt::Display for Subject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ticket(key) => write!(f, "{key}"),
            Self::Rollout(name) => write!(f, "{ROLLOUT_PREFIX}{name}"),
            Self::Topic(name) => write!(f, "{TOPIC_PREFIX}{name}"),
        }
    }
}

impl TryFrom<String> for Subject {
    type Error = SubjectError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl From<Subject> for String {
    fn from(subject: Subject) -> Self {
        subject.to_string()
    }
}

/// The name of a rollout or a topic.
///
/// Witnesses 1 to 64 characters, each a lowercase ASCII letter, a digit, `-`, `_` or `.`,
/// starting with a letter or digit: safe in a URL path, a page and a terminal as it is.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Slug(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{0:?} is not a name: 1 to 64 lowercase letters, digits, '-', '_' or '.', starting with a \
     letter or digit"
)]
pub struct SlugError(String);

impl Slug {
    const LEN: std::ops::RangeInclusive<usize> = 1..=64;

    pub fn parse(text: &str) -> Result<Self, SlugError> {
        let first_ok = text
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        let rest_ok = text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'));
        if first_ok && rest_ok && Self::LEN.contains(&text.len()) {
            Ok(Self(text.to_owned()))
        } else {
            Err(SlugError(text.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Slug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for Slug {
    type Error = SlugError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl From<Slug> for String {
    fn from(slug: Slug) -> Self {
        slug.0
    }
}

/// The short name of a reminder, `r7`, by which `conn remind --done` ends it.
///
/// Witnesses an `r` and a positive number written in plain digits, so one reminder has one
/// spelling. The commands give each new reminder the number after the highest the ledger has
/// ever held ([`Ledger::next_reminder_id`]); a done one's number is not given again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ReminderId(NonZeroU32);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a reminder id: write r<number>, as `conn remind` printed it (r1, r2, ...)")]
pub struct ReminderIdError(String);

const REMINDER_PREFIX: char = 'r';

impl ReminderId {
    pub const FIRST: Self = Self(NonZeroU32::MIN);

    pub fn parse(text: &str) -> Result<Self, ReminderIdError> {
        let refuse = || ReminderIdError(text.to_owned());
        let digits = text.strip_prefix(REMINDER_PREFIX).ok_or_else(refuse)?;
        let number: NonZeroU32 = digits.parse().map_err(|_| refuse())?;
        let id = Self(number);
        // `+7` and `007` parse as numbers but are not how an id is written.
        if id.to_string() == text {
            Ok(id)
        } else {
            Err(refuse())
        }
    }

    /// The id after this one. A ledger is capped at 16 MiB, far fewer lines than `u32::MAX`
    /// reminders, so the saturation is not reached.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

impl fmt::Display for ReminderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{REMINDER_PREFIX}{}", self.0)
    }
}

impl TryFrom<String> for ReminderId {
    type Error = ReminderIdError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl From<ReminderId> for String {
    fn from(id: ReminderId) -> Self {
        id.to_string()
    }
}

/// A sentence a session wrote for a person to read: what it waits for, what it will do next,
/// how a rollout ended.
///
/// Witnesses non-blank text of at most [`Note::CHARS_MAX`] characters, trimmed. It is the
/// session's own words, so a page shows it redacted like any other session text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Note(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NoteError {
    #[error("the text is empty")]
    Blank,
    #[error("the text is {chars} characters; at most {} fit", Note::CHARS_MAX)]
    TooLong { chars: usize },
}

impl Note {
    /// A line or two: the ledger says what happens next, the transcript says why.
    pub const CHARS_MAX: usize = 400;

    pub fn parse(text: &str) -> Result<Self, NoteError> {
        let text = text.trim();
        let chars = text.chars().count();
        if chars == 0 {
            Err(NoteError::Blank)
        } else if chars > Self::CHARS_MAX {
            Err(NoteError::TooLong { chars })
        } else {
            Ok(Self(text.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for Note {
    type Error = NoteError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl From<Note> for String {
    fn from(note: Note) -> Self {
        note.0
    }
}

/// What an idle session waits for. A rollout, a ticket or topic, a pull request, and a time end
/// the wait by themselves; anything else (a person, tomorrow's data run, a reply) is said in words and ended
/// by the session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum WaitOn {
    /// The next finish of this rollout after the wait began.
    Rollout(Slug),
    /// A ticket or topic another session works on: over once it is released after the wait
    /// began, which its owner does when its part is done.
    Subject(Subject),
    /// A pull request's end: over once it is merged, or closed without merging.
    PullRequest(PullRequestRef),
    Until(Instant),
    For(Note),
}

/// What a wait on a pull request is written with, before `owner/repo#123`.
const PULL_REQUEST_PREFIX: &str = "pr:";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{0:?} is not something to wait on: write rollout:<name>, a ticket key (ABC-123), \
     topic:<name> or pr:<owner>/<repo>#<number>"
)]
pub struct WaitOnError(String);

impl WaitOn {
    /// A wait on a named thing, as `conn wait` takes it.
    pub fn parse_thing(text: &str) -> Result<Self, WaitOnError> {
        let refuse = || WaitOnError(text.to_owned());
        if let Some(pr) = text.strip_prefix(PULL_REQUEST_PREFIX) {
            return pr.parse().map(Self::PullRequest).map_err(|_| refuse());
        }
        match Subject::parse(text).map_err(|_| refuse())? {
            Subject::Rollout(name) => Ok(Self::Rollout(name)),
            subject @ (Subject::Ticket(_) | Subject::Topic(_)) => Ok(Self::Subject(subject)),
        }
    }

    /// What it waits on in words: a thing as [`WaitOn::parse_thing`] reads it, else the time or
    /// the session's own words.
    pub fn words(&self) -> String {
        match self {
            Self::Rollout(name) => Subject::Rollout(name.clone()).to_string(),
            Self::Subject(subject) => subject.to_string(),
            Self::PullRequest(pr) => format!("{PULL_REQUEST_PREFIX}{pr}"),
            Self::Until(at) => format!("the time {at}"),
            Self::For(note) => note.as_str().to_owned(),
        }
    }

    /// Whether it is a thing one waits "on", rather than a time or a description.
    pub const fn is_thing(&self) -> bool {
        match self {
            Self::Rollout(_) | Self::Subject(_) | Self::PullRequest(_) => true,
            Self::Until(_) | Self::For(_) => false,
        }
    }
}

/// How a rollout ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Shipped,
    RolledBack,
    Abandoned,
}

impl Outcome {
    pub const fn words(self) -> &'static str {
        match self {
            Self::Shipped => "shipped",
            Self::RolledBack => "rolled back",
            Self::Abandoned => "abandoned",
        }
    }
}

/// One thing a session did to the ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Act {
    /// The session owns the subject from now; `took_from` is the owner it replaced, if any.
    Claim {
        subject: Subject,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        took_from: Option<SessionId>,
    },
    Release {
        subject: Subject,
    },
    /// The session's wait, replacing any earlier one. `ticket` is a ticket a time or prose wait
    /// is about: the wait is over once it closes. Absent from lines written before it existed,
    /// and from every wait that names no such ticket.
    Wait {
        on: WaitOn,
        then: Note,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<JiraKey>,
    },
    /// The session is no longer waiting.
    Unwait,
    RolloutStart {
        rollout: Slug,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ships: Vec<Subject>,
    },
    RolloutFinish {
        rollout: Slug,
        outcome: Outcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<Note>,
    },
    /// The shipped ticket's close check cannot be done before `until`, when `check` is what to
    /// check; replaces any earlier deferral of the ticket.
    Defer {
        ticket: JiraKey,
        until: Instant,
        check: Note,
    },
    /// The session asks to be reminded, from `at`, to check `check`. Independent of the
    /// session's wait and of its card; a session holds any number of them.
    Remind {
        id: ReminderId,
        at: Instant,
        check: Note,
    },
    /// The reminder is ended, by any session: it is no longer listed.
    RemindDone {
        id: ReminderId,
    },
    /// The user answered the reminder on the Follow-ups page. The line's `session` is the one
    /// that set the reminder: the user is no session.
    RemindAnswer {
        id: ReminderId,
        answer: ReminderAnswer,
    },
}

/// What the user did with a reminder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ReminderAnswer {
    /// It is ended, as [`Act::RemindDone`] ends it.
    Done,
    /// It is not due again before this time.
    SnoozedUntil(Instant),
}

/// One line of the ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub at: Instant,
    pub session: SessionId,
    pub act: Act,
}
