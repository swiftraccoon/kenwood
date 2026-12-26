//! The GPS settings (Menus 400 to 414) and the five own positions in a copy of
//! the memory.
//!
//! [`MemoryImage::gps`](super::MemoryImage::gps) reads them. To change one, use
//! its name with a [`PatchPlanner`](super::PatchPlanner), such as
//! `gps.TrackLog`.
//!
//! # Layout
//!
//! | Address | Setting | Name |
//! |---|---|---|
//! | `0x1100` | receiver on or off (Menu 400) | `gps.BuiltInGps` |
//! | `0x1101` | position ambiguity (Menu 402) | `gps.PositionAmbiguity` |
//! | `0x1102` | operating mode (Menu 403) | `gps.OperatingMode` |
//! | `0x1103` | battery saver (Menu 404) | `gps.BatterySaver` |
//! | `0x1104` | output to a computer (Menu 405) | `gps.PcOutput` |
//! | `0x1105` | sentences of the output, one bit each (Menu 406) | `gps.Sentence_Gpgga` and others |
//! | `0x1106` | track log on or off (Menu 410) | `gps.TrackLog` |
//! | `0x1108` | when the track log writes (Menu 412) | `gps.RecodeMethod` |
//! | `0x1110` | interval in seconds, 2 bytes (Menu 413) | `gps.Interval` |
//! | `0x1112` | distance in hundredths, 2 bytes (Menu 414) | `gps.Distance` |
//! | `0x1120` | five own positions of 32 bytes | `gps.MyPositionList[0]` to `[4]` |
//! | `0x11C0` | position in use (Menu 401): 0 to 4 stored, 5 GPS | `gps.MyPositionSelect` |
//!
//! Numbers of more than one byte are little-endian. The coordinates of an own
//! position can be read by name only, such as
//! `gps.MyPositionList[0].LatitudeDegree`. Which value of `NorthSouth` and
//! `EastWest` stands for which hemisphere is unverified. Where the 100 position
//! memories of the radio stand is unknown.

use super::settings::{StoredMenuError, stored_menu_text, stored_menu_value};
use crate::types::aprs::PositionAmbiguity;
use crate::types::gps::{
    GpsBatterySaver, GpsSettings, MyPositionSlot, NmeaSentences, PositionAltitudeMeters,
    PositionName, TrackDistanceHundredths, TrackIntervalSeconds, TrackLogSettings,
    TrackRecordMethod,
};
use crate::types::{GpsRadioMode, MyPositionSelection};
use kenwood_schema::DecodedFieldValue;

/// Address of the first setting.
const GPS_MENU_OFFSET: usize = 0x1100;

/// Address after the last setting.
const GPS_MENU_END: usize = 0x11C1;

/// Number of bytes of the settings.
const GPS_MENU_SIZE: usize = GPS_MENU_END - GPS_MENU_OFFSET;

/// `gps.BuiltInGps`: 0 off, 1 on.
const GPS_ENABLED_OFFSET: usize = 0x1100;

/// `gps.PositionAmbiguity`: 0 to 4.
const GPS_POSITION_AMBIGUITY_OFFSET: usize = 0x1101;

/// `gps.OperatingMode`: 0 transceiver, 1 GPS receiver.
const GPS_OPERATING_MODE_OFFSET: usize = 0x1102;

/// `gps.BatterySaver`: 0 to 5.
const GPS_BATTERY_SAVER_OFFSET: usize = 0x1103;

/// `gps.PcOutput`: 0 off, 1 on.
const GPS_PC_OUTPUT_OFFSET: usize = 0x1104;

/// `gps.Sentence_*`: bits 0 to 5.
const GPS_NMEA_FLAGS_OFFSET: usize = 0x1105;

/// `gps.TrackLog`: 0 off, 1 on.
const GPS_TRACK_LOG_OFFSET: usize = 0x1106;

/// `gps.RecodeMethod`: 0 time, 1 distance, 2 beacon.
const GPS_TRACK_RECORD_METHOD_OFFSET: usize = 0x1108;

/// `gps.Interval`: 2 to 1800.
const GPS_TRACK_INTERVAL_OFFSET: usize = 0x1110;

/// `gps.Distance`: 1 to 999.
const GPS_TRACK_DISTANCE_OFFSET: usize = 0x1112;

/// `gps.MyPositionSelect`: 0 to 4 stored positions, 5 GPS.
const MY_POSITION_SELECT_OFFSET: usize = 0x11C0;

