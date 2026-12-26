//! The 1,000 channels in a copy of the memory, and the names of the 30 groups.
//!
//! [`MemoryImage::channels`](super::MemoryImage::channels) reads them,
//! [`MemoryImage::channels_mut`](super::MemoryImage::channels_mut) changes them
//! in the copy. [`channel_plan`](super::channel_plan) changes them in a
//! connected radio.
//!
//! # Layout
//!
//! | Address | Records |
//! |---|---|
//! | `0x02000` | 1,200 flags of 4 bytes, see [`StoredChannelFlag`] |
//! | `0x04000` | 1,152 channels of 40 bytes, see [`StoredChannel`]; a page of 256 bytes holds six and 16 unused bytes |
//! | `0x10000` | 1,200 names of 16 bytes |
//!
//! The records 0 to 999 are the channels of that number. The names 1,152 to
//! 1,181 are the groups 0 to 29.

use crate::error::ValidationError;
use crate::protocol::programming::{
    self, CHANNEL_DATA_RECORD_COUNT, CHANNEL_RECORD_SIZE, CHANNELS_PER_MEMGROUP, FLAG_RECORD_SIZE,
    MEMGROUP_COUNT, NAME_ENTRY_SIZE, PAGE_SIZE,
};
use crate::types::{
    ChannelDisplayName, ChannelMode, Frequency, MemoryChannelBand, MemoryGroup, RegularChannel,
    StoredChannel, StoredChannelData, StoredChannelFlag,
};

use super::MemoryError;

/// Address of the flags.
const FLAGS_OFFSET: usize = 0x2000;

/// Address of the channels.
const DATA_OFFSET: usize = 0x4000;

/// Address of the names.
const NAMES_OFFSET: usize = 0x10000;

/// A channel of the memory: its number, name, settings and flag.
///
/// [`ChannelAccess`] reads one.
/// [`ChannelDraft`](super::channel_plan::ChannelDraft) is the easy way to make
/// or change one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelEntry {
    number: RegularChannel,
    name: ChannelDisplayName,
    data: StoredChannelData,
    flag: StoredChannelFlag,
}

impl ChannelEntry {
    /// An empty channel.
    #[must_use]
    pub fn empty(number: RegularChannel) -> Self {
        Self {
            number,
            name: ChannelDisplayName::default(),
            data: StoredChannelData::new_unprogrammed([0xFF; StoredChannel::BYTE_SIZE]),
            flag: StoredChannelFlag::empty_for_regular_channel(number),
        }
    }

    /// A channel in use. `band` is the frequency range of the receive frequency;
    /// scans skip a channel with `scan_lockout`.
    ///
    /// # Errors
    ///
    /// [`ValidationError`] if the receive frequency is 0 or [`u32::MAX`], which
    /// stand for an empty channel.
    pub fn new_programmed(
        number: RegularChannel,
        name: ChannelDisplayName,
        stored_channel: StoredChannel,
        band: MemoryChannelBand,
        group: MemoryGroup,
        scan_lockout: bool,
    ) -> Result<Self, ValidationError> {
        let entry = Self {
            number,
            name,
            data: StoredChannelData::new_programmed(stored_channel)?,
            flag: StoredChannelFlag::programmed(band, group, scan_lockout),
        };
        entry.validate()?;
        Ok(entry)
    }

    fn from_stored_parts(
        number: RegularChannel,
        name: ChannelDisplayName,
        data: StoredChannelData,
        flag: StoredChannelFlag,
    ) -> Result<Self, ValidationError> {
        let entry = Self {
            number,
            name,
            data,
            flag,
        };
        entry.validate()?;
        Ok(entry)
    }

    /// Its number.
    #[must_use]
    pub const fn number(&self) -> RegularChannel {
        self.number
    }

    /// The same channel under another number.
    pub(super) const fn at(mut self, number: RegularChannel) -> Self {
        self.number = number;
        self
    }

    /// What two duplicates have in common.
    pub(super) fn duplicate_key(&self) -> Option<(Frequency, ChannelMode)> {
        self.programmed()
            .map(|record| (record.receive_frequency, record.mode))
    }

