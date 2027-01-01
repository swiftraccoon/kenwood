//! Memory channels: addresses, groups, and the records of commands and memory.
//!
//! | Type | Is |
//! |------|----|
//! | [`MemoryChannelAddress`] | the address of a channel in the commands `ME` and `MR` |
//! | [`MemoryGroup`] | one of the 30 groups of channels |
//! | [`CatChannelRecord`] | the settings of a VFO or a channel, as `FO` and `ME` answer them |
//! | [`CatMemoryChannelRecord`] | the whole answer of `ME`: a memory channel |
//! | [`StoredChannel`] | the settings of a channel in the memory and in a `.d75` file |
//! | [`StoredChannelFlag`] | whether that channel is used, its group and its scan lockout |
//!
//! # The channels of the radio
//!
//! | Address | Channels |
//! |---------|----------|
//! | `000`-`999` | 1000 regular channels |
//! | `L00`-`L49`, `U00`-`U49` | lower and upper limits of 50 program scans |
//! | `Pri` | the priority channel |
//! | `A01`-`A10` | weather channels (TH-D75A only) |
//! | `T01`-`T30` | a regional bank of unknown use |
//!
//! There is also a call channel for each band and mode.
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 202 | which channels the knob recalls: all, or those of the present frequency range (`Current Band`); memory scan and group link scan follow it | `radio.RecallMethod` | all |
//! | 203 | up to 30 groups for a [group link scan](super::scan), by number; 255 is none | `radio.GroupLink0` to `radio.GroupLink29` | none |
//!
//! - A channel has a repeater offset or, as an *odd split*, its own transmit
//!   frequency. The display marks an odd split with `+-`.
//! - `[F]`, `[VFO]` copies a channel into the VFO. With reverse on, the
//!   transmit frequency of an odd split becomes the VFO frequency.
//!
//! # Layout of a stored channel
//!
//! A [`StoredChannel`] has 40 bytes. Numbers are little-endian, callsigns are
//! filled up with zero bytes.
//!
//! | Byte | Bits | Holds |
//! |------|------|-------|
//! | `0x00`-`0x03` | | receive frequency in Hz |
//! | `0x04`-`0x07` | | repeater offset or transmit frequency in Hz |
//! | `0x08` | 7:4 | receive step |
//! | | 3:0 | transmit step |
//! | `0x09` | 7:4 | mode |
//! | | 3 | set for NFM only |
//! | | 2 | fine tuning on |
//! | | 1:0 | fine step |
//! | `0x0A` | 7:4 | tone mode: 8 tone, 4 CTCSS, 2 DCS, 1 cross tone, 0 off |
//! | | 3 | reverse |
//! | | 2 | odd split |
//! | | 1:0 | shift direction |
//! | `0x0B` | | tone |
//! | `0x0C` | 7:6 | unknown |
//! | | 5:0 | CTCSS tone |
//! | `0x0D` | 7 | unknown |
//! | | 6:0 | DCS code |
//! | `0x0E` | 7:6 | unknown |
//! | | 5:4 | cross-tone type |
//! | | 3:2 | unknown |
//! | | 1:0 | type of digital squelch |
//! | `0x0F`-`0x16` | | URCALL |
//! | `0x17`-`0x1E` | | RPT1 |
//! | `0x1F`-`0x26` | | RPT2 |
//! | `0x27` | 7 | unknown |
//! | | 6:0 | code of the digital squelch |
//!
//! A [`StoredChannelFlag`] has 4 bytes:
//!
//! | Byte | Bits | Holds |
//! |------|------|-------|
//! | `0` | 7:0 | `0xFF` if the channel is empty |
//! | | 2:0 | frequency range: 0 VHF, 1 220 MHz, 2 UHF, 5 50 MHz |
//! | `1` | 0 | scan lockout |
//! | `2` | 7:0 | group; 30 for the limits of the program scans, 31 for the priority channel, 32 for weather channels, 34 for call channels |
//! | `3` | 7:0 | `0xFF` |
//!
//! A record that is read, changed and written back keeps its unknown bits.

use std::fmt;
use std::num::ParseIntError;
use std::str::FromStr;

use checked_newtype::{checked_integer_traits, forward_formats};

use crate::error::{ProtocolError, ValidationError};
use crate::types::RegularChannel;
use crate::types::dstar::{DigitalSquelchCode, DigitalSquelchType, DstarCallsign};
use crate::types::frequency::Frequency;
use crate::types::mode::{ChannelMode, ShiftDirection, StepSize};
use crate::types::tone::{CtcssCode, DcsCode, ToneCode, ToneMode};

/// One of the 30 groups of memory channels, 0 to 29.
///
/// In a new radio, channels 0-99 belong to group 0, 100-199 to group 1, and so
/// on to group 9; groups 10-29 are empty, and the radio skips empty groups.
/// Menu 201 gives a group a name of up to 16 characters, Menu 203 links groups
/// for the group link scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MemoryGroup(u8);

impl MemoryGroup {
    /// First group.
    pub const MIN: u8 = 0;

    /// Last group.
    pub const MAX: u8 = 29;

    /// Number of groups.
    pub const COUNT: usize = 30;

    /// Checks a group number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::MemoryGroupOutOfRange`] above 29.
    pub const fn new(group: u8) -> Result<Self, ValidationError> {
        if group <= Self::MAX {
            Ok(Self(group))
        } else {
            Err(ValidationError::MemoryGroupOutOfRange { group })
        }
    }

    /// The group number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }

    /// All groups, 0 to 29.
    pub fn all() -> impl ExactSizeIterator<Item = Self> + DoubleEndedIterator {
        (Self::MIN..=Self::MAX).map(Self)
    }
}

checked_integer_traits!(MemoryGroup, u8, as_raw, ValidationError);
forward_formats!(MemoryGroup, as_raw: Display);

impl FromStr for MemoryGroup {
    type Err = ValidationError;

    /// Reads a decimal group number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidTextValue`] for text that is no number,
    /// [`ValidationError::MemoryGroupOutOfRange`] above 29.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let group =
            text.parse()
                .map_err(|error: ParseIntError| ValidationError::InvalidTextValue {
                    name: "memory group",
                    value: text.to_owned(),
                    detail: "must be a number from 0 to 29",
                    reason: error.to_string(),
                })?;
        Self::new(group)
    }
}

impl From<MemoryGroup> for usize {
    fn from(group: MemoryGroup) -> Self {
        Self::from(group.as_raw())
    }
}

/// The frequency range of a channel, as its [`StoredChannelFlag`] names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemoryChannelBand {
    /// VHF. Stored number 0.
    Vhf,
    /// 220 MHz. Stored number 1.
    Band220,
    /// UHF. Stored number 2.
    Uhf,
    /// 50 MHz. Stored number 5.
    Band50MHz,
}

impl MemoryChannelBand {
    /// The range for a stored number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::MemoryChannelBandOutOfRange`] for any number but 0, 1, 2
    /// and 5.
    pub const fn from_wire_code(marker: u8) -> Result<Self, ValidationError> {
        match marker {
            0x00 => Ok(Self::Vhf),
            0x01 => Ok(Self::Band220),
            0x02 => Ok(Self::Uhf),
            0x05 => Ok(Self::Band50MHz),
            _ => Err(ValidationError::MemoryChannelBandOutOfRange { marker }),
        }
    }

    /// The stored number.
    #[must_use]
    pub const fn to_wire_code(self) -> u8 {
        match self {
            Self::Vhf => 0x00,
            Self::Band220 => 0x01,
            Self::Uhf => 0x02,
            Self::Band50MHz => 0x05,
        }
    }
}

impl TryFrom<u8> for MemoryChannelBand {
    type Error = ValidationError;

    fn try_from(marker: u8) -> Result<Self, Self::Error> {
        Self::from_wire_code(marker)
    }
}

impl From<MemoryChannelBand> for u8 {
    fn from(band: MemoryChannelBand) -> Self {
        band.to_wire_code()
    }
}

/// Whether a memory channel is used and, if so, its frequency range, its group
/// and its scan lockout.
///
/// The [module](self) has the layout of its 4 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredChannelFlag {
    wire: [u8; Self::WIRE_SIZE],
    state: StoredChannelFlagState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum StoredChannelFlagState {
    Empty,
    Programmed {
        band: MemoryChannelBand,
        group: Option<MemoryGroup>,
        scan_lockout: bool,
    },
}

