//! What a session is called, everywhere conn names one to the person: the pages, the saves and
//! the snapshot. One order, so that a session met on one page is recognised on the next.

use super::{Model, Titles, WorkItemRow};
use crate::ledger::Subject;
use crate::types::{Instant, SessionId};
use crate::util::redact::{Redacted, first_line};

/// The most characters of a name a card, a row, a link, a save or the snapshot carries: a bound
/// on what a long first prompt puts there, not the cut a reader sees. A page cuts a name to the
/// width it has (`a.name` in the stylesheet), and the session's own page shows it whole.
pub const NAME_CHARS_MAX: usize = 240;

/// The words a session is named by, whole; each page decides how much of them it shows.
pub enum SessionName {
    /// The name the person gave it.
    Given(Redacted<String>),
    /// No given name: what its gist says it is about.
    Headline(Redacted<String>),
    /// Nor a gist: the summary of the ticket the session claimed first, then the ticket's
    /// key, which says where the words came from.
    Ticketed {
        summary: Redacted<String>,
        key: Redacted<String>,
    },
    /// Nor an owned ticket with a known summary: the topic Claude Code derived.
    AiTitled(Redacted<String>),
    /// None of those: the first prompt that reads as words (a slash command reads as
    /// `/name args`), then the short id to tell sessions that began alike apart.
    Prompted {
        prompt: Redacted<String>,
        short_id: Redacted<String>,
    },
    /// None of the above: the start of its id.
    IdOnly(Redacted<String>),
}

/// How `id` is named, on every page: the name it was given, else its gist's headline, else the
/// summary of the ticket it claimed first, else the topic Claude Code derived, else its first
/// held prompt that reads as words, else its id.
pub fn session_name(model: &Model, titles: &Titles, id: &SessionId) -> SessionName {
    let present = |title: &Option<Redacted<String>>| {
        title
            .clone()
            .filter(|title| !title.as_str().trim().is_empty())
    };
    if let Some(given) = present(&titles.given) {
        return SessionName::Given(given);
    }
    if let Some(headline) = present(&titles.headline) {
        return SessionName::Headline(headline);
    }
    if let Some(row) = owned_tickets(model, id).first() {
        return SessionName::Ticketed {
            summary: row.summary.clone(),
            key: Redacted::of(&row.key.to_string()),
        };
    }
    if let Some(ai) = present(&titles.ai) {
        return SessionName::AiTitled(ai);
    }
    let short_id = Redacted::of(id.short());
    let prompt = model
        .prompts
        .get(id)
        .and_then(|prompts| prompt_title(prompts.iter().map(|held| &held.text)));
    match prompt {
        Some(prompt) => SessionName::Prompted { prompt, short_id },
        None => SessionName::IdOnly(short_id),
    }
}

/// The listed work items among the tickets `id` owns, the earliest claimed first. The earliest
/// claim is usually the work the session was started for; later ones are what it picked up on
/// the way. Only a ticket in the work items list has a known summary, so one outside it is
/// left out.
pub fn owned_tickets<'m>(model: &'m Model, id: &SessionId) -> Vec<&'m WorkItemRow> {
    let mut owned: Vec<(Instant, &WorkItemRow)> = model
        .coordination
        .ledger
        .claims()
        .into_iter()
        .filter(|(_, held)| held.session == *id)
        .filter_map(|(subject, held)| match subject {
            Subject::Ticket(key) => Some((held.since, model.work_items.row(&key.to_string())?)),
            Subject::Rollout(_) | Subject::Topic(_) => None,
        })
        .collect();
    owned.sort_by_key(|(since, _)| *since);
    owned.into_iter().map(|(_, row)| row).collect()
}

/// The wrapper Claude Code records around a typed slash command: the command's name.
const COMMAND_MESSAGE_TAG: &str = "command-message";
/// The wrapper around the arguments typed after a slash command.
const COMMAND_ARGS_TAG: &str = "command-args";

/// The text between `<tag>` and `</tag>`, trimmed, where `text` holds both; `None` when either
/// is missing.
fn tag_content<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let (_, after_open) = text.split_once(&format!("<{tag}>"))?;
    let (content, _) = after_open.split_once(&format!("</{tag}>"))?;
    Some(content.trim())
}

/// What a prompt reads as in a title: a slash command's `/name args`, else its first line. `None`
/// when the prompt is not words a person typed: blank, or opening with a tag that is not a command
/// wrapper (a task notification, a local command's output), or with a command wrapper that names
/// no command.
pub fn prompt_reading(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    if !line.starts_with('<') {
        return Some(line.to_owned());
    }
    if !line.starts_with(&format!("<{COMMAND_MESSAGE_TAG}>")) {
        return None;
    }
    let name = tag_content(line, COMMAND_MESSAGE_TAG).filter(|name| !name.is_empty())?;
    Some(
        match tag_content(text, COMMAND_ARGS_TAG).filter(|args| !args.is_empty()) {
            Some(args) => format!("/{name} {args}"),
            None => format!("/{name}"),
        },
    )
}

/// What the first of `prompts` that reads as words says.
pub fn prompt_title<'a>(
    prompts: impl IntoIterator<Item = &'a Redacted<String>>,
) -> Option<Redacted<String>> {
    prompts
        .into_iter()
        .find_map(|prompt| prompt_reading(prompt.as_str()))
        .map(|reading| Redacted::of(&reading))
}

impl SessionName {
    /// The name whole: what the session's page heads with and a filter matches.
    pub const fn whole(&self) -> &Redacted<String> {
        match self {
            Self::Given(text)
            | Self::Headline(text)
            | Self::AiTitled(text)
            | Self::IdOnly(text) => text,
            Self::Ticketed { summary, .. } => summary,
            Self::Prompted { prompt, .. } => prompt,
        }
    }

    /// The name on one line, bounded by [`NAME_CHARS_MAX`].
    pub fn label(&self) -> Redacted<String> {
        first_line(self.whole(), NAME_CHARS_MAX)
    }

    /// What follows a name the session was not given, shown muted: the ticket key after a
    /// summary, the short id after a prompt.
    pub const fn muted_after(&self) -> Option<&Redacted<String>> {
        match self {
            Self::Ticketed { key, .. } => Some(key),
            Self::Prompted { short_id, .. } => Some(short_id),
            Self::Given(_) | Self::Headline(_) | Self::AiTitled(_) | Self::IdOnly(_) => None,
        }
    }

    /// Every word the name holds, for a filter to match.
    pub fn words(&self) -> String {
        match self.muted_after() {
            Some(after) => format!("{} {}", self.whole().as_str(), after.as_str()),
            None => self.whole().as_str().to_owned(),
        }
    }
}
