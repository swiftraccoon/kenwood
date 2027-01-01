//! VFO, memory and CALL mode, the addresses of memory channels, steps, and the
//! roles of the two bands.

use std::fmt;

use checked_newtype::{checked_integer_traits, forward_formats};

use crate::error::{SettingName, ValidationError};
use crate::types::{Band, Frequency};

/// The number of a regular memory channel, 0 to 999.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RegularChannel(u16);

impl RegularChannel {
    /// The highest number.
    pub const MAX: u16 = 999;

    /// Check a number.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(value: u16) -> Result<Self, ValidationError> {
        if value <= Self::MAX {
            Ok(Self(value))
        } else {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::MemoryChannel,
                value: value as u64,
                max: Self::MAX as u64,
            })
        }
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

checked_integer_traits!(RegularChannel, u16, get, ValidationError);
forward_formats!(RegularChannel, get: Display);

/// The number of a pair of memory channels for the program scan, 0 to 49.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProgramScanIndex(u8);

impl ProgramScanIndex {
    /// The highest number.
    pub const MAX: u8 = 49;

    /// Check a number.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value <= Self::MAX {
            Ok(Self(value))
        } else {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::ProgramScanIndex,
                value: value as u64,
                max: Self::MAX as u64,
            })
        }
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(ProgramScanIndex, u8, get, ValidationError);
forward_formats!(ProgramScanIndex, get: Display);

/// Where a band takes its frequency from (`VM`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TuningMode {
    /// From its VFO (`0`), which [`Radio::tune`](crate::Radio::tune) sets.
    Vfo = 0,
    /// From a memory channel (`1`).
    /// [`Radio::get_current_channel`](crate::Radio::get_current_channel) says
    /// which.
    Memory = 1,
    /// From a CALL channel (`2`).
    ///
    /// There are six, one for FM and one for DV in each of the ranges VHF, 220 MHz
    /// and UHF. The band takes the one for the range and the mode that it had
    /// before.
    ///
    /// [`Radio::get_channel_record`](crate::Radio::get_channel_record) reads it.
    /// The radio refuses to change the mode or the record meanwhile. A CALL channel
    /// is changed in programming mode, with [`memory`](crate::memory).
    Call = 2,
    /// From the D-STAR repeater list (`3`).
    ///
    /// The band has the frequency and the offset of the selected repeater, and its
    /// mode is [`OperatingMode::Dr`](crate::types::OperatingMode::Dr).
    DStarRepeater = 3,
}

impl TuningMode {
    /// The number that the command carries.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for TuningMode {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Vfo),
            1 => Ok(Self::Memory),
            2 => Ok(Self::Call),
            3 => Ok(Self::DStarRepeater),
            _ => Err(ValidationError::SettingOutOfRange {
                setting: SettingName::TuningMode,
                value: u64::from(value),
                max: 3,
            }),
        }
    }
}

impl fmt::Display for TuningMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Vfo => "VFO",
            Self::Memory => "Memory",
            Self::Call => "CALL",
            Self::DStarRepeater => "DR",
        })
    }
}

/// On which side of the receive frequency a channel with an offset transmits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShiftDirection {
    /// On the receive frequency itself (`0`).
    Simplex = 0,
    /// Above it (`1`).
    Plus = 1,
    /// Below it (`2`).
    Minus = 2,
    /// 7.6 MHz below it, whatever the offset is (`3`). Only a TM-D750E offers it.
    Minus7Point6MHz = 3,
}

impl ShiftDirection {
    /// The number that a command carries.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for ShiftDirection {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Simplex),
            1 => Ok(Self::Plus),
            2 => Ok(Self::Minus),
            3 => Ok(Self::Minus7Point6MHz),
            _ => Err(ValidationError::SettingOutOfRange {
                setting: SettingName::ShiftDirection,
                value: u64::from(value),
                max: 3,
            }),
        }
    }
}

impl fmt::Display for ShiftDirection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Simplex => "simplex",
            Self::Plus => "+",
            Self::Minus => "-",
            Self::Minus7Point6MHz => "-7.6 MHz",
        })
    }
}