impl StoredChannelFlag {
    /// Bytes of a flag in the memory.
    pub const WIRE_SIZE: usize = 4;

    const BAND_CODE_MASK: u8 = 0x07;
    const SCAN_LOCKOUT_MASK: u8 = 0x01;
    const EMPTY_MARKER: u8 = 0xFF;

    /// The flag of an empty channel, with group 0.
    ///
    /// [`Self::empty_for_regular_channel`] is the one for a regular channel, where
    /// the group byte stays set.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            wire: [Self::EMPTY_MARKER, 0x00, 0x00, 0xFF],
            state: StoredChannelFlagState::Empty,
        }
    }

    /// The flag of an empty regular channel. It holds the group that the channel
    /// has in a new radio: group 0 for channels 0-99 to group 9 for 900-999.
    #[must_use]
    pub const fn empty_for_regular_channel(channel: RegularChannel) -> Self {
        let [default_group, _] = (channel.as_raw() / 100).to_le_bytes();
        Self {
            wire: [Self::EMPTY_MARKER, 0x00, default_group, 0xFF],
            state: StoredChannelFlagState::Empty,
        }
    }

    /// The flag of a channel that is used.
    #[must_use]
    pub const fn programmed(
        band: MemoryChannelBand,
        group: MemoryGroup,
        scan_lockout: bool,
    ) -> Self {
        Self {
            wire: [
                band.to_wire_code(),
                if scan_lockout {
                    Self::SCAN_LOCKOUT_MASK
                } else {
                    0x00
                },
                group.as_raw(),
                0xFF,
            ],
            state: StoredChannelFlagState::Programmed {
                band,
                group: Some(group),
                scan_lockout,
            },
        }
    }

    /// Reads a flag from its 4 bytes. The other bytes of an empty channel are kept,
    /// not checked.
    ///
    /// # Errors
    ///
    /// If the channel is used: [`ValidationError::MemoryChannelBandOutOfRange`] for
    /// an unknown frequency range, [`ValidationError::MemoryGroupOutOfRange`] for a
    /// group above 29.
    pub fn try_from_wire(wire: [u8; Self::WIRE_SIZE]) -> Result<Self, ValidationError> {
        let mut flag = Self::of_special_channel(wire)?;
        if let StoredChannelFlagState::Programmed { group, .. } = &mut flag.state {
            *group = Some(MemoryGroup::new(wire[2])?);
        }
        Ok(flag)
    }

    /// Reads the flag of a channel that belongs to no group.
    pub(crate) fn of_special_channel(wire: [u8; Self::WIRE_SIZE]) -> Result<Self, ValidationError> {
        let state = if wire[0] == Self::EMPTY_MARKER {
            StoredChannelFlagState::Empty
        } else {
            StoredChannelFlagState::Programmed {
                band: MemoryChannelBand::from_wire_code(wire[0] & Self::BAND_CODE_MASK)?,
                group: None,
                scan_lockout: wire[1] & Self::SCAN_LOCKOUT_MASK != 0,
            }
        };
        Ok(Self { wire, state })
    }

    /// Whether the channel is empty.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        matches!(self.state, StoredChannelFlagState::Empty)
    }

    /// Whether the channel is used.
    #[must_use]
    pub const fn is_programmed(self) -> bool {
        !self.is_empty()
    }

    /// The frequency range, `None` for an empty channel.
    #[must_use]
    pub const fn band(self) -> Option<MemoryChannelBand> {
        match self.state {
            StoredChannelFlagState::Empty => None,
            StoredChannelFlagState::Programmed { band, .. } => Some(band),
        }
    }

    /// The group, `None` for an empty channel and for a
    /// [special one](crate::memory::SpecialChannel).
    #[must_use]
    pub const fn group(self) -> Option<MemoryGroup> {
        match self.state {
            StoredChannelFlagState::Empty => None,
            StoredChannelFlagState::Programmed { group, .. } => group,
        }
    }

    /// Whether scans skip the channel, `None` for an empty channel.
    #[must_use]
    pub const fn scan_lockout(self) -> Option<bool> {
        match self.state {
            StoredChannelFlagState::Empty => None,
            StoredChannelFlagState::Programmed { scan_lockout, .. } => Some(scan_lockout),
        }
    }

    /// This flag with the unknown bits of `original`.
    pub(crate) const fn preserving_opaque_bits(mut self, original: Self) -> Self {
        self.wire[0] =
            (self.wire[0] & Self::BAND_CODE_MASK) | (original.wire[0] & !Self::BAND_CODE_MASK);
        self.wire[1] = (self.wire[1] & Self::SCAN_LOCKOUT_MASK)
            | (original.wire[1] & !Self::SCAN_LOCKOUT_MASK);
        self.wire[3] = original.wire[3];
        self
    }

    /// The 4 bytes of the flag, with the unknown bits as they were read.
    #[must_use]
    pub const fn to_wire_bytes(self) -> [u8; Self::WIRE_SIZE] {
        self.wire
    }
}

impl TryFrom<&[u8]> for StoredChannelFlag {
    type Error = ValidationError;

    fn try_from(bytes: &[u8]) -> Result<Self, Self::Error> {
        let wire: [u8; Self::WIRE_SIZE] =
            bytes
                .try_into()
                .map_err(|_| ValidationError::StoredChannelFlagLength {
                    actual: bytes.len(),
                })?;
        Self::try_from_wire(wire)
    }
}

/// The kinds of addresses that `ME` and `MR` accept. `Pri` is not among them:
/// the radio answers it, but does not take it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum MemoryChannelAddressValue {
    Channel(RegularChannel),
    ProgramLower(u8),
    ProgramUpper(u8),
    RegionalT(u8),
    RegionalA(u8),
}

/// The address of a memory channel in the commands `ME` (read) and `MR`
/// (recall).
///
/// Its text has three characters, such as `007` or `L00`; the [module](self)
/// lists all of them.
///
/// ```
/// use kenwood_thd75::types::{MemoryChannelAddress, RegularChannel};
///
/// let channel = MemoryChannelAddress::from(RegularChannel::new(7)?);
/// assert_eq!(channel.to_string(), "007");
///
/// let limit = MemoryChannelAddress::try_from("L00")?;
/// assert_eq!(limit, MemoryChannelAddress::program_lower(0)?);
/// # Ok::<(), kenwood_thd75::error::ValidationError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MemoryChannelAddress(MemoryChannelAddressValue);

impl MemoryChannelAddress {
    /// A regular channel, `000` to `999`.
    #[must_use]
    pub const fn regular(channel: RegularChannel) -> Self {
        Self(MemoryChannelAddressValue::Channel(channel))
    }

    /// The lower limit of a program scan, `L00` to `L49`.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 49.
    pub const fn program_lower(index: u8) -> Result<Self, ValidationError> {
        if index <= 49 {
            Ok(Self(MemoryChannelAddressValue::ProgramLower(index)))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "lower program-scan memory",
                value: index,
                detail: "must be L00-L49",
            })
        }
    }

    /// The upper limit of a program scan, `U00` to `U49`.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 49.
    pub const fn program_upper(index: u8) -> Result<Self, ValidationError> {
        if index <= 49 {
            Ok(Self(MemoryChannelAddressValue::ProgramUpper(index)))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "upper program-scan memory",
                value: index,
                detail: "must be U00-U49",
            })
        }
    }

    /// A channel of the bank `T01` to `T30`.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] outside 1 to 30.
    pub const fn regional_t(index: u8) -> Result<Self, ValidationError> {
        if index >= 1 && index <= 30 {
            Ok(Self(MemoryChannelAddressValue::RegionalT(index)))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "regional T memory",
                value: index,
                detail: "must be T01-T30",
            })
        }
    }

    /// A weather channel, `A01` to `A10`.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] outside 1 to 10.
    pub const fn regional_a(index: u8) -> Result<Self, ValidationError> {
        if index >= 1 && index <= 10 {
            Ok(Self(MemoryChannelAddressValue::RegionalA(index)))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "regional A memory",
                value: index,
                detail: "must be A01-A10",
            })
        }
    }

    /// The channel number, `None` if this is no regular channel.
    #[must_use]
    pub const fn regular_channel(self) -> Option<RegularChannel> {
        match self {
            Self(MemoryChannelAddressValue::Channel(channel)) => Some(channel),
            _ => None,
        }
    }

    fn invalid(selector: &str) -> ValidationError {
        ValidationError::InvalidMemorySelector {
            selector: selector.to_owned(),
            detail: "expected 000-999, L00-L49, U00-U49, T01-T30, or A01-A10",
        }
    }
}

