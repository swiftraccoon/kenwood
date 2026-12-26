//! What a program needs from anything that sends and receives packets.

use ax25_codec::Ax25Packet;
use kenwood_transport::Transport;

use crate::error::KissLinkError;
use crate::link::KissLink;
use crate::received::Received;

/// Something that sends and receives AX.25 packets: a [`KissLink`], or a radio
/// in KISS mode.
///
/// Code that takes any `PacketPort` works with every modem. Implement it for a
/// modem of your own, such as one that does not speak KISS.
///
/// ```
/// use kiss_link::{PacketPort, Received};
///
/// /// Prints every packet that comes in.
/// async fn print_packets<P: PacketPort>(port: &mut P) -> Result<(), P::Error> {
///     loop {
///         if let Received::Packet(packet) = port.receive().await? {
///             println!("{packet}");
///         }
///     }
/// }
/// ```
///
/// # Dropped calls
///
/// A future of [`flush`](Self::flush) or [`receive`](Self::receive) can be
/// dropped at any time, and an implementation must keep to this. The modem
/// still gets every packet whole, once and in the order of the queue, and no
/// received packet is lost.
pub trait PacketPort: Send {
    /// Why the port cannot be used any more. An error is final.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Puts a packet behind those that wait to be sent.
    ///
    /// # Errors
    ///
    /// Returns an error if the port has failed or was ended. The packet is not
    /// in the queue then.
    fn queue_packet(&mut self, packet: &Ax25Packet) -> Result<(), Self::Error>;

    /// Waits until the modem has every packet of the queue.
    ///
    /// # Errors
    ///
    /// Returns an error if the port fails or has failed.
    fn flush(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Waits for the next packet from the modem, however long that takes.
    ///
    /// This sends the packets of the queue first.
    ///
    /// # Errors
    ///
    /// Returns an error if the port fails, has failed or was ended.
    fn receive(&mut self) -> impl Future<Output = Result<Received, Self::Error>> + Send;
}

impl<T: Transport + 'static> PacketPort for KissLink<T> {
    type Error = KissLinkError;

    fn queue_packet(&mut self, packet: &Ax25Packet) -> Result<(), Self::Error> {
        self.queue_packet(packet)
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        self.flush().await
    }

    async fn receive(&mut self) -> Result<Received, Self::Error> {
        self.receive().await
    }
}
