//! The channels behind the 1,000 regular ones.

use std::collections::BTreeSet;
use std::fmt;

use checked_newtype::checked_integer_traits;

use super::{ChannelAccess, flag_address, name_address, record_address};
use crate::error::ValidationError;
use crate::memory::MemoryError;
use crate::protocol::programming::{McpPage, PAGE_SIZE};
use crate::types::{ChannelDisplayName, StoredChannel, StoredChannelData, StoredChannelFlag};

/// The band of a call channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CallBand {
    /// 144 MHz.
    Vhf,
    /// 220 MHz.
    Band220,
    /// 430 MHz.
    Uhf,
}

impl CallBand {
    const fn position(self) -> u16 {
        match self {
            Self::Vhf => 0,
            Self::Band220 => 1,
            Self::Uhf => 2,
        }
    }
}

/// Whether a call channel is the one for FM or for DV.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CallMode {
    /// FM.
    Fm,
    /// DV, for D-STAR.
    Dv,
}

impl CallMode {
    const fn position(self) -> u16 {
        match self {
            Self::Fm => 0,
            Self::Dv => 1,
        }
    }
}

/// A channel that the radio keeps behind the 1,000 regular ones.
///
/// The number of its record is 1000 to 1151:
///
/// | Record | Channel |
/// |---|---|
/// | 1000 to 1099 | the limits of the 50 program scans; which limit stands in which record is unverified |
/// | 1100 | the [priority channel](Self::PRIORITY) |
/// | 1101 to 1110 | the [weather channels](Self::weather) |
/// | 1111 to 1130 | unverified; empty in a TH-D75A |
/// | 1131 to 1136 | the [call channels](Self::call) |
/// | 1137 to 1151 | unverified; empty in a TH-D75A |
///
/// [`ChannelAccess::special`] reads one of them,
/// [`Radio::read_special_channels`](crate::Radio::read_special_channels) those
/// of a connected radio that are in use. A program cannot change them with this
/// crate.
///
/// ```
/// use kenwood_thd75::memory::{CallBand, CallMode, SpecialChannel};
///
/// let channel = SpecialChannel::call(CallBand::Uhf, CallMode::Fm);
/// assert_eq!(channel, SpecialChannel::new(1135)?);
/// assert_eq!(channel.to_string(), "call channel UHF FM");
/// # Ok::<(), kenwood_thd75::error::ValidationError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SpecialChannel(u16);

/// Record of the first weather channel.
const FIRST_WEATHER: u16 = 1101;

/// Record of the first call channel.
const FIRST_CALL: u16 = 1131;

/// How many places the name of a call channel stands behind its record.
const CALL_NAME_DISTANCE: u16 = 5;

impl SpecialChannel {
    /// The first record.
    pub const MIN: u16 = 1000;

    /// The last record.
    pub const MAX: u16 = 1151;

    /// The channel that the priority scan listens to.
    pub const PRIORITY: Self = Self(1100);

    /// The channel in a record.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IntegerOutOfRange`] unless `record` is 1000 to 1151.
    pub const fn new(record: u16) -> Result<Self, ValidationError> {
        if record < Self::MIN || record > Self::MAX {
            return Err(ValidationError::IntegerOutOfRange {
                name: "record of a special channel",
                value: record as i64,
                detail: "must be 1000-1151",
            });
        }
        Ok(Self(record))
    }

    /// A [weather channel](crate::types::weather), 1 to 10.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] for another number.
    pub const fn weather(number: u8) -> Result<Self, ValidationError> {
        if number < 1 || number > 10 {
            return Err(ValidationError::SettingOutOfRange {
                name: "weather channel",
                value: number,
                detail: "must be 1-10",
            });
        }
        Ok(Self(FIRST_WEATHER + number as u16 - 1))
    }

    /// The call channel of a band and a mode.
    #[must_use]
    pub const fn call(band: CallBand, mode: CallMode) -> Self {
        Self(FIRST_CALL + 2 * band.position() + mode.position())
    }

    /// All records, in ascending order.
    pub fn all() -> impl ExactSizeIterator<Item = Self> + DoubleEndedIterator {
        (Self::MIN..=Self::MAX).map(Self)
    }

    /// The number of the record.
    #[must_use]
    pub const fn as_raw(self) -> u16 {
        self.0
    }

