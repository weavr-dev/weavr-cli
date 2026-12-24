//! Attaching a view to a running session (`weavr session attach`, K-10).

mod ended;
pub mod prefix;
pub mod terminal;

use std::io::{IsTerminal, Read, Write};
use std::time::Duration;

use tokio::sync::mpsc;

use crate::commands::{
    EXIT_REFUSED, EXIT_USAGE, Outcome, failure, interactive, resolve_target, unexpected,
};
use crate::ipc::{AttachError, AttachEvent, AttachReader, AttachWriter, Connection, Response};
use crate::messages::Messages;
use prefix::{PrefixAction, PrefixFilter};
use weavr_types::SessionState;

/// How often the view checks whether the terminal changed size (K-11).
const SIZE_POLL: Duration = Duration::from_millis(250);
const CLEAR: &[u8] = b"\x1b[2J\x1b[H";

enum End {
    Detached,
    Ended(Option<i32>),
    ConnectionLost,
}

/// `weavr session attach <target>`.
pub(crate) async fn run(mut conn: Connection, m: &Messages, target: &str) -> Outcome {
    if !interactive() || !std::io::stdout().is_terminal() {
        return Err(failure(EXIT_USAGE, m.get("error.attach_needs_terminal")));
    }
    let (cols, rows) = terminal::size();
    let attached = match resolve_target(&mut conn, m, target).await {
        Ok(session) => conn
            .attach(&session.id, cols, rows)
            .await
            .map_err(|e| match e {
                AttachError::Refused(Response::Error { code }) if code == "answering_question" => {
                    failure(EXIT_REFUSED, m.get("error.answering_only"))
                }
                e => unexpected(m, e),
            })?,
        // No running session; one that ended is known only when attaching.
        Err(missing) => match conn.attach(target, cols, rows).await {
            Ok(attached) => attached,
            Err(_) => return Err(missing),
        },
    };
    let (session, reader, writer) = attached.into_split();
    if session.state != SessionState::Running {
        return ended::print(reader, m, &session).await;
    }
    let end = {
        let _raw = terminal::RawTerminal::enter().map_err(|e| unexpected(m, e))?;
        pump(reader, writer, (cols, rows)).await
    };
    let alias = session.alias.as_str();
    match end {
        End::Detached => println!("{}", m.fmt("session.detached", &[("alias", alias)])),
        End::Ended(code) => println!("{}", ended::line(m, alias, code)),
        End::ConnectionLost => {
            eprintln!("{}", m.fmt("session.connection_lost", &[("alias", alias)]))
        }
    }
    Ok(())
}

/// Moves bytes between the user's terminal and the session until detach or exit.
async fn pump(mut reader: AttachReader, mut writer: AttachWriter, mut size: (u16, u16)) -> End {
    let mut out = std::io::stdout();
    // Neither reading frames nor reading the keyboard can sit in a `select!` branch.
    let (events_tx, mut events) = mpsc::channel(256);
    let event_task = tokio::spawn(async move {
        while let Ok(event) = reader.next_event().await {
            let last = matches!(event, AttachEvent::Ended { .. });
            if events_tx.send(event).await.is_err() || last {
                return;
            }
        }
    });
    let (keys_tx, mut keys) = mpsc::channel::<Vec<u8>>(256);
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 1024];
        while let Ok(n) = stdin.read(&mut buf) {
            if n == 0 || keys_tx.blocking_send(buf[..n].to_vec()).is_err() {
                return;
            }
        }
    });
    let mut prefix = PrefixFilter::default();
    let mut tick = tokio::time::interval(SIZE_POLL);
    let end = loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(AttachEvent::Snapshot(bytes)) => {
                    let _ = out.write_all(CLEAR).and_then(|()| out.write_all(&bytes)).and_then(|()| out.flush());
                }
                Some(AttachEvent::Output(bytes)) => {
                    let _ = out.write_all(&bytes).and_then(|()| out.flush());
                }
                // This window's terminal keeps its own size; the screen that follows is cut.
                Some(AttachEvent::Resized { .. }) => {}
                Some(AttachEvent::Ended { exit_code, .. }) => break End::Ended(exit_code),
                None => break End::ConnectionLost,
            },
            pressed = keys.recv() => {
                let Some(bytes) = pressed else { break End::Detached };
                let mut detach = false;
                for action in prefix.feed(&bytes) {
                    match action {
                        PrefixAction::Forward(bytes) => {
                            if writer.send_input(&bytes).await.is_err() {
                                detach = true;
                            }
                        }
                        PrefixAction::Detach => detach = true,
                    }
                }
                if detach {
                    break End::Detached;
                }
            }
            _ = tick.tick() => {
                let now = terminal::size();
                if now != size {
                    size = now;
                    if writer.resize(size.0, size.1).await.is_err() {
                        break End::ConnectionLost;
                    }
                }
            }
        }
    };
    event_task.abort();
    end
}
