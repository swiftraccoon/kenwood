// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later
//
// This is an independent implementation of public wire behavior. Protocol
// facts were cross-checked against BrandMeister go-brandmeister, DigestPlay's
// Rewind.h, and DJ4CK's pyspot_rx; no source code from those projects is
// incorporated here.

#![doc = include_str!("../README.md")]

use checked_newtype::{checked_integer_traits, forward_formats};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub use wire::{
    ControlOctet, FeatureId, PacketFlags, PollFlags, PollKind, PollState, RemoteId, ServiceCode,
    ServiceOptions, TransportSequence, WireDmrId,
};

mod codec;
mod wire;

/// The first eight bytes of every datagram.
pub const SIGNATURE: [u8; 8] = *b"REWIND01";
/// Length of the envelope before the payload, in bytes.
pub const HEADER_LEN: usize = 18;
/// UDP port of a master server for the service Open DMR Terminal.
pub const DEFAULT_OPEN_TERMINAL_PORT: u16 = 54_006;
/// Longest datagram that the codec reads or writes, in bytes.
///
/// It is the longest IPv4 packet (65,535 bytes, [RFC 791]) without the shortest
/// IP header (20) and the UDP header (8, [RFC 768]). The limit is the same for
/// IPv6.
///
/// [RFC 791]: https://www.rfc-editor.org/rfc/rfc791.html#section-3.1
/// [RFC 768]: https://www.rfc-editor.org/rfc/rfc768.html
pub const MAX_DATAGRAM_LEN: usize = 65_507;
/// Longest payload in bytes: [`MAX_DATAGRAM_LEN`] without the envelope.
pub const MAX_PAYLOAD_LEN: usize = MAX_DATAGRAM_LEN - HEADER_LEN;
/// Length of the digest that answers a challenge, in bytes.
pub const AUTHENTICATION_LEN: usize = 32;
/// Length of a [`FullLinkControl`], in bytes.
pub const FULL_LINK_CONTROL_LEN: usize = 12;
/// Length of the voice in one packet, in bytes: three AMBE+2 frames of 9 bytes,
/// which are 60 ms.
pub const DMR_AUDIO_LEN: usize = 27;
/// Length of a [`SuperHeader`], in bytes.
pub const SUPER_HEADER_LEN: usize = 32;

/// A session code without a name in [`SessionType`].
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct UnknownSessionType(u32);

impl UnknownSessionType {
    /// Accept any code that has no name.
    ///
    /// # Errors
    ///
    /// Returns [`CodecError::KnownSessionType`] for 5 and 7.
    pub const fn new(raw: u32) -> Result<Self, CodecError> {
        if matches!(raw, 5 | 7) {
            Err(CodecError::KnownSessionType { raw })
        } else {
            Ok(Self(raw))
        }
    }

    /// Return the code.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

checked_integer_traits!(UnknownSessionType, u32, get, CodecError);

/// Kind of a call, in a [`Subscription`] and in a [`SuperHeader`].
///
/// Four bytes on the wire. Every code has exactly one value here, so reading
/// and writing it returns the same code:
///
/// ```
/// use dmr_rewind_core::SessionType;
///
/// assert_eq!(SessionType::from_raw(7), SessionType::GroupVoice);
/// let other = SessionType::from_raw(0x1234);
/// assert!(matches!(other, SessionType::Unknown(_)));
/// assert_eq!(other.as_raw(), 0x1234);
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SessionType {
    /// Private voice call, code 5.
    PrivateVoice,
    /// Voice call to a talkgroup, code 7.
    GroupVoice,
    /// Any other code.
    Unknown(UnknownSessionType),
}

impl SessionType {
    /// Name a code; one without a name becomes [`Self::Unknown`].
    #[must_use]
    pub const fn from_raw(raw: u32) -> Self {
        match raw {
            5 => Self::PrivateVoice,
            7 => Self::GroupVoice,
            value => Self::Unknown(UnknownSessionType(value)),
        }
    }