    /// Its name, which may be empty.
    #[must_use]
    pub const fn name(&self) -> &ChannelDisplayName {
        &self.name
    }

    /// The same channel under another name.
    #[must_use]
    pub fn with_name(mut self, name: ChannelDisplayName) -> Self {
        self.name = name;
        self
    }

    /// The channel with the unknown bits of the flag `original`.
    pub(super) const fn with_flag_bits(mut self, original: StoredChannelFlag) -> Self {
        self.flag = self.flag.preserving_opaque_bits(original);
        self
    }

    /// The channel with the unknown bits of `original`.
    pub(super) fn preserving_opaque_bits(&self, original: &Self) -> Result<Self, MemoryError> {
        let (Some(mut channel), Some(before)) = (self.programmed().cloned(), original.programmed())
        else {
            return Err(MemoryError::InvalidChannelEntry {
                channel: self.number,
                detail: "editing requires two programmed entries".into(),
            });
        };
        channel.preserve_opaque_bits(before);
        let data = StoredChannelData::new_programmed(channel).map_err(|error| {
            MemoryError::InvalidChannelEntry {
                channel: self.number,
                detail: error.to_string(),
            }
        })?;
        Ok(Self {
            number: self.number,
            name: self.name.clone(),
            data,
            flag: self.flag.preserving_opaque_bits(original.flag),
        })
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

    /// Its flag: frequency range, group and scan lockout.
    #[must_use]
    pub const fn flag(&self) -> StoredChannelFlag {
        self.flag
    }

    /// Whether it is in use.
    #[must_use]
    pub const fn is_programmed(&self) -> bool {
        self.flag.is_programmed()
    }

    /// Its number, name, settings and flag.
    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        RegularChannel,
        ChannelDisplayName,
        StoredChannelData,
        StoredChannelFlag,
    ) {
        (self.number, self.name, self.data, self.flag)
    }

    /// Checks the receive frequency as [`new_programmed`](Self::new_programmed)
    /// does.
    ///
    /// # Errors
    ///
    /// [`ValidationError`] if it is 0 or [`u32::MAX`] in a channel in use.
    pub fn validate(&self) -> Result<(), ValidationError> {
        if let Some(channel) = self.programmed() {
            channel.validate_programmed()?;
        }
        Ok(())
    }
}

/// Reads the channels and the names of the groups in a
/// [`MemoryImage`](super::MemoryImage).
///
/// This looks up channel 42 in a backup and renames it there:
///
/// ```rust,no_run
/// use kenwood_thd75::{ChannelDisplayName, MemoryImage, RegularChannel};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut backup = MemoryImage::open("radio.d75")?;
/// let channel = backup.channels().get(RegularChannel::new(42)?)?;
/// if let Some(settings) = channel.programmed() {
///     println!("{} {}", channel.name(), settings.receive_frequency);
///     let renamed = channel.with_name(ChannelDisplayName::new("LOCAL")?);
///     backup.channels_mut().set(&renamed)?;
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct ChannelAccess<'a> {
    image: &'a [u8],
}

impl<'a> ChannelAccess<'a> {
    /// Reads from the bytes of an image.
    pub(crate) const fn new(image: &'a [u8]) -> Self {
        Self { image }
    }

    /// Number of channels in use, 0 to 1,000.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if a flag is malformed.
    pub fn count(&self) -> Result<usize, MemoryError> {
        let mut count = 0;
        for channel in RegularChannel::all() {
            count += usize::from(self.is_used(channel)?);
        }
        Ok(count)
    }

    /// Whether a channel is in use.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if its flag is malformed.
    pub fn is_used(&self, number: RegularChannel) -> Result<bool, MemoryError> {
        Ok(!self.flag(number)?.is_empty())
    }

    /// A channel, which may be empty.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if one of its records is malformed.
    pub fn get(&self, number: RegularChannel) -> Result<ChannelEntry, MemoryError> {
        let flag = self.flag(number)?;
        let data = self.stored_data_with_flag(number, flag)?;
        let name = self.name(number)?;

        ChannelEntry::from_stored_parts(number, name, data, flag).map_err(|error| {
            MemoryError::ParseError {
                region: format!("channel {number}"),
                detail: error.to_string(),
            }
        })
    }

