//! GPS settings and stored positions.
//!
//! | Menu | Setting | Type |
//! |------|---------|------|
//! | 400 | receiver on or off; default on | [`GpsSettings`] |
//! | 401 | position that the radio sends; default GPS | [`MyPositionSelection`](crate::types::MyPositionSelection) |
//! | 403 | transceiver or GPS receiver; default transceiver | [`GpsRadioMode`](crate::types::GpsRadioMode) |
//! | 404 | battery saver of the receiver; default automatic | [`GpsBatterySaver`] |
//! | 405 | output to a computer; default off | [`GpsSettings`] |
//! | 406 | sentences of this output; default GGA and RMC | [`NmeaSentences`] |
//! | 410, 412-414 | track log; default off | [`TrackLogSettings`] |
//! | 973 | how the radio shows coordinates | [`CoordinateFormat`] |
//! | 974 | how the radio shows a grid square | [`GridSquareFormat`] |
//!
//! Menu 981 sends the output to USB or Bluetooth.

use checked_newtype::checked_integer_traits;
use nmea_codec::Position;

use crate::error::ValidationError;

/// Whether the GPS receiver is on (Menu 400) and whether its data go to a
/// computer (Menu 405). The command `GP` reads and sets both together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct GpsSettings {
    enabled: bool,
    pc_output: bool,
}

impl GpsSettings {
    /// Both off.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            enabled: false,
            pc_output: false,
        }
    }

    /// Switches the receiver on or off.
    #[must_use]
    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Switches the output on or off.
    #[must_use]
    pub const fn with_pc_output(mut self, pc_output: bool) -> Self {
        self.pc_output = pc_output;
        self
    }

    /// Whether the receiver is on.
    #[must_use]
    pub const fn enabled(self) -> bool {
        self.enabled
    }

    /// Whether the data go to a computer.
    #[must_use]
    pub const fn pc_output(self) -> bool {
        self.pc_output
    }

    /// The values of a new radio: receiver on, output off.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self::new().with_enabled(true)
    }
}

/// How long the GPS receiver is off, again and again, to save the battery (Menu
/// 404, default `Auto`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GpsBatterySaver {
    /// Never. Stored number 0.
    Off = 0,
    /// 1 minute. Stored number 1.
    OneMinute = 1,
    /// 2 minutes. Stored number 2.
    TwoMinutes = 2,
    /// 4 minutes. Stored number 3.
    FourMinutes = 3,
    /// 8 minutes. Stored number 4.
    EightMinutes = 4,
    /// 1 minute at first, then longer and longer, up to 8. Stored number 5.
    Auto = 5,
}

impl TryFrom<u8> for GpsBatterySaver {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Off),
            1 => Ok(Self::OneMinute),
            2 => Ok(Self::TwoMinutes),
            3 => Ok(Self::FourMinutes),
            4 => Ok(Self::EightMinutes),
            5 => Ok(Self::Auto),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "GPS battery saver",
                value,
                detail: "must be 0-5",
            }),
        }
    }
}

impl From<GpsBatterySaver> for u8 {
    fn from(mode: GpsBatterySaver) -> Self {
        mode as Self
    }
}

/// A NMEA 0183 sentence that the radio can send to a computer (Menu 406).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NmeaSentence {
    /// `$GPGGA`: position, altitude and quality of the fix. Bit 0.
    Gga,
    /// `$GPGLL`: position. Bit 1.
    Gll,
    /// `$GPGSA`: accuracy and the satellites in use. Bit 2.
    Gsa,
    /// `$GPGSV`: satellites in view. Bit 3.
    Gsv,
    /// `$GPRMC`: position, time, speed and direction. Bit 4.
    Rmc,
    /// `$GPVTG`: direction and speed. Bit 5.
    Vtg,
}

impl NmeaSentence {
    const fn bit(self) -> u8 {
        match self {
            Self::Gga => 1 << 0,
            Self::Gll => 1 << 1,
            Self::Gsa => 1 << 2,
            Self::Gsv => 1 << 3,
            Self::Rmc => 1 << 4,
            Self::Vtg => 1 << 5,
        }
    }