/// Why a GPS setting of the memory cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum GpsValueError {
    /// The image ends before the setting, which a
    /// [`MemoryImage`](super::MemoryImage) does not.
    MissingRange {
        /// Name of the setting.
        setting: &'static str,
        /// Its address.
        offset: usize,
        /// Number of its bytes.
        len: usize,
    },
    /// A number of one byte is no value of the setting.
    InvalidByte {
        /// Name of the setting.
        setting: &'static str,
        /// Its address.
        offset: usize,
        /// The number.
        value: u8,
        /// Which numbers are its values.
        detail: &'static str,
    },
    /// A number of two bytes is no value of the setting.
    InvalidU16 {
        /// Name of the setting.
        setting: &'static str,
        /// Its address.
        offset: usize,
        /// The number.
        value: u16,
        /// Which numbers are its values.
        detail: &'static str,
    },
    /// A number of four bytes is no value of the setting.
    InvalidI32 {
        /// Name of the setting.
        setting: &'static str,
        /// Its address.
        offset: usize,
        /// The number.
        value: i32,
        /// Which numbers are its values.
        detail: &'static str,
    },
}

impl std::fmt::Display for GpsValueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingRange {
                setting,
                offset,
                len,
            } => write!(
                f,
                "{setting} needs {len} byte(s) at MCP offset 0x{offset:04X}, but the range is missing"
            ),
            Self::InvalidByte {
                setting,
                offset,
                value,
                detail,
            } => write!(
                f,
                "{setting} has invalid byte {value} at MCP offset 0x{offset:04X} ({detail})"
            ),
            Self::InvalidU16 {
                setting,
                offset,
                value,
                detail,
            } => write!(
                f,
                "{setting} has invalid u16 value {value} at MCP offset 0x{offset:04X} ({detail})"
            ),
            Self::InvalidI32 {
                setting,
                offset,
                value,
                detail,
            } => write!(
                f,
                "{setting} has invalid i32 value {value} at MCP offset 0x{offset:04X} ({detail})"
            ),
        }
    }
}

impl std::error::Error for GpsValueError {}

/// Reads the GPS settings and own positions in a
/// [`MemoryImage`](super::MemoryImage).
///
/// ```rust
/// use kenwood_thd75::{MemoryImage, types::gps::MyPositionSlot};
///
/// # fn inspect(image: &MemoryImage) -> Result<(), Box<dyn std::error::Error>> {
/// let gps = image.gps();
/// println!("receiver on: {}", gps.gps_enabled()?);
/// for number in 0..MyPositionSlot::COUNT {
///     let slot = MyPositionSlot::new(number)?;
///     let name = gps.my_position_name(slot)?;
///     println!("{}: {} m", name.as_str(), gps.my_position_altitude(slot)?.as_meters());
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct GpsAccess<'a> {
    image: &'a [u8],
}

impl<'a> GpsAccess<'a> {
    /// Reads from the bytes of an image.
    pub(crate) const fn new(image: &'a [u8]) -> Self {
        Self { image }
    }

    /// The bytes `0x1100` to `0x11C0`, or `None` if the image is too short, which a
    /// [`MemoryImage`](super::MemoryImage) is not.
    #[must_use]
    pub fn menu_region(&self) -> Option<&[u8]> {
        self.image.get(GPS_MENU_OFFSET..GPS_MENU_END)
    }

    /// Number of bytes that [`menu_region`](Self::menu_region) returns.
    #[must_use]
    pub const fn menu_region_size(&self) -> usize {
        GPS_MENU_SIZE
    }

    /// Whether the receiver is on (Menu 400).
    ///
    /// # Errors
    ///
    /// [`GpsValueError`] for another number than 0 and 1.
    pub fn gps_enabled(&self) -> Result<bool, GpsValueError> {
        self.strict_bool("gps.BuiltInGps", GPS_ENABLED_OFFSET)
    }

    /// Whether the GPS data go to a computer (Menu 405).
    ///
    /// # Errors
    ///
    /// [`GpsValueError`] for another number than 0 and 1.
    pub fn pc_output(&self) -> Result<bool, GpsValueError> {
        self.strict_bool("gps.PcOutput", GPS_PC_OUTPUT_OFFSET)
    }

    /// [`gps_enabled`](Self::gps_enabled) and [`pc_output`](Self::pc_output)
    /// together, as the command `GP` returns them.
    ///
    /// # Errors
    ///
    /// [`GpsValueError`] for another number than 0 and 1.
    pub fn settings(&self) -> Result<GpsSettings, GpsValueError> {
        Ok(GpsSettings::new()
            .with_enabled(self.gps_enabled()?)
            .with_pc_output(self.pc_output()?))
    }

    /// Whether the radio is a transceiver or only a GPS receiver (Menu 403).
    ///
    /// # Errors
    ///
    /// [`GpsValueError`] above 1.
    pub fn operating_mode(&self) -> Result<GpsRadioMode, GpsValueError> {
        let value = self.byte("gps.OperatingMode", GPS_OPERATING_MODE_OFFSET)?;
        GpsRadioMode::try_from(value).map_err(|_| GpsValueError::InvalidByte {
            setting: "gps.OperatingMode",
            offset: GPS_OPERATING_MODE_OFFSET,
            value,
            detail: "expected 0..=1",
        })
    }