    /// The channels in use, by number.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if a record of any channel is malformed.
    pub fn all(&self) -> Result<Vec<ChannelEntry>, MemoryError> {
        let mut entries = Vec::new();
        for channel in RegularChannel::all() {
            let entry = self.get(channel)?;
            if entry.is_programmed() {
                entries.push(entry);
            }
        }
        Ok(entries)
    }

    /// All 1,000 channels, also the empty ones, by number.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if a record of any channel is malformed.
    pub fn all_slots(&self) -> Result<Vec<ChannelEntry>, MemoryError> {
        let mut entries = Vec::with_capacity(RegularChannel::COUNT);
        for channel in RegularChannel::all() {
            entries.push(self.get(channel)?);
        }
        Ok(entries)
    }

    /// The name of a channel, which may be empty.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if it is malformed.
    pub fn name(&self, number: RegularChannel) -> Result<ChannelDisplayName, MemoryError> {
        let number_usize = usize::from(number);
        let offset = NAMES_OFFSET + number_usize * NAME_ENTRY_SIZE;
        let bytes = self
            .image
            .get(offset..offset + NAME_ENTRY_SIZE)
            .ok_or_else(|| MemoryError::ParseError {
                region: format!("channel {number} name"),
                detail: "name entry is outside the memory image".to_owned(),
            })?;
        let wire: [u8; NAME_ENTRY_SIZE] =
            bytes.try_into().map_err(|_| MemoryError::ParseError {
                region: format!("channel {number} name"),
                detail: format!("expected {NAME_ENTRY_SIZE} bytes, got {}", bytes.len()),
            })?;
        programming::decode_channel_display_name(wire).map_err(|error| MemoryError::ParseError {
            region: format!("channel {number} name"),
            detail: error.to_string(),
        })
    }

    /// The flag of a channel: frequency range, group and scan lockout.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if a channel in use has an unknown frequency
    /// range or a group above 29.
    pub fn flag(&self, number: RegularChannel) -> Result<StoredChannelFlag, MemoryError> {
        let number_usize = usize::from(number);
        let offset = FLAGS_OFFSET + number_usize * FLAG_RECORD_SIZE;
        let slice = self
            .image
            .get(offset..offset + FLAG_RECORD_SIZE)
            .ok_or_else(|| MemoryError::ParseError {
                region: format!("channel {number} flag"),
                detail: "flag record is outside the memory image".to_owned(),
            })?;
        programming::parse_channel_flag(slice).map_err(|error| MemoryError::ParseError {
            region: format!("channel {number} flag"),
            detail: error.to_string(),
        })
    }

    /// The settings of a channel, or the 40 bytes of an empty one.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if the flag or the settings are malformed.
    pub fn stored_data(&self, number: RegularChannel) -> Result<StoredChannelData, MemoryError> {
        let flag = self.flag(number)?;
        self.stored_data_with_flag(number, flag)
    }

    fn stored_data_with_flag(
        &self,
        number: RegularChannel,
        flag: StoredChannelFlag,
    ) -> Result<StoredChannelData, MemoryError> {
        let number_usize = usize::from(number);

        let memgroup = number_usize / CHANNELS_PER_MEMGROUP;
        let slot = number_usize % CHANNELS_PER_MEMGROUP;

        debug_assert!(
            memgroup < MEMGROUP_COUNT,
            "validated regular channel must map inside the channel memory groups"
        );

        let offset = DATA_OFFSET + memgroup * PAGE_SIZE + slot * CHANNEL_RECORD_SIZE;
        let slice = self
            .image
            .get(offset..offset + CHANNEL_RECORD_SIZE)
            .ok_or_else(|| MemoryError::ParseError {
                region: format!("channel {number} data"),
                detail: "channel record is outside the memory image".to_owned(),
            })?;
        StoredChannelData::from_bytes(slice, flag).map_err(|error| MemoryError::ParseError {
            region: format!("channel {number} data"),
            detail: error.to_string(),
        })
    }

