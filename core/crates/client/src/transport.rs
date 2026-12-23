//! The client's end of the local endpoint: a randomly named pipe on Windows, an owner-only
//! socket on Unix (K-1).

use std::io;

#[cfg(windows)]
pub type ClientStream = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(unix)]
pub type ClientStream = tokio::net::UnixStream;

/// Opens the endpoint named in `daemon.json`, without introducing itself.
#[cfg(windows)]
pub async fn connect_raw(endpoint: &str) -> io::Result<ClientStream> {
    /// All pipe instances are busy; the client retries.
    const ERROR_PIPE_BUSY: i32 = 231;
    let mut attempts = 0;
    loop {
        match tokio::net::windows::named_pipe::ClientOptions::new().open(endpoint) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempts < 100 => {
                attempts += 1;
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            other => return other,
        }
    }
}

/// Opens the endpoint named in `daemon.json`, without introducing itself.
#[cfg(unix)]
pub async fn connect_raw(endpoint: &str) -> io::Result<ClientStream> {
    tokio::net::UnixStream::connect(endpoint).await
}
