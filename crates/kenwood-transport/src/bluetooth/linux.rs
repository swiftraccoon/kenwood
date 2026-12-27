//! Bluetooth connections on Linux.

use std::io;
use std::time::Duration;

use bluer::l2cap::{self, SeqPacket};
use bluer::rfcomm::{SocketAddr, Stream};
use bluer::{Address, AddressType};
use tokio::io::AsyncReadExt;

use super::socket::{closed, write_frame};
use super::{BluetoothAddress, RfcommChannel, sdp};
use crate::{Transport, TransportError};

/// How long connecting to a device, or asking for its services, may take.
const BUDGET: Duration = Duration::from_secs(20);

/// The L2CAP channel on which a device answers questions about its services.
const SERVICE_DISCOVERY: u16 = 1;

/// More than the longest packet of an answer: a header of five bytes, and as
/// many as a length of two bytes can tell.
const PACKET_ROOM: usize = 0x1_0010;

/// A Bluetooth connection on Linux, to one channel of one device.
///
/// It uses a socket of the kernel, so no `/dev/rfcomm0` is needed. Pair the
/// device first. [`serial_port_channel`](Self::serial_port_channel) asks it for
/// the channel of its serial port.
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

    /// Ask a device for the channel of its service Serial Port (UUID 0x1101).
    ///
    /// The channel can change, for example with the firmware of the device, so ask
    /// before each connection. This takes up to 20 seconds, on a connection of its
    /// own that is closed afterwards. Dropping the future ends it.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::RfcommConnect`] with the error of the socket.
    /// [`io::ErrorKind::TimedOut`] means that the 20 seconds have passed,
    /// [`io::ErrorKind::NotFound`] that the device has no such service, or several,
    /// and [`io::ErrorKind::InvalidData`] that its answer cannot be read.
    ///
    /// # Panics
    ///
    /// Panics outside a Tokio runtime with I/O and time.
    pub async fn serial_port_channel(
        address: &BluetoothAddress,
    ) -> Result<RfcommChannel, TransportError> {
        let device = device(address)?;
        within_budget(async {
            let services = services(device).await?;
            let channels = sdp::channels(&services).ok_or_else(unreadable)?;
            only_channel(&channels)
        })
        .await
    }

    /// Return the address of the device.
    #[must_use]
    pub const fn address(&self) -> &BluetoothAddress {
        &self.address
    }

    fn peer(&self) -> Result<SocketAddr, TransportError> {
        Ok(SocketAddr::new(device(&self.address)?, self.channel.get()))
    }
}

/// `address` as the sockets take it.
fn device(address: &BluetoothAddress) -> Result<Address, TransportError> {
    let address = address.as_str().replace('-', ":").parse();
    address.map_err(|error| {
        TransportError::RfcommConnect(io::Error::new(io::ErrorKind::InvalidInput, error))
    })
}

/// The list with the protocols of every serial port of a device.
async fn services(device: Address) -> io::Result<Vec<u8>> {
    let address = l2cap::SocketAddr::new(device, AddressType::BrEdr, SERVICE_DISCOVERY);
    let socket = SeqPacket::connect(address).await?;
    wait_for_connection(|| socket.as_ref().conn_info().map(drop)).await?;
    let mut packet = vec![0; PACKET_ROOM];
    let mut list = Vec::new();
    let mut continuation = Vec::new();
    for number in 1..=u16::MAX {
        let _length = socket.send(&sdp::question(number, &continuation)).await?;
        let length = socket.recv(&mut packet).await?;
        let received = packet.get(..length).unwrap_or_default();
        let part = sdp::part(received, number).ok_or_else(unreadable)?;
        list.extend(part.list);
        if part.continuation.is_empty() {
            return Ok(list);
        }
        continuation = part.continuation;
    }
    Err(unreadable())
}

/// The channel, if there is exactly one.
fn only_channel(channels: &[RfcommChannel]) -> io::Result<RfcommChannel> {
    let reason = match channels {
        [channel] => return Ok(*channel),
        [] => "the device has no service Serial Port".to_owned(),
        several => {
            let several: Vec<String> = several.iter().map(ToString::to_string).collect();
            format!(
                "the device has several serial ports, on the channels {}",
                several.join(", ")
            )
        }
    };
    Err(io::Error::new(io::ErrorKind::NotFound, reason))
}

fn unreadable() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "the list of services of the device cannot be read",
    )
}

/// Wait for `work` for at most [`BUDGET`].
async fn within_budget<T>(work: impl Future<Output = io::Result<T>>) -> Result<T, TransportError> {
    tokio::time::timeout(BUDGET, work)
        .await
        .unwrap_or_else(|_elapsed| Err(io::ErrorKind::TimedOut.into()))
        .map_err(TransportError::RfcommConnect)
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
        // On the heap. The compiler limits how deep futures can be nested, and a
        // program waits for this one deep inside its own.
        self.stream = Some(Box::pin(within_budget(pending)).await?);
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

    #[test]
    fn the_serial_port_has_to_be_the_only_one() -> Result<(), Box<dyn std::error::Error>> {
        let [first, second] = [RfcommChannel::new(3)?, RfcommChannel::new(27)?];
        assert_eq!(only_channel(&[second])?, second, "one serial port");
        for (channels, expected) in [
            (vec![], "no service Serial Port"),
            (vec![first, second], "on the channels 3, 27"),
        ] {
            let result = only_channel(&channels);
            assert!(
                matches!(&result, Err(error) if error.kind() == io::ErrorKind::NotFound
                    && error.to_string().contains(expected)),
                "{channels:?}: {result:?}"
            );
        }
        Ok(())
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
