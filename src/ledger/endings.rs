//! What ends a wait outside the ledger: a ticket Jira resolved, a pull request GitHub merged or
//! closed.
//!
//! `conn serve` reads both, for the tickets and pull requests that waits name, and saves what
//! has ended under the state directory, so that the hook and `conn who`, which must not wait on
//! Jira or GitHub, know it too.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Display;
use std::hash::Hash;
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::gh::{PullRequestEnd, PullRequestRef};
use crate::jira::resolution::Closed;
use crate::types::JiraKey;
use crate::util::fs::write_private;

/// How a kind of thing that waits name ends, and where the ended ones are saved.
pub trait Ending: Clone + PartialEq + Serialize + DeserializeOwned {
    /// What names one; its text, which [`Ending::parse_key`] reads back, is the saved key.
    type Key: Clone + Eq + Hash + Display;
    /// The file in the state directory that holds the ended ones.
    const FILE_NAME: &'static str;

    fn parse_key(text: &str) -> Option<Self::Key>;
}

/// The things of one kind read as ended, by name. One read as open again leaves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endings<E: Ending>(HashMap<E::Key, E>);

/// The tickets Jira was last read to have closed.
pub type ClosedTickets = Endings<Closed>;
/// The pull requests GitHub was last read to have merged or closed.
pub type EndedPullRequests = Endings<PullRequestEnd>;

impl Ending for Closed {
    type Key = JiraKey;
    const FILE_NAME: &'static str = "ticket-resolutions.json";

    fn parse_key(text: &str) -> Option<JiraKey> {
        JiraKey::parse(text)
    }
}

impl Ending for PullRequestEnd {
    type Key = PullRequestRef;
    const FILE_NAME: &'static str = "pull-request-ends.json";

    fn parse_key(text: &str) -> Option<PullRequestRef> {
        text.parse().ok()
    }
}

impl<E: Ending> Default for Endings<E> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<E: Ending> Endings<E> {
    /// The set saved under `state_dir`; empty when none was saved or it cannot be read, which
    /// only means no wait is known to be over by it.
    pub fn load(state_dir: &Path) -> Self {
        let path = state_dir.join(E::FILE_NAME);
        let saved = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<BTreeMap<String, E>>(&bytes)
                .inspect_err(|error| {
                    tracing::warn!(path = %path.display(), %error, "a file of what waits name that has ended is unreadable");
                })
                .unwrap_or_default(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "a file of what waits name that has ended cannot be read");
                BTreeMap::new()
            }
        };
        Self(
            saved
                .into_iter()
                .filter_map(|(key, ended)| Some((E::parse_key(&key)?, ended)))
                .collect(),
        )
    }

    pub fn get(&self, key: &E::Key) -> Option<&E> {
        self.0.get(key)
    }

    /// Takes in one read, which says how `key` ended or, with `None`, that it is open; whether
    /// the set changed.
    pub fn record(&mut self, key: E::Key, read: impl Into<Option<E>>) -> bool {
        match read.into() {
            Some(ended) => self.0.insert(key, ended.clone()).as_ref() != Some(&ended),
            None => self.0.remove(&key).is_some(),
        }
    }

    /// Takes in one read as [`Endings::record`] does and saves the set; whether it changed. One
    /// that cannot be saved is not taken in, so that the pages agree with the hook, which reads
    /// the file, on whether a wait is over; taking it in again tries again.
    pub fn record_saved(
        &mut self,
        key: E::Key,
        read: impl Into<Option<E>>,
        state_dir: &Path,
    ) -> bool {
        let before = self.clone();
        let name = key.to_string();
        if !self.record(key, read) {
            return false;
        }
        match self.save(state_dir) {
            Ok(()) => {
                tracing::debug!(%name, "a read of something a wait names changed what is known of its end");
                true
            }
            Err(error) => {
                tracing::warn!(%name, %error, "that something a wait names has ended could not be saved");
                *self = before;
                false
            }
        }
    }

    pub fn save(&self, state_dir: &Path) -> std::io::Result<()> {
        let by_key: BTreeMap<String, &E> = self
            .0
            .iter()
            .map(|(key, ended)| (key.to_string(), ended))
            .collect();
        let bytes = serde_json::to_vec_pretty(&by_key).map_err(std::io::Error::other)?;
        write_private(&state_dir.join(E::FILE_NAME), &bytes)
    }
}

/// Everything read as ended that waits can name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownEndings {
    pub tickets: ClosedTickets,
    pub pull_requests: EndedPullRequests,
}

impl KnownEndings {
    /// What is saved under `state_dir`.
    pub fn load(state_dir: &Path) -> Self {
        Self {
            tickets: Endings::load(state_dir),
            pull_requests: Endings::load(state_dir),
        }
    }
}