    /// Return the code.
    #[must_use]
    pub const fn as_raw(self) -> u32 {
        match self {
            Self::PrivateVoice => 5,
            Self::GroupVoice => 7,
            Self::Unknown(value) => value.get(),
        }
    }
}

impl From<u32> for SessionType {
    fn from(raw: u32) -> Self {
        Self::from_raw(raw)
    }
}

impl From<SessionType> for u32 {
    fn from(value: SessionType) -> Self {
        value.as_raw()
    }
}

/// A six-bit opcode without a name in [`FullLinkControlType`].
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct UnknownFullLinkControlType(u8);

impl UnknownFullLinkControlType {
    /// Accept an opcode from 1 to 63 other than 3.
    ///
    /// # Errors
    ///
    /// Returns [`CodecError::InvalidFlco`] for 0 (group voice), 3 (private
    /// voice) and values above 63.
    pub const fn new(flco: u8) -> Result<Self, CodecError> {
        if flco > 0x3f || matches!(flco, 0 | 3) {
            Err(CodecError::InvalidFlco { flco })
        } else {
            Ok(Self(flco))
        }
    }

    /// Return the opcode.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(UnknownFullLinkControlType, u8, get, CodecError);

/// Kind of a call, from the opcode (FLCO) of its [`FullLinkControl`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FullLinkControlType {
    /// Group voice, opcode 0.
    Group,
    /// Private voice, opcode 3.
    Private,
    /// Any other opcode.
    Unknown(UnknownFullLinkControlType),
}

impl FullLinkControlType {
    /// Name the opcode in the low six bits of a control octet.
    ///
    /// The upper two bits are ignored; [`ControlOctet`] says what they are.
    #[must_use]
    pub const fn from_flco(flco: u8) -> Self {
        match flco & 0x3f {
            0 => Self::Group,
            3 => Self::Private,
            value => Self::Unknown(UnknownFullLinkControlType(value)),
        }
    }

    /// Return the opcode, 0 to 63.
    #[must_use]
    pub const fn as_flco(self) -> u8 {
        match self {
            Self::Group => 0,
            Self::Private => 3,
            Self::Unknown(value) => value.get(),
        }
    }
}

impl From<FullLinkControlType> for u8 {
    fn from(value: FullLinkControlType) -> Self {
        value.as_flco()
    }
}

/// A DMR ID of 24 bits, as a [`FullLinkControl`] has it.
///
/// Every value up to [`Self::MAX`] is accepted, zero included, whether or not
/// it is assigned to a station or a talkgroup. The IDs in other packets have 32
/// bits, see [`WireDmrId`].
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DmrId(u32);

impl DmrId {
    /// The largest ID, 16,777,215.
    pub const MAX: Self = Self(0x00ff_ffff);

    /// Accept an ID that fits 24 bits.
    ///
    /// # Errors
    ///
    /// Returns [`CodecError::DmrIdOutOfRange`] above [`Self::MAX`].
    pub const fn new(value: u32) -> Result<Self, CodecError> {
        if value <= Self::MAX.get() {
            Ok(Self(value))
        } else {
            Err(CodecError::DmrIdOutOfRange { value })
        }
    }

    /// Return the ID.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

checked_integer_traits!(DmrId, u32, get, CodecError);
forward_formats!(DmrId, get: Display);

/// Who calls whom, in twelve bytes of a voice header or a terminator.
///
/// The two DMR IDs are big-endian, unlike the other numbers of the protocol.
///
/// ```
/// use dmr_rewind_core::{FullLinkControl, FullLinkControlType};
///
/// let bytes = [0, 0, 0, 0x00, 0x00, 0x5b, 0x2f, 0x52, 0x32, 0, 0, 0];
/// let control = FullLinkControl::from_bytes(bytes);
/// assert_eq!(control.call_type(), FullLinkControlType::Group);
/// assert_eq!(control.destination_id.get(), 91);
/// assert_eq!(control.source_id.get(), 3_101_234);
/// assert_eq!(control.to_bytes(), bytes);
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FullLinkControl {
    /// Byte 0: opcode (FLCO) and two flags.
    pub flco: ControlOctet,
    /// Byte 1: feature set.
    pub feature_id: FeatureId,
    /// Byte 2: service options.
    pub service_options: ServiceOptions,
    /// Bytes 3 to 5: DMR ID of the called station or talkgroup, big-endian.
    pub destination_id: DmrId,
    /// Bytes 6 to 8: DMR ID of the calling station, big-endian.
    pub source_id: DmrId,
    /// Bytes 9 to 11, kept as they are.
    pub tail: [u8; 3],
}

impl FullLinkControl {
    /// Read the twelve bytes. Every content is accepted.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; FULL_LINK_CONTROL_LEN]) -> Self {
        let [
            flco,
            feature_id,
            service_options,
            destination_1,
            destination_2,
            destination_3,
            source_1,
            source_2,
            source_3,
            tail_1,
            tail_2,
            tail_3,
        ] = bytes;