/// A memory channel, as
/// [`Radio::get_memory_channel`](crate::Radio::get_memory_channel) and the
/// other methods for channels take it.
///
/// ```
/// use kenwood_tmd750::types::MemoryChannelAddress;
///
/// let channel = MemoryChannelAddress::regular(21)?;
/// assert_eq!(channel.to_string(), "021");
/// assert!(MemoryChannelAddress::regular(1000).is_err());
/// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
/// ```
///
/// A command has three characters for it, which each variant shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemoryChannelAddress {
    /// A regular channel, `000` to `999`.
    Regular(RegularChannel),
    /// The lower limit of a program scan, `L00` to `L49`.
    ProgramScanLower(ProgramScanIndex),
    /// The upper limit of a program scan, `U00` to `U49`.
    ProgramScanUpper(ProgramScanIndex),
    /// The channel of the priority scan, `Pri`.
    Priority,
}

impl MemoryChannelAddress {
    /// The highest number of a regular channel.
    pub const MAX_REGULAR: u16 = 999;
    /// The highest number of a pair for the program scan.
    pub const MAX_PROGRAM_SCAN: u8 = 49;

    /// A regular channel.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX_REGULAR`].
    pub fn regular(channel: u16) -> Result<Self, ValidationError> {
        match RegularChannel::new(channel) {
            Ok(channel) => Ok(Self::Regular(channel)),
            Err(error) => Err(error),
        }
    }

    /// The lower limit of a program scan.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above
    /// [`Self::MAX_PROGRAM_SCAN`].
    pub fn program_scan_lower(index: u8) -> Result<Self, ValidationError> {
        match ProgramScanIndex::new(index) {
            Ok(index) => Ok(Self::ProgramScanLower(index)),
            Err(error) => Err(error),
        }
    }

    /// The upper limit of a program scan.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above
    /// [`Self::MAX_PROGRAM_SCAN`].
    pub fn program_scan_upper(index: u8) -> Result<Self, ValidationError> {
        match ProgramScanIndex::new(index) {
            Ok(index) => Ok(Self::ProgramScanUpper(index)),
            Err(error) => Err(error),
        }
    }

    /// The three characters for a command.
    #[must_use]
    pub fn to_wire_string(self) -> String {
        match self {
            Self::Regular(channel) => format!("{channel:03}"),
            Self::ProgramScanLower(index) => format!("L{index:02}"),
            Self::ProgramScanUpper(index) => format!("U{index:02}"),
            Self::Priority => "Pri".to_owned(),
        }
    }

    /// Read the three characters of a command.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidMemoryAddress`] for any other text.
    pub fn from_wire_str(text: &str) -> Result<Self, ValidationError> {
        let invalid = || ValidationError::InvalidMemoryAddress {
            text: text.to_owned(),
        };
        if text == "Pri" {
            return Ok(Self::Priority);
        }
        let bytes = text.as_bytes();
        let [first, second, third] = bytes else {
            return Err(invalid());
        };
        let digits = |high: u8, low: u8| -> Option<u8> {
            (high.is_ascii_digit() && low.is_ascii_digit())
                .then(|| (high - b'0') * 10 + (low - b'0'))
        };
        match first {
            b'L' => digits(*second, *third)
                .ok_or_else(invalid)
                .and_then(|index| Self::program_scan_lower(index).map_err(|_| invalid())),
            b'U' => digits(*second, *third)
                .ok_or_else(invalid)
                .and_then(|index| Self::program_scan_upper(index).map_err(|_| invalid())),
            _ if first.is_ascii_digit() => digits(*second, *third)
                .map(|low| u16::from(*first - b'0') * 100 + u16::from(low))
                .ok_or_else(invalid)
                .and_then(|channel| Self::regular(channel).map_err(|_| invalid())),
            _ => Err(invalid()),
        }
    }
}

impl fmt::Display for MemoryChannelAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_wire_string())
    }
}

