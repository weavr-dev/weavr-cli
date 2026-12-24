//! Speaking to Weavr's local service: where it keeps its state, how it is found and started, and
//! the messages it answers. Every surface on this computer (command line, terminal interface,
//! desktop app) uses this crate and decides nothing itself: the service does (WR-ARC-02).
//!
//! A [`Connection`] answers one [`Request`] at a time. [`Connection::attach`] turns it into the
//! view of one session, so a surface keeps another connection for everything else. The calls
//! need a Tokio runtime with its input/output and time enabled.
//!
//! The running service may be older than the surface: an update leaves it, and its sessions,
//! alone. It answers a request it does not know with the code `unsupported_request`, one from
//! before [`CONTRACT`] with `invalid_request`; [`Connection::is_older`] says so beforehand.
//!
//! ```no_run
//! use weavr_client::{AttachEvent, Request, Response, StatePaths, connect_or_start};
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let paths = StatePaths::resolve()?;
//! // `weavr-core` is looked for next to the running program, and started if none runs.
//! let program = std::env::current_exe()?;
//! let mut service = connect_or_start(&paths, &program).await?;
//!
//! let reply = service.call(Request::ListSessions).await?;
//! let Response::Sessions { sessions } = reply else {
//!     return Err(format!("unexpected: {reply:?}").into());
//! };
//! let Some(session) = sessions.first() else {
//!     return Ok(());
//! };
//!
//! // A view: first the screen as it is, then everything the session writes.
//! let view = connect_or_start(&paths, &program).await?;
//! let (_, mut output, mut input) = view.attach(&session.id, 120, 32).await?.into_split();
//! input.send_input(b"echo hello\r").await?;
//! input.resize(100, 30).await?;
//! while let Ok(event) = output.next_event().await {
//!     match event {
//!         AttachEvent::Snapshot(bytes) | AttachEvent::Output(bytes) => drop(bytes), // draw it
//!         AttachEvent::Resized { .. } => {}
//!         AttachEvent::Ended { .. } => break,
//!     }
//! }
//!
//! // Closing a view leaves the session running; this ends it.
//! let target = session.id.clone();
//! service.call(Request::Terminate { target }).await?;
//! # Ok(())
//! # }
//! ```

mod account;
mod attach;
mod computer;
mod connection;
pub mod frame;
mod grants;
pub mod messages;
mod paths;
mod platform;
mod search;
mod start;
pub mod transport;
mod watched;

pub use account::{Account, account_file, is_safe_address, load_account};
pub use attach::{AttachError, AttachEvent, AttachReader, AttachWriter, Attached};
pub use computer::{now_ms, user_home};
pub use connection::{
    BUILD, ConnectError, Connection, built_at, commit, connect, number, other_build, read_control,
    send_control, shutdown,
};
pub use grants::{Held, grants_file, held_grants, question_ends};
pub use messages::{
    AgentAnswer, AgentView, Asker, CONTRACT, DaemonFile, FeatureView, GoingOnView, LinkState,
    OtherTool, PROTOCOL, PairCode, PairState, RelayError, RemoteBrowser, RemoteConnected,
    RemoteCut, RemoteStatus, Request, Response, SessionView, ShareWhat, UpdateView, WentOn,
    WorkspaceView,
};
pub use paths::StatePaths;
pub use search::{find, installed, search_path};
pub use start::{
    UPDATE_ALONE, WITH_PARENT, connect_or_start, installed_service, run_service, update_alone,
};
pub use watched::{QuestionView, QuestionWait, QuestionWay, StageView};

/// How long the service lets the relay take over one call. A surface that stops waiting for the
/// service waits longer than that, to hear what came of it.
pub const RELAY_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);
