//! Bluetooth connections on Linux.

use std::io;
use std::time::Duration;

use bluer::rfcomm::{SocketAddr, Stream};
use tokio::io::AsyncReadExt;

use super::socket::{closed, write_frame};
use super::{BluetoothAddress, RfcommChannel};
use crate::{Transport, TransportError};

/// A Bluetooth connection on Linux, to one channel of one device.
///
/// It uses a socket of the kernel, so no `/dev/rfcomm0` is needed. Pair the
/// device first. You must know the channel, because this type does not ask the
/// device for its services.
///
/// A finished write means that the socket has taken all bytes. A write that
/// fails or is dropped closes the socket, because the device can have a part of
/// the command. Reads wait without a deadline.
///
/// [`close`](Transport::close) drops the socket. Other connections to the
/// device, such as sound, stay open. [`reopen`](Transport::reopen) connects to
/// the same address and channel.
///
/// ```no_run
/// use kenwood_transport::Transport;
/// use kenwood_transport::bluetooth::{RfcommChannel, RfcommTransport};
///
/// # async fn example() -> Result<(), kenwood_transport::TransportError> {
/// let address = "00:11:22:33:44:55".parse()?;
/// let mut device = RfcommTransport::connect(address, RfcommChannel::new(2)?).await?;
/// device.write(b"PING\r").await?;
/// device.close().await?;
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
    /// Connect to a channel of a device.
    ///
    /// This is one attempt of up to 20 seconds. Dropping the future ends it.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::RfcommConnect`] with the error of the socket.
    /// [`io::ErrorKind::TimedOut`] means that the 20 seconds have passed. Shortly
    /// after a connection was closed, a new one can fail with
    /// [`io::ErrorKind::ResourceBusy`]: wait a moment and try again.
    ///
    /// # Panics
    ///
    /// Panics outside a Tokio runtime with I/O and time.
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

    /// Return the address of the device.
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

/// Ask every 10 ms whether the kernel has the connection.
///
/// A socket can be writable and name its peer while `RFCOMM_CONNINFO` still
/// returns `ENOTCONN`.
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
