//! Review requests: pull requests linked in the Slack channels the config names, that still
//! wait on the signed-in GitHub user.
//!
//! A request is a pull request some message in the last [`LOOKBACK_DAYS`] links by its URL (a
//! `repo#12` or `owner/repo#12` is a mention, not an ask), open, written by someone else, and
//! not yet approved by the user at its current commit. Its message is the newest one linking
//! it, at the top of a channel or among the first replies of a thread there. One read of the
//! queue is a run per channel through the Slack connector (see [`headless`]), a run per thread
//! that is new or has new replies since the last read, and a `gh pr view` per pull request; a
//! channel, a thread or a pull request that cannot be read is a [`Problem`] beside what could,
//! never a silent gap.

pub mod classify;
pub mod github;
pub mod headless;
pub mod journal;
pub mod slack;
pub mod watch;

use std::collections::{HashMap, HashSet};

use crate::gh::{GhError, PullRequestRef};
use crate::links::Extractor;
use crate::types::{Instant, Link};
use crate::util::runner::CommandRunner;
use github::{CommitSha, PrFacts};
use headless::HeadlessError;
use slack::{ChannelId, Message, SlackTs, ThreadCache, ThreadParent};

/// How far back a message still asks. Review requests are immediate: one older than this has
/// been answered, given to someone else, or asked again, and the new ask is a new message.
pub const LOOKBACK_DAYS: i64 = 2;

/// The most pull requests one read asks GitHub about, newest request first: a few a day is
/// the norm, and each costs a `gh` call.
const REQUESTS_MAX: usize = 40;

/// The `[reviews]` section: where requests are listened for.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewsConfig {
    pub channels: Vec<ChannelId>,
}

/// One pull request waiting on the user, and the message that asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub pr: PullRequestRef,
    pub message: Message,
    pub facts: PrFacts,
}

impl Request {
    /// The ask this request stands for: its pull request and the message that asked.
    pub fn ask(&self) -> Ask {
        Ask {
            pr: self.pr.clone(),
            channel: self.message.channel.clone(),
            ts: self.message.ts.clone(),
        }
    }
}

/// One ask for a review: a pull request and the message that asked for it. A dismissal is of
/// an ask, so a newer message asking for the same pull request is a new ask, and its card is
/// back; new commits are not.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ask {
    pub pr: PullRequestRef,
    pub channel: ChannelId,
    pub ts: SlackTs,
}

/// Something one read could not see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    Channel {
        channel: ChannelId,
        error: HeadlessError,
    },
    Thread {
        thread: ThreadParent,
        error: HeadlessError,
    },
    PullRequest {
        pr: PullRequestRef,
        error: GhError,
    },
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Channel { channel, error } => write!(f, "Slack channel {channel}: {error}"),
            Self::Thread { thread, error } => write!(
                f,
                "Slack thread {} in {}: {error}",
                thread.ts(),
                thread.channel()
            ),
            Self::PullRequest { pr, error } => write!(f, "{pr}: {error}"),
        }
    }
}

/// One read of the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Queue {
    pub read_at: Instant,
    /// The GitHub login the requests wait on.
    pub me: String,
    /// Newest request first.
    pub requests: Vec<Request>,
    pub problems: Vec<Problem>,
}

/// The read could not start: who the user is on GitHub is unknown.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("cannot tell who is signed in to gh: {0}")]
pub struct NoLogin(pub GhError);