    /// The name without `$GP`, such as `GGA`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Gga => "GGA",
            Self::Gll => "GLL",
            Self::Gsa => "GSA",
            Self::Gsv => "GSV",
            Self::Rmc => "RMC",
            Self::Vtg => "VTG",
        }
    }
}

/// The sentences that the radio sends to a computer (Menu 406): at least one
/// [`NmeaSentence`]. The command `GS` reads and sets them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NmeaSentences(u8);

impl NmeaSentences {
    const VALID_BITS: u8 = 0x3F;

    /// All six sentences.
    #[must_use]
    pub const fn all() -> Self {
        Self(Self::VALID_BITS)
    }

    /// The sentences of a new radio: GGA and RMC.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self(NmeaSentence::Gga.bit() | NmeaSentence::Rmc.bit())
    }

    /// The stored number, with one bit for each sentence.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Whether the radio sends `sentence`.
    #[must_use]
    pub const fn contains(self, sentence: NmeaSentence) -> bool {
        self.0 & sentence.bit() != 0
    }

    /// Adds a sentence.
    #[must_use]
    pub const fn with(self, sentence: NmeaSentence) -> Self {
        Self(self.0 | sentence.bit())
    }

    /// Removes a sentence.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] if none would remain.
    pub const fn without(self, sentence: NmeaSentence) -> Result<Self, ValidationError> {
        let bits = self.0 & !sentence.bit();
        if bits == 0 {
            Err(ValidationError::SettingOutOfRange {
                name: "NMEA sentence selection",
                value: bits,
                detail: "at least one of bits 0-5 must be selected",
            })
        } else {
            Ok(Self(bits))
        }
    }

    /// Reads the six fields of the command `GS`, in the order of the bits.
    pub(crate) const fn try_from_flags(
        [gga, gll, gsa, gsv, rmc, vtg]: [bool; 6],
    ) -> Result<Self, ValidationError> {
        let bits = (gga as u8)
            | (gll as u8) << 1
            | (gsa as u8) << 2
            | (gsv as u8) << 3
            | (rmc as u8) << 4
            | (vtg as u8) << 5;
        if bits == 0 {
            Err(ValidationError::SettingOutOfRange {
                name: "NMEA sentence selection",
                value: bits,
                detail: "at least one of bits 0-5 must be selected",
            })
        } else {
            Ok(Self(bits))
        }
    }
}

impl TryFrom<u8> for NmeaSentences {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if value == 0 || value & !Self::VALID_BITS != 0 {
            Err(ValidationError::SettingOutOfRange {
                name: "NMEA sentence selection",
                value,
                detail: "must select at least one of bits 0-5 and set no reserved bits",
            })
        } else {
            Ok(Self(value))
        }
    }
}

impl From<NmeaSentences> for u8 {
    fn from(sentences: NmeaSentences) -> Self {
        sentences.bits()
    }
}

/// Settings of the track log (Menus 410, 412, 413 and 414). The log has the GPS
/// position even while the beacons carry a stored one (Menu 401).
///
/// The radio writes the log to its microSD card, as NMEA text in `.nme` files
/// in `KENWOOD/TH-D75/GPS_LOG`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TrackLogSettings {
    enabled: bool,
    record_method: TrackRecordMethod,
    interval: TrackIntervalSeconds,
    distance: TrackDistanceHundredths,
}

impl TrackLogSettings {
    /// Settings from their four parts.
    #[must_use]
    pub const fn new(
        enabled: bool,
        record_method: TrackRecordMethod,
        interval: TrackIntervalSeconds,
        distance: TrackDistanceHundredths,
    ) -> Self {
        Self {
            enabled,
            record_method,
            interval,
            distance,
        }
    }

    /// Whether the log is on (Menu 410).
    #[must_use]
    pub const fn enabled(self) -> bool {
        self.enabled
    }

    /// When the radio writes a position (Menu 412).
    #[must_use]
    pub const fn record_method(self) -> TrackRecordMethod {
        self.record_method
    }

    /// Time between two positions (Menu 413).
    #[must_use]
    pub const fn interval(self) -> TrackIntervalSeconds {
        self.interval
    }

    /// Distance between two positions (Menu 414).
    #[must_use]
    pub const fn distance(self) -> TrackDistanceHundredths {
        self.distance
    }

