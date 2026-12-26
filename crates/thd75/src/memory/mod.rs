//! The memory of the radio: channels, lists and menu settings.
//!
//! A [`MemoryImage`] is a copy of that memory.
//! [`Radio::read_configuration`](crate::Radio::read_configuration) reads it
//! from the radio, [`MemoryImage::open`] from a backup. A change in the image
//! reaches the radio only when it is written there: the whole image with
//! [`Radio::write_configuration`](crate::Radio::write_configuration), a part of
//! it as the table says.
//!
//! | What | In the image | On the radio |
//! |---|---|---|
//! | Channels, names of groups | [`channels`](MemoryImage::channels), [`channels_mut`](MemoryImage::channels_mut) | [`channel_plan`] |
//! | Channels from a `RepeaterBook` export | [`repeaterbook`] | [`channel_plan`] |
//! | Common menu settings | [`settings`](MemoryImage::settings), [`settings_mut`](MemoryImage::settings_mut), [`gps`](MemoryImage::gps) | |
//! | Every menu setting, by its name | [`menu_setting`](MemoryImage::menu_setting), [`PatchPlanner`] | [`Radio::apply_menu_patches_via_mcp`](crate::Radio::apply_menu_patches_via_mcp) |
//! | Sets of display and sound settings | [`profiles`] | [`profiles`] |
//! | D-STAR callsigns and repeaters | [`dstar`](MemoryImage::dstar) | |
//! | APRS messages, as bytes | [`aprs`](MemoryImage::aprs) | |
//! | Differences between two images | [`backup`] | [`backup::MenuRestore`] |
//!
//! # Layout
//!
//! The memory has 500,480 bytes, 1,955 pages of 256 bytes. In a `.d75` file a
//! header of 256 bytes stands before them, so an address there is 256 higher.
//!
//! | Address | Content |
//! |---|---|
//! | `0x00000` | Settings; the menus begin at `0x1000` |
//! | `0x02000` | Flags of the channels, 1,200 of 4 bytes |
//! | `0x04000` | Channels, 1,152 of 40 bytes, six to a page |
//! | `0x10000` | Names, 1,200 of 16 bytes; 1,152 to 1,181 are the groups |
//! | `0x15100` | APRS messages |
//! | `0x25000` | D-STAR callsigns, 300 of 64 bytes |
//! | `0x2A000` | D-STAR repeaters, 1,500 of 80 bytes, three to a page |
//! | `0x4D000` | Paired Bluetooth devices |
//! | `0x50000` | Picture at power-on, 86,400 bytes |
//! | `0x65180` | Picture of the GPS log, 86,400 bytes; its end lies in the factory calibration |
//! | `0x7A100` | Factory calibration, the last two pages, which this crate never writes |

use std::fmt;

use kenwood_schema::DecodedFieldValue;

use crate::protocol::programming;
use crate::types::{FirmwareIdentity, RadioModel, RegularChannel};

pub use aprs::AprsAccess;
pub use channels::{ChannelAccess, ChannelEntry, ChannelWriter};
pub use dstar::DstarAccess;
pub use gps::{GpsAccess, GpsValueError};
pub use menu_fields::{
    MCP_D75_MENU_FIELDS, MCP_D75_SCHEMA_VERSION, MCP_D75_SOURCE_SHA256, MenuField, menu_field,
};
pub use menu_numbers::MenuNumber;
pub use schema::{FieldDescriptor, PagePatch, PatchPlanner, PatchSet, SchemaError};
pub use settings::{SettingsAccess, SettingsValueError, SettingsWriter};

pub mod aprs;
pub mod backup;
pub mod channel_plan;
pub mod channels;
pub mod dstar;
pub mod gps;
pub mod menu_fields;
mod menu_numbers;
mod menu_patch;
pub mod profiles;
pub mod repeaterbook;
pub mod schema;
pub mod settings;

/// Why a memory image cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemoryError {
    /// The bytes are not as many as the memory has, or a range ends outside of it.
    InvalidSize {
        /// Number of bytes, or the address where the range ends.
        actual: usize,
        /// Number of bytes that the memory has.
        expected: usize,
    },
    /// There is no channel of this number.
    ChannelOutOfRange {
        /// The number.
        channel: u16,
        /// The highest number.
        max: u16,
    },
    /// A channel holds a value that the memory cannot store.
    InvalidChannelEntry {
        /// The channel.
        channel: RegularChannel,
        /// What is wrong.
        detail: String,
    },
    /// The end of a range is above [`usize::MAX`].
    RegionEndOverflow {
        /// Address of the first byte.
        offset: usize,
        /// Number of bytes.
        length: usize,
    },
    /// The bytes of an item are no value that the radio stores there.
    ParseError {
        /// Name of the item, such as `channel 42 data`.
        region: String,
        /// What is wrong.
        detail: String,
    },
    /// A byte of a menu setting is missing or no value of it.
    SettingsValue {
        /// Which byte.
        source: SettingsValueError,
    },
    /// [`MemoryImage::modify_setting`] changed more than one byte.
    MultipleSettingBytesChanged {
        /// Address of the first changed byte.
        first: u16,
        /// Address of the second one.
        second: u16,
    },
}

impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSize { actual, expected } => {
                write!(
                    f,
                    "invalid memory image size: {actual} bytes (expected {expected})"
                )
            }
            Self::ChannelOutOfRange { channel, max } => {
                write!(f, "channel {channel} out of range (max {max})")
            }
            Self::InvalidChannelEntry { channel, detail } => {
                write!(f, "invalid channel {channel}: {detail}")
            }
            Self::RegionEndOverflow { offset, length } => write!(
                f,
                "memory region end overflows usize: offset {offset} + length {length}"
            ),
            Self::ParseError { region, detail } => {
                write!(f, "failed to parse {region}: {detail}")
            }
            Self::SettingsValue { source } => source.fmt(f),
            Self::MultipleSettingBytesChanged { first, second } => write!(
                f,
                "single-setting mutation changed MCP bytes 0x{first:04X} and 0x{second:04X}"
            ),
        }
    }
}

impl std::error::Error for MemoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::SettingsValue { source } => Some(source),
            _ => None,
        }
    }
}

impl From<SettingsValueError> for MemoryError {
    fn from(source: SettingsValueError) -> Self {
        Self::SettingsValue { source }
    }
}

/// Model whose menu settings [`MCP_D75_MENU_FIELDS`] lists.
pub const MCP_D75_SCHEMA_MODEL: &str = "TH-D75";

/// Firmware whose menu settings [`MCP_D75_MENU_FIELDS`] lists.
pub const MCP_D75_SCHEMA_FIRMWARE: &str = "1.03";

/// Answers to the command `FV` of the firmware that stores its settings as
/// [`MCP_D75_MENU_FIELDS`] says.
///
/// `1.03` and `1.03.000` are firmware of Kenwood, `1.03.AZM` is a patched one.
/// [`channel_plan`], [`profiles`] and the methods of [`Radio`](crate::Radio)
/// that read or write menu settings by name refuse every other answer, also
/// `1.03.001`.
pub const MCP_D75_SCHEMA_FIRMWARE_IDENTITIES: &[&str] = &["1.03", "1.03.000", "1.03.AZM"];

/// [`MCP_D75_SCHEMA_FIRMWARE`] for each of
/// [`MCP_D75_SCHEMA_FIRMWARE_IDENTITIES`], `None` for any other firmware.
#[must_use]
pub fn canonicalize_mcp_d75_schema_firmware(firmware: &FirmwareIdentity) -> Option<&'static str> {
    MCP_D75_SCHEMA_FIRMWARE_IDENTITIES
        .contains(&firmware.as_str())
        .then_some(MCP_D75_SCHEMA_FIRMWARE)
}

/// Whether a radio is a TH-D75 with one of the
/// [`MCP_D75_SCHEMA_FIRMWARE_IDENTITIES`].
#[must_use]
pub fn is_supported_mcp_d75_schema_target(model: RadioModel, firmware: &FirmwareIdentity) -> bool {
    model == RadioModel::ThD75 && canonicalize_mcp_d75_schema_firmware(firmware).is_some()
}

/// A copy of the memory of the radio, 500,480 bytes.
///
/// [`Radio::read_configuration`](crate::Radio::read_configuration) reads it
/// from the radio, [`open`](Self::open) from a backup.
/// [`Radio::write_configuration`](crate::Radio::write_configuration) writes it
/// to the radio, except for the factory calibration. To write a `.d75` file,
/// use a [`RadioConfig`](crate::RadioConfig), which keeps the header of the
/// file.
///
/// This lists the channels of a backup and switches the key beep off in the
/// copy:
///
/// ```rust,no_run
/// use kenwood_thd75::MemoryImage;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut image = MemoryImage::open("radio.d75")?;
/// for channel in image.channels().all()? {
///     println!("{} {}", channel.number(), channel.name());
/// }
/// image.settings_mut().set_key_beep(false)?;
/// # Ok(())
/// # }
/// ```
///
/// `Debug` shows the length and none of the bytes.
#[derive(Clone)]
pub struct MemoryImage {
    raw: Vec<u8>,
}

