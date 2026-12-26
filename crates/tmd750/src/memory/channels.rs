//! The channels of the radio and the names of the memory groups (Menus 200, 201
//! and 204).
//!
//! These are the memory channels 000 to 999, the limits for Program Scan, the
//! priority channel, the APRS channel, ten weather channels and six CALL
//! channels. [`Channels`] reads and stores all of them:
//!
//! ```
//! use kenwood_tmd750::memory::{ChannelNameText, Channels, Configuration, MemoryGroup};
//! use kenwood_tmd750::types::{CatMemoryChannelRecord, MemoryChannelAddress};
//!
//! fn store_a_channel(
//!     memory: &mut Configuration,
//!     record: &CatMemoryChannelRecord,
//! ) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut channels = Channels::read(memory)?;
//!     let channel = MemoryChannelAddress::regular(40)?;
//!     channels.set(channel, record)?;
//!     channels.set_name(channel, &ChannelNameText::new("Simplex")?);
//!     channels.set_group(channel, MemoryGroup::new(3)?)?;
//!     channels.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! # Stored format
//!
//! Each channel has a slot in three tables:
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x2000` + 4 × slot | 4 | flags, a [`StoredChannelFlag`] |
//! | `0x4000` + 256 × (slot / 6) + 40 × (slot mod 6) | 40 | record, a [`StoredChannel`] |
//! | `0x10000` + 16 × slot | 16 | name, filled with NUL |
//!
//! | Slots | Channels |
//! |---|---|
//! | 0 to 999 | the memory channels 000 to 999 |
//! | 1000 to 1099 | the limits for Program Scan: `L00`, `U00`, `L01`, `U01` and so on |
//! | 1100 | the priority channel |
//! | 1101 | the APRS channel |
//! | 1102 to 1111 | the weather channels |
//! | 1112 to 1131 | unused |
//! | 1132 to 1137 | the CALL channels, in the order of [`CallChannel::ALL`] |
//!
//! The names of the CALL channels are four slots later, in 1136 to 1141. After
//! them come the names of the memory groups, in 1152 to 1181, and the name of
//! the group of the weather channels, in 1182.
//!
//! The first byte of the flags is `0xFF` for an empty channel, whose record
//! has fifteen bytes of `0xFF`, then `CQCQCQ` and two times `DIRECT`, each
//! filled with NUL to eight bytes, and a zero. The flags of a CALL channel are
//! no [`StoredChannelFlag`]: they are 1, 2 or 3 for VHF, 220 MHz and UHF, then
//! `0xFF`, 34 and `0xFF`.
//!
//! [`StoredChannelFlag`]: crate::types::StoredChannelFlag

use std::fmt;

pub use call::{CallBand, CallChannel, CallChannelEntry, CallMode};
pub use edit::{ChannelEdit, ChannelNameEdit};
pub use group::{MEMORY_GROUPS, MemoryGroup};
pub use weather::WeatherChannelEntry;

use super::{ChannelNameText, Configuration, NotRead};
use crate::error::ValidationError;
use crate::types::stored::EMPTY_CHANNEL_RECORD;
use crate::types::{
    BandCode, CHANNEL_NAME_SIZE, CHANNEL_RECORD_SIZE, CatMemoryChannelRecord, ChannelName,
    FLAG_RECORD_SIZE, Frequency, MemoryChannelAddress, OperatingMode, PhysicalChannel, Region,
    StoredChannel, StoredChannelEntry, WeatherChannel,
};

mod call;
mod edit;
mod group;
#[cfg(test)]
mod tests;
mod weather;

/// The slots with flags and a record.
const SLOTS: u16 = 1138;
/// The slots with a name.
const NAME_SLOTS: u16 = 1183;

/// The flags of a slot.
pub(crate) const fn flag_region(slot: u16) -> Region {
    let start = 0x2000 + 4 * slot as u32;
    Region::const_new(start, start + 4)
}

/// The record of a slot. A page has six, and 16 unused bytes.
pub(crate) const fn record_region(slot: u16) -> Region {
    let slot = slot as u32;
    let start = 0x4000 + 256 * (slot / 6) + 40 * (slot % 6);
    Region::const_new(start, start + 40)
}

/// The name of a slot.
pub(crate) const fn name_region(slot: u16) -> Region {
    let start = 0x1_0000 + 16 * slot as u32;
    Region::const_new(start, start + 16)
}

/// The channels of the radio and the names of the memory groups.
///
/// A channel is decoded when it is asked for, so that one with a value that
/// this crate does not know does not hide the others.
///
/// `Debug` shows how many channels are stored.
#[derive(Clone, PartialEq, Eq)]
pub struct Channels {
    flags: Vec<[u8; FLAG_RECORD_SIZE]>,
    records: Vec<[u8; CHANNEL_RECORD_SIZE]>,
    names: Vec<[u8; CHANNEL_NAME_SIZE]>,
}

impl Channels {
    /// Where the three tables are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        let table = |place: fn(u16) -> Region, slots: u16| {
            Region::const_new(place(0).start(), place(slots - 1).end())
        };
        vec![
            table(flag_region, SLOTS),
            table(record_region, SLOTS),
            table(name_region, NAME_SLOTS),
        ]
    }

    /// Read all channels.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelsError::NotRead`] when they were not all read.
    pub fn read(memory: &Configuration) -> Result<Self, ChannelsError> {
        memory.require(&Self::regions())?;
        Ok(Self {
            flags: read_table(memory, SLOTS, flag_region)?,
            records: read_table(memory, SLOTS, record_region)?,
            names: read_table(memory, NAME_SLOTS, name_region)?,
        })
    }

    /// One memory channel, limit for Program Scan, the priority channel or the
    /// APRS channel.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelsError::Channel`] for a stored value that no channel
    /// has.
    pub fn entry(
        &self,
        channel: impl Into<PhysicalChannel>,
    ) -> Result<StoredChannelEntry, ChannelsError> {
        let channel = channel.into();
        let slot = channel.index();
        let flag = *of(&self.flags, slot);
        let name = *of(&self.names, slot);
        StoredChannelEntry::from_records(channel, flag, of(&self.records, slot), name)
            .map_err(|source| ChannelsError::Channel { channel, source })
    }

    /// All of them, stored or empty, in the order of their slots.
    pub fn entries(&self) -> impl Iterator<Item = Result<StoredChannelEntry, ChannelsError>> {
        PhysicalChannel::all().map(|channel| self.entry(channel))
    }

    /// Those that are stored, and an error for each that cannot be decoded.
    pub fn programmed(&self) -> impl Iterator<Item = Result<StoredChannelEntry, ChannelsError>> {
        self.entries()
            .filter(|entry| !matches!(entry, Ok(entry) if entry.record().is_none()))
    }

    /// Store a channel. It keeps its name and its group.
    ///
    /// The record is the one that the command `ME` stores
    /// ([`Radio::write_memory_channel`](crate::Radio::write_memory_channel)).
    /// The priority channel is accepted too, which `ME` refuses.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelsError::Channel`] for a mode above 15, which the record
    /// has no room for.
    pub fn set(
        &mut self,
        address: MemoryChannelAddress,
        record: &CatMemoryChannelRecord,
    ) -> Result<(), ChannelsError> {
        let channel = PhysicalChannel::from(address);
        let stored = StoredChannel::from_cat_record(record)
            .map_err(|source| ChannelsError::Channel { channel, source })?;
        let code = BandCode::for_frequency(record.channel.receive_frequency).as_raw();
        self.put(channel, code, record.scan_lockout, stored.to_bytes());
        Ok(())
    }

    /// Empty a channel and remove its name, as the command `ME` does
    /// ([`Radio::clear_memory_channel`](crate::Radio::clear_memory_channel)).
    pub fn clear(&mut self, address: MemoryChannelAddress) {
        let channel = PhysicalChannel::from(address);
        self.put(channel, BandCode::EMPTY, false, EMPTY_CHANNEL_RECORD);
        self.clear_name(channel);
    }

    /// Give a channel its band code, its lockout and its record.
    fn put(
        &mut self,
        channel: PhysicalChannel,
        code: u8,
        lockout: bool,
        record: [u8; CHANNEL_RECORD_SIZE],
    ) {
        let slot = channel.index();
        let [stored_code, stored_lockout, _group, _other] = of_mut(&mut self.flags, slot);
        *stored_code = code;
        *stored_lockout = u8::from(lockout);
        *of_mut(&mut self.records, slot) = record;
    }

    /// Name a channel. No command does that.
    pub fn set_name(&mut self, channel: impl Into<PhysicalChannel>, name: &ChannelNameText) {
        *of_mut(&mut self.names, channel.into().index()) = name.to_field();
    }

    /// Remove the name of a channel.
    pub fn clear_name(&mut self, channel: impl Into<PhysicalChannel>) {
        *of_mut(&mut self.names, channel.into().index()) = [0; CHANNEL_NAME_SIZE];
    }

    /// Move a stored channel to another memory group.
    ///
    /// Channel 995 is in group 9 at first. The command `ME` moves a channel back
    /// to the group of its first digit whenever it stores one.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelsError::GroupFixed`] for another channel than 000 to
    /// 999, and [`ChannelsError::Empty`] for an empty one.
    pub fn set_group(
        &mut self,
        channel: impl Into<PhysicalChannel>,
        group: MemoryGroup,
    ) -> Result<(), ChannelsError> {
        let channel = channel.into();
        if channel.index() >= PhysicalChannel::FIRST_PROGRAM_SCAN {
            return Err(ChannelsError::GroupFixed { channel });
        }
        let flag = of_mut(&mut self.flags, channel.index());
        if is_empty(*flag) {
            return Err(ChannelsError::Empty { channel });
        }
        let [_code, _lockout, stored, _other] = flag;
        *stored = group.index();
        Ok(())
    }

    /// Store all channels in place of those that `memory` holds.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelsError::NotRead`] when `memory` does not hold them; it
    /// then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), ChannelsError> {
        memory.require(&Self::regions())?;
        store_table(&self.flags, memory, flag_region)?;
        store_table(&self.records, memory, record_region)?;
        store_table(&self.names, memory, name_region)?;
        Ok(())
    }

    /// The name in a slot.
    fn name(&self, slot: u16) -> ChannelName {
        ChannelName::from_bytes(*of(&self.names, slot))
    }
}