    /// The names of all 1,000 channels, by number. An empty channel has an empty
    /// name.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if one of them is malformed.
    pub fn names(&self) -> Result<Vec<ChannelDisplayName>, MemoryError> {
        let mut names = Vec::with_capacity(RegularChannel::COUNT);
        for channel in RegularChannel::all() {
            names.push(self.name(channel)?);
        }
        Ok(names)
    }

    /// The name of a group, which may be empty.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if it is malformed.
    pub fn group_name(&self, group: MemoryGroup) -> Result<ChannelDisplayName, MemoryError> {
        let name_index = 1152 + usize::from(group);
        let offset = NAMES_OFFSET + name_index * NAME_ENTRY_SIZE;
        let bytes = self
            .image
            .get(offset..offset + NAME_ENTRY_SIZE)
            .ok_or_else(|| MemoryError::ParseError {
                region: format!("group {group} name"),
                detail: "group-name entry is outside the memory image".to_owned(),
            })?;
        let wire: [u8; NAME_ENTRY_SIZE] =
            bytes.try_into().map_err(|_| MemoryError::ParseError {
                region: format!("group {group} name"),
                detail: format!("expected {NAME_ENTRY_SIZE} bytes, got {}", bytes.len()),
            })?;
        programming::decode_channel_display_name(wire).map_err(|error| MemoryError::ParseError {
            region: format!("group {group} name"),
            detail: error.to_string(),
        })
    }

    /// The names of all 30 groups, by number.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ParseError`] if one of them is malformed.
    pub fn group_names(&self) -> Result<Vec<ChannelDisplayName>, MemoryError> {
        let mut names = Vec::with_capacity(MemoryGroup::COUNT);
        for group in MemoryGroup::all() {
            names.push(self.group_name(group)?);
        }
        Ok(names)
    }
}

/// Changes the channels and the names of the groups in a
/// [`MemoryImage`](super::MemoryImage).
#[derive(Debug)]
pub struct ChannelWriter<'a> {
    image: &'a mut [u8],
}

impl<'a> ChannelWriter<'a> {
    /// Changes the bytes of an image.
    pub(crate) const fn new(image: &'a mut [u8]) -> Self {
        Self { image }
    }

    /// Writes a channel under its number: flag, settings and name.
    ///
    /// # Errors
    ///
    /// [`MemoryError::InvalidChannelEntry`] if the entry is invalid and
    /// [`MemoryError::ChannelOutOfRange`] if the image is too short; neither can
    /// occur with a [`MemoryImage`](super::MemoryImage) and a [`ChannelEntry`] from
    /// this module. The image stays as it was.
    pub fn set(&mut self, entry: &ChannelEntry) -> Result<(), MemoryError> {
        entry
            .validate()
            .map_err(|error| MemoryError::InvalidChannelEntry {
                channel: entry.number(),
                detail: error.to_string(),
            })?;

        let number = usize::from(entry.number());
        if number >= CHANNEL_DATA_RECORD_COUNT {
            return Err(MemoryError::ChannelOutOfRange {
                channel: entry.number().as_raw(),
                max: RegularChannel::MAX,
            });
        }

        let out_of_range = || MemoryError::ChannelOutOfRange {
            channel: entry.number().as_raw(),
            max: RegularChannel::MAX,
        };

        let flag_offset = FLAGS_OFFSET + number * FLAG_RECORD_SIZE;
        let flag_end = flag_offset + FLAG_RECORD_SIZE;

        let memgroup = number / CHANNELS_PER_MEMGROUP;
        let slot = number % CHANNELS_PER_MEMGROUP;
        let data_offset = DATA_OFFSET + memgroup * PAGE_SIZE + slot * CHANNEL_RECORD_SIZE;
        let data_end = data_offset + CHANNEL_RECORD_SIZE;

        let name_offset = NAMES_OFFSET + number * NAME_ENTRY_SIZE;
        let name_end = name_offset + NAME_ENTRY_SIZE;

        // Look up all three records first, so that an error changes nothing.
        let Some((flags_region, data_and_names)) = self.image.split_at_mut_checked(DATA_OFFSET)
        else {
            return Err(out_of_range());
        };
        let Some((data_region, names_region)) =
            data_and_names.split_at_mut_checked(NAMES_OFFSET - DATA_OFFSET)
        else {
            return Err(out_of_range());
        };

        let Some(flag_bytes) = flags_region.get_mut(flag_offset..flag_end) else {
            return Err(out_of_range());
        };
        let data_relative = data_offset - DATA_OFFSET;
        let Some(data_bytes) = data_region.get_mut(data_relative..data_end - DATA_OFFSET) else {
            return Err(out_of_range());
        };
        let name_relative = name_offset - NAMES_OFFSET;
        let Some(name_bytes) = names_region.get_mut(name_relative..name_end - NAMES_OFFSET) else {
            return Err(out_of_range());
        };

        let next_flag = entry.flag().to_wire_bytes();
        let next_data = entry.data().to_bytes();
        let next_name = entry.name().to_wire_bytes();

        flag_bytes.copy_from_slice(&next_flag);
        data_bytes.copy_from_slice(&next_data);
        name_bytes.copy_from_slice(&next_name);

        Ok(())
    }