        Self {
            flco: ControlOctet::new(flco),
            feature_id: FeatureId::new(feature_id),
            service_options: ServiceOptions::from_bits(service_options),
            destination_id: DmrId(u32::from_be_bytes([
                0,
                destination_1,
                destination_2,
                destination_3,
            ])),
            source_id: DmrId(u32::from_be_bytes([0, source_1, source_2, source_3])),
            tail: [tail_1, tail_2, tail_3],
        }
    }

    /// Name the opcode in [`Self::flco`].
    #[must_use]
    pub const fn call_type(self) -> FullLinkControlType {
        self.flco.call_type()
    }

    /// Write the twelve bytes.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; FULL_LINK_CONTROL_LEN] {
        let [_, destination_1, destination_2, destination_3] =
            self.destination_id.get().to_be_bytes();
        let [_, source_1, source_2, source_3] = self.source_id.get().to_be_bytes();
        let [tail_1, tail_2, tail_3] = self.tail;

        [
            self.flco.get(),
            self.feature_id.get(),
            self.service_options.bits(),
            destination_1,
            destination_2,
            destination_3,
            source_1,
            source_2,
            source_3,
            tail_1,
            tail_2,
            tail_3,
        ]
    }
}

impl From<[u8; FULL_LINK_CONTROL_LEN]> for FullLinkControl {
    fn from(bytes: [u8; FULL_LINK_CONTROL_LEN]) -> Self {
        Self::from_bytes(bytes)
    }
}

impl From<FullLinkControl> for [u8; FULL_LINK_CONTROL_LEN] {
    fn from(value: FullLinkControl) -> Self {
        value.to_bytes()
    }
}

/// Subtype of a DMR data packet: 0 to 15 without 1 and 2.
///
/// The packets with subtype 1 and 2 have a name in [`PacketType`]:
/// `DmrVoiceHeader` and `DmrTerminator`.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DmrDataSubtype(u8);

impl DmrDataSubtype {
    /// Accept a subtype from 0 to 15 other than 1 and 2.
    ///
    /// # Errors
    ///
    /// Returns [`CodecError::InvalidDataSubtype`] for any other value.
    pub const fn new(subtype: u8) -> Result<Self, CodecError> {
        if subtype > 15 || matches!(subtype, 1 | 2) {
            Err(CodecError::InvalidDataSubtype { subtype })
        } else {
            Ok(Self(subtype))
        }
    }

    /// Return the subtype.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(DmrDataSubtype, u8, get, CodecError);

/// Subtype of a DMR audio packet, 0 to 6.
///
/// The packet with subtype 7 is [`PacketType::DmrEmbeddedData`].
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DmrAudioSubtype(u8);

impl DmrAudioSubtype {
    /// Accept a subtype from 0 to 6.
    ///
    /// # Errors
    ///
    /// Returns [`CodecError::InvalidAudioSubtype`] for values above 6.
    pub const fn new(subtype: u8) -> Result<Self, CodecError> {
        if subtype <= 6 {
            Ok(Self(subtype))
        } else {
            Err(CodecError::InvalidAudioSubtype { subtype })
        }
    }