    /// Battery saver of the receiver (Menu 404).
    ///
    /// # Errors
    ///
    /// [`GpsValueError`] above 5.
    pub fn battery_saver(&self) -> Result<GpsBatterySaver, GpsValueError> {
        let value = self.byte("gps.BatterySaver", GPS_BATTERY_SAVER_OFFSET)?;
        GpsBatterySaver::try_from(value).map_err(|_| GpsValueError::InvalidByte {
            setting: "gps.BatterySaver",
            offset: GPS_BATTERY_SAVER_OFFSET,
            value,
            detail: "expected 0..=5",
        })
    }

    /// How many digits of the sent position are left out (Menu 402).
    ///
    /// # Errors
    ///
    /// [`GpsValueError`] above 4.
    pub fn position_ambiguity(&self) -> Result<PositionAmbiguity, GpsValueError> {
        let value = self.byte("gps.PositionAmbiguity", GPS_POSITION_AMBIGUITY_OFFSET)?;
        PositionAmbiguity::try_from(value).map_err(|_| GpsValueError::InvalidByte {
            setting: "gps.PositionAmbiguity",
            offset: GPS_POSITION_AMBIGUITY_OFFSET,
            value,
            detail: "expected 0..=4",
        })
    }

    /// Which position the radio sends, GPS or a stored one (Menu 401).
    ///
    /// # Errors
    ///
    /// [`GpsValueError`] above 5.
    pub fn my_position_selection(&self) -> Result<MyPositionSelection, GpsValueError> {
        let value = self.byte("gps.MyPositionSelect", MY_POSITION_SELECT_OFFSET)?;
        MyPositionSelection::from_mcp_byte(value).map_err(|_| GpsValueError::InvalidByte {
            setting: "gps.MyPositionSelect",
            offset: MY_POSITION_SELECT_OFFSET,
            value,
            detail: "expected 0..=5",
        })
    }

    /// Name of an own position, with its spaces.
    ///
    /// # Errors
    ///
    /// [`StoredMenuError`] for a character that is not printable ASCII and for
    /// bytes after the first zero byte.
    pub fn my_position_name(&self, slot: MyPositionSlot) -> Result<PositionName, StoredMenuError> {
        let field = format!("gps.MyPositionList[{}].Name", slot.index());
        stored_menu_text(self.image, &field, PositionName::new)
    }

    /// Altitude of an own position in whole meters, whatever unit the display
    /// shows.
    ///
    /// # Errors
    ///
    /// [`StoredMenuError`] outside of -500 to 15,000.
    pub fn my_position_altitude(
        &self,
        slot: MyPositionSlot,
    ) -> Result<PositionAltitudeMeters, StoredMenuError> {
        let field = format!("gps.MyPositionList[{}].Altitude", slot.index());
        if let DecodedFieldValue::Signed(value) = stored_menu_value(self.image, &field)?
            && let Ok(meters) = i32::try_from(value)
        {
            return PositionAltitudeMeters::new(meters)
                .map_err(|source| StoredMenuError::InvalidValue { field, source });
        }
        Err(StoredMenuError::RegistryMismatch { field })
    }

    /// The sentences that the radio sends to a computer (Menu 406).
    ///
    /// # Errors
    ///
    /// [`GpsValueError`] if there is none, or if a bit above 5 is set.
    pub fn nmea_sentences(&self) -> Result<NmeaSentences, GpsValueError> {
        let value = self.byte("gps.Sentence_*", GPS_NMEA_FLAGS_OFFSET)?;
        NmeaSentences::try_from(value).map_err(|_| GpsValueError::InvalidByte {
            setting: "gps.Sentence_*",
            offset: GPS_NMEA_FLAGS_OFFSET,
            value,
            detail: "expected a nonempty selection using only bits 0..=5",
        })
    }