    /// The place of its name in the table of names.
    ///
    /// The records behind the call channels have none: their places hold the names
    /// of the call channels, or no text.
    const fn name_index(self) -> Option<u16> {
        match self.0 {
            ..FIRST_CALL => Some(self.0),
            FIRST_CALL..=1136 => Some(self.0 + CALL_NAME_DISTANCE),
            _ => None,
        }
    }

    /// The pages of the flags, the settings and the names of all of them.
    pub(crate) fn pages() -> Vec<McpPage> {
        let used: BTreeSet<usize> = Self::all()
            .flat_map(|channel| {
                let record = usize::from(channel.0);
                [
                    Some(flag_address(record)),
                    Some(record_address(record)),
                    channel
                        .name_index()
                        .map(|index| name_address(usize::from(index))),
                ]
            })
            .flatten()
            .map(|address| address / PAGE_SIZE)
            .collect();
        McpPage::all()
            .filter(|page| used.contains(&usize::from(page.as_raw())))
            .collect()
    }
}

checked_integer_traits!(SpecialChannel, u16, as_raw, ValidationError);

impl fmt::Display for SpecialChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            1100 => formatter.pad("priority channel"),
            FIRST_WEATHER..=1110 => {
                write!(formatter, "weather channel {}", self.0 + 1 - FIRST_WEATHER)
            }
            1131 => formatter.pad("call channel VHF FM"),
            1132 => formatter.pad("call channel VHF DV"),
            1133 => formatter.pad("call channel 220 MHz FM"),
            1134 => formatter.pad("call channel 220 MHz DV"),
            1135 => formatter.pad("call channel UHF FM"),
            1136 => formatter.pad("call channel UHF DV"),
            record => write!(formatter, "channel record {record}"),
        }
    }
}

/// A special channel of the memory: its name, settings and flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecialChannelEntry {
    channel: SpecialChannel,
    name: ChannelDisplayName,
    data: StoredChannelData,
    flag: StoredChannelFlag,
}

impl SpecialChannelEntry {
    /// Which channel it is.
    #[must_use]
    pub const fn channel(&self) -> SpecialChannel {
        self.channel
    }

    /// Its name, which may be empty. The records 1137 to 1151 have none.
    #[must_use]
    pub const fn name(&self) -> &ChannelDisplayName {
        &self.name
    }

    /// Its settings, or `None` if it is empty.
    #[must_use]
    pub const fn programmed(&self) -> Option<&StoredChannel> {
        self.data.programmed()
    }

    /// Its settings, or the 40 bytes of an empty channel.
    #[must_use]
    pub const fn data(&self) -> &StoredChannelData {
        &self.data
    }

    /// Its flag: frequency range and scan lockout. It has no group.
    #[must_use]
    pub const fn flag(&self) -> StoredChannelFlag {
        self.flag
    }

    /// Whether it is in use.
    #[must_use]
    pub const fn is_programmed(&self) -> bool {
        self.flag.is_programmed()
    }
}

