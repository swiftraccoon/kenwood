//! Writing to a socket that must not be used after a write that was not
//! finished.

use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::TransportError;

/// Write `data`, and close the socket unless that succeeds.
///
/// The socket leaves its place before the first await. A write that was dropped
/// can have sent a part of `data`, and does not put it back.
pub(super) async fn write_frame<S: AsyncWrite + Unpin>(
    socket: &mut Option<S>,
    data: &[u8],
) -> Result<(), TransportError> {
    let mut stream = socket.take().ok_or_else(closed)?;
    stream
        .write_all(data)
        .await
        .map_err(TransportError::Write)?;
    *socket = Some(stream);
    Ok(())
}

pub(super) fn closed() -> TransportError {
    TransportError::Disconnected(std::io::ErrorKind::NotConnected.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[tokio::test(start_paused = true)]
    async fn partial_socket_write_retires_connection_on_cancel()
    -> Result<(), Box<dyn std::error::Error>> {
        let (stream, mut peer) = tokio::io::duplex(2);
        let mut socket = Some(stream);
        write_frame(&mut socket, b"ok").await?;
        let mut data = [0; 2];
        let _count = peer.read_exact(&mut data).await?;
        assert_eq!(&data, b"ok", "complete write");
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            write_frame(&mut socket, b"partial"),
        )
        .await;
        assert!(result.is_err(), "full buffer should stall the write");
        assert!(socket.is_none(), "cancelled connection remained usable");
        let mut prefix = Vec::new();
        let _count = peer.read_to_end(&mut prefix).await?;
        assert_eq!(prefix, b"pa", "peer should see only the accepted prefix");
        Ok(())
    }
}
