//! Events of a client session.

use std::fmt;
use std::net::SocketAddr;

use crate::diagnostic::Diagnostic;
use crate::header::DstarHeader;
use crate::types::StreamId;
use crate::voice::VoiceFrame;

/// What a client session tells its caller, the same for every protocol.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Event {
    /// The reflector accepted the link.
    Connected {
        /// Address of the reflector.
        peer: SocketAddr,
    },

    /// The link ended, and a running voice stream with it. This is the last
    /// event of a session.
    Disconnected {
        /// Why it ended.
        reason: DisconnectReason,
    },

    /// A keepalive of the reflector arrived: its answer to a poll, or one that it
    /// sent by itself, as `DCS` reflectors do.
    Keepalive {
        /// Address of the reflector.
        peer: SocketAddr,
    },

    /// A voice stream started on the linked module.
    ///
    /// A `DPlus` reflector sends the calls of its other modules, too. A session
    /// reports nothing of them.
    VoiceStart {
        /// Identifier that the frames and the end of the stream repeat.
        stream_id: StreamId,
        /// Who transmits, and along which route.
        header: DstarHeader,
        /// What the decoder noted about the datagram that opened the stream.
        diagnostics: Vec<Diagnostic>,
    },

    /// A frame of the running voice stream.
    VoiceFrame {
        /// Stream that the frame belongs to.
        stream_id: StreamId,
        /// Sequence byte as received. `0..=20` is the frame's place in its
        /// superframe; [`FrameOrder`](crate::FrameOrder) finds gaps and late
        /// frames with it.
        seq: u8,
        /// Voice and slow data.
        frame: VoiceFrame,
    },

    /// The voice stream ended.
    VoiceEnd {
        /// Stream that ended.
        stream_id: StreamId,
        /// Whether the sender ended it.
        reason: VoiceEndReason,
    },
}

/// Why a link ended.
///
/// It prints in words, for a message:
///
/// ```
/// use dstar_gateway_core::DisconnectReason;
///
/// let reason = DisconnectReason::Rejected;
/// assert_eq!(format!("The link ended: {reason}."), "The link ended: the reflector refused it.");
/// ```
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DisconnectReason {
    /// The clock of the caller cannot express the next deadline.
    ClockRange,
    /// The reflector refused the link.
    Rejected,
    /// The station ended the link, and the reflector confirmed it.
    UnlinkAcked,
    /// The reflector ended the link. `ircDDBGateway` does so when it stops, and
    /// `xlxd` when it has not heard the station for too long.
    EndedByReflector,
    /// Nothing came from the reflector for
    /// [`ProtocolKind::inactivity_timeout`](crate::ProtocolKind::inactivity_timeout),
    /// or it did not accept the link within that time.
    KeepaliveInactivity,
    /// The station ended the link, and the reflector did not confirm it within
    /// two seconds. Some `DExtra` reflectors never do.
    DisconnectTimeout,
}

impl fmt::Display for DisconnectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::ClockRange => "the next deadline is out of the clock's range",
            Self::Rejected => "the reflector refused it",
            Self::UnlinkAcked => "the reflector confirmed the end",
            Self::EndedByReflector => "the reflector ended it",
            Self::KeepaliveInactivity => "nothing came from the reflector for too long",
            Self::DisconnectTimeout => "the reflector did not confirm the end",
        })
    }
}

/// Why a voice stream ended.
///
/// It prints in words, for a message:
///
/// ```
/// use dstar_gateway_core::VoiceEndReason;
///
/// let reason = VoiceEndReason::Inactivity;
/// assert_eq!(format!("Stream lost: {reason}."), "Stream lost: its frames stopped coming.");
/// ```
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VoiceEndReason {
    /// The packet that ends a stream arrived.
    Eot,
    /// No frame came for two seconds. A reflector can have another limit.
    Inactivity,
    /// The link of the station ended. Only a reflector reports this; a client
    /// session has [`Event::Disconnected`] for it.
    LinkEnded,
}

impl fmt::Display for VoiceEndReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Eot => "the sender ended it",
            Self::Inactivity => "its frames stopped coming",
            Self::LinkEnded => "the link ended",
        })
    }
}
