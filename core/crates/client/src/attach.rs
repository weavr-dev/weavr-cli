//! A connection that shows one session: its screen, its output and the keys typed into it.

use std::io;

use weavr_types::Continues;

use crate::connection::{Connection, read_control, send_control};
use crate::frame;
use crate::messages::{Request, Response, SessionView};
use crate::transport::ClientStream;

/// What an attached view receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachEvent {
    /// Redraws the whole screen. The first one brings recent history along, for an empty view.
    /// Each later one, after the view fell behind or got another size, has the screen alone and
    /// is written over what the view shows: a new, empty view would lose its history.
    Snapshot(Vec<u8>),
    Output(Vec<u8>),
    /// The terminal has another size than this view asked for, or this view's again. The
    /// screen in the new size follows.
    Resized {
        cols: u16,
        rows: u16,
        by_browser: bool,
    },
    Ended {
        exit_code: Option<i32>,
        continues: Option<Continues>,
    },
}

/// The service did not attach the view.
#[derive(Debug, thiserror::Error)]
pub enum AttachError {
    #[error("the service refused to attach: {0:?}")]
    Refused(Response),
    #[error("attach failed: {0}")]
    Io(#[from] io::Error),
}

/// A view attached to one session.
pub struct Attached {
    pub session: SessionView,
    reader: AttachReader,
    writer: AttachWriter,
}

pub struct AttachReader {
    inner: tokio::io::ReadHalf<ClientStream>,
}

pub struct AttachWriter {
    inner: tokio::io::WriteHalf<ClientStream>,
}

impl Attached {
    pub fn into_split(self) -> (SessionView, AttachReader, AttachWriter) {
        (self.session, self.reader, self.writer)
    }

    pub async fn next_event(&mut self) -> io::Result<AttachEvent> {
        self.reader.next_event().await
    }

    pub async fn send_input(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writer.send_input(bytes).await
    }

    pub async fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        self.writer.resize(cols, rows).await
    }
}

impl AttachReader {
    /// Not cancel-safe: run it in its own task rather than in a `select!` branch.
    pub async fn next_event(&mut self) -> io::Result<AttachEvent> {
        loop {
            match frame::read_frame(&mut self.inner).await? {
                (frame::FrameKind::Snapshot, bytes) => return Ok(AttachEvent::Snapshot(bytes)),
                (frame::FrameKind::Output, bytes) => return Ok(AttachEvent::Output(bytes)),
                (frame::FrameKind::Control, payload) => match serde_json::from_slice(&payload) {
                    Ok(Response::Ended {
                        exit_code,
                        continues,
                    }) => {
                        return Ok(AttachEvent::Ended {
                            exit_code,
                            continues,
                        });
                    }
                    Ok(Response::Resized {
                        cols,
                        rows,
                        by_browser,
                    }) => {
                        return Ok(AttachEvent::Resized {
                            cols,
                            rows,
                            by_browser,
                        });
                    }
                    _ => {}
                },
                (frame::FrameKind::Input, _) => {}
            }
        }
    }
}

impl AttachWriter {
    pub async fn send_input(&mut self, bytes: &[u8]) -> io::Result<()> {
        for piece in bytes.chunks(frame::MAX_PAYLOAD) {
            frame::write_frame(&mut self.inner, frame::FrameKind::Input, piece).await?;
        }
        Ok(())
    }

    pub async fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        send_control(&mut self.inner, &Request::Resize { cols, rows }).await
    }
}

impl Connection {
    /// Turns this connection into a view of `target`; size of the view in cells.
    pub async fn attach(
        mut self,
        target: &str,
        cols: u16,
        rows: u16,
    ) -> Result<Attached, AttachError> {
        send_control(
            &mut self.stream,
            &Request::Attach {
                target: target.to_owned(),
                cols,
                rows,
            },
        )
        .await?;
        match read_control::<_, Response>(&mut self.stream).await? {
            Response::Session { session } => {
                let (reader, writer) = tokio::io::split(self.stream);
                Ok(Attached {
                    session: *session,
                    reader: AttachReader { inner: reader },
                    writer: AttachWriter { inner: writer },
                })
            }
            other => Err(AttachError::Refused(other)),
        }
    }
}
