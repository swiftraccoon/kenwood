//! The control field: what kind of frame a frame is.

use core::fmt;

use crate::error::Ax25Error;

/// Whether a frame is a command or a response (AX.25 v2.2 §6.1.2).
///
/// The C bits in the addresses of destination and source say it. Stations older
/// than AX.25 v2.0 give both the same value; each of these two forms has its
/// own variant, so that a frame is written as it was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommandResponse {
    /// A command: the C bit of the destination is set. APRS packets are
    /// commands.
    Command,
    /// A response: the C bit of the source is set.
    Response,
    /// Neither, from an old station: both C bits are clear.
    LegacyBothClear,
    /// Neither, from an old station: both C bits are set.
    LegacyBothSet,
}

/// The poll/final bit of the control field: the poll bit of a command, the
/// final bit of a response ([`CommandResponse`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PollFinal {
    /// The bit is clear.
    #[default]
    Clear,
    /// The bit is set.
    Set,
}

impl PollFinal {
    /// Return whether the bit is set.
    #[must_use]
    pub const fn is_set(self) -> bool {
        matches!(self, Self::Set)
    }
}

impl From<bool> for PollFinal {
    fn from(value: bool) -> Self {
        if value { Self::Set } else { Self::Clear }
    }
}

impl From<PollFinal> for bool {
    fn from(value: PollFinal) -> Self {
        value.is_set()
    }
}

/// A send or receive sequence number of connected mode, 0 to 7.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ax25SequenceNumber(u8);

impl Ax25SequenceNumber {
    /// The lowest sequence number, 0.
    pub const MIN: Self = Self(0);
    /// The highest sequence number, 7.
    pub const MAX: Self = Self(7);

    /// Make a sequence number.
    ///
    /// # Errors
    ///
    /// Returns [`Ax25Error::InvalidSequenceNumber`] if `value` is above 7.
    pub const fn new(value: u8) -> Result<Self, Ax25Error> {
        if value <= Self::MAX.0 {
            Ok(Self(value))
        } else {
            Err(Ax25Error::InvalidSequenceNumber(value))
        }
    }

    /// Return the number.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for Ax25SequenceNumber {
    type Error = Ax25Error;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<Ax25SequenceNumber> for u8 {
    fn from(value: Ax25SequenceNumber) -> Self {
        value.get()
    }
}

/// The kind of an unnumbered frame that AX.25 v2.2 does not name: its control
/// byte with a clear poll/final bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnknownUnnumberedKind(u8);

impl UnknownUnnumberedKind {
    /// Make a kind of its control byte.
    ///
    /// # Errors
    ///
    /// Returns [`Ax25Error::InvalidUnknownUnnumberedKind`] if `value` is not the
    /// control byte of an unnumbered frame (its two low bits are set), has the
    /// poll/final bit `0x10` set, or has a variant of its own in
    /// [`UnnumberedKind`].
    pub const fn new(value: u8) -> Result<Self, Ax25Error> {
        if value & 0x03 != 0x03 || value & 0x10 != 0 || is_known_unnumbered_kind(value) {
            Err(Ax25Error::InvalidUnknownUnnumberedKind(value))
        } else {
            Ok(Self(value))
        }
    }

    /// Return the control byte with a clear poll/final bit.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for UnknownUnnumberedKind {
    type Error = Ax25Error;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<UnknownUnnumberedKind> for u8 {
    fn from(value: UnknownUnnumberedKind) -> Self {
        value.as_byte()
    }
}

const fn is_known_unnumbered_kind(value: u8) -> bool {
    matches!(
        value,
        0x03 | 0x0F | 0x2F | 0x43 | 0x63 | 0x6F | 0x87 | 0xAF | 0xE3
    )
}

/// The control field of a frame: its kind, with sequence numbers and poll/final
/// bit (AX.25 v2.2 §4.2).
///
/// APRS uses the UI frame, control byte `0x03`. The other frames belong to
/// connected mode.
///
/// ```
/// use ax25_codec::Ax25Control;
///
/// assert!(Ax25Control::from(0x03).is_ui());
/// assert_eq!(Ax25Control::from(0x3f).to_string(), "SABM P/F");
/// assert_eq!(Ax25Control::from(0xd6).to_string(), "I N(S)=3 N(R)=6 P/F");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ax25Control {
    /// Information frame (I): data of a connection.
    Information {
        /// Send sequence number, N(S).
        ns: Ax25SequenceNumber,
        /// Receive sequence number, N(R).
        nr: Ax25SequenceNumber,
        /// Poll/final bit.
        pf: PollFinal,
    },
    /// Supervisory frame (S): the flow control of a connection.
    Supervisory {
        /// Which one.
        kind: SupervisoryKind,
        /// Receive sequence number, N(R).
        nr: Ax25SequenceNumber,
        /// Poll/final bit.
        pf: PollFinal,
    },
    /// Unnumbered frame (U): begin and end of a connection, and data without
    /// one.
    Unnumbered {
        /// Which one.
        kind: UnnumberedKind,
        /// Poll/final bit.
        pf: PollFinal,
    },
}

impl Ax25Control {
    /// Return whether this is a UI frame, with the poll bit set or clear.
    #[must_use]
    pub const fn is_ui(self) -> bool {
        matches!(
            self,
            Self::Unnumbered {
                kind: UnnumberedKind::UnnumberedInformation,
                ..
            }
        )
    }

