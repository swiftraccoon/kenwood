//! The packets of all protocols.

use crate::diagnostic::DiagnosticSink;
use crate::types::{Callsign, Module, ProtocolKind, RepeaterIdentity};

use super::voice::VoicePacket;
use super::{DecodeError, dcs, dextra, dplus};

/// Packet between a station and a reflector, as it arrived.
///
/// The bytes do not tell who sent it: a reflector returns polls and, in
/// `DPlus`, [`Self::Link1`] and [`Self::Unlink`] unchanged.
///
/// Callsigns keep their received bytes, whatever they are, except that of the
/// `station` in the packets of `DExtra` and `DCS` that link and unlink: it is
/// checked, because the link belongs to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Packet {
    /// First link request of `DPlus`, which names nobody, or its confirmation.
    Link1,

    /// Second link request of `DPlus`. Some reflectors accept it by returning
    /// it.
    Link2 {
        /// Callsign of the station.
        callsign: Callsign,
    },

    /// Answer of a `DPlus` reflector to the second link request.
    Link2Reply {
        /// What the reflector answers.
        result: Link2Result,
    },

    /// Link request of `DExtra` or `DCS`.
    Link {
        /// The station and the module of it that shall be linked.
        station: RepeaterIdentity,
        /// The module of the reflector to link to.
        reflector_module: Module,
        /// Whether the station asks for [`Self::Unlinked`] when the link ends.
        /// `DCS` stations never do: their reflectors answer with
        /// [`Self::LinkNak`].
        wants_unlinked: bool,
    },

    /// A `DExtra` or `DCS` reflector accepts a link request.
    LinkAck {
        /// The station of the request.
        station: RepeaterIdentity,
        /// The module of the request.
        reflector_module: Module,
    },

    /// A `DExtra` or `DCS` reflector refuses a link request or, without a
    /// module, confirms the end of a link.
    LinkNak {
        /// The station of the request.
        station: RepeaterIdentity,
        /// The module of the request, if it was a link request.
        reflector_module: Option<Module>,
    },

    /// The sender ends a link. In `DPlus`, also the confirmation.
    Unlink {
        /// Who is named: a station names itself. A reflector names the station,
        /// itself with the module of the link, or nobody. `DPlus` packets have
        /// no name.
        station: Option<RepeaterIdentity>,
    },

    /// A `DExtra` reflector confirms the end of a link. It names nobody.
    Unlinked,

    /// Keepalive.
    Poll(Poll),

    /// Part of a voice stream.
    Voice(VoicePacket),
}

impl Packet {
    /// Reads a datagram of `protocol`.
    ///
    /// Voice packets with unusual flags or numbers are read too, and reported to
    /// `diagnostics`.
    ///
    /// # Errors
    ///
    /// [`DecodeError`] tells why the datagram is no packet of the protocol.
    ///
    /// ```
    /// use dstar_gateway_core::codec::{Packet, dplus};
    /// use dstar_gateway_core::{NullSink, ProtocolKind};
    ///
    /// let packet = Packet::decode(ProtocolKind::DPlus, &dplus::LINK1, &mut NullSink)?;
    /// assert_eq!(packet, Packet::Link1);
    /// # Ok::<(), dstar_gateway_core::codec::DecodeError>(())
    /// ```
    pub fn decode(
        protocol: ProtocolKind,
        datagram: &[u8],
        diagnostics: &mut dyn DiagnosticSink,
    ) -> Result<Self, DecodeError> {
        let packet = match protocol {
            ProtocolKind::DPlus => dplus::decode(datagram),
            ProtocolKind::DExtra => dextra::decode(datagram),
            ProtocolKind::Dcs => dcs::decode(datagram),
        }?;
        if let Self::Voice(voice) = &packet {
            voice.diagnose(protocol, diagnostics);
        }
        Ok(packet)
    }
}

/// Answer of a `DPlus` reflector to the second link request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Link2Result {
    /// `OKRW`: the station is linked.
    Accept,
    /// `BUSY`: the station is refused.
    Busy,
    /// Another word.
    Unknown {
        /// The word.
        reply: [u8; 4],
    },
}

/// Keepalive of a protocol.
///
/// A station polls every [`ProtocolKind::poll_interval`], and the reflector
/// returns the same bytes. `DCS` reflectors also send a packet of their own
/// ([`dcs::encode_keepalive`]), in which both callsigns contain the module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Poll {
    /// `DPlus`: names nobody.
    DPlus,
    /// `DExtra`: names its sender.
    DExtra {
        /// Callsign of the sender.
        callsign: Callsign,
    },
    /// `DCS`: names both sides.
    Dcs {
        /// Callsign of the station.
        callsign: Callsign,
        /// Callsign of the reflector.
        reflector: Callsign,
    },
}

impl Poll {
    /// The poll of a station: 3, 9 or 17 bytes.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match *self {
            Self::DPlus => dplus::POLL.to_vec(),
            Self::DExtra { callsign } => dextra::poll(callsign).to_vec(),
            Self::Dcs {
                callsign,
                reflector,
            } => dcs::poll(callsign, reflector).to_vec(),
        }
    }

    /// Callsign of the station, which `DPlus` does not name.
    #[must_use]
    pub const fn callsign(&self) -> Option<Callsign> {
        match *self {
            Self::DPlus => None,
            Self::DExtra { callsign } | Self::Dcs { callsign, .. } => Some(callsign),
        }
    }
}
