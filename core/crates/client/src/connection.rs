//! An authenticated connection to the local service, and the messages on it.

use std::io;

use crate::frame;
use crate::messages::{CONTRACT, DaemonFile, PROTOCOL, Request, Response, SessionView};
use crate::paths::StatePaths;
use crate::transport::{self, ClientStream};

/// This build: the version, and in a release also the commit it was made from.
/// A surface is built in a repository of its own and finds that repository's commit here, so
/// a service of another build is nothing to act on: what it can do is said by [`CONTRACT`], and
/// whether a newer one was installed by [`installed_service`](crate::installed_service).
pub const BUILD: &str = env!("WEAVR_BUILD");

/// When this build was made, in seconds after the Unix epoch. `None`: it was made by hand.
pub fn built_at() -> Option<u64> {
    env!("WEAVR_BUILT_AT").parse().ok()
}

/// The version number in a build: all that people are shown (`update-2`, V-3).
pub fn number(build: &str) -> &str {
    build.split_once('+').map_or(build, |(number, _)| number)
}

/// The commit in a build; `None` in one made by hand.
pub fn commit(build: &str) -> Option<&str> {
    build.split_once('+').map(|(_, commit)| commit)
}

/// Whether the running service is of another build than the release `installed`: an update
/// replaces the program and leaves the running service, and its sessions, alone. A build made
/// by hand does not know its commit and never says so.
pub fn other_build(installed: &str, running: &str) -> bool {
    installed.contains('+') && installed != running
}

/// Why no connection to the service could be made.
#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("the local service is not running")]
    NotRunning,
    #[error("the running local service has an incompatible version ({daemon_version})")]
    Incompatible { daemon_version: String },
    /// `weavr-core` is neither next to the running program nor where `WEAVR_CORE` says.
    #[error("the program of the local service was not found")]
    ServiceMissing,
    /// The session that asked is answering a question, and may not end others.
    #[error("this session is answering a question")]
    Answering,
    #[error("the local service refused the connection")]
    Rejected,
    #[error("local service connection failed: {0}")]
    Io(#[from] io::Error),
}

/// An authenticated connection to the service.
pub struct Connection {
    pub(crate) stream: ClientStream,
    pub daemon_version: String,
    /// What the service can be asked; see [`Connection::is_older`].
    pub contract: u32,
    /// Sessions lost in an earlier crash; shown once (K-13).
    pub lost: Vec<SessionView>,
}

/// Connects to the running service; [`ConnectError::NotRunning`] if there is none.
pub async fn connect(paths: &StatePaths) -> Result<Connection, ConnectError> {
    if !paths.daemon_file.exists() || !paths.service_alive() {
        return Err(ConnectError::NotRunning);
    }
    let text = std::fs::read(&paths.daemon_file).map_err(|_| ConnectError::NotRunning)?;
    let daemon: DaemonFile = serde_json::from_slice(&text).map_err(|_| ConnectError::NotRunning)?;
    let mut stream = transport::connect_raw(&daemon.endpoint)
        .await
        .map_err(|_| ConnectError::NotRunning)?;
    let hello = Request::Hello {
        protocol: PROTOCOL,
        client_version: BUILD.to_owned(),
        cookie: daemon.cookie.clone(),
    };
    send_control(&mut stream, &hello)
        .await
        .map_err(|_| ConnectError::NotRunning)?;
    match read_control::<_, Response>(&mut stream).await {
        Ok(Response::Welcome {
            daemon_version,
            lost,
            contract,
        }) => Ok(Connection {
            stream,
            daemon_version,
            contract,
            lost,
        }),
        Ok(Response::Rejected { daemon_version, .. }) => {
            Err(ConnectError::Incompatible { daemon_version })
        }
        Ok(other) => Err(ConnectError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unexpected {other:?}"),
        ))),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Err(ConnectError::Rejected),
        Err(e) => Err(ConnectError::Io(e)),
    }
}

/// Stops the running service with the version-independent `Shutdown` message.
pub async fn shutdown(paths: &StatePaths) -> Result<(), ConnectError> {
    if !paths.daemon_file.exists() || !paths.service_alive() {
        return Ok(());
    }
    let text = std::fs::read(&paths.daemon_file).map_err(|_| ConnectError::NotRunning)?;
    let daemon: DaemonFile = serde_json::from_slice(&text).map_err(|_| ConnectError::NotRunning)?;
    let mut stream = transport::connect_raw(&daemon.endpoint).await?;
    send_control(
        &mut stream,
        &Request::Shutdown {
            cookie: daemon.cookie,
        },
    )
    .await?;
    // The service may close the connection right after replying.
    match read_control::<_, Response>(&mut stream).await {
        Ok(Response::Stopped) | Err(_) => Ok(()),
        Ok(Response::Error { code }) if code == "answering_question" => {
            Err(ConnectError::Answering)
        }
        Ok(other) => Err(ConnectError::Io(io::Error::other(format!(
            "unexpected {other:?}"
        )))),
    }
}

impl Connection {
    /// Whether the service may lack something this surface asks for. Another build alone is no
    /// reason to say anything: the two are updated and released apart.
    pub fn is_older(&self) -> bool {
        self.contract < CONTRACT
    }

    /// Sends a request and waits for its answer.
    pub async fn call(&mut self, request: Request) -> Result<Response, ConnectError> {
        send_control(&mut self.stream, &request).await?;
        Ok(read_control(&mut self.stream).await?)
    }
}

/// Sends one control message.
pub async fn send_control<S: tokio::io::AsyncWrite + Unpin>(
    stream: &mut S,
    message: &impl serde::Serialize,
) -> io::Result<()> {
    let payload =
        serde_json::to_vec(message).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    frame::write_frame(stream, frame::FrameKind::Control, &payload).await
}

/// Reads one control message.
pub async fn read_control<S: tokio::io::AsyncRead + Unpin, T: serde::de::DeserializeOwned>(
    stream: &mut S,
) -> io::Result<T> {
    match frame::read_frame(stream).await? {
        (frame::FrameKind::Control, payload) => serde_json::from_slice(&payload)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a control frame",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_is_a_number_and_a_commit() {
        assert_eq!(number("1.0.2+7c1b31b"), "1.0.2");
        assert_eq!(commit("1.0.2+7c1b31b"), Some("7c1b31b"));
        assert_eq!((number("1.0.2"), commit("1.0.2")), ("1.0.2", None));
    }

    #[test]
    fn a_release_notices_a_service_of_another_build() {
        assert!(other_build("0.1.0+7c1b31b", "0.1.0+9c7c432"));
        assert!(
            other_build("0.1.0+7c1b31b", "0.1.0"),
            "from before builds were noted"
        );
        assert!(!other_build("0.1.0+7c1b31b", "0.1.0+7c1b31b"));
        assert!(
            !other_build("0.1.0", "0.1.0+7c1b31b"),
            "a build made by hand"
        );
    }
}