impl fmt::Debug for Channels {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let stored = self.flags.iter().filter(|flag| !is_empty(**flag));
        formatter
            .debug_struct("Channels")
            .field("stored", &stored.count())
            .finish_non_exhaustive()
    }
}

/// Whether these flags are those of an empty channel.
const fn is_empty([code, ..]: [u8; FLAG_RECORD_SIZE]) -> bool {
    code == BandCode::EMPTY
}

/// What a table has for `slot`.
fn of<T>(table: &[T], slot: u16) -> &T {
    let entry = table.get(usize::from(slot));
    entry.unwrap_or_else(|| unreachable!("a table has every slot"))
}

/// What a table has for `slot`, to change it.
fn of_mut<T>(table: &mut [T], slot: u16) -> &mut T {
    let entry = table.get_mut(usize::from(slot));
    entry.unwrap_or_else(|| unreachable!("a table has every slot"))
}

/// Read a table of `slots`, each at its `place`.
fn read_table<const N: usize>(
    memory: &Configuration,
    slots: u16,
    place: fn(u16) -> Region,
) -> Result<Vec<[u8; N]>, NotRead> {
    (0..slots).map(|slot| memory.array(place(slot))).collect()
}

/// Store a table, each slot at its `place`.
fn store_table<const N: usize>(
    table: &[[u8; N]],
    memory: &mut Configuration,
    place: fn(u16) -> Region,
) -> Result<(), NotRead> {
    for (slot, entry) in (0..).zip(table) {
        memory.bytes_mut(place(slot))?.copy_from_slice(entry);
    }
    Ok(())
}

