//! The control socket: how `conn next`, `prev`, `first` and `last`, bound to keys in the
//! compositor, ask the running server to raise the terminal of a card in the inbox.
//!
//! Only the server holds the inbox, so the command asks it rather than building one. The
//! socket is `serve.sock` in the state directory, which is the user's alone (`0700`), so
//! reaching it takes no token: the directory's mode is the credential, as it is for every
//! other file there. One server holds the state directory's lock, so a socket file found at
//! start is a dead server's and is replaced; the server removes its own when it stops.
//!
//! The exchange is one JSON line each way: a [`Request`], then its reply.

use std::future::Future;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use super::App;
use super::action::{self, Effects, FocusOutcome};
use crate::gist::GistView;
use crate::model::{Walk, Way};
use crate::sessions::windows::{self, session_title};
use crate::util::fs::FILE_MODE;

/// The socket's file name in the state directory.
pub const SOCKET: &str = "serve.sock";

/// The longest request line read; a request is a few words.
const REQUEST_BYTES_MAX: u64 = 1024;
/// How long the server waits after a failed accept before the next.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);
/// How long a client may take to send its request.
const REQUEST_WAIT: Duration = Duration::from_secs(5);
/// How long a client waits for the reply: the server runs the compositor's tool at most three
/// times (the windows, to tell the focused one; the windows again, to find the card's; the focus),
/// each bounded by [`windows::TIMEOUT`], and has a little more to do besides.
const REPLY_WAIT: Duration = windows::TIMEOUT
    .saturating_mul(3)
    .saturating_add(Duration::from_secs(5));

/// What a client asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    /// Raise the terminal of the inbox card after the one whose terminal was focused last.
    Next,
    /// Raise the terminal of the inbox card before the one whose terminal was focused last.
    Previous,
    /// Raise the terminal of the longest waiting inbox card.
    First,
    /// Raise the terminal of the newest inbox card.
    Last,
}

/// Where a walk through the inbox starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    /// Beside the card whose terminal was focused last.
    Focused,
    /// At the end the way begins from: the first card going forward, the last going back.
    End,
}

impl Request {
    /// The walk it asks for: [`Request::First`] is a walk forward from the end, and
    /// [`Request::Last`] one backward.
    fn walk(self) -> (Start, Way) {
        match self {
            Self::Next => (Start::Focused, Way::Next),
            Self::Previous => (Start::Focused, Way::Previous),
            Self::First => (Start::End, Way::Next),
            Self::Last => (Start::End, Way::Previous),
        }
    }
}

/// What the server did about a [`Request`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Reply {
    /// The card's terminal is raised; it is the `ordinal`th of the inbox's `of`, from 1.
    Raised {
        name: String,
        ordinal: usize,
        of: usize,
    },
    /// The inbox holds no card on the human.
    Empty,
    /// No card in the inbox runs in a terminal.
    NoTerminal { of: usize },
    /// The card's terminal could not be raised; `detail` says why.
    NotRaised {
        name: String,
        ordinal: usize,
        of: usize,
        detail: String,
    },
}

impl Reply {
    /// The line the command prints.
    pub fn words(&self) -> String {
        match self {
            Self::Raised { name, ordinal, of } => {
                format!("{name} ({ordinal} of {of} in the inbox)")
            }
            Self::Empty => "The inbox is empty.".to_owned(),
            Self::NoTerminal { of } => format!(
                "None of the {of} card(s) in the inbox runs in a terminal; open them from the page."
            ),
            Self::NotRaised {
                name,
                ordinal,
                of,
                detail,
            } => format!("{name} ({ordinal} of {of} in the inbox): {detail}"),
        }
    }
}

/// Why the control socket could not be served.
#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error("cannot remove the old control socket {}: {source}", path.display())]
    Stale { path: PathBuf, source: io::Error },
    #[error("cannot listen on {}: {source}", path.display())]
    Bind { path: PathBuf, source: io::Error },
}

/// Why a client got no answer.
#[derive(Debug, thiserror::Error)]
pub enum AskError {
    /// No socket, or one nobody listens on: no server runs over the state directory, or the
    /// one that does was started by a conn older than `conn next`.
    #[error(
        "nothing listens at {}: start conn serve, or restart one started before conn had `conn next`",
        path.display()
    )]
    NotServing { path: PathBuf },
    #[error("cannot reach {}: {source}", path.display())]
    Connect { path: PathBuf, source: io::Error },
    #[error("talking to conn serve failed: {0}")]
    Io(#[from] io::Error),
    #[error("conn serve did not answer within {} s", REPLY_WAIT.as_secs())]
    TimedOut,
    /// The server closed the connection without a reply: it was stopping, or did not take the
    /// request (a server older than this conn).
    #[error(
        "conn serve closed the connection without answering; it may be stopping, or older than this conn"
    )]
    NoReply,
    #[error("conn serve answered something that is not a reply: {0}")]
    Malformed(serde_json::Error),
}

/// The control socket, listening; its file is removed when this is dropped.
#[derive(Debug)]
pub struct Control {
    path: PathBuf,
    listener: UnixListener,
}

impl Drop for Control {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.path)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %self.path.display(), "cannot remove the control socket");
        }
    }
}

/// Listens on the state directory's socket. The caller holds the state directory's lock, so a
/// socket file already there is a server's that is gone.
pub fn bind(state_dir: &Path) -> Result<Control, ServeError> {
    let path = state_dir.join(SOCKET);
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(ServeError::Stale { path, source }),
    }
    let listener = UnixListener::bind(&path).map_err(|source| ServeError::Bind {
        path: path.clone(),
        source,
    })?;
    // The directory already keeps others out; the socket says so too, whatever the umask.
    let control = Control { path, listener };
    std::fs::set_permissions(&control.path, std::fs::Permissions::from_mode(FILE_MODE)).map_err(
        |source| ServeError::Bind {
            path: control.path.clone(),
            source,
        },
    )?;
    Ok(control)
}