impl TryFrom<u16> for MemoryChannelAddress {
    type Error = ValidationError;

    fn try_from(channel: u16) -> Result<Self, Self::Error> {
        RegularChannel::new(channel).map(Self::regular)
    }
}

impl From<RegularChannel> for MemoryChannelAddress {
    fn from(channel: RegularChannel) -> Self {
        Self::regular(channel)
    }
}

impl TryFrom<&str> for MemoryChannelAddress {
    type Error = ValidationError;

    fn try_from(selector: &str) -> Result<Self, Self::Error> {
        if selector.len() != 3 || !selector.is_ascii() {
            return Err(Self::invalid(selector));
        }

        let bytes = selector.as_bytes();
        if bytes.iter().all(u8::is_ascii_digit) {
            let channel = selector
                .parse::<u16>()
                .map_err(|_| Self::invalid(selector))?;
            return RegularChannel::new(channel).map(Self::regular);
        }
        let Some((&prefix, digits)) = bytes.split_first() else {
            return Err(Self::invalid(selector));
        };
        if !digits.iter().all(u8::is_ascii_digit) {
            return Err(Self::invalid(selector));
        }
        let number = std::str::from_utf8(digits)
            .ok()
            .and_then(|value| value.parse::<u16>().ok())
            .ok_or_else(|| Self::invalid(selector))?;

        let index = u8::try_from(number).map_err(|_| Self::invalid(selector))?;
        match prefix {
            b'L' if index <= 49 => Self::program_lower(index),
            b'U' if index <= 49 => Self::program_upper(index),
            b'T' if (1..=30).contains(&index) => Self::regional_t(index),
            b'A' if (1..=10).contains(&index) => Self::regional_a(index),
            _ => Err(Self::invalid(selector)),
        }
        .map_err(|_| Self::invalid(selector))
    }
}

impl fmt::Display for MemoryChannelAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            MemoryChannelAddressValue::Channel(channel) => {
                write!(f, "{:03}", channel.as_raw())
            }
            MemoryChannelAddressValue::ProgramLower(index) => write!(f, "L{index:02}"),
            MemoryChannelAddressValue::ProgramUpper(index) => write!(f, "U{index:02}"),
            MemoryChannelAddressValue::RegionalT(index) => write!(f, "T{index:02}"),
            MemoryChannelAddressValue::RegionalA(index) => write!(f, "A{index:02}"),
        }
    }
}

/// The channel that a band has recalled, as `MR` answers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CurrentMemorySelector {
    /// A channel that `ME` and `MR` can also address.
    Address(MemoryChannelAddress),
    /// The priority channel (`Pri`), which no command can address.
    Priority,
}

impl CurrentMemorySelector {
    /// The address for `ME` and `MR`, `None` for the priority channel.
    #[must_use]
    pub const fn address(self) -> Option<MemoryChannelAddress> {
        match self {
            Self::Address(address) => Some(address),
            Self::Priority => None,
        }
    }

    /// The channel number, `None` if this is no regular channel.
    #[must_use]
    pub const fn regular_channel(self) -> Option<RegularChannel> {
        match self.address() {
            Some(address) => address.regular_channel(),
            None => None,
        }
    }

    fn invalid(selector: &str) -> ValidationError {
        ValidationError::InvalidMemorySelector {
            selector: selector.to_owned(),
            detail: "expected 000-999, L00-L49, U00-U49, T01-T30, A01-A10, or Pri",
        }
    }
}

impl From<MemoryChannelAddress> for CurrentMemorySelector {
    fn from(address: MemoryChannelAddress) -> Self {
        Self::Address(address)
    }
}

impl From<RegularChannel> for CurrentMemorySelector {
    fn from(channel: RegularChannel) -> Self {
        Self::Address(channel.into())
    }
}

impl TryFrom<&str> for CurrentMemorySelector {
    type Error = ValidationError;

    fn try_from(selector: &str) -> Result<Self, Self::Error> {
        if selector == "Pri" {
            Ok(Self::Priority)
        } else {
            MemoryChannelAddress::try_from(selector)
                .map(Self::Address)
                .map_err(|_| Self::invalid(selector))
        }
    }
}

impl fmt::Display for CurrentMemorySelector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Address(address) => address.fmt(formatter),
            Self::Priority => formatter.write_str("Pri"),
        }
    }
}

/// The bits of unknown meaning beside the CTCSS, DCS and digital squelch codes
/// of a channel.
///
/// `FO`, `ME` and the memory carry them; a channel keeps them when it is
/// written back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChannelCodeUnidentifiedBits {
    ctcss_code_bits_7_to_6: u8,
    dcs_code_bit_7: bool,
    digital_squelch_code_bit_7: bool,
}

impl ChannelCodeUnidentifiedBits {
    /// Takes the two bits above the CTCSS code and the one above each of the other
    /// codes.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] if the two bits are above 3.
    pub const fn new(
        ctcss_code_bits_7_to_6: u8,
        dcs_code_bit_7: bool,
        digital_squelch_code_bit_7: bool,
    ) -> Result<Self, ValidationError> {
        if ctcss_code_bits_7_to_6 <= 3 {
            Ok(Self {
                ctcss_code_bits_7_to_6,
                dcs_code_bit_7,
                digital_squelch_code_bit_7,
            })
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "channel CTCSS-code unidentified bits 7:6",
                value: ctcss_code_bits_7_to_6,
                detail: "must fit two bits (0-3)",
            })
        }
    }

    /// The two bits above the CTCSS code, 0 to 3.
    #[must_use]
    pub const fn ctcss_code_bits_7_to_6(self) -> u8 {
        self.ctcss_code_bits_7_to_6
    }

    /// The bit above the DCS code.
    #[must_use]
    pub const fn dcs_code_bit_7(self) -> bool {
        self.dcs_code_bit_7
    }

    /// The bit above the digital squelch code.
    #[must_use]
    pub const fn digital_squelch_code_bit_7(self) -> bool {
        self.digital_squelch_code_bit_7
    }

    const fn ctcss_wire_value(self, code: CtcssCode) -> u8 {
        (self.ctcss_code_bits_7_to_6 << 6) | code.as_raw()
    }

    const fn dcs_wire_value(self, code: DcsCode) -> u8 {
        let high_bit = if self.dcs_code_bit_7 { 0x80 } else { 0 };
        high_bit | code.as_raw()
    }

    const fn digital_squelch_wire_value(self, code: DigitalSquelchCode) -> u8 {
        let high_bit = if self.digital_squelch_code_bit_7 {
            0x80
        } else {
            0
        };
        high_bit | code.as_raw()
    }
}

/// What a channel says about its transmit frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelTransmitValue {
    /// Distance from the receive frequency; [`ShiftDirection`] says whether above
    /// or below.
    RepeaterOffset(Frequency),
    /// The transmit frequency itself (odd split).
    SplitTransmitFrequency(Frequency),
}

impl fmt::Display for ChannelTransmitValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RepeaterOffset(offset) => write!(formatter, "repeater offset {offset}"),
            Self::SplitTransmitFrequency(frequency) => {
                write!(formatter, "split transmit frequency {frequency}")
            }
        }
    }
}