    /// Names a group. An empty name removes the name.
    ///
    /// # Errors
    ///
    /// [`MemoryError::ChannelOutOfRange`] if the image is too short, which a
    /// [`MemoryImage`](super::MemoryImage) is not.
    pub fn set_group_name(
        &mut self,
        group: MemoryGroup,
        name: &ChannelDisplayName,
    ) -> Result<(), MemoryError> {
        let name_index = 1152 + usize::from(group);
        let offset = NAMES_OFFSET + name_index * NAME_ENTRY_SIZE;
        let dst = self
            .image
            .get_mut(offset..offset + NAME_ENTRY_SIZE)
            .ok_or_else(|| MemoryError::ChannelOutOfRange {
                channel: u16::from(group.as_raw()),
                max: u16::from(MemoryGroup::MAX),
            })?;

        dst.copy_from_slice(&name.to_wire_bytes());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::programming::TOTAL_SIZE;
    use crate::types::{Frequency, MemoryChannelBand};

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    type BoxErr = Box<dyn std::error::Error>;

    fn synthetic_stored_channel(receive_frequency: Frequency) -> StoredChannel {
        let mut wire = [0_u8; StoredChannel::BYTE_SIZE];
        wire[..4].copy_from_slice(&receive_frequency.to_le_bytes());
        StoredChannel::from_bytes(&wire).unwrap_or_else(|error| {
            unreachable!("fixed all-zero synthetic channel record must decode: {error}")
        })
    }

    /// Sets the byte at `offset`.
    fn set_byte(image: &mut [u8], offset: usize, value: u8) -> Result<(), BoxErr> {
        let img_len = image.len();
        *image
            .get_mut(offset)
            .ok_or_else(|| format!("set_byte: offset {offset} out of range (len={img_len})"))? =
            value;
        Ok(())
    }

    /// Copies `data` to `offset`.
    fn write_slice(image: &mut [u8], offset: usize, data: &[u8]) -> Result<(), BoxErr> {
        let end = offset + data.len();
        let img_len = image.len();
        image
            .get_mut(offset..end)
            .ok_or_else(|| {
                format!("write_slice: range {offset}..{end} out of bounds (len={img_len})")
            })?
            .copy_from_slice(data);
        Ok(())
    }

    /// Fills `len` bytes from `offset` with `value`.
    fn fill_range(image: &mut [u8], offset: usize, len: usize, value: u8) -> Result<(), BoxErr> {
        let end = offset + len;
        let img_len = image.len();
        image
            .get_mut(offset..end)
            .ok_or_else(|| {
                format!("fill_range: range {offset}..{end} out of bounds (len={img_len})")
            })?
            .fill(value);
        Ok(())
    }

    /// An image with the channels 0 (VHF) and 5 (UHF).
    fn make_test_image() -> Result<Vec<u8>, BoxErr> {
        let mut image = vec![0xFF_u8; TOTAL_SIZE];

        // The radio stores an empty name as zero bytes.
        fill_range(
            &mut image,
            NAMES_OFFSET,
            programming::TOTAL_CHANNEL_ENTRIES * NAME_ENTRY_SIZE,
            0x00,
        )?;

        // Flag of channel 0.
        set_byte(&mut image, 0x2000, 0x00)?; // VHF
        set_byte(&mut image, 0x2001, 0x00)?; // no lockout
        set_byte(&mut image, 0x2002, 0x00)?; // group 0
        set_byte(&mut image, 0x2003, 0xFF)?;

        // Settings of channel 0.
        let freq: u32 = 146_520_000;
        write_slice(&mut image, 0x4000, &freq.to_le_bytes())?;
        // No repeater offset
        write_slice(&mut image, 0x4004, &[0, 0, 0, 0])?;
        // Receive and transmit step 5 kHz
        set_byte(&mut image, 0x4008, 0x00)?;
        // FM, no fine tuning
        set_byte(&mut image, 0x4009, 0x00)?;
        // No tone, no reverse, no split, simplex
        set_byte(&mut image, 0x400A, 0x00)?;
        // Tone, CTCSS tone, DCS code
        set_byte(&mut image, 0x400B, 0x00)?;
        set_byte(&mut image, 0x400C, 0x00)?;
        set_byte(&mut image, 0x400D, 0x00)?;
        // Cross tone and digital squelch
        set_byte(&mut image, 0x400E, 0x00)?;
        // URCALL, RPT1, RPT2
        fill_range(&mut image, 0x400F, 24, 0x00)?;
        // Code of the digital squelch
        set_byte(&mut image, 0x4027, 0x00)?;

        // Name of channel 0.
        write_slice(&mut image, 0x10000, b"2M CALL\0\0\0\0\0\0\0\0\0")?;

        // Flag of channel 5, the last one of the first page.
        set_byte(&mut image, 0x2000 + 5 * 4, 0x02)?; // UHF
        set_byte(&mut image, 0x2000 + 5 * 4 + 1, 0x01)?; // lockout
        set_byte(&mut image, 0x2000 + 5 * 4 + 2, 0x03)?; // group 3
        set_byte(&mut image, 0x2000 + 5 * 4 + 3, 0xFF)?;

        // Settings of channel 5.
        let ch5_freq: u32 = 446_000_000;
        write_slice(&mut image, 0x40C8, &ch5_freq.to_le_bytes())?;
        write_slice(&mut image, 0x40CC, &[0, 0, 0, 0])?;
        set_byte(&mut image, 0x40D0, 0x00)?;
        set_byte(&mut image, 0x40D1, 0x00)?;
        set_byte(&mut image, 0x40D2, 0x00)?;
        set_byte(&mut image, 0x40D3, 0x00)?;
        set_byte(&mut image, 0x40D4, 0x00)?;
        set_byte(&mut image, 0x40D5, 0x00)?;
        set_byte(&mut image, 0x40D6, 0x00)?;
        fill_range(&mut image, 0x40D7, 24, 0x00)?;
        set_byte(&mut image, 0x40EF, 0x00)?;

        // Name of channel 5.
        write_slice(&mut image, 0x10000 + 5 * 16, b"UHF CHAN\0\0\0\0\0\0\0\0")?;

        Ok(image)
    }

    #[test]
    fn from_raw_valid_size() {
        let image = vec![0u8; TOTAL_SIZE];
        assert!(super::super::MemoryImage::from_raw(image).is_ok());
    }

    #[test]
    fn from_raw_invalid_size() -> TestResult {
        let image = vec![0u8; 1000];
        let err = super::super::MemoryImage::from_raw(image)
            .err()
            .ok_or("expected InvalidSize error but got Ok")?;
        assert!(
            matches!(err, MemoryError::InvalidSize { .. }),
            "expected InvalidSize, got {err:?}"
        );
        Ok(())
    }

    #[test]
    fn channel_is_used() -> TestResult {
        let image = make_test_image()?;
        let mi = super::super::MemoryImage::from_raw(image)?;
        let ch = mi.channels();
        assert!(ch.is_used(RegularChannel::new(0)?)?);
        assert!(!ch.is_used(RegularChannel::new(1)?)?);
        assert!(ch.is_used(RegularChannel::new(5)?)?);
        Ok(())
    }

    #[test]
    fn channel_count() -> TestResult {
        let image = make_test_image()?;
        let mi = super::super::MemoryImage::from_raw(image)?;
        let ch = mi.channels();
        assert_eq!(ch.count()?, 2); // channels 0 and 5
        Ok(())
    }

    #[test]
    fn channel_get_name() -> TestResult {
        let image = make_test_image()?;
        let mi = super::super::MemoryImage::from_raw(image)?;
        let ch = mi.channels();
        assert_eq!(ch.name(RegularChannel::new(0)?)?.as_str(), "2M CALL");
        assert_eq!(ch.name(RegularChannel::new(5)?)?.as_str(), "UHF CHAN");
        assert!(ch.name(RegularChannel::new(1)?)?.is_empty());
        Ok(())
    }

    #[test]
    fn channel_get_entry() -> TestResult {
        let image = make_test_image()?;
        let mi = super::super::MemoryImage::from_raw(image)?;
        let ch = mi.channels();

        let entry0 = ch.get(RegularChannel::new(0)?)?;
        assert!(entry0.is_programmed());
        assert_eq!(entry0.flag().scan_lockout(), Some(false));
        assert_eq!(entry0.name().as_str(), "2M CALL");
        assert_eq!(
            entry0
                .programmed()
                .ok_or("channel 0 should be programmed")?
                .receive_frequency
                .as_hz(),
            146_520_000,
        );

        let entry5 = ch.get(RegularChannel::new(5)?)?;
        assert!(entry5.is_programmed());
        assert_eq!(entry5.flag().scan_lockout(), Some(true));
        assert_eq!(entry5.name().as_str(), "UHF CHAN");
        assert_eq!(
            entry5
                .programmed()
                .ok_or("channel 5 should be programmed")?
                .receive_frequency
                .as_hz(),
            446_000_000,
        );
        Ok(())
    }

    #[test]
    fn channel_all_returns_only_used() -> TestResult {
        let image = make_test_image()?;
        let mi = super::super::MemoryImage::from_raw(image)?;
        let ch = mi.channels();
        let all = ch.all()?;
        assert_eq!(all.len(), 2);
        assert_eq!(
            all.first().ok_or("all[0] missing")?.number(),
            RegularChannel::new(0)?
        );
        assert_eq!(
            all.get(1).ok_or("all[1] missing")?.number(),
            RegularChannel::new(5)?
        );
        Ok(())
    }

    #[test]
    fn channel_flag() -> TestResult {
        let image = make_test_image()?;
        let mi = super::super::MemoryImage::from_raw(image)?;
        let ch = mi.channels();

        let ch0_flag = ch.flag(RegularChannel::new(0)?)?;
        assert_eq!(ch0_flag.band(), Some(MemoryChannelBand::Vhf));
        assert_eq!(ch0_flag.scan_lockout(), Some(false));
        assert_eq!(ch0_flag.group(), Some(MemoryGroup::new(0)?));
        assert_eq!(ch0_flag.to_wire_bytes(), [0x00, 0x00, 0x00, 0xFF]);

        let ch5_flag = ch.flag(RegularChannel::new(5)?)?;
        assert_eq!(ch5_flag.band(), Some(MemoryChannelBand::Uhf));
        assert_eq!(ch5_flag.scan_lockout(), Some(true));
        assert_eq!(ch5_flag.group(), Some(MemoryGroup::new(3)?));
        assert_eq!(ch5_flag.to_wire_bytes(), [0x02, 0x01, 0x03, 0xFF]);
        Ok(())
    }

    #[test]
    fn channel_group_names() -> TestResult {
        let mut image = make_test_image()?;
        // Group 0 is name 1,152.
        write_slice(&mut image, 0x10000 + 1152 * 16, b"Ham Radio\0\0\0\0\0\0\0")?;

        let mi = super::super::MemoryImage::from_raw(image)?;
        let ch = mi.channels();
        assert_eq!(ch.group_name(MemoryGroup::new(0)?)?.as_str(), "Ham Radio");
        assert!(ch.group_name(MemoryGroup::new(1)?)?.is_empty());
        Ok(())
    }

    #[test]
    fn channel_writer_set() -> TestResult {
        let image = make_test_image()?;
        let mut mi = super::super::MemoryImage::from_raw(image)?;

        let entry = ChannelEntry::new_programmed(
            RegularChannel::new(10)?,
            ChannelDisplayName::new("TEST CH")?,
            synthetic_stored_channel(Frequency::new(145_000_000)),
            MemoryChannelBand::Vhf,
            MemoryGroup::new(0)?,
            false,
        )?;

        {
            let mut writer = ChannelWriter::new(mi.as_raw_mut());
            writer.set(&entry)?;
        }

        let ch = mi.channels();
        let channel = RegularChannel::new(10)?;
        assert!(ch.is_used(channel)?);
        let read_back = ch.get(channel)?;
        assert!(read_back.is_programmed());
        assert_eq!(read_back.name().as_str(), "TEST CH");
        assert_eq!(
            read_back
                .programmed()
                .ok_or("written channel should be programmed")?
                .receive_frequency
                .as_hz(),
            145_000_000,
        );
        Ok(())
    }

    #[test]
    fn channel_writer_group_name() -> TestResult {
        let image = make_test_image()?;
        let mut mi = super::super::MemoryImage::from_raw(image)?;

        {
            let mut writer = ChannelWriter::new(mi.as_raw_mut());
            writer.set_group_name(MemoryGroup::new(0)?, &ChannelDisplayName::new("My Group")?)?;
        }

        let ch = mi.channels();
        assert_eq!(ch.group_name(MemoryGroup::new(0)?)?.as_str(), "My Group");
        Ok(())
    }

    #[test]
    fn channel_writer_accepts_last_regular_channel() -> TestResult {
        let image = make_test_image()?;
        let mut mi = super::super::MemoryImage::from_raw(image)?;

        let entry = ChannelEntry::new_programmed(
            RegularChannel::new(RegularChannel::MAX)?,
            ChannelDisplayName::new("LAST DATA SLOT")?,
            synthetic_stored_channel(Frequency::new(433_920_000)),
            MemoryChannelBand::Uhf,
            MemoryGroup::new(0)?,
            true,
        )?;

        {
            let mut writer = ChannelWriter::new(mi.as_raw_mut());
            writer.set(&entry)?;
        }

        let read_back = mi
            .channels()
            .get(RegularChannel::new(RegularChannel::MAX)?)?;
        assert!(read_back.is_programmed());
        assert_eq!(read_back.flag().scan_lockout(), Some(true));
        assert_eq!(read_back.name().as_str(), "LAST DATA SLOT");
        assert_eq!(
            read_back
                .programmed()
                .ok_or("last regular channel should be programmed")?
                .receive_frequency
                .as_hz(),
            433_920_000,
        );
        Ok(())
    }

    #[test]
    fn channel_writer_short_image_error_is_transactional() -> TestResult {
        // The image ends before the names.
        let mut image = vec![0x7C; NAMES_OFFSET];
        let before = image.clone();
        let entry = ChannelEntry::new_programmed(
            RegularChannel::new(10)?,
            ChannelDisplayName::new("NO DESTINATION")?,
            synthetic_stored_channel(Frequency::new(145_000_000)),
            MemoryChannelBand::Vhf,
            MemoryGroup::new(0)?,
            true,
        )?;

        let err = {
            let mut writer = ChannelWriter::new(&mut image);
            writer
                .set(&entry)
                .err()
                .ok_or("expected short image channel write to fail")?
        };
        assert_eq!(
            err,
            MemoryError::ChannelOutOfRange {
                channel: 10,
                max: RegularChannel::MAX,
            }
        );
        assert_eq!(image, before, "failed channel write mutated short image");
        Ok(())
    }
}