/// Reads every channel and the first replies of each thread in it, then asks GitHub about
/// each pull request they link. `threads` holds the replies read before, across reads.
pub async fn read_queue(
    runner: &dyn CommandRunner,
    config: &ReviewsConfig,
    extractor: &Extractor,
    threads: &mut ThreadCache,
    now: Instant,
) -> Result<Queue, NoLogin> {
    let me = github::login(runner).await.map_err(NoLogin)?;
    let mut problems = Vec::new();
    let mut messages = Vec::new();
    let mut parents = Vec::new();
    let mut read_channels = HashSet::new();
    for channel in &config.channels {
        match slack::read_channel(runner, channel, lookback_start(now)).await {
            Ok(read) => {
                messages.extend(read.messages);
                parents.extend(read.parents);
                read_channels.insert(channel.clone());
            }
            Err(error) => problems.push(Problem::Channel {
                channel: channel.clone(),
                error,
            }),
        }
    }
    let thread_read = threads.read(runner, &parents, &read_channels).await;
    messages.extend(thread_read.replies);
    problems.extend(
        thread_read
            .failed
            .into_iter()
            .map(|(thread, error)| Problem::Thread { thread, error }),
    );
    // Not a problem: the next read, minutes away, reads them, and a health page saying the
    // review source failed would be wrong.
    for thread in &thread_read.deferred {
        tracing::warn!(channel = %thread.channel(), ts = %thread.ts(), "a Slack thread is left for the next read of the review queue");
    }
    let mut requests = Vec::new();
    for (pr, message) in newest_per_pull_request(messages, extractor, now) {
        match github::facts(runner, &pr, &me).await {
            Ok(facts) if facts.awaits(&me) => requests.push(Request { pr, message, facts }),
            Ok(_) => {}
            Err(error) => problems.push(Problem::PullRequest { pr, error }),
        }
    }
    Ok(Queue {
        read_at: now,
        me,
        requests,
        problems,
    })
}

/// Why a click on Approve did not approve.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ApproveError {
    #[error("{pr} has new commits since its card was drawn (now at {}); reload the page", now.short())]
    Moved { pr: PullRequestRef, now: CommitSha },
    #[error("{0} no longer waits on you: merged, closed or already approved")]
    NoLongerWaits(PullRequestRef),
    #[error("could not approve {pr}: {error}")]
    GitHub { pr: PullRequestRef, error: GhError },
}

/// Approves `request` if it is still at `head` and still waits on `me`: a click approves
/// what the card showed, nothing newer.
pub async fn approve(
    runner: &dyn CommandRunner,
    request: &Request,
    head: &CommitSha,
    me: &str,
) -> Result<(), ApproveError> {
    let pr = &request.pr;
    let gh = |error| ApproveError::GitHub {
        pr: pr.clone(),
        error,
    };
    let now = github::facts(runner, pr, me).await.map_err(gh)?;
    if now.head != *head {
        return Err(ApproveError::Moved {
            pr: pr.clone(),
            now: now.head,
        });
    }
    if !now.awaits(me) {
        return Err(ApproveError::NoLongerWaits(pr.clone()));
    }
    github::approve(runner, pr).await.map_err(gh)
}

/// Each pull request linked by its URL in a message of the last [`LOOKBACK_DAYS`], with the
/// newest such message, newest first, at most [`REQUESTS_MAX`].
pub fn newest_per_pull_request(
    messages: Vec<Message>,
    extractor: &Extractor,
    now: Instant,
) -> Vec<(PullRequestRef, Message)> {
    let mut newest: HashMap<PullRequestRef, Message> = HashMap::new();
    for message in messages {
        if !within_lookback(&message.ts, now) {
            continue;
        }
        let prs: Vec<PullRequestRef> = extractor
            .url_links(&message.text)
            .iter()
            .filter(|link| matches!(link, Link::PullRequest { .. }))
            .filter_map(|link| {
                PullRequestRef::try_from(link)
                    .inspect_err(|error| {
                        tracing::warn!(%link, %error, ts = %message.ts, "a pull request a review message links cannot be asked about; skipped");
                    })
                    .ok()
            })
            .collect();
        for pr in prs {
            let newer = newest.get(&pr).is_none_or(|held| held.ts < message.ts);
            if newer {
                newest.insert(pr, message.clone());
            }
        }
    }
    let mut ordered: Vec<(PullRequestRef, Message)> = newest.into_iter().collect();
    ordered.sort_by(|(a_pr, a), (b_pr, b)| {
        b.ts.cmp(&a.ts)
            .then_with(|| a_pr.to_string().cmp(&b_pr.to_string()))
    });
    ordered.truncate(REQUESTS_MAX);
    ordered
}

/// Whether a message posted at `ts` still asks at `now`: it is no older than [`LOOKBACK_DAYS`].
pub fn within_lookback(ts: &SlackTs, now: Instant) -> bool {
    ts.seconds() >= lookback_start(now).as_second()
}

/// The oldest instant a message may be from and still ask: [`LOOKBACK_DAYS`] before `now`.
fn lookback_start(now: Instant) -> Instant {
    now.saturating_sub(jiff::SignedDuration::from_hours(LOOKBACK_DAYS * 24))
        .unwrap_or(Instant::MIN)
}