    /// The settings of a new radio: off, by time, 10 seconds, 0.01.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self::new(
            false,
            TrackRecordMethod::Time,
            TrackIntervalSeconds::new_unchecked(10),
            TrackDistanceHundredths::new_unchecked(1),
        )
    }
}

/// When the track log writes a position (Menu 412, default `Time`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackRecordMethod {
    /// After the time in Menu 413. Stored number 0.
    Time = 0,
    /// After the distance in Menu 414. Stored number 1.
    Distance = 1,
    /// With each APRS beacon. Stored number 2.
    Beacon = 2,
}

impl TryFrom<u8> for TrackRecordMethod {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Time),
            1 => Ok(Self::Distance),
            2 => Ok(Self::Beacon),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "track record method",
                value,
                detail: "must be 0-2",
            }),
        }
    }
}

impl From<TrackRecordMethod> for u8 {
    fn from(method: TrackRecordMethod) -> Self {
        method as Self
    }
}

/// Time between two positions in the track log: 2 to 1800 seconds (Menu 413,
/// default 10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TrackIntervalSeconds(u16);

impl TrackIntervalSeconds {
    /// Shortest time in seconds.
    pub const MIN: u16 = 2;
    /// Longest time in seconds.
    pub const MAX: u16 = 1800;

    const fn new_unchecked(seconds: u16) -> Self {
        Self(seconds)
    }

    /// Checks a time in seconds.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IntegerOutOfRange`] unless `seconds` is 2 to 1800.
    pub const fn new(seconds: u16) -> Result<Self, ValidationError> {
        if seconds >= Self::MIN && seconds <= Self::MAX {
            Ok(Self(seconds))
        } else {
            Err(ValidationError::IntegerOutOfRange {
                name: "track-log time interval",
                value: seconds as i64,
                detail: "must be 2-1800 seconds",
            })
        }
    }

    /// The time in seconds.
    #[must_use]
    pub const fn as_seconds(self) -> u16 {
        self.0
    }
}

impl From<TrackIntervalSeconds> for u16 {
    fn from(interval: TrackIntervalSeconds) -> Self {
        interval.as_seconds()
    }
}

/// Distance between two positions in the track log: 0.01 to 9.99 (Menu 414,
/// default 0.01), in miles, kilometers or nautical miles, as Menu 970 says.
///
/// The number counts hundredths: 1 is 0.01, 999 is 9.99.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TrackDistanceHundredths(u16);

impl TrackDistanceHundredths {
    /// Shortest distance, 0.01.
    pub const MIN: u16 = 1;
    /// Longest distance, 9.99.
    pub const MAX: u16 = 999;

    const fn new_unchecked(hundredths: u16) -> Self {
        Self(hundredths)
    }

    /// Checks a distance in hundredths.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IntegerOutOfRange`] unless `hundredths` is 1 to 999.
    pub const fn new(hundredths: u16) -> Result<Self, ValidationError> {
        if hundredths >= Self::MIN && hundredths <= Self::MAX {
            Ok(Self(hundredths))
        } else {
            Err(ValidationError::IntegerOutOfRange {
                name: "track-log distance",
                value: hundredths as i64,
                detail: "must be 1-999 hundredths of the selected unit",
            })
        }
    }

    /// The distance in hundredths.
    #[must_use]
    pub const fn as_hundredths(self) -> u16 {
        self.0
    }
}

impl From<TrackDistanceHundredths> for u16 {
    fn from(distance: TrackDistanceHundredths) -> Self {
        distance.as_hundredths()
    }
}

/// Number of a stored own position, counted from 0: 0 is `My Position 1` on the
/// radio, 4 is `My Position 5`.
///
/// [`MyPositionSelection`](crate::types::MyPositionSelection) chooses which of
/// them the radio sends, and counts from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MyPositionSlot(u8);

impl MyPositionSlot {
    /// Number of positions.
    pub const COUNT: u8 = 5;