    /// Return the control byte.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        match self {
            Self::Information { ns, nr, pf } => {
                (ns.get() << 1) | (nr.get() << 5) | if pf.is_set() { 0x10 } else { 0 }
            }
            Self::Supervisory { kind, nr, pf } => {
                let kind_bits = match kind {
                    SupervisoryKind::ReceiveReady => 0x01,
                    SupervisoryKind::ReceiveNotReady => 0x05,
                    SupervisoryKind::Reject => 0x09,
                    SupervisoryKind::SelectiveReject => 0x0D,
                };
                kind_bits | (nr.get() << 5) | if pf.is_set() { 0x10 } else { 0 }
            }
            Self::Unnumbered { kind, pf } => kind.as_byte() | if pf.is_set() { 0x10 } else { 0 },
        }
    }
}

/// Reads a control byte of modulo 8, in which every value is a frame.
impl From<u8> for Ax25Control {
    fn from(value: u8) -> Self {
        let pf = PollFinal::from(value & 0x10 != 0);
        let nr = Ax25SequenceNumber(value >> 5);
        if value & 0x01 == 0 {
            return Self::Information {
                ns: Ax25SequenceNumber((value >> 1) & 0x07),
                nr,
                pf,
            };
        }
        if value & 0x03 == 0x01 {
            let kind = match (value >> 2) & 0x03 {
                0 => SupervisoryKind::ReceiveReady,
                1 => SupervisoryKind::ReceiveNotReady,
                2 => SupervisoryKind::Reject,
                _ => SupervisoryKind::SelectiveReject,
            };
            return Self::Supervisory { kind, nr, pf };
        }
        // Without the poll/final bit.
        let kind = match value & 0xEF {
            0x03 => UnnumberedKind::UnnumberedInformation,
            0x2F => UnnumberedKind::SetAsyncBalancedMode,
            0x6F => UnnumberedKind::SetAsyncBalancedModeExtended,
            0x43 => UnnumberedKind::Disconnect,
            0x0F => UnnumberedKind::DisconnectedMode,
            0x63 => UnnumberedKind::UnnumberedAcknowledge,
            0x87 => UnnumberedKind::FrameReject,
            0xAF => UnnumberedKind::ExchangeIdentification,
            0xE3 => UnnumberedKind::Test,
            other => UnnumberedKind::Other(UnknownUnnumberedKind(other)),
        };
        Self::Unnumbered { kind, pf }
    }
}

impl From<Ax25Control> for u8 {
    fn from(value: Ax25Control) -> Self {
        value.as_byte()
    }
}

/// Writes the abbreviation of AX.25 v2.2 for the frame, its sequence numbers,
/// and `P/F` for a set poll/final bit: `UI`, `SABM P/F`, `RR N(R)=4` or
/// `I N(S)=3 N(R)=6`. A kind without a name is written as `U 0x0B`.
impl fmt::Display for Ax25Control {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let poll_final = match *self {
            Self::Information { ns, nr, pf } => {
                write!(formatter, "I N(S)={} N(R)={}", ns.get(), nr.get())?;
                pf
            }
            Self::Supervisory { kind, nr, pf } => {
                write!(formatter, "{} N(R)={}", kind.name(), nr.get())?;
                pf
            }
            Self::Unnumbered { kind, pf } => {
                match kind {
                    UnnumberedKind::Other(kind) => write!(formatter, "U {:#04X}", kind.as_byte())?,
                    known => formatter.write_str(known.name())?,
                }
                pf
            }
        };
        if poll_final.is_set() {
            formatter.write_str(" P/F")?;
        }
        Ok(())
    }
}

/// The kinds of supervisory (S) frames (AX.25 v2.2 §4.3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SupervisoryKind {
    /// Receive Ready (RR).
    ReceiveReady,
    /// Receive Not Ready (RNR).
    ReceiveNotReady,
    /// Reject (REJ).
    Reject,
    /// Selective Reject (SREJ), new in AX.25 v2.2.
    SelectiveReject,
}