impl ChannelAccess<'_> {
    /// A limit of a program scan, the priority channel, a weather channel or a
    /// call channel. It may be empty.
    ///
    /// ```rust,no_run
    /// use kenwood_thd75::MemoryImage;
    /// use kenwood_thd75::memory::SpecialChannel;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let backup = MemoryImage::open("radio.d75")?;
    /// let priority = backup.channels().special(SpecialChannel::PRIORITY)?;
    /// match priority.programmed() {
    ///     Some(settings) => println!("priority: {}", settings.receive_frequency),
    ///     None => println!("no priority channel"),
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if one of its records is malformed.
    pub fn special(&self, channel: SpecialChannel) -> Result<SpecialChannelEntry, MemoryError> {
        let index = usize::from(channel.as_raw());
        let malformed = |part: &str, detail: String| MemoryError::ParseError {
            region: format!("{channel} {part}"),
            detail,
        };

        let flag = self.bytes(flag_address(index), format_args!("{channel} flag"))?;
        let flag = StoredChannelFlag::of_special_channel(flag)
            .map_err(|error| malformed("flag", error.to_string()))?;
        let data: [u8; StoredChannel::BYTE_SIZE] =
            self.bytes(record_address(index), format_args!("{channel} data"))?;
        let data = StoredChannelData::from_bytes(&data, flag)
            .map_err(|error| malformed("data", error.to_string()))?;
        let name = match channel.name_index() {
            Some(index) => self.name_at(usize::from(index), format_args!("{channel} name"))?,
            None => ChannelDisplayName::default(),
        };
        Ok(SpecialChannelEntry {
            channel,
            name,
            data,
            flag,
        })
    }

    /// The [special channels](Self::special) in use, by record.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if a record of any of them is malformed.
    pub fn all_special(&self) -> Result<Vec<SpecialChannelEntry>, MemoryError> {
        let mut entries = Vec::new();
        for channel in SpecialChannel::all() {
            let entry = self.special(channel)?;
            if entry.is_programmed() {
                entries.push(entry);
            }
        }
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::MemoryImage;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    // What the records and the names of a radio look like is tested in
    // `tests/memory_golden.rs`.

    #[test]
    fn every_record_has_a_channel_and_a_text() -> TestResult {
        assert_eq!(SpecialChannel::all().len(), 152, "1000 to 1151");
        for outside in [0, 999, 1152, u16::MAX] {
            assert!(SpecialChannel::new(outside).is_err(), "{outside}");
        }

        let mut channels = vec![SpecialChannel::PRIORITY];
        for number in 1..=10 {
            channels.push(SpecialChannel::weather(number)?);
        }
        for band in [CallBand::Vhf, CallBand::Band220, CallBand::Uhf] {
            for mode in [CallMode::Fm, CallMode::Dv] {
                channels.push(SpecialChannel::call(band, mode));
            }
        }
        for outside in [0, 11, u8::MAX] {
            assert!(SpecialChannel::weather(outside).is_err(), "{outside}");
        }

        let named: Vec<(u16, String)> = channels
            .iter()
            .map(|channel| (channel.as_raw(), channel.to_string()))
            .collect();
        let expected = [
            (1100, "priority channel"),
            (1101, "weather channel 1"),
            (1102, "weather channel 2"),
            (1103, "weather channel 3"),
            (1104, "weather channel 4"),
            (1105, "weather channel 5"),
            (1106, "weather channel 6"),
            (1107, "weather channel 7"),
            (1108, "weather channel 8"),
            (1109, "weather channel 9"),
            (1110, "weather channel 10"),
            (1131, "call channel VHF FM"),
            (1132, "call channel VHF DV"),
            (1133, "call channel 220 MHz FM"),
            (1134, "call channel 220 MHz DV"),
            (1135, "call channel UHF FM"),
            (1136, "call channel UHF DV"),
        ]
        .map(|(record, text)| (record, text.to_owned()));
        assert_eq!(named, expected);
        assert_eq!(
            SpecialChannel::new(1137)?.to_string(),
            "channel record 1137"
        );
        Ok(())
    }

    #[test]
    fn the_pages_hold_all_flags_records_and_names() {
        let pages: Vec<u16> = SpecialChannel::pages()
            .into_iter()
            .map(McpPage::as_raw)
            .collect();
        let expected: Vec<u16> = (0x2F..=0x31)
            .chain(0xE6..=0xFF)
            .chain(0x13E..=0x147)
            .collect();
        assert_eq!(pages, expected);
    }

    #[test]
    fn an_error_names_the_channel_and_the_malformed_part() -> TestResult {
        let priority = usize::from(SpecialChannel::PRIORITY.as_raw());
        for (address, bytes, text) in [
            // The frequency range 3 does not exist.
            (
                flag_address(priority),
                [0x03].as_slice(),
                "priority channel flag",
            ),
            // In use, but its record is erased.
            (flag_address(priority), &[0x00], "priority channel data"),
            // A character that no name has.
            (name_address(priority), &[0x07], "priority channel name"),
        ] {
            let mut image = MemoryImage::erased();
            for name in 0..1200 {
                image.write_region(name_address(name), &[0; 16])?;
            }
            assert_eq!(image.channels().all_special()?, [], "all are empty");

            image.write_region(address, bytes)?;
            let result = image.channels().all_special();
            let Err(MemoryError::ParseError { region, .. }) = result else {
                return Err(format!("{text}: {result:?}").into());
            };
            assert_eq!(region, text);
        }
        Ok(())
    }
}