impl fmt::Debug for MemoryImage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "MemoryImage({} bytes)", self.raw.len())
    }
}

impl MemoryImage {
    /// Takes the bytes that
    /// [`Radio::read_memory_image`](crate::Radio::read_memory_image) returns.
    ///
    /// # Errors
    ///
    /// [`MemoryError::InvalidSize`] if they are not 500,480.
    pub fn from_raw(data: Vec<u8>) -> Result<Self, MemoryError> {
        if data.len() != programming::TOTAL_SIZE {
            return Err(MemoryError::InvalidSize {
                actual: data.len(),
                expected: programming::TOTAL_SIZE,
            });
        }
        Ok(Self { raw: data })
    }

    /// The bytes, for
    /// [`Radio::write_memory_image`](crate::Radio::write_memory_image).
    #[must_use]
    pub fn into_raw(self) -> Vec<u8> {
        self.raw
    }

    /// The bytes.
    #[must_use]
    pub fn as_raw(&self) -> &[u8] {
        &self.raw
    }

    /// The bytes, to change them.
    #[must_use]
    pub fn as_raw_mut(&mut self) -> &mut [u8] {
        &mut self.raw
    }

    /// Changes the menu settings that a [`PatchPlanner`] has collected. Settings
    /// that share a byte with them stay as they are.
    ///
    /// [`Radio::apply_menu_patches_via_mcp`](crate::Radio::apply_menu_patches_via_mcp)
    /// does the same on a connected radio.
    ///
    /// # Errors
    ///
    /// [`SchemaError::OutOfBounds`] if a patch ends outside of the image, which
    /// then stays as it was.
    pub fn apply_menu_patches(&mut self, patches: &PatchSet) -> Result<(), SchemaError> {
        patches.apply_to_image(&mut self.raw)
    }