#[cfg(test)]
mod tests {
    //! The request list from hand-written messages, with placeholder repositories.

    use super::*;
    use crate::config::Config;

    fn extractor() -> Extractor {
        let config = Config::parse(
            "[slack]\nhost = \"example.slack.com\"\n[github]\ndefault_owner = \"example-org\"\n",
            std::path::Path::new("/cfg.toml"),
            std::path::Path::new("/home/dev"),
        )
        .unwrap();
        Extractor::from_config(&config).unwrap()
    }

    fn message(ts: &str, text: &str) -> Message {
        Message {
            channel: ChannelId::parse("D0ABC123").unwrap(),
            ts: slack::SlackTs::parse(ts).unwrap(),
            author: "Ada".to_owned(),
            author_id: "U1".to_owned(),
            text: text.to_owned(),
        }
    }

    const NOW: i64 = 1_793_300_000;
    const PR_A: &str = "https://github.com/example-org/a/pull/1";
    const PR_B: &str = "https://github.com/example-org/b/pull/2";

    /// Each pull request keeps its newest message, the list is newest first, and a message
    /// older than the lookback asks nothing. Mutation: keep the first message instead of the
    /// newest, compare timestamps as text (`99…` after `100…`), or drop the lookback.
    #[test]
    fn each_pull_request_keeps_its_newest_message_within_the_lookback() {
        let day = 24 * 60 * 60;
        let messages = vec![
            message(
                &format!("{}.000001", NOW - day - day / 2),
                &format!("first ask {PR_A}"),
            ),
            message(
                &format!("{}.000001", NOW - day),
                &format!("again {PR_A} and {PR_B}"),
            ),
            message(&format!("{}.000002", NOW - day), &format!("bump {PR_B}")),
            message(
                &format!("{}.000001", NOW - 2 * day - 1),
                "old https://github.com/example-org/c/pull/3",
            ),
            message(
                "99999999.000001",
                "ancient https://github.com/example-org/d/pull/4",
            ),
        ];
        let now = Instant::from_second(NOW).unwrap();
        let got: Vec<(String, String)> = newest_per_pull_request(messages, &extractor(), now)
            .into_iter()
            .map(|(pr, m)| (pr.to_string(), m.text))
            .collect();
        assert_eq!(
            got,
            vec![
                ("example-org/b#2".to_owned(), format!("bump {PR_B}")),
                (
                    "example-org/a#1".to_owned(),
                    format!("again {PR_A} and {PR_B}")
                ),
            ]
        );
    }

    /// A message that names a pull request without its URL asks nothing, though a default
    /// owner is configured. Mutation: read the message with `Extractor::extract`.
    #[test]
    fn a_pull_request_named_without_its_url_is_not_asked_for() {
        let text = format!("before infra#8 or other-org/infra#9 merges, see {PR_A}");
        let messages = vec![message(&format!("{NOW}.000001"), &text)];
        let got: Vec<String> =
            newest_per_pull_request(messages, &extractor(), Instant::from_second(NOW).unwrap())
                .into_iter()
                .map(|(pr, _)| pr.to_string())
                .collect();
        assert_eq!(got, ["example-org/a#1"]);
    }