/// The settings that the answers of `FO` (a VFO) and `ME` (a memory channel)
/// have in common.
///
/// The answers hold no channel name and no RPT1 and RPT2; [`StoredChannel`] has
/// the repeaters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatChannelRecord {
    /// Receive frequency.
    pub receive_frequency: Frequency,
    /// Repeater offset, or the transmit frequency if the channel is an odd split.
    pub transmit_offset_or_frequency: Frequency,
    /// Tuning step for receiving.
    pub receive_step: StepSize,
    /// Tuning step for transmitting.
    pub transmit_step: StepSize,
    /// Mode.
    pub mode: ChannelMode,
    /// Whether fine tuning is on.
    pub fine_tuning: bool,
    /// Step of fine tuning.
    pub fine_step: FineStep,
    /// Which kind of tone or code is in use.
    pub tone_mode: ToneMode,
    /// Whether the receive and the transmit frequency are exchanged.
    pub reverse: bool,
    /// Direction of the repeater offset. An odd split stands in
    /// [`CatMemoryChannelRecord::split`].
    pub shift: ShiftDirection,
    /// Tone or 1750 Hz burst to transmit.
    pub tone_code: ToneCode,
    /// CTCSS tone of the squelch.
    pub ctcss_code: CtcssCode,
    /// DCS code.
    pub dcs_code: DcsCode,
    /// What is transmitted and what opens the squelch in the mode
    /// [`ToneMode::CrossTone`].
    pub cross_tone: CrossToneField,
    /// D-STAR destination callsign (URCALL).
    pub ur_call: DstarCallsign,
    /// Type of the D-STAR squelch.
    pub digital_squelch: DigitalSquelchType,
    /// Code of the D-STAR squelch.
    pub digital_squelch_code: DigitalSquelchCode,
    /// Bits of unknown meaning beside the three codes.
    pub unidentified_code_bits: ChannelCodeUnidentifiedBits,
}

/// A memory channel as `ME` answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatMemoryChannelRecord {
    /// The settings that `FO` answers as well.
    pub channel: CatChannelRecord,
    /// Whether the channel has its own transmit frequency (odd split).
    pub split: bool,
    /// Whether scans skip the channel.
    pub scan_lockout: bool,
}

impl CatMemoryChannelRecord {
    /// The transmit field as offset or as frequency.
    #[must_use]
    pub const fn transmit_value(&self) -> ChannelTransmitValue {
        if self.split {
            ChannelTransmitValue::SplitTransmitFrequency(self.channel.transmit_offset_or_frequency)
        } else {
            ChannelTransmitValue::RepeaterOffset(self.channel.transmit_offset_or_frequency)
        }
    }
}

/// What a channel transmits and what opens its squelch in cross-tone mode, for
/// repeaters that use two kinds of tone.
///
/// `[TONE]`, pressed four times, switches cross tone on. The display shows the
/// letters of the variants.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CrossToneType {
    /// Sends a DCS code, squelch without tone (`D/O`). Stored number 0.
    DcsOff = 0,
    /// Sends a tone, squelch waits for a DCS code (`T/D`). Stored number 1.
    ToneDcs = 1,
    /// Sends a DCS code, squelch waits for a CTCSS tone (`D/C`). Stored number 2.
    DcsCtcss = 2,
    /// Sends a tone, squelch waits for a CTCSS tone (`T/C`). Stored number 3.
    ToneCtcss = 3,
}

impl CrossToneType {
    /// Number of types.
    pub const COUNT: u8 = 4;
}

impl TryFrom<u8> for CrossToneType {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::DcsOff),
            1 => Ok(Self::ToneDcs),
            2 => Ok(Self::DcsCtcss),
            3 => Ok(Self::ToneCtcss),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "cross-tone type",
                value,
                detail: "must be 0-3",
            }),
        }
    }
}

impl From<CrossToneType> for u8 {
    fn from(ct: CrossToneType) -> Self {
        ct as Self
    }
}

/// The [`CrossToneType`] of a channel together with two bits of unknown
/// meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CrossToneField(u8);

impl CrossToneField {
    /// Highest number.
    pub const MAX: u8 = 0x0F;

    /// Checks a number: bits 1:0 are the type, bits 3:2 are unknown.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 15.
    pub const fn new(raw: u8) -> Result<Self, ValidationError> {
        if raw <= Self::MAX {
            Ok(Self(raw))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "cross-tone field",
                value: raw,
                detail: "must fit one hexadecimal digit (0x0-0xF)",
            })
        }
    }

    /// All four bits.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }

    /// The type, from bits 1:0.
    #[must_use]
    pub const fn tone_type(self) -> CrossToneType {
        let low_bits = self.0 & 0x03;
        if low_bits == 0 {
            CrossToneType::DcsOff
        } else if low_bits == 1 {
            CrossToneType::ToneDcs
        } else if low_bits == 2 {
            CrossToneType::DcsCtcss
        } else {
            CrossToneType::ToneCtcss
        }
    }

    /// The unknown bits 3:2, as 0 to 3.
    #[must_use]
    pub const fn unidentified_bits(self) -> u8 {
        self.0 >> 2
    }
}

checked_integer_traits!(CrossToneField, u8, as_raw, ValidationError);

impl From<CrossToneType> for CrossToneField {
    fn from(tone_type: CrossToneType) -> Self {
        Self(u8::from(tone_type))
    }
}

/// Bits 3:2 of byte `0x0E` of a stored channel. Their meaning is unknown;
/// radios use all four values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChannelByte0eBits3To2(u8);

impl ChannelByte0eBits3To2 {
    /// Number of values.
    pub const COUNT: u8 = 4;

    /// Checks the two bits.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 3.
    pub const fn new(raw: u8) -> Result<Self, ValidationError> {
        if raw < Self::COUNT {
            Ok(Self(raw))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "channel byte 0x0E bits 3:2",
                value: raw,
                detail: "must fit two bits (0-3)",
            })
        }
    }

    /// The two bits, 0 to 3.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(ChannelByte0eBits3To2, u8, as_raw, ValidationError);

/// Step of fine tuning: 20, 100, 500 or 1000 Hz.
///
/// Fine tuning works on Band B in LSB, USB, CW and AM. `[F]`, `[MHz]` switches
/// it on. The display then also shows the 100 Hz digit, and the normal step,
/// the MHz mode and the MHz scan are off. Switching it off keeps the frequency;
/// the next change uses the normal step. Each frequency range has its own fine
/// step.
///
/// The Operating Tips name a step of 200 Hz; the radio has 500 Hz.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FineStep {
    /// 20 Hz. Stored number 0.
    Hz20 = 0,
    /// 100 Hz. Stored number 1.
    Hz100 = 1,
    /// 500 Hz. Stored number 2.
    Hz500 = 2,
    /// 1000 Hz. Stored number 3.
    Hz1000 = 3,
}

impl FineStep {
    /// Number of steps.
    pub const COUNT: u8 = 4;

    /// All steps, the smallest first.
    pub const ALL: [Self; Self::COUNT as usize] =
        [Self::Hz20, Self::Hz100, Self::Hz500, Self::Hz1000];

    /// The step in Hz.
    #[must_use]
    pub const fn as_hz(self) -> u32 {
        match self {
            Self::Hz20 => 20,
            Self::Hz100 => 100,
            Self::Hz500 => 500,
            Self::Hz1000 => 1_000,
        }
    }
}

impl TryFrom<u8> for FineStep {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Hz20),
            1 => Ok(Self::Hz100),
            2 => Ok(Self::Hz500),
            3 => Ok(Self::Hz1000),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "fine step",
                value,
                detail: "must be 0-3",
            }),
        }
    }
}

impl From<FineStep> for u8 {
    fn from(fs: FineStep) -> Self {
        fs as Self
    }
}

impl fmt::Display for FineStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} Hz", self.as_hz())
    }
}

