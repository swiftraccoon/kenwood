//! Direct Linux Bluetooth Classic streams.

use std::io;
use std::time::Duration;

use bluer::rfcomm::{SocketAddr, Stream};
use tokio::io::AsyncReadExt;

use super::socket::{closed, write_frame};
use super::{BluetoothAddress, RfcommChannel};
use crate::{Transport, TransportError};

/// A Linux RFCOMM socket pinned to one address and channel.
///
/// Opening and reopening each make one 20-second attempt using the system's
/// adapter and pairing policy. This deadline includes waiting for the kernel
/// to report an active RFCOMM connection. Closing drops the socket without
/// disconnecting other profiles. Reads are cancellation-safe. A successful write means the
/// socket accepted every byte. Failure or cancellation during a write retires
/// the socket because a prefix might have been accepted. The caller sets I/O
/// deadlines. An immediate reopen can return
/// [`TransportError::RfcommConnect`] with [`io::ErrorKind::ResourceBusy`].
///
/// ```no_run
/// use kenwood_transport::bluetooth::{RfcommChannel, RfcommTransport};
/// use kenwood_transport::{Transport, TransportError};
///
/// # async fn example() -> Result<(), TransportError> {
/// let mut link = RfcommTransport::connect(
///     "00:11:22:33:44:55".parse()?, RfcommChannel::new(2)?,
/// ).await?;
/// link.close().await?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct RfcommTransport {
    address: BluetoothAddress,
    channel: RfcommChannel,
    stream: Option<Stream>,
}

impl RfcommTransport {
    /// Connect directly without discovery. Cancellation drops the pending socket.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::RfcommConnect`] on timeout or socket failure.
    ///
    /// # Panics
    ///
    /// Requires a Tokio runtime with I/O and time enabled.
    pub async fn connect(
        address: BluetoothAddress,
        channel: RfcommChannel,
    ) -> Result<Self, TransportError> {
        let mut link = Self {
            address,
            channel,
            stream: None,
        };
        link.reopen().await?;
        Ok(link)
    }

    /// Address retained across closes and reconnects.
    #[must_use]
    pub const fn address(&self) -> &BluetoothAddress {
        &self.address
    }

    fn peer(&self) -> Result<SocketAddr, TransportError> {
        let address = self
            .address
            .as_str()
            .replace('-', ":")
            .parse()
            .map_err(|error| {
                TransportError::RfcommConnect(io::Error::new(io::ErrorKind::InvalidInput, error))
            })?;
        Ok(SocketAddr::new(address, self.channel.get()))
    }
}

impl Transport for RfcommTransport {
    fn uses_bluetooth(&self) -> bool {
        true
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        write_frame(&mut self.stream, data).await
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        self.stream
            .as_mut()
            .ok_or_else(closed)?
            .read(buf)
            .await
            .map_err(TransportError::Read)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        self.stream = None;
        std::future::ready(Ok(()))
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        self.stream = None;
        let peer = self.peer()?;
        let pending = async {
            let stream = Stream::connect(peer).await?;
            wait_for_connection(|| stream.as_ref().conn_info().map(drop)).await?;
            Ok(stream)
        };
        self.stream = Some(
            tokio::time::timeout(Duration::from_secs(20), pending)
                .await
                .map_err(|_| TransportError::RfcommConnect(io::ErrorKind::TimedOut.into()))?
                .map_err(TransportError::RfcommConnect)?,
        );
        Ok(())
    }
}

// A writable socket can already report the requested peer while
// RFCOMM_CONNINFO still returns ENOTCONN. Keep the stream private until ready.
async fn wait_for_connection(mut check: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    loop {
        match check() {
            Err(error) if error.kind() == io::ErrorKind::NotConnected => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn pending_connection_waits_for_kernel_readiness()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut checks = 0;
        let start = tokio::time::Instant::now();
        wait_for_connection(|| {
            checks += 1;
            if checks < 3 {
                Err(io::ErrorKind::NotConnected.into())
            } else {
                Ok(())
            }
        })
        .await?;
        assert_eq!(checks, 3, "stopped before readiness");
        assert_eq!(
            start.elapsed(),
            Duration::from_millis(20),
            "unexpected check interval"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn connection_wait_respects_cancellation_and_terminal_errors() {
        let result = tokio::time::timeout(
            Duration::from_millis(25),
            wait_for_connection(|| Err(io::ErrorKind::NotConnected.into())),
        )
        .await;
        assert!(
            result.is_err(),
            "pending socket escaped its deadline: {result:?}"
        );
        let start = tokio::time::Instant::now();
        let result = wait_for_connection(|| Err(io::ErrorKind::ConnectionRefused.into())).await;
        assert!(
            matches!(&result, Err(e) if e.kind() == io::ErrorKind::ConnectionRefused),
            "socket error lost: {result:?}"
        );
        assert!(start.elapsed().is_zero(), "delayed a terminal failure");
    }

    #[tokio::test]
    async fn closed_socket_retains_peer_and_rejects_io() -> Result<(), Box<dyn std::error::Error>> {
        let mut link = RfcommTransport {
            address: "01-23-45-67-89-AB".parse()?,
            channel: RfcommChannel::new(7)?,
            stream: None,
        };
        link.close().await?;
        assert!(
            link.uses_bluetooth(),
            "reopen lost the Bluetooth classification"
        );
        let peer = link.peer()?;
        assert_eq!(
            peer.addr.0,
            [1, 35, 69, 103, 137, 171],
            "address order changed"
        );
        assert_eq!(peer.channel, 7, "channel changed");
        assert!(
            matches!(link.write(b"x").await, Err(TransportError::Disconnected(_))),
            "closed socket accepted a write"
        );
        assert!(
            matches!(
                link.read(&mut [0]).await,
                Err(TransportError::Disconnected(_))
            ),
            "closed socket allowed a read"
        );
        Ok(())
    }
}