    /// Reads the real queue from the configured channels: Slack through the connector, then
    /// `gh`. Run by hand with `cargo test -- --ignored the_real_queue`.
    #[tokio::test]
    #[ignore = "reads the real Slack channels and GitHub"]
    #[allow(
        clippy::print_stdout,
        reason = "an ignored smoke test reports what it read to its runner"
    )]
    async fn the_real_queue_reads() {
        let config = Config::load().unwrap();
        let reviews = config.reviews.clone().unwrap();
        let extractor = Extractor::from_config(&config).unwrap();
        let queue = read_queue(
            &crate::util::runner::TokioRunner,
            &reviews,
            &extractor,
            &mut ThreadCache::default(),
            Instant::now(),
        )
        .await
        .unwrap();
        for request in &queue.requests {
            println!(
                "{} by {} (+{} -{}, {} files) asked by {} at {}",
                request.pr,
                request.facts.author,
                request.facts.additions,
                request.facts.deletions,
                request.facts.files.len(),
                request.message.author,
                request.message.ts
            );
        }
        for problem in &queue.problems {
            println!("problem: {problem}");
        }
    }

    fn request(head: &str) -> Request {
        Request {
            pr: PullRequestRef::new("example-org", "infra", 4242).unwrap(),
            message: message("1793300000.000001", "please"),
            facts: github::parse_facts(&view("OPEN", head), "ada").unwrap(),
        }
    }

    fn view(state: &str, head: &str) -> Vec<u8> {
        serde_json::json!({"state": state, "author": {"login": "bo"}, "title": "t",
            "headRefOid": head, "reviews": [], "additions": 1, "deletions": 0, "files": []})
        .to_string()
        .into_bytes()
    }

    fn printed(stdout: &[u8]) -> crate::util::runner::Output {
        crate::util::runner::Output {
            exit: crate::util::runner::Exit::Success,
            stdout: stdout.to_vec(),
            stderr: String::new(),
        }
    }

    /// A pull request asked for only in a thread reply is a request, asked by the reply.
    /// Mutation: leave the thread parents unread (red, no request); drop the replies from the
    /// messages (red, no request).
    #[tokio::test]
    async fn a_request_asked_in_a_thread_is_read() {
        let channel = "Channel: #team (C0ABC123)\n\n\
            === Message from Ada (U0AAA111) at t === \nMessage TS: 1793299000.000001\n\
            > can someone help with access?\n> Thread: 1 replies (latest: t)\n";
        let thread = "Channel: #team (C0ABC123)\n\n--- Reply 1 of 1 ---\n\
            From: Bo (U0BBB222)\nTime: t\nMessage TS: 1793299500.000001\n\
            > here: [the PR](<https://github.com/example-org/infra/pull/4242>)\n";
        let answer = |dump: &str| {
            serde_json::json!({"messages": dump, "pagination_info": "none"}).to_string()
        };
        let runner = crate::util::runner::FakeRunner::new([
            Ok(printed(b"ada\n")),
            Ok(headless::answered_run(slack::READ_TOOL, &answer(channel))),
            Ok(headless::answered_run(slack::THREAD_TOOL, &answer(thread))),
            Ok(printed(&view("OPEN", SHOWN))),
        ]);
        let config = ReviewsConfig {
            channels: vec![ChannelId::parse("C0ABC123").unwrap()],
        };
        let queue = read_queue(
            &runner,
            &config,
            &extractor(),
            &mut ThreadCache::default(),
            Instant::from_second(NOW).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(queue.problems, []);
        let asked: Vec<(String, &str)> = queue
            .requests
            .iter()
            .map(|r| (r.pr.to_string(), r.message.ts.as_str()))
            .collect();
        assert_eq!(
            asked,
            [("example-org/infra#4242".to_owned(), "1793299500.000001")]
        );
    }

    const SHOWN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const PUSHED: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    /// A click approves the commit the card showed and nothing newer: the head is read again
    /// first, and a moved head or a pull request that no longer waits is refused before `gh pr
    /// review` runs. Mutation: skip the head check (the pushed commit is approved), or the
    /// waits check (the merged one is).
    #[tokio::test]
    async fn approve_approves_only_the_commit_the_card_showed() {
        let head = CommitSha::parse(SHOWN).unwrap();
        let runner = crate::util::runner::FakeRunner::new([
            Ok(printed(&view("OPEN", SHOWN))),
            Ok(printed(b"")),
        ]);
        assert_eq!(
            approve(&runner, &request(SHOWN), &head, "ada").await,
            Ok(())
        );
        assert_eq!(
            runner.lines(),
            [
                "gh pr view 4242 --repo example-org/infra --json state,author,title,headRefOid,reviews,additions,deletions,files",
                "gh pr review 4242 --repo example-org/infra --approve",
            ]
        );

        let moved = crate::util::runner::FakeRunner::new([Ok(printed(&view("OPEN", PUSHED)))]);
        assert!(matches!(
            approve(&moved, &request(SHOWN), &head, "ada").await,
            Err(ApproveError::Moved { .. })
        ));
        assert_eq!(moved.lines().len(), 1, "no approval after a moved head");

        let merged = crate::util::runner::FakeRunner::new([Ok(printed(&view("MERGED", SHOWN)))]);
        assert!(matches!(
            approve(&merged, &request(SHOWN), &head, "ada").await,
            Err(ApproveError::NoLongerWaits(_))
        ));
        assert_eq!(
            merged.lines().len(),
            1,
            "no approval of a merged pull request"
        );
    }
}
