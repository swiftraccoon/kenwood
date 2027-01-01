//! Events of a server session and of the endpoint that owns it.

use std::fmt;
use std::net::SocketAddr;

use crate::header::DstarHeader;
use crate::session::client::VoiceEndReason;
use crate::types::{Callsign, Module, StreamId};
use crate::voice::VoiceFrame;

/// Why a reflector refused a client.
///
/// Every protocol has its own refusal packet, or none; the endpoint picks it.
/// The packet does not tell the reason.
///
/// It prints in words, for a message:
///
/// ```
/// use dstar_gateway_core::RejectReason;
///
/// let reason = RejectReason::MaxClients;
/// assert_eq!(format!("No link for W1AW: {reason}."), "No link for W1AW: the module is full.");
/// ```
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RejectReason {
    /// The reflector has as many clients as it takes.
    Busy,
    /// The station or its address is banned.
    Banned {
        /// Why, in the words that the log gets.
        reason: String,
    },
    /// The reflector has no such module.
    UnknownModule,
    /// The module has as many clients as it takes.
    MaxClients,
    /// A reason of the caller's own.
    Custom {
        /// Number that the caller chose. It is not sent.
        code: u8,
        /// The words that the log gets, before the number.
        message: String,
    },
}

impl fmt::Display for RejectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.pad("the reflector is full"),
            Self::Banned { reason } => f.pad(reason),
            Self::UnknownModule => f.pad("the reflector has no such module"),
            Self::MaxClients => f.pad("the module is full"),
            Self::Custom { code, message } => write!(f, "{message} (code {code})"),
        }
    }
}

/// Why the link of a client to a reflector ended.
///
/// It prints in words, for a message:
///
/// ```
/// use dstar_gateway_core::UnlinkReason;
///
/// let reason = UnlinkReason::Requested;
/// assert_eq!(format!("W1AW is gone: {reason}."), "W1AW is gone: the station ended the link.");
/// ```
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnlinkReason {
    /// The station ended the link.
    Requested,
    /// The station asked for another module or with another callsign, and has
    /// that link now.
    Replaced,
    /// The linked station sent a further link request, and the reflector refused
    /// it.
    Refused,
    /// Nothing came from the station for too long.
    Silent,
    /// Too many packets in a row could not be sent to the station.
    Unreachable,
}

impl fmt::Display for UnlinkReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Requested => "the station ended the link",
            Self::Replaced => "the station asked for another link",
            Self::Refused => "the reflector refused a further request",
            Self::Silent => "nothing came from the station for too long",
            Self::Unreachable => "packets could not be sent to the station",
        })
    }
}

/// What happened to a client of a reflector, the same for every protocol.
///
/// A [`ServerSessionCore`](super::ServerSessionCore) reports what its station
/// sends. What follows from the time or from a decision of the reflector comes
/// from the endpoint that owns the sessions, for example
/// `dstar_gateway_server::ProtocolEndpoint`: refused and removed stations, and
/// streams that nobody hears or that stop without an end.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ServerEvent {
    /// A client linked to a module. A session reports the client again if it
    /// repeats its request; an endpoint does not.
    ClientLinked {
        /// Address of the client.
        peer: SocketAddr,
        /// Callsign of the client.
        callsign: Callsign,
        /// Module of the reflector.
        module: Module,
    },
    /// The link of a client ended.
    ClientUnlinked {
        /// Address of the client.
        peer: SocketAddr,
        /// Callsign of the client.
        callsign: Callsign,
        /// Module of the reflector.
        module: Module,
        /// Why the link ended.
        reason: UnlinkReason,
    },
    /// A client started a voice stream. An earlier one of the client whose end
    /// did not arrive is over; an endpoint reports that before.
    ///
    /// An endpoint reports this, too, when a stream that was
    /// [`Self::ClientStreamUnheard`] is heard from now on.
    ClientStreamStarted {
        /// Address of the client.
        peer: SocketAddr,
        /// Module of the reflector.
        module: Module,
        /// Identifier that the frames and the end of the stream repeat.
        stream_id: StreamId,
        /// Header of the stream.
        header: DstarHeader,
    },
    /// A client sent a frame of its stream.
    ClientStreamFrame {
        /// Address of the client.
        peer: SocketAddr,
        /// Module of the reflector.
        module: Module,
        /// Stream that the frame belongs to.
        stream_id: StreamId,
        /// Sequence byte as received.
        seq: u8,
        /// Voice and slow data.
        frame: VoiceFrame,
    },
    /// The stream of a client ended. A session reports only the end that the
    /// client itself sends, [`VoiceEndReason::Eot`].
    ClientStreamEnded {
        /// Address of the client.
        peer: SocketAddr,
        /// Module of the reflector.
        module: Module,
        /// Stream that ended.
        stream_id: StreamId,
        /// Why it ended.
        reason: VoiceEndReason,
    },
    /// A client started a voice stream that nobody hears, because another
    /// station has the module. Neither its frames nor its end are reported, and
    /// the client is not told.
    ///
    /// The stream is heard as soon as the module is free and the client sends its
    /// header again. In `DCS`, every frame has the header.
    ClientStreamUnheard {
        /// Address of the client.
        peer: SocketAddr,
        /// Module of the reflector.
        module: Module,
        /// Identifier of the stream.
        stream_id: StreamId,
        /// Header of the stream.
        header: DstarHeader,
    },
    /// The endpoint refused a link request.
    ClientRejected {
        /// Address of the station.
        peer: SocketAddr,
        /// Callsign in the request. The first of the two `DPlus` requests has
        /// none.
        callsign: Option<Callsign>,
        /// Module of the reflector in the request. `DPlus` requests have none.
        module: Option<Module>,
        /// Why the endpoint refused it.
        reason: RejectReason,
    },
    /// The endpoint dropped voice of a client that may only listen. The client
    /// is not told.
    VoiceFromReadOnlyDropped {
        /// Address of the client.
        peer: SocketAddr,
        /// Stream of the dropped datagram.
        stream_id: StreamId,
    },
}
