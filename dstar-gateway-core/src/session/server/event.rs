//! Events of a server session and of the endpoint that owns it.

use std::net::SocketAddr;

use crate::header::DstarHeader;
use crate::types::{Callsign, Module, StreamId};
use crate::voice::VoiceFrame;

/// Why a reflector refused a client.
///
/// Every protocol has its own refusal packet, or none; the endpoint picks it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RejectReason {
    /// The reflector has as many clients as it takes.
    Busy,
    /// The station or its address is banned.
    Banned {
        /// Reason for the log.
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
        /// Text for the log.
        message: String,
    },
}

/// What happened to a client of a reflector, the same for every protocol.
///
/// A [`ServerSessionCore`](super::ServerSessionCore) reports links, unlinks
/// and streams. The other events come from the endpoint that owns the
/// sessions, for example `dstar_gateway_server::ProtocolEndpoint`.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ServerEvent {
    /// A client linked to a module. The same client is reported again if it
    /// repeats its request.
    ClientLinked {
        /// Address of the client.
        peer: SocketAddr,
        /// Callsign of the client.
        callsign: Callsign,
        /// Module of the reflector.
        module: Module,
    },
    /// A client ended its link.
    ClientUnlinked {
        /// Address of the client.
        peer: SocketAddr,
    },
    /// A client started a voice stream. An earlier one of the client whose end
    /// did not arrive is over.
    ClientStreamStarted {
        /// Address of the client.
        peer: SocketAddr,
        /// Identifier that the frames and the end of the stream repeat.
        stream_id: StreamId,
        /// Header of the stream.
        header: DstarHeader,
    },
    /// A client sent a frame of its stream.
    ClientStreamFrame {
        /// Address of the client.
        peer: SocketAddr,
        /// Stream that the frame belongs to.
        stream_id: StreamId,
        /// Sequence byte as received.
        seq: u8,
        /// Voice and slow data.
        frame: VoiceFrame,
    },
    /// A client ended its stream.
    ClientStreamEnded {
        /// Address of the client.
        peer: SocketAddr,
        /// Stream that ended.
        stream_id: StreamId,
        /// Sequence byte of the last packet as received. Its bit `0x40` marks
        /// the end.
        seq: u8,
    },
    /// The endpoint refused a link. The client has no session.
    ClientRejected {
        /// Address of the client.
        peer: SocketAddr,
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
    /// The endpoint ended the session of a client that no longer answers or
    /// that cannot be reached.
    ClientEvicted {
        /// Address of the client.
        peer: SocketAddr,
        /// Reason for the log.
        reason: String,
    },
}