    /// Return the subtype.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(DmrAudioSubtype, u8, get, CodecError);

/// A packet code without a name in [`PacketType`].
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct UnknownPacketType(u16);

impl UnknownPacketType {
    /// Accept a code that has no name.
    ///
    /// # Errors
    ///
    /// Returns [`CodecError::KnownPacketType`] when [`PacketType::from_raw`]
    /// has a name for the code.
    pub const fn new(raw: u16) -> Result<Self, CodecError> {
        if matches!(PacketType::from_raw(raw), PacketType::Unknown(_)) {
            Ok(Self(raw))
        } else {
            Err(CodecError::KnownPacketType { raw })
        }
    }

    /// Return the code.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

checked_integer_traits!(UnknownPacketType, u16, get, CodecError);

/// What a packet is, from the type code of its envelope.
///
/// [`Payload`] has the content. Every code has exactly one value here, so
/// reading and writing it returns the same code:
///
/// ```
/// use dmr_rewind_core::{DmrAudioSubtype, PacketType};
///
/// let voice = PacketType::DmrAudio(DmrAudioSubtype::new(4)?);
/// assert_eq!(PacketType::from_raw(0x0924), voice);
/// assert_eq!(voice.as_raw(), 0x0924);
/// assert_eq!(PacketType::from_raw(0xbeef).as_raw(), 0xbeef);
/// # Ok::<(), dmr_rewind_core::CodecError>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PacketType {
    /// Keepalive, with or without version data (`0x0000`).
    KeepAlive,
    /// End of the session (`0x0001`).
    Close,
    /// Challenge of the server (`0x0002`).
    Challenge,
    /// Digest that answers a challenge (`0x0003`).
    Authentication,
    /// Redirection to another server (`0x0008`).
    Redirection,
    /// Text report (`0x0100`).
    Report,
    /// Busy notice (`0x0200`).
    BusyNotice,
    /// Address notice (`0x0201`).
    AddressNotice,
    /// Binding notice (`0x0202`).
    BindingNotice,
    /// Kairos external-server data (`0x0800`).
    ExternalServer,
    /// Kairos remote-control data (`0x0801`).
    RemoteControl,
    /// Kairos SNMP trap (`0x0802`).
    SnmpTrap,
    /// Hytera peer data (`0x0810`).
    PeerData,
    /// Hytera RDAC data (`0x0811`).
    RdacData,
    /// Hytera media data (`0x0812`).
    MediaData,
    /// Application configuration (`0x0900`).
    Configuration,
    /// Request for the calls of a target, or its confirmation (`0x0901`).
    Subscription,
    /// End of a subscription, or its confirmation (`0x0902`).
    Cancelling,
    /// Poll of the state of a session (`0x0903`).
    SessionPoll,
    /// Voice header with full link control (`0x0911`).
    DmrVoiceHeader,
    /// Terminator of the voice, empty or with full link control (`0x0912`).
    DmrTerminator,
    /// Other DMR data: `0x0910` plus the subtype, up to `0x091f`.
    DmrData(DmrDataSubtype),
    /// Voice: `0x0920` plus the subtype, up to `0x0926`.
    DmrAudio(DmrAudioSubtype),
    /// Embedded data of the voice (`0x0927`).
    DmrEmbeddedData,
    /// Super-header, the two sides of a call (`0x0928`).
    SuperHeader,
    /// Application failure (`0x0929`).
    Failure,
    /// Idle state of a terminal (`0x0a00`).
    TerminalIdle,
    /// Attachment of a terminal (`0x0a02`).
    TerminalAttach,
    /// Detachment of a terminal (`0x0a03`).
    TerminalDetach,
    /// Wakeup of a terminal (`0x0a04`).
    TerminalWakeup,
    /// Text message (`0x0a10`).
    MessageText,
    /// Status of a text message (`0x0a11`).
    MessageStatus,
    /// Location report (`0x0a20`).
    LocationReport,
    /// Location request (`0x0a21`).
    LocationRequest,
    /// Any other code.
    Unknown(UnknownPacketType),
}

impl PacketType {
    /// Name a type code; one without a name becomes [`Self::Unknown`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        match raw {
            0x0000 => Self::KeepAlive,
            0x0001 => Self::Close,
            0x0002 => Self::Challenge,
            0x0003 => Self::Authentication,
            0x0008 => Self::Redirection,
            0x0100 => Self::Report,
            0x0200 => Self::BusyNotice,
            0x0201 => Self::AddressNotice,
            0x0202 => Self::BindingNotice,
            0x0800 => Self::ExternalServer,
            0x0801 => Self::RemoteControl,
            0x0802 => Self::SnmpTrap,
            0x0810 => Self::PeerData,
            0x0811 => Self::RdacData,
            0x0812 => Self::MediaData,
            0x0900 => Self::Configuration,
            0x0901 => Self::Subscription,
            0x0902 => Self::Cancelling,
            0x0903 => Self::SessionPoll,
            0x0911 => Self::DmrVoiceHeader,
            0x0912 => Self::DmrTerminator,
            0x0910..=0x091f => {
                let [subtype, _] = (raw - 0x0910).to_le_bytes();
                Self::DmrData(DmrDataSubtype(subtype))
            }
            0x0920..=0x0926 => {
                let [subtype, _] = (raw - 0x0920).to_le_bytes();
                Self::DmrAudio(DmrAudioSubtype(subtype))
            }
            0x0927 => Self::DmrEmbeddedData,
            0x0928 => Self::SuperHeader,
            0x0929 => Self::Failure,
            0x0a00 => Self::TerminalIdle,
            0x0a02 => Self::TerminalAttach,
            0x0a03 => Self::TerminalDetach,
            0x0a04 => Self::TerminalWakeup,
            0x0a10 => Self::MessageText,
            0x0a11 => Self::MessageStatus,
            0x0a20 => Self::LocationReport,
            0x0a21 => Self::LocationRequest,
            value => Self::Unknown(UnknownPacketType(value)),
        }
    }