/// The settings of a memory channel as the memory and a `.d75` file hold them.
///
/// [`MemoryImage::channels`](crate::MemoryImage::channels) reads them from a
/// backup. Name, group and scan lockout stand elsewhere in the memory: see
/// [`ChannelDisplayName`](crate::types::ChannelDisplayName) and
/// [`StoredChannelFlag`]. The [module](self) has the layout of the 40 bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredChannel {
    /// The frequency on which the radio receives, also with reverse on.
    pub receive_frequency: Frequency,
    /// Repeater offset, or the transmit frequency if `split` is set.
    /// [`Self::transmit_value`] tells them apart.
    pub transmit_offset_or_frequency: Frequency,
    /// Tuning step for receiving.
    pub receive_step: StepSize,
    /// Tuning step for transmitting.
    pub transmit_step: StepSize,
    /// Mode.
    pub mode: ChannelMode,
    /// Whether fine tuning is on.
    pub fine_tuning: bool,
    /// Step of fine tuning.
    pub fine_step: FineStep,
    /// Which kind of tone or code is in use.
    pub tone_mode: ToneMode,
    /// Whether reverse is on. The receive frequency belongs to it, so other crates
    /// change both with [`Self::set_reverse`].
    pub(crate) reverse: bool,
    /// Whether the channel has its own transmit frequency (odd split).
    pub split: bool,
    /// Direction of the repeater offset.
    pub shift: ShiftDirection,
    /// Tone or 1750 Hz burst to transmit.
    pub tone_code: ToneCode,
    /// CTCSS tone of the squelch.
    pub ctcss_code: CtcssCode,
    /// DCS code.
    pub dcs_code: DcsCode,
    /// What is transmitted and what opens the squelch in the mode
    /// [`ToneMode::CrossTone`].
    pub cross_tone: CrossToneField,
    /// Two bits of unknown meaning.
    pub byte_0e_bits_3_to_2: ChannelByte0eBits3To2,
    /// Type of the D-STAR squelch.
    pub digital_squelch: DigitalSquelchType,
    /// D-STAR destination callsign (URCALL).
    pub ur_call: DstarCallsign,
    /// D-STAR access repeater (RPT1).
    pub rpt1: DstarCallsign,
    /// D-STAR link repeater or gateway (RPT2).
    pub rpt2: DstarCallsign,
    /// Code of the D-STAR squelch.
    pub digital_squelch_code: DigitalSquelchCode,
    /// Bits of unknown meaning beside the three codes.
    pub unidentified_code_bits: ChannelCodeUnidentifiedBits,
}

impl StoredChannel {
    /// Bytes of a stored channel.
    pub const BYTE_SIZE: usize = 40;

    /// Takes the unknown bits of `original`.
    pub(crate) const fn preserve_opaque_bits(&mut self, original: &Self) {
        self.unidentified_code_bits = original.unidentified_code_bits;
        self.byte_0e_bits_3_to_2 = original.byte_0e_bits_3_to_2;
        self.cross_tone = CrossToneField((self.cross_tone.0 & 3) | (original.cross_tone.0 & !3));
    }

    /// Whether reverse is on.
    #[must_use]
    pub const fn reverse(&self) -> bool {
        self.reverse
    }

    /// The frequency on which the radio transmits: the receive frequency with the
    /// repeater offset, or the own transmit frequency of an odd split. With reverse
    /// on, the offset counts the other way: `Plus` then transmits below the receive
    /// frequency.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IntegerOutOfRange`] if this is not a frequency from 1 Hz
    /// to 4,294,967,294 Hz.
    pub fn transmit_frequency(&self) -> Result<Frequency, ValidationError> {
        let receive = i64::from(self.receive_frequency.as_hz());
        let value = i64::from(self.transmit_offset_or_frequency.as_hz());
        let shift = match self.shift {
            ShiftDirection::Simplex => 0,
            ShiftDirection::Plus => value,
            ShiftDirection::Minus => -value,
            ShiftDirection::Minus7Point6MHz => -7_600_000,
        };
        let transmit = if self.split {
            value
        } else if self.reverse {
            receive - shift
        } else {
            receive + shift
        };
        u32::try_from(transmit)
            .ok()
            .filter(|hertz| !matches!(*hertz, 0 | u32::MAX))
            .map(Frequency::new)
            .ok_or(ValidationError::IntegerOutOfRange {
                name: "stored channel transmit frequency",
                value: transmit,
                detail: "must be 1-4,294,967,294 Hz",
            })
    }

    /// Turns reverse on or off. The radio then receives where it transmitted and
    /// transmits where it received; shift and offset stay. If reverse is already
    /// so, nothing changes.
    ///
    /// This is what the `[REV]` key does with the firmware 1.03. It is unverified
    /// on a radio.
    ///
    /// An odd split has no reverse. Turning it off there only clears a flag without
    /// effect.
    ///
    /// # Errors
    ///
    /// The channel stays as it is.
    ///
    /// - [`ValidationError::SettingOutOfRange`]: reverse cannot be turned on for an
    ///   odd split.
    /// - [`ValidationError::IntegerOutOfRange`]: there is no
    ///   [`transmit_frequency`](Self::transmit_frequency).
    pub fn set_reverse(&mut self, reverse: bool) -> Result<(), ValidationError> {
        if self.split {
            if reverse {
                return Err(ValidationError::SettingOutOfRange {
                    name: "reverse",
                    value: 1,
                    detail: "a channel with its own transmit frequency has no reverse",
                });
            }
        } else if self.reverse != reverse {
            self.receive_frequency = self.transmit_frequency()?;
        }
        self.reverse = reverse;
        Ok(())
    }

    /// Checks that this can be the record of a channel that is used.
    ///
    /// [`Self::from_bytes`] does not know the flag of the channel and also takes
    /// the records of empty channels.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IntegerOutOfRange`] if the receive frequency is 0 or
    /// `u32::MAX`, as in an empty record.
    pub const fn validate_programmed(&self) -> Result<(), ValidationError> {
        let frequency = self.receive_frequency.as_hz();
        if frequency == 0 || frequency == u32::MAX {
            Err(ValidationError::IntegerOutOfRange {
                name: "stored channel receive frequency",
                value: frequency as i64,
                detail: "must be 1-4,294,967,294 Hz",
            })
        } else {
            Ok(())
        }
    }

    /// Reads a channel from its 40 bytes.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::FieldParse`] unless there are 40 bytes and each field holds
    /// a number that the radio uses. The NFM bit must agree with the mode.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let actual_length = bytes.len();
        let bytes: &[u8; Self::BYTE_SIZE] = bytes.try_into().map_err(|_| {
            Self::parse_error(
                "length",
                format!(
                    "expected exactly {} bytes, got {actual_length}",
                    Self::BYTE_SIZE
                ),
            )
        })?;