/// One of the ten weather channels, 1 to 10, which a TM-D750A for the USA and
/// Canada has.
///
/// [`Radio::recall_channel`](crate::Radio::recall_channel) sets a band to one,
/// and a step from the last memory channel leads to them. A command has `A01`
/// to `A10` for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WeatherChannel(u8);

checked_integer_traits!(WeatherChannel, u8, number, ValidationError);

impl WeatherChannel {
    /// The number of weather channels.
    pub const COUNT: u8 = 10;

    /// Check a number.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] outside 1 to 10.
    pub const fn new(number: u8) -> Result<Self, ValidationError> {
        if number == 0 || number > Self::COUNT {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::WeatherChannel,
                value: number as u64,
                max: Self::COUNT as u64,
            })
        } else {
            Ok(Self(number))
        }
    }

    /// All weather channels, from 1 on.
    pub fn all() -> impl Iterator<Item = Self> {
        (1..=Self::COUNT).map(Self)
    }

    /// The number, 1 to 10.
    #[must_use]
    pub const fn number(self) -> u8 {
        self.0
    }

    /// The three characters for a command.
    #[must_use]
    pub fn to_wire_string(self) -> String {
        format!("A{:02}", self.0)
    }

    /// Read the three characters of a command.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidMemoryAddress`] for any other text.
    pub fn from_wire_str(text: &str) -> Result<Self, ValidationError> {
        Self::all()
            .find(|channel| channel.to_wire_string() == text)
            .ok_or_else(|| ValidationError::InvalidMemoryAddress {
                text: text.to_owned(),
            })
    }
}

impl fmt::Display for WeatherChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "WX {}", self.0)
    }
}

/// A channel that commands read and go to: a memory channel or a weather
/// channel.
///
/// [`Radio::recall_channel`](crate::Radio::recall_channel) and
/// [`Radio::get_memory_channel`](crate::Radio::get_memory_channel) take a
/// [`MemoryChannelAddress`] or a [`WeatherChannel`] as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelSelector {
    /// A memory channel.
    Memory(MemoryChannelAddress),
    /// A weather channel.
    Weather(WeatherChannel),
}

impl ChannelSelector {
    /// The three characters for a command.
    #[must_use]
    pub fn to_wire_string(self) -> String {
        match self {
            Self::Memory(address) => address.to_wire_string(),
            Self::Weather(channel) => channel.to_wire_string(),
        }
    }

    /// Read the three characters of a command.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidMemoryAddress`] for any other text.
    pub fn from_wire_str(text: &str) -> Result<Self, ValidationError> {
        MemoryChannelAddress::from_wire_str(text)
            .map(Self::Memory)
            .or_else(|_| WeatherChannel::from_wire_str(text).map(Self::Weather))
    }
}

impl From<MemoryChannelAddress> for ChannelSelector {
    fn from(address: MemoryChannelAddress) -> Self {
        Self::Memory(address)
    }
}

impl From<WeatherChannel> for ChannelSelector {
    fn from(channel: WeatherChannel) -> Self {
        Self::Weather(channel)
    }
}

impl fmt::Display for ChannelSelector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Memory(address) => address.fmt(formatter),
            Self::Weather(channel) => channel.fmt(formatter),
        }
    }
}

/// The channel that a band in Memory mode is on (`MR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CurrentMemorySelector {
    /// A memory channel. Commands also read and select it, unless it is the
    /// [priority channel](MemoryChannelAddress::Priority).
    Address(MemoryChannelAddress),
    /// A weather channel.
    Weather(WeatherChannel),
    /// The APRS channel. The radio reports it, but refuses commands that read or
    /// select it.
    Aprs,
    /// Another channel, for which this crate has no name.
    Unnamed(UnnamedChannel),
}

impl CurrentMemorySelector {
    /// The text for the APRS channel. It ends with a space.
    pub const APRS_WIRE: &str = "AP ";

    /// Read the three characters of a reply.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidMemoryAddress`] for a text that is not
    /// three printable ASCII characters.
    pub fn from_wire_str(text: &str) -> Result<Self, ValidationError> {
        Self::named(text).map_or_else(|| UnnamedChannel::new(text).map(Self::Unnamed), Ok)
    }