    /// Return the type code.
    #[must_use]
    pub const fn as_raw(self) -> u16 {
        match self {
            Self::KeepAlive => 0x0000,
            Self::Close => 0x0001,
            Self::Challenge => 0x0002,
            Self::Authentication => 0x0003,
            Self::Redirection => 0x0008,
            Self::Report => 0x0100,
            Self::BusyNotice => 0x0200,
            Self::AddressNotice => 0x0201,
            Self::BindingNotice => 0x0202,
            Self::ExternalServer => 0x0800,
            Self::RemoteControl => 0x0801,
            Self::SnmpTrap => 0x0802,
            Self::PeerData => 0x0810,
            Self::RdacData => 0x0811,
            Self::MediaData => 0x0812,
            Self::Configuration => 0x0900,
            Self::Subscription => 0x0901,
            Self::Cancelling => 0x0902,
            Self::SessionPoll => 0x0903,
            Self::DmrVoiceHeader => 0x0911,
            Self::DmrTerminator => 0x0912,
            Self::DmrData(subtype) => 0x0910 + subtype.get() as u16,
            Self::DmrAudio(subtype) => 0x0920 + subtype.get() as u16,
            Self::DmrEmbeddedData => 0x0927,
            Self::SuperHeader => 0x0928,
            Self::Failure => 0x0929,
            Self::TerminalIdle => 0x0a00,
            Self::TerminalAttach => 0x0a02,
            Self::TerminalDetach => 0x0a03,
            Self::TerminalWakeup => 0x0a04,
            Self::MessageText => 0x0a10,
            Self::MessageStatus => 0x0a11,
            Self::LocationReport => 0x0a20,
            Self::LocationRequest => 0x0a21,
            Self::Unknown(value) => value.get(),
        }
    }
}

impl From<u16> for PacketType {
    fn from(raw: u16) -> Self {
        Self::from_raw(raw)
    }
}

impl From<PacketType> for u16 {
    fn from(value: PacketType) -> Self {
        value.as_raw()
    }
}

/// The envelope of a packet, as [`Packet::header`] returns it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Header {
    /// What the packet is.
    pub packet_type: PacketType,
    /// Flags of the packet.
    pub flags: PacketFlags,
    /// Sequence number of the packet.
    pub sequence: TransportSequence,
    /// Length of the payload, in bytes.
    pub payload_len: u16,
}