        let receive_frequency = Frequency::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let transmit_offset_or_frequency =
            Frequency::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);

        let receive_step = Self::parse_field("receive step", StepSize::try_from(bytes[0x08] >> 4))?;
        let transmit_step =
            Self::parse_field("transmit step", StepSize::try_from(bytes[0x08] & 0x0F))?;

        let mode_and_fine = bytes[0x09];
        let mode = Self::parse_field("mode", ChannelMode::try_from(mode_and_fine >> 4))?;
        let nfm_marker = mode_and_fine & 0x08 != 0;
        let expected_nfm_marker = mode == ChannelMode::Nfm;
        if nfm_marker != expected_nfm_marker {
            return Err(Self::parse_error(
                "NFM marker",
                format!(
                    "bit 3 is {}, but mode {mode} requires {}",
                    u8::from(nfm_marker),
                    u8::from(expected_nfm_marker),
                ),
            ));
        }
        let fine_tuning = mode_and_fine & 0x04 != 0;
        let fine_step = Self::parse_field("fine step", FineStep::try_from(mode_and_fine & 0x03))?;

        let tone_and_shift = bytes[0x0A];
        let tone_mode = Self::parse_field("tone mode", ToneMode::try_from(tone_and_shift >> 4))?;
        let reverse = tone_and_shift & 0x08 != 0;
        let split = tone_and_shift & 0x04 != 0;
        let shift = Self::parse_field("shift", ShiftDirection::try_from(tone_and_shift & 0x03))?;

        let transmit_tone_code = Self::parse_field("tone code", ToneCode::new(bytes[0x0B]))?;
        let ctcss_code = Self::parse_field("CTCSS code", CtcssCode::new(bytes[0x0C] & 0x3F))?;
        let dcs_code = Self::parse_field("DCS code", DcsCode::new(bytes[0x0D] & 0x7F))?;

        let cross_route_and_squelch = bytes[0x0E];
        let cross_tone = Self::parse_field(
            "cross-tone field",
            CrossToneField::new(cross_route_and_squelch >> 4),
        )?;
        let byte_0e_bits_3_to_2 = Self::parse_field(
            "byte 0x0E bits 3:2",
            ChannelByte0eBits3To2::new((cross_route_and_squelch >> 2) & 0x03),
        )?;
        let digital_squelch = Self::parse_field(
            "digital squelch",
            DigitalSquelchType::try_from(cross_route_and_squelch & 0x03),
        )?;

        let mut ur_call_bytes = [0_u8; DstarCallsign::WIRE_LEN];
        ur_call_bytes.copy_from_slice(&bytes[0x0F..0x17]);
        let ur_call =
            Self::parse_field("URCALL", DstarCallsign::try_from_flash_bytes(ur_call_bytes))?;

        let mut rpt1_bytes = [0_u8; DstarCallsign::WIRE_LEN];
        rpt1_bytes.copy_from_slice(&bytes[0x17..0x1F]);
        let rpt1 = Self::parse_field("RPT1", DstarCallsign::try_from_flash_bytes(rpt1_bytes))?;

        let mut rpt2_bytes = [0_u8; DstarCallsign::WIRE_LEN];
        rpt2_bytes.copy_from_slice(&bytes[0x1F..0x27]);
        let rpt2 = Self::parse_field("RPT2", DstarCallsign::try_from_flash_bytes(rpt2_bytes))?;

        let digital_squelch_code = Self::parse_field(
            "digital squelch code",
            DigitalSquelchCode::new(bytes[0x27] & 0x7F),
        )?;
        let unidentified_code_bits = ChannelCodeUnidentifiedBits {
            ctcss_code_bits_7_to_6: bytes[0x0C] >> 6,
            dcs_code_bit_7: bytes[0x0D] & 0x80 != 0,
            digital_squelch_code_bit_7: bytes[0x27] & 0x80 != 0,
        };

        Ok(Self {
            receive_frequency,
            transmit_offset_or_frequency,
            receive_step,
            transmit_step,
            mode,
            fine_tuning,
            fine_step,
            tone_mode,
            reverse,
            split,
            shift,
            tone_code: transmit_tone_code,
            ctcss_code,
            dcs_code,
            cross_tone,
            byte_0e_bits_3_to_2,
            digital_squelch,
            ur_call,
            rpt1,
            rpt2,
            digital_squelch_code,
            unidentified_code_bits,
        })
    }

    /// The 40 bytes of the channel.
    #[must_use]
    pub fn to_bytes(&self) -> [u8; Self::BYTE_SIZE] {
        let mut bytes = [0_u8; Self::BYTE_SIZE];

        bytes[0x00..0x04].copy_from_slice(&self.receive_frequency.to_le_bytes());
        bytes[0x04..0x08].copy_from_slice(&self.transmit_offset_or_frequency.to_le_bytes());

        bytes[0x08] = (u8::from(self.receive_step) << 4) | u8::from(self.transmit_step);
        bytes[0x09] = (u8::from(self.mode) << 4)
            | (u8::from(self.mode == ChannelMode::Nfm) << 3)
            | (u8::from(self.fine_tuning) << 2)
            | u8::from(self.fine_step);
        bytes[0x0A] = (u8::from(self.tone_mode) << 4)
            | (u8::from(self.reverse) << 3)
            | (u8::from(self.split) << 2)
            | u8::from(self.shift);
        bytes[0x0B] = self.tone_code.as_raw();
        bytes[0x0C] = self
            .unidentified_code_bits
            .ctcss_wire_value(self.ctcss_code);
        bytes[0x0D] = self.unidentified_code_bits.dcs_wire_value(self.dcs_code);
        bytes[0x0E] = (u8::from(self.cross_tone) << 4)
            | (u8::from(self.byte_0e_bits_3_to_2) << 2)
            | u8::from(self.digital_squelch);

        bytes[0x0F..0x17].copy_from_slice(&self.ur_call.to_flash_bytes());
        bytes[0x17..0x1F].copy_from_slice(&self.rpt1.to_flash_bytes());
        bytes[0x1F..0x27].copy_from_slice(&self.rpt2.to_flash_bytes());
        bytes[0x27] = self
            .unidentified_code_bits
            .digital_squelch_wire_value(self.digital_squelch_code);

        bytes
    }

    fn parse_field<T, E>(field: &'static str, result: Result<T, E>) -> Result<T, ProtocolError>
    where
        E: fmt::Display,
    {
        result.map_err(|error| Self::parse_error(field, error))
    }

    fn parse_error(field: &'static str, detail: impl fmt::Display) -> ProtocolError {
        ProtocolError::FieldParse {
            command: "stored channel".to_owned(),
            field: field.to_owned(),
            detail: detail.to_string(),
        }
    }

    /// The transmit field as offset or as frequency.
    #[must_use]
    pub const fn transmit_value(&self) -> ChannelTransmitValue {
        if self.split {
            ChannelTransmitValue::SplitTransmitFrequency(self.transmit_offset_or_frequency)
        } else {
            ChannelTransmitValue::RepeaterOffset(self.transmit_offset_or_frequency)
        }
    }
}

/// The 40 bytes of a channel record: a [`StoredChannel`] if the channel is
/// used, else the bytes as they are.
///
/// The records of unused channels are mostly filled with `0xFF`, which is no
/// valid channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredChannelData(StoredChannelDataState);

#[derive(Debug, Clone, PartialEq, Eq)]
enum StoredChannelDataState {
    Programmed(StoredChannel),
    Unprogrammed([u8; StoredChannel::BYTE_SIZE]),
}

impl StoredChannelData {
    /// The record of a channel that is used.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IntegerOutOfRange`] if the receive frequency is 0 or
    /// `u32::MAX`.
    pub fn new_programmed(channel: StoredChannel) -> Result<Self, ValidationError> {
        channel.validate_programmed()?;
        Ok(Self(StoredChannelDataState::Programmed(channel)))
    }

    pub(crate) const fn new_unprogrammed(bytes: [u8; StoredChannel::BYTE_SIZE]) -> Self {
        Self(StoredChannelDataState::Unprogrammed(bytes))
    }

    /// Reads a record. `flag` says whether the channel is used.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::FieldParse`] unless there are 40 bytes, and if a channel
    /// that is used has an invalid field.
    pub fn from_bytes(bytes: &[u8], flag: StoredChannelFlag) -> Result<Self, ProtocolError> {
        if flag.is_programmed() {
            let channel = StoredChannel::from_bytes(bytes)?;
            Self::new_programmed(channel)
                .map_err(|error| StoredChannel::parse_error("receive frequency", error))
        } else {
            let actual_length = bytes.len();
            let wire = bytes.try_into().map_err(|_| ProtocolError::FieldParse {
                command: "stored channel data".to_owned(),
                field: "length".to_owned(),
                detail: format!(
                    "expected exactly {} bytes, got {actual_length}",
                    StoredChannel::BYTE_SIZE,
                ),
            })?;
            Ok(Self::new_unprogrammed(wire))
        }
    }

    /// The channel, `None` if it is not used.
    #[must_use]
    pub const fn programmed(&self) -> Option<&StoredChannel> {
        match &self.0 {
            StoredChannelDataState::Programmed(channel) => Some(channel),
            StoredChannelDataState::Unprogrammed(_) => None,
        }
    }

    /// The bytes of an unused channel, `None` if it is used.
    #[must_use]
    pub const fn unprogrammed_bytes(&self) -> Option<&[u8; StoredChannel::BYTE_SIZE]> {
        match &self.0 {
            StoredChannelDataState::Programmed(_) => None,
            StoredChannelDataState::Unprogrammed(bytes) => Some(bytes),
        }
    }