impl SupervisoryKind {
    /// The abbreviation that AX.25 v2.2 uses.
    const fn name(self) -> &'static str {
        match self {
            Self::ReceiveReady => "RR",
            Self::ReceiveNotReady => "RNR",
            Self::Reject => "REJ",
            Self::SelectiveReject => "SREJ",
        }
    }
}

/// The kinds of unnumbered (U) frames (AX.25 v2.2 §4.3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnnumberedKind {
    /// Unnumbered Information (UI): data without a connection, such as an APRS
    /// packet.
    UnnumberedInformation,
    /// Set Asynchronous Balanced Mode (SABM): asks for a connection.
    SetAsyncBalancedMode,
    /// Set Asynchronous Balanced Mode Extended (SABME): asks for a connection
    /// with modulo 128.
    SetAsyncBalancedModeExtended,
    /// Disconnect (DISC): ends a connection.
    Disconnect,
    /// Disconnected Mode (DM): there is no connection.
    DisconnectedMode,
    /// Unnumbered Acknowledge (UA).
    UnnumberedAcknowledge,
    /// Frame Reject (FRMR).
    FrameReject,
    /// Exchange Identification (XID).
    ExchangeIdentification,
    /// Test (TEST).
    Test,
    /// A kind that AX.25 v2.2 does not name.
    Other(UnknownUnnumberedKind),
}