    /// Checks a number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 4.
    pub const fn new(index: u8) -> Result<Self, ValidationError> {
        if index < Self::COUNT {
            Ok(Self(index))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "My Position slot",
                value: index,
                detail: "must be 0-4",
            })
        }
    }

    /// The number.
    #[must_use]
    pub const fn index(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(MyPositionSlot, u8, index, ValidationError);

/// One of the five stored own positions, `My Position 1` to `My Position 5`.
/// The radio can send it instead of the position from GPS.
///
/// The radio also has 100 position memories with time and icon. On the radio,
/// one of them can be copied to an own position or to an APRS object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MyPosition {
    name: PositionName,
    position: Position,
    altitude: PositionAltitudeMeters,
}

impl MyPosition {
    /// A position from its parts.
    #[must_use]
    pub const fn new(
        name: PositionName,
        position: Position,
        altitude: PositionAltitudeMeters,
    ) -> Self {
        Self {
            name,
            position,
            altitude,
        }
    }

    /// The name.
    #[must_use]
    pub const fn name(&self) -> &PositionName {
        &self.name
    }

    /// Latitude and longitude.
    #[must_use]
    pub const fn position(&self) -> Position {
        self.position
    }

    /// The altitude.
    #[must_use]
    pub const fn altitude(&self) -> PositionAltitudeMeters {
        self.altitude
    }
}

/// Name of a stored position: up to 8 ASCII characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct PositionName(String);

impl PositionName {
    /// Most characters of a name.
    pub const MAX_LEN: usize = 8;

    /// Checks a name.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] above 8 bytes,
    /// [`ValidationError::InvalidTextByte`] for a NUL or a character outside ASCII.
    pub fn new(name: &str) -> Result<Self, ValidationError> {
        if name.len() > Self::MAX_LEN {
            return Err(ValidationError::TextLengthOutOfRange {
                name: "position name",
                len: name.len(),
                detail: "must be at most 8 encoded bytes",
            });
        }
        if let Some((offset, value)) = name
            .bytes()
            .enumerate()
            .find(|(_, byte)| !byte.is_ascii() || *byte == 0)
        {
            return Err(ValidationError::InvalidTextByte {
                name: "position name",
                offset,
                value,
                detail: "must contain only non-NUL ASCII bytes",
            });
        }
        Ok(Self(name.to_owned()))
    }

    /// The text of the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Altitude of a stored position: -500 to 15,000 whole meters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PositionAltitudeMeters(i32);

impl PositionAltitudeMeters {
    /// Lowest altitude in meters.
    pub const MIN: i32 = -500;
    /// Highest altitude in meters.
    pub const MAX: i32 = 15_000;

    /// Checks an altitude in meters.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IntegerOutOfRange`] unless `meters` is -500 to 15,000.
    pub const fn new(meters: i32) -> Result<Self, ValidationError> {
        if meters >= Self::MIN && meters <= Self::MAX {
            Ok(Self(meters))
        } else {
            Err(ValidationError::IntegerOutOfRange {
                name: "My Position altitude",
                value: meters as i64,
                detail: "must be -500 through 15000 metres",
            })
        }
    }

    /// The altitude in meters.
    #[must_use]
    pub const fn as_meters(self) -> i32 {
        self.0
    }
}

impl From<PositionAltitudeMeters> for i32 {
    fn from(altitude: PositionAltitudeMeters) -> Self {
        altitude.as_meters()
    }
}

/// How the radio shows latitude and longitude (Menu 973, default `Dmm`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoordinateFormat {
    /// Degrees and minutes, `dd°mm.mm'`. Stored number 0.
    Dmm = 0,
    /// Degrees, minutes and seconds, `dd°mm'ss.s"`. Stored number 1.
    Dms = 1,
}

impl TryFrom<u8> for CoordinateFormat {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Dmm),
            1 => Ok(Self::Dms),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "coordinate display format",
                value,
                detail: "must be 0-1",
            }),
        }
    }
}

impl From<CoordinateFormat> for u8 {
    fn from(format: CoordinateFormat) -> Self {
        format as Self
    }
}

/// Which grid square the radio shows (Menu 974, default `Maidenhead`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GridSquareFormat {
    /// Maidenhead grid, such as `FN31`. Stored number 0.
    Maidenhead = 0,
    /// Search and rescue grid, `SAR Grid (CONV)` on the radio. Stored number 1.
    SarConv = 1,
    /// Search and rescue grid by cells, `SAR Grid (CELL)` on the radio. Stored
    /// number 2.
    SarCell = 2,
}