/// Answers each client until `stopped` settles, each on a task of its own.
pub async fn serve(control: Control, app: App, stopped: impl Future<Output = ()>) {
    tokio::pin!(stopped);
    loop {
        tokio::select! {
            () = &mut stopped => break,
            accepted = control.listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let app = app.clone();
                    tokio::spawn(async move { answer(stream, &app).await });
                }
                Err(error) => {
                    // An error that lasts (no file descriptors left) would otherwise spin.
                    tracing::warn!(%error, "the control socket refused a client");
                    tokio::time::sleep(ACCEPT_PAUSE).await;
                }
            },
        }
    }
    drop(control);
}

/// Reads one request and writes its reply; a request that does not parse, or never comes, is
/// logged and the connection closed.
async fn answer(stream: UnixStream, app: &App) {
    let (reader, mut writer) = stream.into_split();
    let mut line = String::new();
    let read = tokio::time::timeout(
        REQUEST_WAIT,
        BufReader::new(tokio::io::AsyncReadExt::take(reader, REQUEST_BYTES_MAX))
            .read_line(&mut line),
    )
    .await;
    let request = match read {
        Ok(Ok(_)) => serde_json::from_str::<Request>(line.trim()),
        Ok(Err(error)) => {
            tracing::warn!(%error, "cannot read a control request");
            return;
        }
        Err(_) => {
            tracing::warn!("a control client sent no request in time");
            return;
        }
    };
    let reply = match request {
        Ok(request) => {
            let (start, way) = request.walk();
            walk(app, start, way).await
        }
        Err(error) => {
            tracing::warn!(%error, "a control request is not one");
            return;
        }
    };
    let mut text = match serde_json::to_string(&reply) {
        Ok(text) => text,
        Err(error) => {
            tracing::warn!(%error, "cannot write a control reply");
            return;
        }
    };
    text.push('\n');
    if let Err(error) = writer.write_all(text.as_bytes()).await {
        tracing::warn!(%error, "cannot send a control reply");
    }
}

/// Raises the terminal of the card [`crate::model::Model::walk`] picks `way` from `start`. A
/// compositor that cannot say which terminal was focused starts the walk from the end;
/// raising the card then reports the same trouble.
async fn walk(app: &App, start: Start, way: Way) -> Reply {
    let parts = &app.inner;
    // With no card to raise, whichever terminal is focused does not matter: the compositor is
    // not asked.
    match parts.model.read().await.walk(None, way) {
        Walk::Empty => return Reply::Empty,
        Walk::NoTerminal { of } => return Reply::NoTerminal { of },
        Walk::Card { .. } => {}
    }
    let focused = match start {
        Start::Focused => action::last_terminal(&parts.model, &*parts.runner)
            .await
            .ok()
            .flatten(),
        Start::End => None,
    };
    let (session, name, ordinal, of) = {
        let model = parts.model.read().await;
        match model.walk(focused.as_ref(), way) {
            Walk::Empty => return Reply::Empty,
            Walk::NoTerminal { of } => return Reply::NoTerminal { of },
            Walk::Card { entry, ordinal, of } => {
                // Named as the hook titles a session, from the card's own gist: the window
                // shows the same short id, though its headline may be an earlier gist's, the
                // hook having set it at the last prompt.
                let gist = match &entry.gist {
                    GistView::Current(gist) | GistView::Earlier { gist, .. } => {
                        Some(gist.text.as_str())
                    }
                    GistView::Pending | GistView::Failed(_) => None,
                };
                let given = entry
                    .titles
                    .given
                    .as_ref()
                    .map(crate::util::redact::Redacted::as_str);
                let cwd = model
                    .session(&entry.session)
                    .and_then(|view| view.session.cwd.as_deref());
                let name = session_title(given, gist, cwd, &entry.session);
                (entry.session.clone(), name, ordinal, of)
            }
        }
    };
    let effects = Effects {
        handle: &parts.handle,
        model: &parts.model,
        runner: &parts.runner,
        roots: parts.extractor.roots(),
    };
    let detail = match action::focus(&effects, &session).await {
        Ok(FocusOutcome::Focused) => return Reply::Raised { name, ordinal, of },
        Ok(outcome) => outcome.words().1,
        Err(error) => error.to_string(),
    };
    Reply::NotRaised {
        name,
        ordinal,
        of,
        detail,
    }
}

/// Asks the server over `state_dir` to do what `request` says.
pub async fn ask(state_dir: &Path, request: Request) -> Result<Reply, AskError> {
    let path = state_dir.join(SOCKET);
    let stream = UnixStream::connect(&path).await.map_err(|source| {
        // No file, or a file nobody listens on: a server that never ran, or one that died
        // without removing it.
        let absent = matches!(
            source.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
        );
        if absent {
            AskError::NotServing { path: path.clone() }
        } else {
            AskError::Connect {
                path: path.clone(),
                source,
            }
        }
    })?;
    let (reader, mut writer) = stream.into_split();
    let mut line = serde_json::to_string(&request).map_err(AskError::Malformed)?;
    line.push('\n');
    writer.write_all(line.as_bytes()).await?;
    let mut line = String::new();
    let read = tokio::time::timeout(REPLY_WAIT, BufReader::new(reader).read_line(&mut line))
        .await
        .map_err(|_| AskError::TimedOut)??;
    if read == 0 {
        return Err(AskError::NoReply);
    }
    serde_json::from_str(line.trim()).map_err(AskError::Malformed)
}
