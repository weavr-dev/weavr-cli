//! Framing (K-3): 4-byte big-endian length, 1-byte kind, payload; at most 1 MiB.

use std::io;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Largest accepted payload.
pub const MAX_PAYLOAD: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// A JSON request or response.
    Control = 0,
    /// Process output bytes.
    Output = 1,
    /// Keyboard input bytes.
    Input = 2,
    /// Escape sequences that redraw a whole screen.
    Snapshot = 3,
}

impl TryFrom<u8> for FrameKind {
    type Error = io::Error;
    fn try_from(value: u8) -> io::Result<FrameKind> {
        match value {
            0 => Ok(FrameKind::Control),
            1 => Ok(FrameKind::Output),
            2 => Ok(FrameKind::Input),
            3 => Ok(FrameKind::Snapshot),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown frame kind {other}"),
            )),
        }
    }
}

fn too_large(len: usize) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("frame of {len} bytes exceeds {MAX_PAYLOAD}"),
    )
}

pub async fn write_frame<W: AsyncWrite + Unpin>(
    w: &mut W,
    kind: FrameKind,
    payload: &[u8],
) -> io::Result<()> {
    if payload.len() > MAX_PAYLOAD {
        return Err(too_large(payload.len()));
    }
    let len = u32::try_from(payload.len()).map_err(|_| too_large(payload.len()))?;
    let mut buf = Vec::with_capacity(5 + payload.len());
    buf.extend_from_slice(&len.to_be_bytes());
    buf.push(kind as u8);
    buf.extend_from_slice(payload);
    w.write_all(&buf).await?;
    w.flush().await
}

pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<(FrameKind, Vec<u8>)> {
    let mut header = [0u8; 5];
    r.read_exact(&mut header).await?;
    let len = usize::try_from(u32::from_be_bytes([
        header[0], header[1], header[2], header[3],
    ]))
    .unwrap_or(usize::MAX);
    if len > MAX_PAYLOAD {
        return Err(too_large(len));
    }
    let kind = FrameKind::try_from(header[4])?;
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).await?;
    Ok((kind, payload))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[tokio::test]
    async fn frame_round_trips_each_kind() {
        let (mut a, mut b) = tokio::io::duplex(4096);
        for (kind, payload) in [
            (FrameKind::Control, b"{\"type\":\"ListSessions\"}".to_vec()),
            (FrameKind::Output, "çıktı".as_bytes().to_vec()),
            (FrameKind::Input, vec![0x02, b'd']),
            (FrameKind::Snapshot, Vec::new()),
        ] {
            write_frame(&mut a, kind, &payload).await.unwrap();
            assert_eq!(read_frame(&mut b).await.unwrap(), (kind, payload));
        }
    }

    #[tokio::test]
    async fn oversized_frame_is_rejected() {
        let (mut a, mut b) = tokio::io::duplex(64);
        let len = u32::try_from(MAX_PAYLOAD + 1).unwrap();
        a.write_all(&len.to_be_bytes()).await.unwrap();
        a.write_all(&[0]).await.unwrap();
        let err = read_frame(&mut b).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        let err = write_frame(&mut a, FrameKind::Output, &vec![0; MAX_PAYLOAD + 1])
            .await
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn unknown_kind_is_rejected() {
        let (mut a, mut b) = tokio::io::duplex(64);
        a.write_all(&0u32.to_be_bytes()).await.unwrap();
        a.write_all(&[9]).await.unwrap();
        assert_eq!(
            read_frame(&mut b).await.unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