    /// The settings of the track log (Menus 410 and 412 to 414).
    ///
    /// # Errors
    ///
    /// [`GpsValueError`] if one of them is no value of its menu.
    pub fn track_log(&self) -> Result<TrackLogSettings, GpsValueError> {
        let enabled = self.strict_bool("gps.TrackLog", GPS_TRACK_LOG_OFFSET)?;

        let method_value = self.byte("gps.RecodeMethod", GPS_TRACK_RECORD_METHOD_OFFSET)?;
        let record_method =
            TrackRecordMethod::try_from(method_value).map_err(|_| GpsValueError::InvalidByte {
                setting: "gps.RecodeMethod",
                offset: GPS_TRACK_RECORD_METHOD_OFFSET,
                value: method_value,
                detail: "expected 0..=2",
            })?;

        let interval_value = self.u16_le("gps.Interval", GPS_TRACK_INTERVAL_OFFSET)?;
        let interval =
            TrackIntervalSeconds::new(interval_value).map_err(|_| GpsValueError::InvalidU16 {
                setting: "gps.Interval",
                offset: GPS_TRACK_INTERVAL_OFFSET,
                value: interval_value,
                detail: "expected 2..=1800 seconds",
            })?;

        let distance_value = self.u16_le("gps.Distance", GPS_TRACK_DISTANCE_OFFSET)?;
        let distance = TrackDistanceHundredths::new(distance_value).map_err(|_| {
            GpsValueError::InvalidU16 {
                setting: "gps.Distance",
                offset: GPS_TRACK_DISTANCE_OFFSET,
                value: distance_value,
                detail: "expected 1..=999 hundredths of the selected unit",
            }
        })?;

        Ok(TrackLogSettings::new(
            enabled,
            record_method,
            interval,
            distance,
        ))
    }

    fn strict_bool(&self, setting: &'static str, offset: usize) -> Result<bool, GpsValueError> {
        let value = self.byte(setting, offset)?;
        match value {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(GpsValueError::InvalidByte {
                setting,
                offset,
                value,
                detail: "expected 0 or 1",
            }),
        }
    }

    fn byte(&self, setting: &'static str, offset: usize) -> Result<u8, GpsValueError> {
        self.image
            .get(offset)
            .copied()
            .ok_or(GpsValueError::MissingRange {
                setting,
                offset,
                len: 1,
            })
    }