/// The ten bytes of a call sign in a [`SuperHeader`].
///
/// Every content and padding is accepted and kept.
///
/// ```
/// use dmr_rewind_core::Callsign;
///
/// let call = Callsign::from_bytes(*b"W1AW  \0\0\0\0");
/// assert_eq!(call.to_trimmed_lossy(), "W1AW");
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Callsign([u8; 10]);

impl Callsign {
    /// Take the bytes as received.
    #[must_use]
    pub const fn from_bytes(raw: [u8; 10]) -> Self {
        Self(raw)
    }

    /// Return the bytes as received.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; 10] {
        self.0
    }

    /// Return the text before the first NUL, without whitespace at its end.
    ///
    /// Bytes that are not UTF-8 become the replacement character U+FFFD.
    #[must_use]
    pub fn to_trimmed_lossy(self) -> String {
        let end = self
            .0
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(self.0.len());
        let bytes = self.0.get(..end).unwrap_or_default();
        String::from_utf8_lossy(bytes).trim_end().to_owned()
    }
}

impl From<[u8; 10]> for Callsign {
    fn from(raw: [u8; 10]) -> Self {
        Self::from_bytes(raw)
    }
}

impl From<Callsign> for [u8; 10] {
    fn from(value: Callsign) -> Self {
        value.to_bytes()
    }
}

impl AsRef<[u8; 10]> for Callsign {
    fn as_ref(&self) -> &[u8; 10] {
        &self.0
    }
}

/// How a program names itself in a keepalive.
///
/// The description takes at most [`MAX_PAYLOAD_LEN`] less five bytes.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct VersionData {
    /// Bytes 0 to 3: the number of the program or of its user.
    pub remote_id: RemoteId,
    /// Byte 4: the service that the program asks for.
    pub service: ServiceCode,
    /// The bytes after these: name and version of the program.
    pub description: Vec<u8>,
}

/// The calls that a program asks for or no longer wants, in eight bytes.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Subscription {
    /// Bytes 0 to 3: group or private calls.
    pub session_type: SessionType,
    /// Bytes 4 to 7: DMR ID of the called station or talkgroup.
    pub target: WireDmrId,
}

/// A poll of the state of a session: four numbers of 32 bits.
///
/// The codec keeps the numbers and gives them no meaning.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SessionPoll {
    /// Bytes 0 to 3: what is polled.
    pub kind: PollKind,
    /// Bytes 4 to 7: flags.
    pub flags: PollFlags,
    /// Bytes 8 to 11: the DMR ID that is polled.
    pub number: WireDmrId,
    /// Bytes 12 to 15: state of the session.
    pub state: PollState,
}

/// The two sides of a call with their call signs, in 32 bytes.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SuperHeader {
    /// Bytes 0 to 3: group or private call.
    pub session_type: SessionType,
    /// Bytes 4 to 7: DMR ID of the calling station, or zero.
    pub source_id: WireDmrId,
    /// Bytes 8 to 11: DMR ID of the called station or talkgroup, or zero.
    pub target_id: WireDmrId,
    /// Bytes 12 to 21: call sign of the calling station.
    pub source_call: Callsign,
    /// Bytes 22 to 31: call sign of the called station or talkgroup.
    pub target_call: Callsign,
}

/// Content of a packet.
///
/// Each variant belongs to the [`PacketType`] of the same name, `Busy` to
/// `BusyNotice` and `Opaque` to every type that has no variant here.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum Payload {
    /// How the sender names itself, or `None` in an empty confirmation.
    KeepAlive(Option<VersionData>),
    /// End of the session, without content.
    Close,
    /// The bytes that [`authentication_digest`] needs.
    Challenge(Vec<u8>),
    /// The result of [`authentication_digest`].
    Authentication([u8; AUTHENTICATION_LEN]),
    /// The bytes of a redirection.
    Redirection(Vec<u8>),
    /// The bytes of a text report.
    Report(Vec<u8>),
    /// The bytes of a notice that the server is busy.
    Busy(Vec<u8>),
    /// The wanted calls, or `None` in an empty confirmation.
    Subscription(Option<Subscription>),
    /// The calls no longer wanted, or `None`, which confirms a request or ends
    /// all subscriptions.
    Cancelling(Option<Subscription>),
    /// Poll of the state of a session.
    SessionPoll(SessionPoll),
    /// Who calls whom.
    DmrVoiceHeader(FullLinkControl),
    /// Who called whom, or `None` in an empty terminator. Both occur in practice.
    DmrTerminator(Option<FullLinkControl>),
    /// Three AMBE+2 frames of 9 bytes, together 60 ms of voice.
    DmrAudio([u8; DMR_AUDIO_LEN]),
    /// The embedded data of the voice, of any length.
    DmrEmbeddedData(Vec<u8>),
    /// Who calls whom, with call signs.
    SuperHeader(SuperHeader),
    /// The bytes of an application failure.
    Failure(Vec<u8>),
    /// The bytes of any other packet.
    Opaque(Vec<u8>),
}