impl TryFrom<u8> for GridSquareFormat {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Maidenhead),
            1 => Ok(Self::SarConv),
            2 => Ok(Self::SarCell),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "grid display format",
                value,
                detail: "must be 0-2",
            }),
        }
    }
}

impl From<GridSquareFormat> for u8 {
    fn from(format: GridSquareFormat) -> Self {
        format as Self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gps_settings_model_only_the_gp_fields() {
        let settings = GpsSettings::new().with_pc_output(true);
        assert!(!settings.enabled());
        assert!(settings.pc_output());

        let factory = GpsSettings::factory_default();
        assert!(factory.enabled());
        assert!(!factory.pc_output());
    }

    #[test]
    fn gps_battery_saver_matches_official_raw_domain() -> Result<(), Box<dyn std::error::Error>> {
        let battery_modes = [
            GpsBatterySaver::Off,
            GpsBatterySaver::OneMinute,
            GpsBatterySaver::TwoMinutes,
            GpsBatterySaver::FourMinutes,
            GpsBatterySaver::EightMinutes,
            GpsBatterySaver::Auto,
        ];
        for (raw, expected) in (0_u8..=5).zip(battery_modes) {
            assert_eq!(GpsBatterySaver::try_from(raw)?, expected);
            assert_eq!(u8::from(expected), raw);
        }
        assert!(GpsBatterySaver::try_from(6).is_err());
        Ok(())
    }

    #[test]
    fn nmea_sentences_enforce_exact_nonempty_six_bit_domain()
    -> Result<(), Box<dyn std::error::Error>> {
        let sentences = NmeaSentences::try_from(0x15)?;
        assert_eq!(sentences.bits(), 0x15);
        assert!(sentences.contains(NmeaSentence::Gga));
        assert!(!sentences.contains(NmeaSentence::Gll));
        assert!(sentences.contains(NmeaSentence::Gsa));
        assert!(sentences.contains(NmeaSentence::Rmc));
        assert_eq!(u8::from(sentences), 0x15);

        assert!(NmeaSentences::try_from(0).is_err());
        assert!(NmeaSentences::try_from(0x40).is_err());
        assert!(NmeaSentences::try_from(0x80).is_err());
        Ok(())
    }

    #[test]
    fn nmea_sentence_mutation_preserves_nonempty_invariant()
    -> Result<(), Box<dyn std::error::Error>> {
        let factory = NmeaSentences::factory_default();
        assert_eq!(factory.bits(), 0x11);
        assert!(factory.contains(NmeaSentence::Gga));
        assert!(factory.contains(NmeaSentence::Rmc));
        assert_eq!(NmeaSentences::all().bits(), 0x3F);

        let only_rmc = factory.without(NmeaSentence::Gga)?;
        assert_eq!(only_rmc.bits(), 0x10);
        assert!(only_rmc.without(NmeaSentence::Rmc).is_err());
        assert_eq!(only_rmc.with(NmeaSentence::Vtg).bits(), 0x30);

        let from_wire = NmeaSentences::try_from_flags([true, false, false, false, true, false])?;
        assert_eq!(from_wire, factory);
        assert!(NmeaSentences::try_from_flags([false; 6]).is_err());
        Ok(())
    }

    #[test]
    fn nmea_sentence_labels_are_protocol_identifiers() {
        assert_eq!(NmeaSentence::Gga.label(), "GGA");
        assert_eq!(NmeaSentence::Gll.label(), "GLL");
        assert_eq!(NmeaSentence::Gsa.label(), "GSA");
        assert_eq!(NmeaSentence::Gsv.label(), "GSV");
        assert_eq!(NmeaSentence::Rmc.label(), "RMC");
        assert_eq!(NmeaSentence::Vtg.label(), "VTG");
    }

    #[test]
    fn track_log_method_and_ranges_match_menu_410_through_414()
    -> Result<(), Box<dyn std::error::Error>> {
        let methods = [
            TrackRecordMethod::Time,
            TrackRecordMethod::Distance,
            TrackRecordMethod::Beacon,
        ];
        for (raw, expected) in (0_u8..=2).zip(methods) {
            assert_eq!(TrackRecordMethod::try_from(raw)?, expected);
            assert_eq!(u8::from(expected), raw);
        }
        assert!(TrackRecordMethod::try_from(3).is_err());

        assert!(TrackIntervalSeconds::new(1).is_err());
        assert_eq!(TrackIntervalSeconds::new(2)?.as_seconds(), 2);
        assert_eq!(TrackIntervalSeconds::new(1800)?.as_seconds(), 1800);
        assert!(TrackIntervalSeconds::new(1801).is_err());

        assert!(TrackDistanceHundredths::new(0).is_err());
        assert_eq!(TrackDistanceHundredths::new(1)?.as_hundredths(), 1);
        assert_eq!(TrackDistanceHundredths::new(999)?.as_hundredths(), 999);
        assert!(TrackDistanceHundredths::new(1000).is_err());
        Ok(())
    }

    #[test]
    fn track_log_factory_default_is_explicit_and_valid() {
        let track = TrackLogSettings::factory_default();
        assert!(!track.enabled());
        assert_eq!(track.record_method(), TrackRecordMethod::Time);
        assert_eq!(track.interval().as_seconds(), 10);
        assert_eq!(track.distance().as_hundredths(), 1);
    }

    #[test]
    fn position_name_valid() -> Result<(), Box<dyn std::error::Error>> {
        let name = PositionName::new("Home")?;
        assert_eq!(name.as_str(), "Home");
        Ok(())
    }

    #[test]
    fn position_name_max_length() -> Result<(), Box<dyn std::error::Error>> {
        let name = PositionName::new("12345678")?;
        assert_eq!(name.as_str(), "12345678");
        Ok(())
    }

    #[test]
    fn position_name_too_long() {
        assert!(PositionName::new("123456789").is_err());
    }

    #[test]
    fn position_name_rejects_unsafe_storage_bytes_and_preserves_spaces()
    -> Result<(), Box<dyn std::error::Error>> {
        assert!(PositionName::new("café").is_err());
        assert!(PositionName::new("ab\0cd").is_err());

        let spaced = PositionName::new(" A B ")?;
        assert_eq!(spaced.as_str(), " A B ");
        Ok(())
    }

    #[test]
    fn position_memory_reuses_validated_coordinates_and_altitude()
    -> Result<(), Box<dyn std::error::Error>> {
        let position = Position::new(35.6762, 139.6503)?;
        let altitude = PositionAltitudeMeters::new(40)?;
        let memory = MyPosition::new(PositionName::new(" Tokyo ")?, position, altitude);

        assert_eq!(memory.name().as_str(), " Tokyo ");
        assert_eq!(memory.position(), position, "position");
        assert_eq!(memory.altitude(), altitude);
        assert!(PositionAltitudeMeters::new(-501).is_err());
        assert_eq!(PositionAltitudeMeters::new(-500)?.as_meters(), -500);
        assert_eq!(PositionAltitudeMeters::new(15_000)?.as_meters(), 15_000);
        assert!(PositionAltitudeMeters::new(15_001).is_err());
        Ok(())
    }

    #[test]
    fn coordinate_and_grid_formats_match_official_raw_domains()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(CoordinateFormat::try_from(0)?, CoordinateFormat::Dmm);
        assert_eq!(CoordinateFormat::try_from(1)?, CoordinateFormat::Dms);
        assert_eq!(u8::from(CoordinateFormat::Dmm), 0);
        assert_eq!(u8::from(CoordinateFormat::Dms), 1);
        assert!(CoordinateFormat::try_from(2).is_err());

        assert_eq!(GridSquareFormat::try_from(0)?, GridSquareFormat::Maidenhead);
        assert_eq!(GridSquareFormat::try_from(1)?, GridSquareFormat::SarConv);
        assert_eq!(GridSquareFormat::try_from(2)?, GridSquareFormat::SarCell);
        assert_eq!(u8::from(GridSquareFormat::Maidenhead), 0);
        assert_eq!(u8::from(GridSquareFormat::SarConv), 1);
        assert_eq!(u8::from(GridSquareFormat::SarCell), 2);
        assert!(GridSquareFormat::try_from(3).is_err());
        Ok(())
    }
}
