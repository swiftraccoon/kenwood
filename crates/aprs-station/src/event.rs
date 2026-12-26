//! What a station reports.

use aprs::{AprsData, AprsError, AprsMessage, DigipeaterQueue, DirectMessageAddressee, MessageId};
use ax25_codec::Ax25Packet;
use kiss_link::NoPacket;

/// What [`AprsStation::next_event`](crate::AprsStation::next_event) returns: a
/// packet that came in, or something that the station did.
///
/// A packet is one event, whatever it says. What the station makes of it
/// follows as events of their own.
#[expect(
    clippy::large_enum_variant,
    reason = "most events are packets, and each is moved once"
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StationEvent {
    /// A packet came in.
    PacketReceived {
        /// The packet as it was received, with its sender and its path.
        packet: Ax25Packet,
        /// What it says: a position, a message, weather and so on, or why it
        /// cannot be read.
        data: Result<AprsData, AprsError>,
    },
    /// The modem sent something that is no packet, for example a damaged frame.
    /// The station goes on.
    NoPacket(NoPacket),
    /// A message to this station came, for the first time.
    ///
    /// A copy of it is acknowledged again, and makes only the event
    /// [`PacketReceived`](Self::PacketReceived). A message without a number is a
    /// copy if the same one came less than 30 seconds ago.
    MessageReceived {
        /// Who wrote it, as [`queue_message`](crate::AprsStation::queue_message)
        /// takes it for an answer.
        ///
        /// The sender of the packet is another station if a gateway passed the
        /// message on from the Internet. The writer can have a name there that is
        /// no address on the radio, such as `N0CALL-WX`.
        from: DirectMessageAddressee,
        /// The message.
        message: AprsMessage,
    },
    /// A message of
    /// [`queue_message`](crate::AprsStation::queue_message) was sent, for the
    /// first time or once more.
    MessageSent {
        /// The message.
        id: MessageId,
        /// How often it was sent by now.
        times: u8,
    },
    /// The receiver has acknowledged a message.
    MessageDelivered(MessageId),
    /// The receiver has rejected a message. It is not sent again.
    MessageRejected(MessageId),
    /// Nobody has acknowledged a message, and it is not sent again.
    MessageGivenUp(MessageId),
    /// The digipeater has passed on a packet. This is the packet that was sent,
    /// with its new path.
    PacketRelayed(Ax25Packet),
    /// The digipeater has no room for the packet of the last
    /// [`PacketReceived`](Self::PacketReceived), and does not pass it on.
    DigipeaterFull(DigipeaterQueue),
    /// The station has sent its position to a station that asked for it.
    QueryAnswered {
        /// The station that asked.
        to: DirectMessageAddressee,
    },
}