/// One datagram: an envelope of 18 bytes and the content.
///
/// | Offset | Bytes | Field |
/// | --- | --- | --- |
/// | 0 | 8 | [`SIGNATURE`] |
/// | 8 | 2 | [`PacketType`] |
/// | 10 | 2 | [`PacketFlags`] |
/// | 12 | 4 | [`TransportSequence`] |
/// | 16 | 2 | length of the payload |
/// | 18 | n | [`Payload`] |
///
/// Numbers are little-endian, apart from the DMR IDs of a [`FullLinkControl`].
///
/// ```
/// use dmr_rewind_core::{Packet, PacketFlags, PacketType, Payload};
///
/// let packet = Packet::new(
///     PacketType::Close,
///     PacketFlags::NONE,
///     3.into(),
///     Payload::Close,
/// )?;
/// let datagram = packet.to_bytes();
/// assert_eq!(datagram, b"REWIND01\x01\0\0\0\x03\0\0\0\0\0");
/// assert_eq!(Packet::from_bytes(&datagram)?, packet);
/// # Ok::<(), dmr_rewind_core::CodecError>(())
/// ```
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Packet {
    header: Header,
    payload: Payload,
}

impl Packet {
    /// Make a packet of its parts.
    ///
    /// # Errors
    ///
    /// Returns [`CodecError::PayloadTypeMismatch`] when `payload` belongs to
    /// another packet type, and [`CodecError::PayloadTooLong`] above
    /// [`MAX_PAYLOAD_LEN`].
    pub fn new(
        packet_type: PacketType,
        flags: PacketFlags,
        sequence: TransportSequence,
        payload: Payload,
    ) -> Result<Self, CodecError> {
        let payload_len = codec::validate_and_measure(packet_type, &payload)?;
        let payload_len = u16::try_from(payload_len).map_err(|_| CodecError::PayloadTooLong {
            actual: payload_len,
            maximum: MAX_PAYLOAD_LEN,
        })?;

        Ok(Self {
            header: Header {
                packet_type,
                flags,
                sequence,
                payload_len,
            },
            payload,
        })
    }

    /// Read one complete datagram.
    ///
    /// # Errors
    ///
    /// | Error | When |
    /// | --- | --- |
    /// | [`CodecError::DatagramTooShort`] | below [`HEADER_LEN`] |
    /// | [`CodecError::DatagramTooLong`] | above [`MAX_DATAGRAM_LEN`] |
    /// | [`CodecError::InvalidSignature`] | the first bytes are not [`SIGNATURE`] |
    /// | [`CodecError::TruncatedPayload`] | the payload is shorter than declared |
    /// | [`CodecError::TrailingBytes`] | the payload is longer than declared |
    /// | [`CodecError::InvalidPayloadLength`] | the packet type needs another length |
    pub fn from_bytes(datagram: &[u8]) -> Result<Self, CodecError> {
        codec::decode(datagram)
    }

    /// Write the datagram.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        codec::encode(self)
    }

    /// Return a copy of the envelope.
    #[must_use]
    pub const fn header(&self) -> Header {
        self.header
    }

    /// Return the content.
    #[must_use]
    pub const fn payload(&self) -> &Payload {
        &self.payload
    }

    /// Take the packet apart, without a copy of the payload.
    #[must_use]
    pub fn into_parts(self) -> (Header, Payload) {
        (self.header, self.payload)
    }

    /// Take the content out, without a copy of it.
    #[must_use]
    pub fn into_payload(self) -> Payload {
        self.payload
    }
}