    /// The 40 bytes of the record.
    #[must_use]
    pub fn to_bytes(&self) -> [u8; StoredChannel::BYTE_SIZE] {
        match &self.0 {
            StoredChannelDataState::Programmed(channel) => channel.to_bytes(),
            StoredChannelDataState::Unprogrammed(bytes) => *bytes,
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::error::ValidationError;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn synthetic_stored_channel(receive_frequency: Frequency) -> StoredChannel {
        let mut wire = [0_u8; StoredChannel::BYTE_SIZE];
        wire[..4].copy_from_slice(&receive_frequency.to_le_bytes());
        StoredChannel::from_bytes(&wire).unwrap_or_else(|error| {
            unreachable!("fixed all-zero synthetic channel record must decode: {error}")
        })
    }

    fn to_test_err<E: fmt::Debug>(error: E) -> TestCaseError {
        TestCaseError::fail(format!("{error:?}"))
    }

    proptest! {
        #[test]
        fn reverse_exchanges_both_frequencies_and_a_second_time_restores_them(
            receive in 1..u32::MAX,
            transmit_value in any::<u32>(),
            shift in 0_u8..4,
            split in any::<bool>(),
            is_reversed in any::<bool>(),
        ) {
            let mut channel = synthetic_stored_channel(Frequency::new(receive));
            channel.transmit_offset_or_frequency = Frequency::new(transmit_value);
            channel.shift = ShiftDirection::try_from(shift).map_err(to_test_err)?;
            channel.split = split;
            channel.reverse = is_reversed && !split;
            let before = channel.clone();
            if channel.set_reverse(!before.reverse).is_ok() {
                let transmitted = before.transmit_frequency().map_err(to_test_err)?;
                prop_assert_eq!(channel.receive_frequency, transmitted);
                let transmits = channel.transmit_frequency().map_err(to_test_err)?;
                prop_assert_eq!(transmits, before.receive_frequency);
                channel.set_reverse(before.reverse).map_err(to_test_err)?;
            }
            prop_assert_eq!(channel, before);
        }
    }

    #[test]
    fn stored_channel_flag_preserves_physical_opaque_bits() -> TestResult {
        let wire = [0x08, 0xA0, 0x00, 0x00];
        let flag = StoredChannelFlag::try_from_wire(wire)?;
        assert!(flag.is_programmed());
        assert_eq!(flag.band(), Some(MemoryChannelBand::Vhf));
        assert_eq!(flag.group(), Some(MemoryGroup::new(0)?));
        assert_eq!(flag.scan_lockout(), Some(false));
        assert_eq!(flag.to_wire_bytes(), wire);
        Ok(())
    }

    #[test]
    fn stored_channel_flag_decodes_verified_50_mhz_code() -> TestResult {
        let flag = StoredChannelFlag::try_from_wire([0x05, 0x01, 0x07, 0xA5])?;
        assert_eq!(flag.band(), Some(MemoryChannelBand::Band50MHz));
        assert_eq!(flag.group(), Some(MemoryGroup::new(7)?));
        assert_eq!(flag.scan_lockout(), Some(true));
        assert_eq!(flag.to_wire_bytes(), [0x05, 0x01, 0x07, 0xA5]);
        Ok(())
    }

    #[test]
    fn stored_channel_flag_rejects_unverified_programmed_fields() {
        assert!(matches!(
            StoredChannelFlag::try_from_wire([0x03, 0x00, 0x00, 0xFF]),
            Err(ValidationError::MemoryChannelBandOutOfRange { marker: 3 })
        ));
        assert!(matches!(
            StoredChannelFlag::try_from_wire([0x00, 0x00, 30, 0xFF]),
            Err(ValidationError::MemoryGroupOutOfRange { group: 30 })
        ));
    }

    #[test]
    fn stored_channel_flag_keeps_empty_record_opaque() -> TestResult {
        let wire = [0xFF, 0xA5, 0xFE, 0x00];
        let flag = StoredChannelFlag::try_from_wire(wire)?;
        assert!(flag.is_empty());
        assert_eq!(flag.band(), None);
        assert_eq!(flag.group(), None);
        assert_eq!(flag.scan_lockout(), None);
        assert_eq!(flag.to_wire_bytes(), wire);
        Ok(())
    }

    #[test]
    fn empty_regular_channel_flags_retain_the_default_hundreds_group() -> TestResult {
        let channel_140 = RegularChannel::new(140)?;
        let channel_999 = RegularChannel::new(999)?;

        assert_eq!(
            StoredChannelFlag::empty_for_regular_channel(channel_140).to_wire_bytes(),
            [0xFF, 0x00, 0x01, 0xFF],
        );
        assert_eq!(
            StoredChannelFlag::empty_for_regular_channel(channel_999).to_wire_bytes(),
            [0xFF, 0x00, 0x09, 0xFF],
        );
        Ok(())
    }

    #[test]
    fn stored_channel_data_preserves_every_unprogrammed_byte() -> TestResult {
        let mut wire = [0xFF; StoredChannel::BYTE_SIZE];
        wire[0x0E] = 0x6B;
        wire[0x27] = 0x80;
        let flag = StoredChannelFlag::empty_for_regular_channel(RegularChannel::new(140)?);

        let stored = StoredChannelData::from_bytes(&wire, flag)?;

        assert_eq!(stored.programmed(), None);
        assert_eq!(stored.unprogrammed_bytes(), Some(&wire));
        assert_eq!(stored.to_bytes(), wire);
        Ok(())
    }

    fn populated_stored_channel() -> Result<StoredChannel, ValidationError> {
        Ok(StoredChannel {
            receive_frequency: Frequency::new(145_670_000),
            transmit_offset_or_frequency: Frequency::new(600_000),
            receive_step: StepSize::Hz12500,
            transmit_step: StepSize::Hz25000,
            mode: ChannelMode::Lsb,
            fine_tuning: true,
            fine_step: FineStep::Hz500,
            tone_mode: ToneMode::CrossTone,
            reverse: true,
            split: true,
            shift: ShiftDirection::Plus,
            tone_code: ToneCode::new(50)?,
            ctcss_code: CtcssCode::new(12)?,
            dcs_code: DcsCode::new(42)?,
            cross_tone: CrossToneField::new(0x09)?,
            byte_0e_bits_3_to_2: ChannelByte0eBits3To2::new(2)?,
            digital_squelch: DigitalSquelchType::CallsignSquelch,
            ur_call: DstarCallsign::new("CQCQCQ")?,
            rpt1: DstarCallsign::new("W1AW   B")?,
            rpt2: DstarCallsign::new("W1AW   G")?,
            digital_squelch_code: DigitalSquelchCode::new(99)?,
            unidentified_code_bits: ChannelCodeUnidentifiedBits::new(3, true, true)?,
        })
    }

    #[test]
    fn stored_channel_full_record_round_trips_losslessly() -> TestResult {
        let channel = populated_stored_channel()?;
        let bytes = channel.to_bytes();

        assert_eq!(bytes.len(), StoredChannel::BYTE_SIZE);
        assert_eq!(&bytes[0x00..0x04], &145_670_000_u32.to_le_bytes());
        assert_eq!(&bytes[0x04..0x08], &600_000_u32.to_le_bytes());
        assert_eq!(bytes[0x08], 0x58);
        assert_eq!(bytes[0x09], 0x36);
        assert_eq!(bytes[0x0A], 0x1D);
        assert_eq!(bytes[0x0B], 50);
        assert_eq!(bytes[0x0C], 0xCC);
        assert_eq!(bytes[0x0D], 0xAA);
        assert_eq!(bytes[0x0E], 0x9A);
        assert_eq!(&bytes[0x0F..0x17], b"CQCQCQ\0\0");
        assert_eq!(&bytes[0x17..0x1F], b"W1AW   B");
        assert_eq!(&bytes[0x1F..0x27], b"W1AW   G");
        assert_eq!(bytes[0x27], 0xE3);
        assert_eq!(StoredChannel::from_bytes(&bytes)?, channel);
        assert_eq!(
            channel.transmit_value(),
            ChannelTransmitValue::SplitTransmitFrequency(Frequency::new(600_000)),
        );
        assert_eq!(channel.unidentified_code_bits.ctcss_code_bits_7_to_6(), 3);
        assert!(channel.unidentified_code_bits.dcs_code_bit_7());
        assert!(channel.unidentified_code_bits.digital_squelch_code_bit_7());
        Ok(())
    }

    #[test]
    fn channel_transmit_value_distinguishes_offset_from_split_frequency() {
        let offset = StoredChannel {
            transmit_offset_or_frequency: Frequency::new(600_000),
            ..synthetic_stored_channel(Frequency::new(1))
        };
        assert_eq!(
            offset.transmit_value(),
            ChannelTransmitValue::RepeaterOffset(Frequency::new(600_000)),
        );

        let split = StoredChannel {
            transmit_offset_or_frequency: Frequency::new(146_520_000),
            split: true,
            ..synthetic_stored_channel(Frequency::new(1))
        };
        assert_eq!(
            split.transmit_value(),
            ChannelTransmitValue::SplitTransmitFrequency(Frequency::new(146_520_000)),
        );
    }

    #[test]
    fn stored_channel_mode_nibble_and_nfm_marker_are_exact() -> TestResult {
        for raw in 0..ChannelMode::COUNT {
            let mode = ChannelMode::try_from(raw)?;
            let channel = StoredChannel {
                mode,
                ..synthetic_stored_channel(Frequency::new(1))
            };
            let bytes = channel.to_bytes();

            assert_eq!(bytes[0x09] >> 4, raw);
            assert_eq!(bytes[0x09] & 0x08 != 0, mode == ChannelMode::Nfm);
            assert_eq!(StoredChannel::from_bytes(&bytes)?.mode, mode);
        }
        Ok(())
    }

    #[test]
    fn stored_channel_rejects_contradictory_nfm_markers() {
        let mut fm_with_marker = synthetic_stored_channel(Frequency::new(1)).to_bytes();
        fm_with_marker[0x09] |= 0x08;
        assert!(StoredChannel::from_bytes(&fm_with_marker).is_err());

        let mut nfm_without_marker = StoredChannel {
            mode: ChannelMode::Nfm,
            ..synthetic_stored_channel(Frequency::new(1))
        }
        .to_bytes();
        nfm_without_marker[0x09] &= !0x08;
        assert!(StoredChannel::from_bytes(&nfm_without_marker).is_err());
    }

    #[test]
    fn stored_channel_tone_mode_is_exactly_one_selection() -> TestResult {
        for tone_mode in ToneMode::ALL {
            let channel = StoredChannel {
                tone_mode,
                ..synthetic_stored_channel(Frequency::new(1))
            };
            let bytes = channel.to_bytes();
            assert_eq!(bytes[0x0A] >> 4, u8::from(tone_mode));
            assert_eq!(StoredChannel::from_bytes(&bytes)?.tone_mode, tone_mode);
        }

        for invalid_nibble in [3_u8, 5, 6, 7, 9, 0x0F] {
            let mut bytes = synthetic_stored_channel(Frequency::new(1)).to_bytes();
            bytes[0x0A] = invalid_nibble << 4;
            assert!(StoredChannel::from_bytes(&bytes).is_err());
        }
        Ok(())
    }

    #[test]
    fn stored_channel_step_and_shift_domains_round_trip() -> TestResult {
        for receive_raw in 0..StepSize::COUNT {
            for transmit_raw in 0..StepSize::COUNT {
                let receive_step = StepSize::try_from(receive_raw)?;
                let transmit_step = StepSize::try_from(transmit_raw)?;
                let channel = StoredChannel {
                    receive_step,
                    transmit_step,
                    ..synthetic_stored_channel(Frequency::new(1))
                };
                let parsed = StoredChannel::from_bytes(&channel.to_bytes())?;
                assert_eq!(parsed.receive_step, receive_step);
                assert_eq!(parsed.transmit_step, transmit_step);
            }
        }

        for shift_raw in 0..ShiftDirection::COUNT {
            let shift = ShiftDirection::try_from(shift_raw)?;
            let channel = StoredChannel {
                shift,
                ..synthetic_stored_channel(Frequency::new(1))
            };
            assert_eq!(StoredChannel::from_bytes(&channel.to_bytes())?.shift, shift);
        }
        Ok(())
    }

    #[test]
    fn stored_channel_unidentified_and_digital_squelch_fields_round_trip() -> TestResult {
        for raw in 0..ChannelByte0eBits3To2::COUNT {
            let bits = ChannelByte0eBits3To2::new(raw)?;
            let channel = StoredChannel {
                byte_0e_bits_3_to_2: bits,
                ..synthetic_stored_channel(Frequency::new(1))
            };
            assert_eq!(
                StoredChannel::from_bytes(&channel.to_bytes())?.byte_0e_bits_3_to_2,
                bits,
            );
        }

        for squelch_raw in 0..DigitalSquelchType::COUNT {
            let digital_squelch = DigitalSquelchType::try_from(squelch_raw)?;
            let channel = StoredChannel {
                digital_squelch,
                ..synthetic_stored_channel(Frequency::new(1))
            };
            assert_eq!(
                StoredChannel::from_bytes(&channel.to_bytes())?.digital_squelch,
                digital_squelch,
            );
        }
        Ok(())
    }

    #[test]
    fn programmed_channel_data_rejects_empty_frequency_markers() -> TestResult {
        let flag =
            StoredChannelFlag::programmed(MemoryChannelBand::Vhf, MemoryGroup::new(0)?, false);
        for marker in [0, u32::MAX] {
            let wire = synthetic_stored_channel(Frequency::new(marker)).to_bytes();
            assert!(
                StoredChannelData::from_bytes(&wire, flag).is_err(),
                "programmed receive-frequency marker {marker} must be rejected",
            );
        }
        Ok(())
    }

    #[test]
    fn stored_channel_rejects_every_out_of_domain_wire_field() -> TestResult {
        let invalid_fields = [
            (0x08, 0xF0, "receive step"),
            (0x08, 0x0F, "transmit step"),
            (0x0C, 50, "CTCSS code"),
            (0x0D, 104, "DCS code"),
            (0x0E, 0x0F, "digital squelch"),
            (0x27, 100, "digital squelch code"),
        ];

        for (offset, value, description) in invalid_fields {
            let mut bytes = synthetic_stored_channel(Frequency::new(1)).to_bytes();
            let byte = bytes
                .get_mut(offset)
                .ok_or("test field offset exceeds stored-channel record")?;
            *byte = value;
            assert!(
                StoredChannel::from_bytes(&bytes).is_err(),
                "{description} value 0x{value:02X} must be rejected",
            );
        }
        Ok(())
    }

    #[test]
    fn stored_channel_requires_exact_record_length() {
        for length in [StoredChannel::BYTE_SIZE - 1, StoredChannel::BYTE_SIZE + 1] {
            let bytes = vec![0_u8; length];
            assert!(StoredChannel::from_bytes(&bytes).is_err());
        }
    }

    #[test]
    fn cross_tone_field_preserves_every_wire_nibble() -> TestResult {
        for raw in 0..=CrossToneField::MAX {
            let field = CrossToneField::new(raw)?;
            assert_eq!(field.as_raw(), raw);
            assert_eq!(u8::from(field.tone_type()), raw & 0x03);
            assert_eq!(field.unidentified_bits(), raw >> 2);

            let channel = StoredChannel {
                cross_tone: field,
                ..synthetic_stored_channel(Frequency::new(1))
            };
            assert_eq!(
                StoredChannel::from_bytes(&channel.to_bytes())?.cross_tone,
                field
            );
        }
        assert!(CrossToneField::new(CrossToneField::MAX + 1).is_err());
        Ok(())
    }

    #[test]
    fn cross_tone_and_fine_step_wire_values_round_trip() -> TestResult {
        for raw in 0..CrossToneType::COUNT {
            let value = CrossToneType::try_from(raw)?;
            assert_eq!(u8::from(value), raw);
        }
        assert!(CrossToneType::try_from(CrossToneType::COUNT).is_err());

        for raw in 0..FineStep::COUNT {
            let value = FineStep::try_from(raw)?;
            assert_eq!(u8::from(value), raw);
        }
        assert!(FineStep::try_from(FineStep::COUNT).is_err());
        Ok(())
    }

    #[test]
    fn fine_steps_ascend_in_wire_order_and_display_their_hertz() {
        for ((raw, step), hertz) in (0_u8..).zip(FineStep::ALL).zip([20, 100, 500, 1_000]) {
            assert_eq!(u8::from(step), raw, "wire value of {step}");
            assert_eq!(step.as_hz(), hertz, "size of step {raw}");
            assert_eq!(step.to_string(), format!("{hertz} Hz"), "display");
        }
    }

    #[test]
    fn memory_group_parses_only_numbers_of_the_thirty_groups() -> TestResult {
        for group in MemoryGroup::all() {
            assert_eq!(group.to_string().parse::<MemoryGroup>()?, group, "{group}");
        }
        assert!(
            matches!(
                "30".parse::<MemoryGroup>(),
                Err(ValidationError::MemoryGroupOutOfRange { group: 30 })
            ),
            "group 30 was accepted"
        );
        for text in ["", "one", "-1", "256"] {
            let parsed = text.parse::<MemoryGroup>();
            assert!(
                matches!(&parsed, Err(ValidationError::InvalidTextValue { value, .. }) if value == text),
                "{text:?} gave {parsed:?}"
            );
        }
        Ok(())
    }
}