    /// The variant for `text`, if it has one of its own.
    fn named(text: &str) -> Option<Self> {
        if text == Self::APRS_WIRE {
            return Some(Self::Aprs);
        }
        ChannelSelector::from_wire_str(text).map(Self::from).ok()
    }

    /// The address for commands. `None` for weather channels, the APRS channel and
    /// an unknown one.
    #[must_use]
    pub const fn address(self) -> Option<MemoryChannelAddress> {
        match self {
            Self::Address(address) => Some(address),
            Self::Weather(_) | Self::Aprs | Self::Unnamed(_) => None,
        }
    }
}

impl From<ChannelSelector> for CurrentMemorySelector {
    fn from(channel: ChannelSelector) -> Self {
        match channel {
            ChannelSelector::Memory(address) => Self::Address(address),
            ChannelSelector::Weather(channel) => Self::Weather(channel),
        }
    }
}

impl fmt::Display for CurrentMemorySelector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Address(address) => address.fmt(formatter),
            Self::Weather(channel) => channel.fmt(formatter),
            Self::Aprs => formatter.write_str("APRS"),
            Self::Unnamed(name) => name.fmt(formatter),
        }
    }
}

/// The three characters of a channel for which this crate has no name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnnamedChannel([u8; 3]);

impl UnnamedChannel {
    /// Keep the three characters.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidMemoryAddress`] for a channel that has a
    /// variant of its own in [`CurrentMemorySelector`], and for a text that is not
    /// three printable ASCII characters.
    pub fn new(text: &str) -> Result<Self, ValidationError> {
        <[u8; 3]>::try_from(text.as_bytes())
            .ok()
            .filter(|name| {
                name.iter()
                    .all(|byte| byte.is_ascii_graphic() || *byte == b' ')
            })
            .filter(|_| CurrentMemorySelector::named(text).is_none())
            .map(Self)
            .ok_or_else(|| ValidationError::InvalidMemoryAddress {
                text: text.to_owned(),
            })
    }

    /// The three characters.
    #[must_use]
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_else(|_| unreachable!("the name is ASCII"))
    }
}

impl fmt::Display for UnnamedChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Which way [`Radio::step`](crate::Radio::step) goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepDirection {
    /// To a higher frequency, or to the next channel (`UP`).
    Up,
    /// To a lower frequency, or to the channel before (`DW`).
    Down,
}

impl fmt::Display for StepDirection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Up => "up",
            Self::Down => "down",
        })
    }
}

/// How many steps [`Radio::step`](crate::Radio::step) goes, 1 to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StepCount(u8);

impl StepCount {
    /// One step.
    pub const ONE: Self = Self(1);
    /// The most steps.
    pub const MAX: u8 = 100;

    /// Check a number of steps.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] for 0 and above
    /// [`Self::MAX`].
    pub const fn new(count: u8) -> Result<Self, ValidationError> {
        if count == 0 || count > Self::MAX {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::StepCount,
                value: count as u64,
                max: Self::MAX as u64,
            })
        } else {
            Ok(Self(count))
        }
    }

    /// The number of steps.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(StepCount, u8, get, ValidationError);
forward_formats!(StepCount, get: Display);

/// Where a band is after [`Radio::step`](crate::Radio::step).
///
/// Its text is `145.190000 MHz`, or `channel 021 on 145.190000 MHz` in Memory
/// mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stepped {
    /// The frequency on which the band receives.
    pub frequency: Frequency,
    /// The channel that the band is on, or `None` outside Memory mode.
    pub channel: Option<CurrentMemorySelector>,
}

impl fmt::Display for Stepped {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(channel) = self.channel {
            write!(formatter, "channel {channel} on ")?;
        }
        self.frequency.fmt(formatter)
    }
}