    /// Reads the channels and the names of the groups.
    #[must_use]
    pub fn channels(&self) -> ChannelAccess<'_> {
        ChannelAccess::new(&self.raw)
    }

    /// Changes the channels and the names of the groups.
    #[must_use]
    pub fn channels_mut(&mut self) -> ChannelWriter<'_> {
        ChannelWriter::new(&mut self.raw)
    }

    /// Reads the common menu settings.
    #[must_use]
    pub fn settings(&self) -> SettingsAccess<'_> {
        SettingsAccess::new(&self.raw)
    }

    /// Changes the common menu settings.
    #[must_use]
    pub fn settings_mut(&mut self) -> SettingsWriter<'_> {
        SettingsWriter::new(&mut self.raw)
    }

    /// Changes one menu setting and says which byte of the memory that was:
    /// `Some((address, value))`, or `None` if the setting had this value already.
    ///
    /// A program that shows a copy of the memory can so write the one byte to the
    /// radio. The closure may change one byte at most. After an error the image is
    /// as it was.
    ///
    /// # Errors
    ///
    /// [`MemoryError::SettingsValue`] if the closure fails,
    /// [`MemoryError::MultipleSettingBytesChanged`] if it changes two bytes or
    /// more, and [`MemoryError::InvalidSize`] if the image ends within the
    /// settings.
    pub fn modify_setting<F>(&mut self, f: F) -> Result<Option<(u16, u8)>, MemoryError>
    where
        F: FnOnce(&mut SettingsWriter<'_>) -> Result<(), SettingsValueError>,
    {
        // Every byte that `SettingsWriter` can change: the state of the bands
        // (power 0x0359, attenuator 0x035C, one or two bands 0x0396), the
        // radio menus (0x1000..0x10E0), the APRS lock (0x120A) and the volume
        // of emergency calls (0x1A03). A change outside of this range would be
        // reported as none.
        const SETTINGS_START: usize = 0x0000;
        const SETTINGS_END: usize = 0x2000;

        let snapshot_src =
            self.raw
                .get(SETTINGS_START..SETTINGS_END)
                .ok_or(MemoryError::InvalidSize {
                    actual: self.raw.len(),
                    expected: SETTINGS_END,
                })?;
        let mut snapshot = [0u8; SETTINGS_END - SETTINGS_START];
        snapshot.copy_from_slice(snapshot_src);
        let restore = |raw: &mut [u8]| {
            let region = raw
                .get_mut(SETTINGS_START..SETTINGS_END)
                .unwrap_or_else(|| {
                    unreachable!("settings writer cannot resize its borrowed memory image")
                });
            region.copy_from_slice(&snapshot);
        };

        if let Err(error) = f(&mut SettingsWriter::new(&mut self.raw)) {
            restore(&mut self.raw);
            return Err(error.into());
        }

        let current_region =
            self.raw
                .get(SETTINGS_START..SETTINGS_END)
                .ok_or(MemoryError::InvalidSize {
                    actual: self.raw.len(),
                    expected: SETTINGS_END,
                })?;
        let mut changes = snapshot.iter().zip(current_region).enumerate().filter_map(
            |(index, (&before, &after))| {
                (before != after).then_some((SETTINGS_START + index, after))
            },
        );
        let first = changes.next();
        let second = changes.next();
        drop(changes);

        let typed_change = |(offset, value): (usize, u8)| {
            let offset = u16::try_from(offset)
                .unwrap_or_else(|_| unreachable!("settings-region offset fits in u16"));
            (offset, value)
        };
        if let Some(second) = second {
            let (first, _) = typed_change(
                first.unwrap_or_else(|| unreachable!("a second change requires a first change")),
            );
            let (second, _) = typed_change(second);
            restore(&mut self.raw);
            return Err(MemoryError::MultipleSettingBytesChanged { first, second });
        }
        Ok(first.map(typed_change))
    }

    /// The bytes of the APRS messages. The settings of APRS are menu settings.
    #[must_use]
    pub fn aprs(&self) -> AprsAccess<'_> {
        AprsAccess::new(&self.raw)
    }

    /// Reads a menu setting by its name in [`MCP_D75_MENU_FIELDS`], such as
    /// `aprs.MyCallsign`. Returns `None` if there is no such name.
    ///
    /// # Errors
    ///
    /// [`SchemaError`] if the stored bytes are no value that the menu offers.
    pub fn menu_setting(&self, name: &str) -> Result<Option<DecodedFieldValue>, SchemaError> {
        menu_field(name)
            .map(|field| field.read(&self.raw))
            .transpose()
    }

    /// Reads the D-STAR callsigns and repeaters.
    #[must_use]
    pub fn dstar(&self) -> DstarAccess<'_> {
        DstarAccess::new(&self.raw)
    }

    /// Reads the GPS settings and the stored positions.
    #[must_use]
    pub fn gps(&self) -> GpsAccess<'_> {
        GpsAccess::new(&self.raw)
    }

    /// The `len` bytes at the address `offset`, or `None` if they end outside of
    /// the image.
    #[must_use]
    pub fn read_region(&self, offset: usize, len: usize) -> Option<&[u8]> {
        let end = offset.checked_add(len)?;
        self.raw.get(offset..end)
    }

    /// Writes bytes at the address `offset`.
    ///
    /// # Errors
    ///
    /// [`MemoryError::InvalidSize`] or [`MemoryError::RegionEndOverflow`] if they
    /// end outside of the image, which then stays as it was.
    pub fn write_region(&mut self, offset: usize, data: &[u8]) -> Result<(), MemoryError> {
        let end = offset
            .checked_add(data.len())
            .ok_or(MemoryError::RegionEndOverflow {
                offset,
                length: data.len(),
            })?;
        let raw_len = self.raw.len();
        let dst = self
            .raw
            .get_mut(offset..end)
            .ok_or(MemoryError::InvalidSize {
                actual: end,
                expected: raw_len,
            })?;
        dst.copy_from_slice(data);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::programming;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn schema_firmware_identity_canonicalization_is_exact() -> TestResult {
        assert!(MCP_D75_SCHEMA_FIRMWARE_IDENTITIES.contains(&"1.03.AZM"));
        for supported in MCP_D75_SCHEMA_FIRMWARE_IDENTITIES {
            let identity = FirmwareIdentity::new(supported)?;
            assert_eq!(
                canonicalize_mcp_d75_schema_firmware(&identity),
                Some(MCP_D75_SCHEMA_FIRMWARE),
                "supported CAT identity was not canonicalized: {supported:?}"
            );
            assert!(
                is_supported_mcp_d75_schema_target(RadioModel::ThD75, &identity),
                "supported schema target was rejected: {supported:?}"
            );
        }

        for rejected in ["1.03.001", "1.04", "1.03.0"] {
            let identity = FirmwareIdentity::new(rejected)?;
            assert_eq!(
                canonicalize_mcp_d75_schema_firmware(&identity),
                None,
                "unsupported CAT identity was accepted: {rejected:?}"
            );
        }
        for malformed in [" 1.03", "1.03 "] {
            assert!(FirmwareIdentity::new(malformed).is_err());
        }
        Ok(())
    }

    #[test]
    fn from_raw_wrong_size() -> TestResult {
        let err = MemoryImage::from_raw(vec![0u8; 100])
            .err()
            .ok_or("expected InvalidSize error but got Ok")?;
        assert!(
            matches!(err, MemoryError::InvalidSize { .. }),
            "expected InvalidSize, got {err:?}"
        );
        Ok(())
    }

    #[test]
    fn modify_setting_returns_changed_byte() -> TestResult {
        let mut image = MemoryImage::from_raw(vec![0u8; programming::TOTAL_SIZE])?;
        // The key beep stands at 0x1071.
        let result = image.modify_setting(|w| w.set_key_beep(true))?;
        assert_eq!(result, Some((0x1071, 1)));
        Ok(())
    }

    #[test]
    fn menu_setting_reaches_aprs_callsign_outside_aprs_bulk_region() -> TestResult {
        let mut image = MemoryImage::from_raw(vec![0u8; programming::TOTAL_SIZE])?;
        image.write_region(0x1200, b"N0CALL\0\0\0")?;

        assert_eq!(
            image.menu_setting("aprs.MyCallsign")?,
            Some(DecodedFieldValue::Text("N0CALL".to_owned()))
        );
        assert_eq!(image.menu_setting("aprs.DoesNotExist")?, None);
        Ok(())
    }

    #[test]
    fn modify_setting_sees_settings_below_0x1000() -> TestResult {
        // The band mode stands at 0x0396, below the menus.
        let mut image = MemoryImage::from_raw(vec![0u8; programming::TOTAL_SIZE])?;
        let result = image.modify_setting(|w| w.set_band_mode(crate::types::BandMode::Dual))?;
        assert_eq!(result, Some((0x0396, 1)));
        Ok(())
    }

    #[test]
    fn modify_setting_no_change_returns_none() -> TestResult {
        let mut image = MemoryImage::from_raw(vec![0u8; programming::TOTAL_SIZE])?;
        // The beep is off already.
        let result = image.modify_setting(|w| w.set_key_beep(false))?;
        assert_eq!(result, None);
        Ok(())
    }

    #[test]
    fn modify_setting_rejects_and_rolls_back_multi_byte_mutation() -> TestResult {
        use crate::types::LinkedVolumeLevel;

        let mut image = MemoryImage::from_raw(vec![0u8; programming::TOTAL_SIZE])?;
        let volume = LinkedVolumeLevel::fixed(5)?;
        let error = image
            .modify_setting(|writer| {
                writer.set_key_beep(true)?;
                writer.set_beep_volume(volume)
            })
            .err()
            .ok_or("two-byte mutation should be rejected")?;

        assert!(matches!(
            error,
            MemoryError::MultipleSettingBytesChanged {
                first: 0x1071,
                second: 0x1072
            }
        ));
        assert_eq!(image.as_raw().get(0x1071..=0x1072), Some([0, 0].as_slice()));
        Ok(())
    }

    #[test]
    fn write_region_out_of_bounds() -> TestResult {
        let mut image = MemoryImage::from_raw(vec![0u8; programming::TOTAL_SIZE])?;
        assert!(
            image
                .write_region(programming::TOTAL_SIZE - 10, &[0u8; 20])
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn read_region_returns_none_when_end_overflows_usize() -> TestResult {
        let image = MemoryImage::from_raw(vec![0u8; programming::TOTAL_SIZE])?;

        assert_eq!(image.read_region(usize::MAX, 1), None);
        assert_eq!(image.read_region(1, usize::MAX), None);
        Ok(())
    }

    #[test]
    fn write_region_reports_end_overflow_before_slicing() -> TestResult {
        let mut image = MemoryImage::from_raw(vec![0u8; programming::TOTAL_SIZE])?;
        let error = image
            .write_region(usize::MAX, &[0xA5])
            .err()
            .ok_or("overflowing write should fail")?;

        assert_eq!(
            error,
            MemoryError::RegionEndOverflow {
                offset: usize::MAX,
                length: 1,
            }
        );
        Ok(())
    }

    #[test]
    fn error_channel_out_of_range_display() {
        let err = MemoryError::ChannelOutOfRange {
            channel: 2000,
            max: 1199,
        };
        let msg = err.to_string();
        assert!(msg.contains("2000"));
        assert!(msg.contains("1199"));
    }

    #[test]
    fn error_parse_error_display() {
        let err = MemoryError::ParseError {
            region: "channel 42 data".into(),
            detail: "bad mode byte".into(),
        };
        let msg = err.to_string();
        assert!(msg.contains("channel 42 data"));
        assert!(msg.contains("bad mode byte"));
    }
}