impl UnnumberedKind {
    /// Return the control byte of the frame with a clear poll/final bit.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        match self {
            Self::UnnumberedInformation => 0x03,
            Self::SetAsyncBalancedMode => 0x2F,
            Self::SetAsyncBalancedModeExtended => 0x6F,
            Self::Disconnect => 0x43,
            Self::DisconnectedMode => 0x0F,
            Self::UnnumberedAcknowledge => 0x63,
            Self::FrameReject => 0x87,
            Self::ExchangeIdentification => 0xAF,
            Self::Test => 0xE3,
            Self::Other(kind) => kind.as_byte(),
        }
    }

    /// The abbreviation that AX.25 v2.2 uses, and `U` for a kind without a
    /// name.
    const fn name(self) -> &'static str {
        match self {
            Self::UnnumberedInformation => "UI",
            Self::SetAsyncBalancedMode => "SABM",
            Self::SetAsyncBalancedModeExtended => "SABME",
            Self::Disconnect => "DISC",
            Self::DisconnectedMode => "DM",
            Self::UnnumberedAcknowledge => "UA",
            Self::FrameReject => "FRMR",
            Self::ExchangeIdentification => "XID",
            Self::Test => "TEST",
            Self::Other(_) => "U",
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::boxed::Box;

    use super::{
        Ax25Control, Ax25SequenceNumber, PollFinal, SupervisoryKind, UnknownUnnumberedKind,
        UnnumberedKind, is_known_unnumbered_kind,
    };

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    /// Every named U-frame modifier matches AX.25 v2.2 §4.3.3 with
    /// the poll/final bit clear and set.
    #[test]
    fn unnumbered_kind_table_matches_spec() {
        let cases: [(u8, UnnumberedKind); 9] = [
            (0x03, UnnumberedKind::UnnumberedInformation),
            (0x2F, UnnumberedKind::SetAsyncBalancedMode),
            (0x6F, UnnumberedKind::SetAsyncBalancedModeExtended),
            (0x43, UnnumberedKind::Disconnect),
            (0x0F, UnnumberedKind::DisconnectedMode),
            (0x63, UnnumberedKind::UnnumberedAcknowledge),
            (0x87, UnnumberedKind::FrameReject),
            (0xAF, UnnumberedKind::ExchangeIdentification),
            (0xE3, UnnumberedKind::Test),
        ];
        for (base, want) in cases {
            for pf_bit in [0x00u8, 0x10] {
                let byte = base | pf_bit;
                assert_eq!(
                    Ax25Control::from(byte),
                    Ax25Control::Unnumbered {
                        kind: want,
                        pf: PollFinal::from(pf_bit != 0),
                    },
                    "U-frame control byte {byte:#04x}"
                );
            }
        }
    }

    /// Golden decode table for the four S-frame kinds per §4.3.2,
    /// across representative N(R) values and both P/F states.
    #[test]
    fn supervisory_kind_table_matches_spec() -> TestResult {
        let cases: [(u8, SupervisoryKind); 4] = [
            (0x01, SupervisoryKind::ReceiveReady),
            (0x05, SupervisoryKind::ReceiveNotReady),
            (0x09, SupervisoryKind::Reject),
            (0x0D, SupervisoryKind::SelectiveReject),
        ];
        for (base, want) in cases {
            for nr in [0u8, 5, 7] {
                for pf_bit in [0x00u8, 0x10] {
                    let byte = base | (nr << 5) | pf_bit;
                    assert_eq!(
                        Ax25Control::from(byte),
                        Ax25Control::Supervisory {
                            kind: want,
                            nr: Ax25SequenceNumber::new(nr)?,
                            pf: PollFinal::from(pf_bit != 0),
                        },
                        "S-frame control byte {byte:#04x}"
                    );
                }
            }
        }
        Ok(())
    }

    /// I-frame N(S)/N(R)/P-F extraction per §4.3.1: N(S) in bits 1-3,
    /// P/F in bit 4, N(R) in bits 5-7.
    #[test]
    fn information_fields_extract_per_spec() -> TestResult {
        let cases: [(u8, u8, bool); 4] = [
            (0, 0, false), // byte 0x00
            (3, 6, true),  // byte 0xD6
            (7, 7, true),  // byte 0xFE
            (1, 4, false), // byte 0x82
        ];
        for (ns, nr, pf) in cases {
            let byte = (ns << 1) | (nr << 5) | if pf { 0x10 } else { 0x00 };
            assert_eq!(
                Ax25Control::from(byte),
                Ax25Control::Information {
                    ns: Ax25SequenceNumber::new(ns)?,
                    nr: Ax25SequenceNumber::new(nr)?,
                    pf: PollFinal::from(pf),
                },
                "I-frame control byte {byte:#04x}"
            );
        }
        Ok(())
    }

    /// UI classification masks the poll/final bit: 0x13 and 0x03 are UI,
    /// while an I-frame byte is never UI.
    #[test]
    fn is_ui_masks_the_pf_bit() {
        assert!(Ax25Control::from(0x03).is_ui(), "0x03 is plain UI");
        assert!(Ax25Control::from(0x13).is_ui(), "0x13 is UI with P/F");
        assert!(
            !Ax25Control::from(0x00).is_ui(),
            "0x00 is an I frame, not UI"
        );
        assert!(
            !Ax25Control::from(0x01).is_ui(),
            "0x01 is an S frame, not UI"
        );
    }

    /// SABME remains a one-byte U frame even though it negotiates
    /// modulo-128 operation for subsequent I and S frames.
    #[test]
    fn sabme_is_classified_as_a_known_unnumbered_frame() {
        assert_eq!(
            Ax25Control::from(0x6F),
            Ax25Control::Unnumbered {
                kind: UnnumberedKind::SetAsyncBalancedModeExtended,
                pf: PollFinal::Clear,
            },
            "SABME is a U frame, not a two-byte extended control field"
        );
    }

    #[test]
    fn every_control_byte_is_written_as_it_was_read() {
        for byte in 0..=u8::MAX {
            assert_eq!(
                u8::from(Ax25Control::from(byte)),
                byte,
                "control byte {byte:#04x}"
            );
        }
    }

    #[test]
    fn an_unknown_unnumbered_kind_is_a_free_pattern_without_the_poll_bit() {
        for byte in 0..=u8::MAX {
            let is_free =
                byte & 0x03 == 0x03 && byte & 0x10 == 0 && !is_known_unnumbered_kind(byte);
            assert_eq!(
                UnknownUnnumberedKind::try_from(byte).is_ok(),
                is_free,
                "unknown U-frame modifier {byte:#04x}",
            );
        }
    }

    #[test]
    fn a_sequence_number_from_0_to_7_converts_both_ways() -> TestResult {
        for value in 0..=u8::MAX {
            let converted = Ax25SequenceNumber::try_from(value);
            assert_eq!(
                converted,
                Ax25SequenceNumber::new(value),
                "sequence {value}"
            );
            if value <= Ax25SequenceNumber::MAX.get() {
                assert_eq!(u8::from(converted?), value);
            }
        }
        Ok(())
    }

    /// Exhaustive family classification over the full byte space:
    /// bit 0 = 0 → I, bits 1..0 = 01 → S, bits 1..0 = 11 → U.
    #[test]
    fn every_byte_classifies_into_the_spec_family() {
        for b in 0..=255u8 {
            let parsed = Ax25Control::from(b);
            match (b & 0x01, b & 0x03) {
                (0, _) => assert!(
                    matches!(parsed, Ax25Control::Information { .. }),
                    "byte {b:#04x} must classify as I"
                ),
                (_, 0x01) => assert!(
                    matches!(parsed, Ax25Control::Supervisory { .. }),
                    "byte {b:#04x} must classify as S"
                ),
                _ => assert!(
                    matches!(parsed, Ax25Control::Unnumbered { .. }),
                    "byte {b:#04x} must classify as U"
                ),
            }
        }
    }
}