/// Which band the panel controls, and on which one the radio transmits (`BC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BandControl {
    /// The control band, which the panel and [`Radio::step`](crate::Radio::step)
    /// tune.
    pub control: Band,
    /// The PTT band, on which the radio transmits. It can name another one:
    /// [`Radio::get_band_control`](crate::Radio::get_band_control) says when.
    pub ptt: Band,
}

impl fmt::Display for BandControl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "control {}, PTT {}", self.control, self.ptt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn tuning_and_shift_values_round_trip() -> TestResult {
        for raw in 0..=3 {
            assert_eq!(TuningMode::try_from(raw)?.as_raw(), raw);
        }
        assert!(TuningMode::try_from(4).is_err());
        assert_eq!(TuningMode::DStarRepeater.to_string(), "DR");
        for raw in 0..=3 {
            assert_eq!(ShiftDirection::try_from(raw)?.as_raw(), raw);
        }
        assert!(ShiftDirection::try_from(4).is_err());
        Ok(())
    }

    #[test]
    fn memory_addresses_have_exactly_three_wire_characters() -> TestResult {
        for (text, address) in [
            ("000", MemoryChannelAddress::regular(0)?),
            ("999", MemoryChannelAddress::regular(999)?),
            ("L00", MemoryChannelAddress::program_scan_lower(0)?),
            ("U49", MemoryChannelAddress::program_scan_upper(49)?),
            ("Pri", MemoryChannelAddress::Priority),
        ] {
            assert_eq!(MemoryChannelAddress::from_wire_str(text)?, address);
            assert_eq!(address.to_wire_string(), text);
        }
        for text in [
            "0", "1", "0001", "1000", "L0", "L50", "U50", "PRI", "AP ", "", "0A0",
        ] {
            let result = MemoryChannelAddress::from_wire_str(text);
            assert!(
                matches!(result, Err(ValidationError::InvalidMemoryAddress { .. })),
                "{text:?}: {result:?}"
            );
        }
        assert!(MemoryChannelAddress::regular(1000).is_err());
        assert!(MemoryChannelAddress::program_scan_lower(50).is_err());
        assert!(MemoryChannelAddress::program_scan_upper(50).is_err());
        assert!(RegularChannel::new(1000).is_err());
        assert!(ProgramScanIndex::new(50).is_err());
        Ok(())
    }

    #[test]
    fn checked_address_payloads_preserve_every_physical_channel_boundary() -> TestResult {
        use crate::types::PhysicalChannel;
        for raw in 0..=RegularChannel::MAX {
            let address = MemoryChannelAddress::Regular(RegularChannel::try_from(raw)?);
            assert_eq!(
                PhysicalChannel::from(address).selector().address(),
                Some(address)
            );
        }
        for raw in 0..=ProgramScanIndex::MAX {
            for address in [
                MemoryChannelAddress::ProgramScanLower(ProgramScanIndex::try_from(raw)?),
                MemoryChannelAddress::ProgramScanUpper(ProgramScanIndex::try_from(raw)?),
            ] {
                assert_eq!(
                    PhysicalChannel::from(address).selector().address(),
                    Some(address)
                );
            }
        }
        Ok(())
    }

    #[test]
    fn current_selector_names_the_aprs_channel() -> TestResult {
        assert_eq!(
            CurrentMemorySelector::from_wire_str("AP ")?,
            CurrentMemorySelector::Aprs
        );
        assert_eq!(CurrentMemorySelector::Aprs.address(), None);
        assert_eq!(
            CurrentMemorySelector::from_wire_str("021")?.address(),
            Some(MemoryChannelAddress::regular(21)?)
        );
        assert!(CurrentMemorySelector::from_wire_str("AP").is_err());
        assert_eq!(CurrentMemorySelector::Aprs.to_string(), "APRS");
        Ok(())
    }

    #[test]
    fn current_selector_names_the_weather_channels() -> TestResult {
        for (number, wire) in [(1, "A01"), (9, "A09"), (10, "A10")] {
            let channel = WeatherChannel::new(number)?;
            assert_eq!(channel.to_wire_string(), wire);
            assert_eq!(WeatherChannel::from_wire_str(wire)?, channel);
            let selector = CurrentMemorySelector::from_wire_str(wire)?;
            assert_eq!(selector, CurrentMemorySelector::Weather(channel));
            assert_eq!(selector.address(), None, "{wire} is not an address");
            assert_eq!(selector.to_string(), format!("WX {number}"));
        }
        for text in ["A00", "A11", "A1", "a01", "001", "AP "] {
            let refused = WeatherChannel::from_wire_str(text);
            assert!(
                matches!(refused, Err(ValidationError::InvalidMemoryAddress { .. })),
                "{text:?}: {refused:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn any_other_printable_channel_name_is_kept_as_received() -> TestResult {
        for text in ["T01", "T30", "A11", "L50", "pri", "WX1"] {
            let selector = CurrentMemorySelector::from_wire_str(text)?;
            assert_eq!(
                selector,
                CurrentMemorySelector::Unnamed(UnnamedChannel::new(text)?)
            );
            assert_eq!(selector.to_string(), text);
            assert_eq!(selector.address(), None);
        }
        for text in ["021", "L00", "U49", "Pri", "AP ", "A01"] {
            assert!(
                UnnamedChannel::new(text).is_err(),
                "{text:?} has a variant of its own"
            );
        }
        for text in ["", "T1", "T001", "T\u{7}1", "\u{e9}1"] {
            assert!(
                CurrentMemorySelector::from_wire_str(text).is_err(),
                "{text:?} is not three printable characters"
            );
        }
        Ok(())
    }

    #[test]
    fn a_channel_selector_is_a_memory_channel_or_a_weather_channel() -> TestResult {
        let memory = MemoryChannelAddress::regular(21)?;
        let weather = WeatherChannel::new(3)?;
        for (selector, wire, text, current) in [
            (
                ChannelSelector::from(memory),
                "021",
                "021",
                CurrentMemorySelector::Address(memory),
            ),
            (
                ChannelSelector::from(weather),
                "A03",
                "WX 3",
                CurrentMemorySelector::Weather(weather),
            ),
        ] {
            assert_eq!(selector.to_wire_string(), wire);
            assert_eq!(selector.to_string(), text);
            assert_eq!(ChannelSelector::from_wire_str(wire)?, selector);
            assert_eq!(CurrentMemorySelector::from(selector), current);
        }
        for text in ["AP ", "A11", "1000", ""] {
            let refused = ChannelSelector::from_wire_str(text);
            assert!(
                matches!(refused, Err(ValidationError::InvalidMemoryAddress { .. })),
                "{text:?}: {refused:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_step_count_is_1_to_100() -> TestResult {
        assert_eq!(StepCount::new(1)?, StepCount::ONE);
        assert_eq!(StepCount::new(100)?.get(), 100);
        assert_eq!(StepCount::try_from(12)?.to_string(), "12");
        for count in [0, 101, u8::MAX] {
            let refused = StepCount::new(count);
            assert!(
                matches!(
                    refused,
                    Err(ValidationError::SettingOutOfRange {
                        setting: SettingName::StepCount,
                        max: 100,
                        ..
                    })
                ),
                "{count}: {refused:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_step_ends_on_a_frequency_or_on_a_channel() -> TestResult {
        let frequency = Frequency::new(145_190_000)?;
        let vfo = Stepped {
            frequency,
            channel: None,
        };
        assert_eq!(vfo.to_string(), "145.190000 MHz");
        let memory = Stepped {
            frequency,
            channel: Some(CurrentMemorySelector::from_wire_str("021")?),
        };
        assert_eq!(memory.to_string(), "channel 021 on 145.190000 MHz");
        assert_eq!(StepDirection::Up.to_string(), "up");
        assert_eq!(StepDirection::Down.to_string(), "down");
        Ok(())
    }

    #[test]
    fn band_control_displays_both_roles() {
        let roles = BandControl {
            control: Band::B,
            ptt: Band::A,
        };
        assert_eq!(roles.to_string(), "control B, PTT A");
    }
}