impl TryFrom<&[u8]> for Packet {
    type Error = CodecError;

    /// The same as [`Self::from_bytes`].
    fn try_from(bytes: &[u8]) -> Result<Self, Self::Error> {
        Self::from_bytes(bytes)
    }
}

/// Why a datagram, a packet or a value was refused.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum CodecError {
    /// The datagram is shorter than the envelope.
    #[error("datagram has {actual} bytes; at least {minimum} required")]
    DatagramTooShort {
        /// Length of the datagram.
        actual: usize,
        /// Length that is needed.
        minimum: usize,
    },
    /// The datagram is longer than [`MAX_DATAGRAM_LEN`].
    #[error("datagram has {actual} bytes; maximum is {maximum}")]
    DatagramTooLong {
        /// Length of the datagram.
        actual: usize,
        /// The limit.
        maximum: usize,
    },
    /// The first eight bytes are not [`SIGNATURE`].
    #[error("invalid REWIND signature")]
    InvalidSignature,
    /// The datagram ends before the declared end of the payload.
    #[error("payload declares {declared} bytes but only {actual} are present")]
    TruncatedPayload {
        /// Length in the envelope.
        declared: usize,
        /// Length of the bytes after the envelope.
        actual: usize,
    },
    /// The datagram goes on after the declared end of the payload.
    #[error("{trailing} trailing bytes follow the declared payload")]
    TrailingBytes {
        /// Number of bytes that are too many.
        trailing: usize,
    },
    /// The packet type needs a payload of another length.
    #[error("{packet_type:?} payload has {actual} bytes; expected {expected}")]
    InvalidPayloadLength {
        /// Type of the packet.
        packet_type: PacketType,
        /// Accepted lengths as text, for example `0 or 12`.
        expected: &'static str,
        /// Length of the payload.
        actual: usize,
    },
    /// The payload belongs to another packet type.
    #[error("payload variant does not match packet type {packet_type:?}")]
    PayloadTypeMismatch {
        /// Type that was asked for.
        packet_type: PacketType,
    },
    /// A data subtype is above 15, or is 1 or 2.
    #[error("DMR data subtype {subtype} is outside 0..=15 or uses a named packet code")]
    InvalidDataSubtype {
        /// Rejected subtype.
        subtype: u8,
    },
    /// An audio subtype is above 6.
    #[error("DMR audio subtype {subtype} exceeds 6")]
    InvalidAudioSubtype {
        /// Rejected subtype.
        subtype: u8,
    },
    /// A packet code has a name in [`PacketType`].
    #[error("packet code 0x{raw:04x} has a named interpretation")]
    KnownPacketType {
        /// Rejected code.
        raw: u16,
    },
    /// A session code has a name in [`SessionType`].
    #[error("session code {raw} has a named interpretation")]
    KnownSessionType {
        /// Rejected code.
        raw: u32,
    },
    /// An opcode is above 63, or has a name in [`FullLinkControlType`].
    #[error("unknown FLCO {flco} exceeds six bits or uses a named voice code")]
    InvalidFlco {
        /// Rejected opcode.
        flco: u8,
    },
    /// The payload is longer than [`MAX_PAYLOAD_LEN`].
    #[error("payload has {actual} bytes; maximum is {maximum}")]
    PayloadTooLong {
        /// Length of the payload.
        actual: usize,
        /// The limit.
        maximum: usize,
    },
    /// An ID is above [`DmrId::MAX`].
    #[error("DMR ID value {value} exceeds maximum {}", DmrId::MAX.get())]
    DmrIdOutOfRange {
        /// Rejected ID.
        value: u32,
    },
}

/// Return the answer to a challenge: the SHA-256 of the challenge followed by
/// the password.
///
/// It is the content of a [`Payload::Authentication`]. Both inputs are used as
/// they are, without a terminating zero.
#[must_use]
pub fn authentication_digest(challenge: &[u8], password: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(challenge);
    hasher.update(password);
    hasher.finalize().into()
}