    fn u16_le(&self, setting: &'static str, offset: usize) -> Result<u16, GpsValueError> {
        let end = offset.checked_add(2).ok_or(GpsValueError::MissingRange {
            setting,
            offset,
            len: 2,
        })?;
        let bytes = self
            .image
            .get(offset..end)
            .ok_or(GpsValueError::MissingRange {
                setting,
                offset,
                len: 2,
            })?;
        let wire: [u8; 2] = bytes
            .try_into()
            .unwrap_or_else(|_| unreachable!("two-byte range must convert to a two-byte array"));
        Ok(u16::from_le_bytes(wire))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::menu_fields::menu_field;
    use crate::protocol::programming::TOTAL_SIZE;
    use crate::types::gps::NmeaSentence;
    use kenwood_schema::{CodecSpec, Endian};

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    type BoxErr = Box<dyn std::error::Error>;

    #[test]
    fn stored_position_names_and_signed_altitudes_ignore_coordinates_and_selector() -> TestResult {
        let mut image = vec![0xFF; GPS_MENU_END];
        for (index, meters) in (0..).zip([-500_i32, -1, 0, 513, 15_000]) {
            let slot = MyPositionSlot::try_from(index)?;
            let base = 0x1120 + usize::from(index) * 0x20;
            let name = format!("P{index}      ");
            image
                .get_mut(base..base + 4)
                .ok_or("altitude")?
                .copy_from_slice(&meters.to_le_bytes());
            image
                .get_mut(base + 14..base + 22)
                .ok_or("name")?
                .copy_from_slice(name.as_bytes());
            let gps = GpsAccess::new(&image);
            assert_eq!(gps.my_position_name(slot)?.as_str(), name);
            assert_eq!(gps.my_position_altitude(slot)?.as_meters(), meters);
            assert_eq!(u8::from(slot), index);
        }
        assert!(MyPositionSlot::new(5).is_err(), "no sixth record");
        assert!(MyPositionSlot::new(u8::MAX).is_err(), "invalid record");
        Ok(())
    }

    #[test]
    fn stored_position_rejects_invalid_fields_independently() -> TestResult {
        let mut image = vec![0; 0x1136];
        let slot = MyPositionSlot::new(0)?;
        write_position_name(&mut image, *b"Home  \0\0")?;
        for meters in [-501_i32, 15_001, i32::MIN, i32::MAX] {
            image
                .get_mut(0x1120..0x1124)
                .ok_or("altitude")?
                .copy_from_slice(&meters.to_le_bytes());
            let gps = GpsAccess::new(&image);
            let result = gps.my_position_altitude(slot);
            assert!(
                matches!(result, Err(StoredMenuError::Schema(_))),
                "{meters}: {result:?}"
            );
            assert_eq!(gps.my_position_name(slot)?.as_str(), "Home  ");
        }
        image.get_mut(0x1120..0x1124).ok_or("altitude")?.fill(0);
        for bytes in [*b"X\0Y\0\0\0\0\0", *b"\n       ", *b"\xFF       "] {
            write_position_name(&mut image, bytes)?;
            let gps = GpsAccess::new(&image);
            let result = gps.my_position_name(slot);
            assert!(
                matches!(result, Err(StoredMenuError::Schema(_))),
                "{result:?}"
            );
            assert_eq!(gps.my_position_altitude(slot)?.as_meters(), 0);
        }
        let short = GpsAccess::new(image.get(..0x1123).ok_or("truncation")?);
        assert!(
            short.my_position_altitude(slot).is_err(),
            "truncated altitude"
        );
        assert!(short.my_position_name(slot).is_err(), "missing name");
        Ok(())
    }

    fn write_position_name(image: &mut [u8], name: [u8; 8]) -> TestResult {
        image
            .get_mut(0x112E..0x1136)
            .ok_or("name")?
            .copy_from_slice(&name);
        Ok(())
    }

    fn set_byte(image: &mut [u8], offset: usize, value: u8) -> Result<(), BoxErr> {
        let image_len = image.len();
        *image
            .get_mut(offset)
            .ok_or_else(|| format!("offset 0x{offset:X} is outside image length {image_len}"))? =
            value;
        Ok(())
    }

    fn set_u16(image: &mut [u8], offset: usize, value: u16) -> Result<(), BoxErr> {
        let end = offset + 2;
        let image_len = image.len();
        image
            .get_mut(offset..end)
            .ok_or_else(|| {
                format!("range 0x{offset:X}..0x{end:X} is outside image length {image_len}")
            })?
            .copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    fn valid_image() -> Result<Vec<u8>, BoxErr> {
        let mut image = vec![0_u8; TOTAL_SIZE];
        set_byte(&mut image, GPS_NMEA_FLAGS_OFFSET, 0x11)?;
        set_u16(&mut image, GPS_TRACK_INTERVAL_OFFSET, 10)?;
        set_u16(&mut image, GPS_TRACK_DISTANCE_OFFSET, 1)?;
        Ok(image)
    }

    fn rejected_value<T>(result: &Result<T, GpsValueError>) -> Result<GpsValueError, BoxErr> {
        match result {
            Ok(_) => Err("malformed GPS value was accepted".into()),
            Err(error) => Ok(*error),
        }
    }

    #[test]
    fn stored_position_selection_translates_all_slots_to_cat_order() -> TestResult {
        let mut image = valid_image()?;
        for (stored, cat) in [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 0)] {
            set_byte(&mut image, 0x11C0, stored)?;
            let selected = GpsAccess::new(&image).my_position_selection()?;
            assert_eq!(selected.as_raw(), cat, "MCP selector {stored}");
            assert_eq!(selected.as_mcp_byte(), stored, "CAT selector {cat}");
        }
        for value in 6..=u8::MAX {
            set_byte(&mut image, 0x11C0, value)?;
            let observed = GpsAccess::new(&image).my_position_selection();
            assert!(
                matches!(observed, Err(GpsValueError::InvalidByte { .. })),
                "{observed:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn gps_menu_region_uses_official_literal_span() -> TestResult {
        let mut image = valid_image()?;
        set_byte(&mut image, 0x1100, 0xA1)?;
        set_byte(&mut image, 0x11C0, 0xB2)?;
        set_byte(&mut image, 0x19000, 0xCC)?;

        let memory = crate::memory::MemoryImage::from_raw(image)?;
        let gps = memory.gps();
        let region = gps.menu_region().ok_or("GPS menu region missing")?;
        assert_eq!(gps.menu_region_size(), 0xC1);
        assert_eq!(region.len(), 0xC1);
        assert_eq!(region.first(), Some(&0xA1));
        assert_eq!(region.last(), Some(&0xB2));
        assert!(!region.contains(&0xCC));
        Ok(())
    }

    #[test]
    fn gps_accessors_use_official_literal_addresses() -> TestResult {
        let mut image = valid_image()?;
        set_byte(&mut image, 0x1100, 1)?;
        set_byte(&mut image, 0x1101, 4)?;
        set_byte(&mut image, 0x1102, 1)?;
        set_byte(&mut image, 0x1103, 5)?;
        set_byte(&mut image, 0x1104, 1)?;
        set_byte(&mut image, 0x1105, 0x15)?;
        set_byte(&mut image, 0x1106, 1)?;
        set_byte(&mut image, 0x1108, 2)?;
        set_u16(&mut image, 0x1110, 1800)?;
        set_u16(&mut image, 0x1112, 999)?;

        let memory = crate::memory::MemoryImage::from_raw(image)?;
        let gps = memory.gps();
        assert!(gps.gps_enabled()?);
        assert_eq!(gps.position_ambiguity()?, PositionAmbiguity::Level4);
        assert_eq!(gps.operating_mode()?, GpsRadioMode::GpsReceiver);
        assert_eq!(gps.battery_saver()?, GpsBatterySaver::Auto);
        assert!(gps.pc_output()?);
        assert_eq!(gps.nmea_sentences()?.bits(), 0x15);

        let settings = gps.settings()?;
        assert!(settings.enabled());
        assert!(settings.pc_output());

        let track = gps.track_log()?;
        assert!(track.enabled());
        assert_eq!(track.record_method(), TrackRecordMethod::Beacon);
        assert_eq!(track.interval().as_seconds(), 1800);
        assert_eq!(track.distance().as_hundredths(), 999);
        Ok(())
    }

    #[test]
    fn gps_constants_bind_official_registry_fields() -> TestResult {
        const ANCHORS: &[(&str, usize, CodecSpec)] = &[
            ("gps.BuiltInGps", GPS_ENABLED_OFFSET, CodecSpec::Bool),
            (
                "gps.PositionAmbiguity",
                GPS_POSITION_AMBIGUITY_OFFSET,
                CodecSpec::Byte { min: 0, max: 4 },
            ),
            (
                "gps.OperatingMode",
                GPS_OPERATING_MODE_OFFSET,
                CodecSpec::Byte { min: 0, max: 1 },
            ),
            (
                "gps.BatterySaver",
                GPS_BATTERY_SAVER_OFFSET,
                CodecSpec::Byte { min: 0, max: 5 },
            ),
            ("gps.PcOutput", GPS_PC_OUTPUT_OFFSET, CodecSpec::Bool),
            (
                "gps.MyPositionSelect",
                MY_POSITION_SELECT_OFFSET,
                CodecSpec::Byte { min: 0, max: 5 },
            ),
            ("gps.TrackLog", GPS_TRACK_LOG_OFFSET, CodecSpec::Bool),
            (
                "gps.RecodeMethod",
                GPS_TRACK_RECORD_METHOD_OFFSET,
                CodecSpec::Byte { min: 0, max: 2 },
            ),
            (
                "gps.Interval",
                GPS_TRACK_INTERVAL_OFFSET,
                CodecSpec::Unsigned {
                    width: 2,
                    endian: Endian::Little,
                    min: 2,
                    max: 1800,
                },
            ),
            (
                "gps.Distance",
                GPS_TRACK_DISTANCE_OFFSET,
                CodecSpec::Unsigned {
                    width: 2,
                    endian: Endian::Little,
                    min: 1,
                    max: 999,
                },
            ),
        ];
        const SENTENCE_BITS: &[(&str, u8)] = &[
            ("gps.Sentence_Gpgga", 0x01),
            ("gps.Sentence_Gpgll", 0x02),
            ("gps.Sentence_Gpgsa", 0x04),
            ("gps.Sentence_Gpgsv", 0x08),
            ("gps.Sentence_Gprmc", 0x10),
            ("gps.Sentence_Gpvtg", 0x20),
        ];

        for &(name, offset, codec) in ANCHORS {
            let field = menu_field(name).ok_or_else(|| format!("missing registry field {name}"))?;
            assert_eq!(field.descriptor.offset, offset, "{name} offset");
            assert_eq!(field.descriptor.codec.spec(), codec, "{name} codec");
        }
        for &(name, mask) in SENTENCE_BITS {
            let field = menu_field(name).ok_or_else(|| format!("missing registry field {name}"))?;
            assert_eq!(field.descriptor.offset, GPS_NMEA_FLAGS_OFFSET, "{name}");
            assert_eq!(
                field.descriptor.codec.spec(),
                CodecSpec::BitBool { mask },
                "{name}"
            );
        }
        Ok(())
    }

    #[test]
    fn retained_radio_dump_matches_all_exposed_gps_fields() -> TestResult {
        let image = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/memory_dump.bin"
        ))?;
        let memory = crate::memory::MemoryImage::from_raw(image)?;
        let gps = memory.gps();

        assert!(!gps.gps_enabled()?);
        assert_eq!(gps.position_ambiguity()?, PositionAmbiguity::Level2);
        assert_eq!(gps.operating_mode()?, GpsRadioMode::Normal);
        assert_eq!(gps.battery_saver()?, GpsBatterySaver::EightMinutes);
        assert!(!gps.pc_output()?);
        assert_eq!(gps.nmea_sentences()?.bits(), 0x3F);

        let track = gps.track_log()?;
        assert!(!track.enabled());
        assert_eq!(track.record_method(), TrackRecordMethod::Time);
        assert_eq!(track.interval().as_seconds(), 10);
        assert_eq!(track.distance().as_hundredths(), 1);
        Ok(())
    }

    #[test]
    fn strict_scalar_domains_accept_every_declared_value() -> TestResult {
        let mut image = valid_image()?;

        for raw in 0..=1 {
            set_byte(&mut image, GPS_ENABLED_OFFSET, raw)?;
            set_byte(&mut image, GPS_PC_OUTPUT_OFFSET, raw)?;
            let gps = GpsAccess::new(&image);
            assert_eq!(gps.gps_enabled()?, raw == 1);
            assert_eq!(gps.pc_output()?, raw == 1);
        }
        for raw in 0..=4 {
            set_byte(&mut image, GPS_POSITION_AMBIGUITY_OFFSET, raw)?;
            assert_eq!(
                GpsAccess::new(&image).position_ambiguity()?,
                PositionAmbiguity::try_from(raw)?
            );
        }
        for raw in 0..=1 {
            set_byte(&mut image, GPS_OPERATING_MODE_OFFSET, raw)?;
            assert_eq!(
                GpsAccess::new(&image).operating_mode()?,
                GpsRadioMode::try_from(raw)?
            );
        }
        for raw in 0..=5 {
            set_byte(&mut image, GPS_BATTERY_SAVER_OFFSET, raw)?;
            assert_eq!(
                GpsAccess::new(&image).battery_saver()?,
                GpsBatterySaver::try_from(raw)?
            );
        }
        for raw in 1..=0x3F {
            set_byte(&mut image, GPS_NMEA_FLAGS_OFFSET, raw)?;
            assert_eq!(GpsAccess::new(&image).nmea_sentences()?.bits(), raw);
        }
        Ok(())
    }

    #[test]
    fn nmea_sentence_selection_is_typed() -> TestResult {
        let mut image = valid_image()?;
        set_byte(&mut image, GPS_NMEA_FLAGS_OFFSET, 0x11)?;
        let sentences = GpsAccess::new(&image).nmea_sentences()?;
        assert!(sentences.contains(NmeaSentence::Gga));
        assert!(sentences.contains(NmeaSentence::Rmc));
        assert!(!sentences.contains(NmeaSentence::Gll));
        assert!(!sentences.contains(NmeaSentence::Gsa));
        assert!(!sentences.contains(NmeaSentence::Gsv));
        assert!(!sentences.contains(NmeaSentence::Vtg));
        Ok(())
    }

    #[test]
    fn track_log_accepts_every_method_and_numeric_boundary() -> TestResult {
        let mut image = valid_image()?;
        for raw in 0..=2 {
            set_byte(&mut image, GPS_TRACK_RECORD_METHOD_OFFSET, raw)?;
            assert_eq!(
                GpsAccess::new(&image).track_log()?.record_method(),
                TrackRecordMethod::try_from(raw)?
            );
        }
        for raw in [TrackIntervalSeconds::MIN, TrackIntervalSeconds::MAX] {
            set_u16(&mut image, GPS_TRACK_INTERVAL_OFFSET, raw)?;
            assert_eq!(
                GpsAccess::new(&image).track_log()?.interval().as_seconds(),
                raw
            );
        }
        set_u16(&mut image, GPS_TRACK_INTERVAL_OFFSET, 10)?;
        for raw in [TrackDistanceHundredths::MIN, TrackDistanceHundredths::MAX] {
            set_u16(&mut image, GPS_TRACK_DISTANCE_OFFSET, raw)?;
            assert_eq!(
                GpsAccess::new(&image)
                    .track_log()?
                    .distance()
                    .as_hundredths(),
                raw
            );
        }
        Ok(())
    }

    #[test]
    fn malformed_scalar_bytes_are_errors_not_defaults() -> TestResult {
        const CASES: &[(usize, u8, GpsValueError)] = &[
            (
                GPS_ENABLED_OFFSET,
                2,
                GpsValueError::InvalidByte {
                    setting: "gps.BuiltInGps",
                    offset: GPS_ENABLED_OFFSET,
                    value: 2,
                    detail: "expected 0 or 1",
                },
            ),
            (
                GPS_PC_OUTPUT_OFFSET,
                2,
                GpsValueError::InvalidByte {
                    setting: "gps.PcOutput",
                    offset: GPS_PC_OUTPUT_OFFSET,
                    value: 2,
                    detail: "expected 0 or 1",
                },
            ),
            (
                GPS_POSITION_AMBIGUITY_OFFSET,
                5,
                GpsValueError::InvalidByte {
                    setting: "gps.PositionAmbiguity",
                    offset: GPS_POSITION_AMBIGUITY_OFFSET,
                    value: 5,
                    detail: "expected 0..=4",
                },
            ),
            (
                GPS_OPERATING_MODE_OFFSET,
                2,
                GpsValueError::InvalidByte {
                    setting: "gps.OperatingMode",
                    offset: GPS_OPERATING_MODE_OFFSET,
                    value: 2,
                    detail: "expected 0..=1",
                },
            ),
            (
                GPS_BATTERY_SAVER_OFFSET,
                6,
                GpsValueError::InvalidByte {
                    setting: "gps.BatterySaver",
                    offset: GPS_BATTERY_SAVER_OFFSET,
                    value: 6,
                    detail: "expected 0..=5",
                },
            ),
        ];

        for &(offset, raw, expected) in CASES {
            let mut image = valid_image()?;
            set_byte(&mut image, offset, raw)?;
            let gps = GpsAccess::new(&image);
            let actual = match offset {
                GPS_ENABLED_OFFSET => rejected_value(&gps.gps_enabled())?,
                GPS_PC_OUTPUT_OFFSET => rejected_value(&gps.pc_output())?,
                GPS_POSITION_AMBIGUITY_OFFSET => rejected_value(&gps.position_ambiguity())?,
                GPS_OPERATING_MODE_OFFSET => rejected_value(&gps.operating_mode())?,
                GPS_BATTERY_SAVER_OFFSET => rejected_value(&gps.battery_saver())?,
                unknown => {
                    return Err(
                        format!("test table contains unknown GPS offset 0x{unknown:X}").into(),
                    );
                }
            };
            assert_eq!(actual, expected);
        }
        Ok(())
    }

    #[test]
    fn malformed_nmea_values_are_errors() -> TestResult {
        for raw in [0, 0x40, 0x80, 0xFF] {
            let mut image = valid_image()?;
            set_byte(&mut image, GPS_NMEA_FLAGS_OFFSET, raw)?;
            assert_eq!(
                rejected_value(&GpsAccess::new(&image).nmea_sentences())?,
                GpsValueError::InvalidByte {
                    setting: "gps.Sentence_*",
                    offset: GPS_NMEA_FLAGS_OFFSET,
                    value: raw,
                    detail: "expected a nonempty selection using only bits 0..=5",
                }
            );
        }
        Ok(())
    }

    #[test]
    fn malformed_track_log_values_are_errors() -> TestResult {
        let mut image = valid_image()?;
        set_byte(&mut image, GPS_TRACK_LOG_OFFSET, 2)?;
        assert_eq!(
            rejected_value(&GpsAccess::new(&image).track_log())?,
            GpsValueError::InvalidByte {
                setting: "gps.TrackLog",
                offset: GPS_TRACK_LOG_OFFSET,
                value: 2,
                detail: "expected 0 or 1",
            }
        );

        let mut image = valid_image()?;
        set_byte(&mut image, GPS_TRACK_RECORD_METHOD_OFFSET, 3)?;
        assert_eq!(
            rejected_value(&GpsAccess::new(&image).track_log())?,
            GpsValueError::InvalidByte {
                setting: "gps.RecodeMethod",
                offset: GPS_TRACK_RECORD_METHOD_OFFSET,
                value: 3,
                detail: "expected 0..=2",
            }
        );

        for raw in [1, 1801, u16::MAX] {
            let mut image = valid_image()?;
            set_u16(&mut image, GPS_TRACK_INTERVAL_OFFSET, raw)?;
            assert_eq!(
                rejected_value(&GpsAccess::new(&image).track_log())?,
                GpsValueError::InvalidU16 {
                    setting: "gps.Interval",
                    offset: GPS_TRACK_INTERVAL_OFFSET,
                    value: raw,
                    detail: "expected 2..=1800 seconds",
                }
            );
        }

        for raw in [0, 1000, u16::MAX] {
            let mut image = valid_image()?;
            set_u16(&mut image, GPS_TRACK_DISTANCE_OFFSET, raw)?;
            assert_eq!(
                rejected_value(&GpsAccess::new(&image).track_log())?,
                GpsValueError::InvalidU16 {
                    setting: "gps.Distance",
                    offset: GPS_TRACK_DISTANCE_OFFSET,
                    value: raw,
                    detail: "expected 1..=999 hundredths of the selected unit",
                }
            );
        }
        Ok(())
    }

    #[test]
    fn missing_scalar_and_u16_ranges_are_reported() -> TestResult {
        assert_eq!(
            rejected_value(&GpsAccess::new(&[]).gps_enabled())?,
            GpsValueError::MissingRange {
                setting: "gps.BuiltInGps",
                offset: GPS_ENABLED_OFFSET,
                len: 1,
            }
        );

        let image = vec![0_u8; GPS_TRACK_INTERVAL_OFFSET + 1];
        assert_eq!(
            rejected_value(&GpsAccess::new(&image).track_log())?,
            GpsValueError::MissingRange {
                setting: "gps.Interval",
                offset: GPS_TRACK_INTERVAL_OFFSET,
                len: 2,
            }
        );
        Ok(())
    }

    #[test]
    fn gps_value_errors_preserve_signed_raw_context() {
        let error = GpsValueError::InvalidI32 {
            setting: "future.signedGpsField",
            offset: 0x1120,
            value: -501,
            detail: "expected -500..=15000",
        };
        assert_eq!(
            error.to_string(),
            "future.signedGpsField has invalid i32 value -501 at MCP offset 0x1120 (expected -500..=15000)"
        );
    }
}