/// Why the channels cannot be read, changed or stored.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ChannelsError {
    /// The channels were not read from the radio.
    #[error("the channels were not read: {0}")]
    NotRead(#[from] NotRead),
    /// A channel has a value that cannot be read or stored.
    #[error("channel {channel}: {source}")]
    Channel {
        /// The channel.
        channel: PhysicalChannel,
        /// What is wrong with it.
        source: ValidationError,
    },
    /// A CALL channel has a value that cannot be read.
    #[error("{channel}: {source}")]
    CallChannel {
        /// The channel.
        channel: CallChannel,
        /// What is wrong with it.
        source: ValidationError,
    },
    /// A weather channel has a value that cannot be read.
    #[error("{channel}: {source}")]
    WeatherChannel {
        /// The channel.
        channel: WeatherChannel,
        /// What is wrong with it.
        source: ValidationError,
    },
    /// The limits for Program Scan, the priority channel and the APRS channel
    /// have groups of their own.
    #[error("physical channel {} is not a regular channel; its group is fixed", channel.index())]
    GroupFixed {
        /// The channel.
        channel: PhysicalChannel,
    },
    /// An empty channel cannot be moved to another group.
    #[error("physical channel {} holds no stored record", channel.index())]
    Empty {
        /// The channel.
        channel: PhysicalChannel,
    },
    /// An empty CALL channel cannot be changed.
    #[error("{channel} has no stored record to replace")]
    CallChannelEmpty {
        /// The channel.
        channel: CallChannel,
    },
    /// The receive frequency of a CALL channel lies outside its band.
    #[error(
        "{channel}: receive frequency {} Hz is outside {}..{} Hz",
        frequency.as_hz(),
        channel.band().minimum_hz(),
        channel.band().end_hz()
    )]
    CallFrequency {
        /// The channel.
        channel: CallChannel,
        /// The receive frequency.
        frequency: Frequency,
    },
    /// A CALL channel for FM or DV has another mode.
    #[error("{channel} holds {} records, not {mode}", channel.mode().operating_mode())]
    CallMode {
        /// The channel.
        channel: CallChannel,
        /// The mode of the record.
        mode: OperatingMode,
    },
}
