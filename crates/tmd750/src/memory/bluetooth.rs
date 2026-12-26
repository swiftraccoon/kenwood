//! The devices that are paired with the radio over Bluetooth.
//!
//! The radio keeps ten of them; Menus 931 to 934 pair and connect them. A
//! standard backup does not hold the list. The file that the radio saves with
//! Menu 800 does.
//!
//! ```
//! use kenwood_tmd750::memory::{Configuration, PairedDeviceList};
//!
//! fn forget_the_first(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut devices = PairedDeviceList::read(memory)?;
//!     devices.clear(0)?;
//!     devices.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! # Stored format
//!
//! Ten slots of 36 bytes from `0x51200` on:
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 20 | name in UTF-8, filled with NUL |
//! | 20 | 6 | address, last byte first |
//! | 26 | 2 | unknown |
//! | 28 | 4 | class of the device, little-endian |
//! | 32 | 4 | unknown |
//!
//! A slot is empty when the six bytes of its address are `0xFF`; the radio
//! fills all of it with `0xFF`. The bytes `0x51368..0x51400` after the slots
//! have no known meaning and are kept.
//!
//! With firmware 1.02, the ten bytes after the address of a paired computer
//! were `00 00 30 01 0e 00 00 00 00 00`.

use std::ops::Range;

use super::{Configuration, NotRead};
use crate::protocol::mcp::regions::PAIRED_DEVICE_LIST;
use crate::types::Region;

/// The devices that the list has room for.
pub const PAIRED_DEVICE_SLOTS: usize = 10;

const SLOT_SIZE: usize = 36;
const NAME: Range<usize> = 0..20;
const ADDRESS: Range<usize> = 20..26;
const FLAGS: Range<usize> = 26..36;
const EMPTY_SLOT: [u8; SLOT_SIZE] = [0xFF; SLOT_SIZE];

/// A device that is paired with the radio.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PairedDevice {
    bytes: [u8; SLOT_SIZE],
}

impl PairedDevice {
    /// A device with this name and address, and the ten bytes that the radio
    /// stores after them.
    ///
    /// # Errors
    ///
    /// Returns [`PairedDeviceError::InvalidName`] for a name of more than 20
    /// bytes or with a NUL in it, and [`PairedDeviceError::InvalidAddress`]
    /// for the address `FF:FF:FF:FF:FF:FF`, which stands for an empty slot.
    pub fn new(name: &str, address: [u8; 6], flags: [u8; 10]) -> Result<Self, PairedDeviceError> {
        if address == [0xFF; 6] {
            return Err(PairedDeviceError::InvalidAddress);
        }
        let mut stored = address;
        stored.reverse();
        let mut device = Self {
            bytes: [0; SLOT_SIZE],
        };
        device.put(ADDRESS, &stored);
        device.put(FLAGS, &flags);
        device.set_name(name)?;
        Ok(device)
    }

    /// The device in a stored slot, or `None` for an empty one.
    fn from_slot(bytes: [u8; SLOT_SIZE]) -> Result<Option<Self>, PairedDeviceError> {
        let device = Self { bytes };
        if device.field(ADDRESS) == [0xFF; 6] {
            return Ok(None);
        }
        let name = device.field(NAME);
        if padded_utf8(name).is_none() {
            return Err(PairedDeviceError::InvalidName {
                bytes: name.to_vec(),
            });
        }
        Ok(Some(device))
    }

    /// The name that the device gave when it was paired.
    #[must_use]
    pub fn name(&self) -> &str {
        padded_utf8(self.field(NAME)).unwrap_or_default()
    }

    /// Give the device another name in the radio's list.
    ///
    /// # Errors
    ///
    /// Returns [`PairedDeviceError::InvalidName`] for a name of more than 20
    /// bytes or with a NUL in it.
    pub fn set_name(&mut self, name: &str) -> Result<(), PairedDeviceError> {
        let bytes = name.as_bytes();
        if bytes.len() > NAME.len() || bytes.contains(&0) {
            return Err(PairedDeviceError::InvalidName {
                bytes: bytes.to_vec(),
            });
        }
        let mut stored = [0; 20];
        for (stored, byte) in stored.iter_mut().zip(bytes) {
            *stored = *byte;
        }
        self.put(NAME, &stored);
        Ok(())
    }

    /// The address in the usual order: `00:11:22:33:44:55` begins with `0x00`.
    #[must_use]
    pub fn address(&self) -> [u8; 6] {
        let mut address = [0; 6];
        address.copy_from_slice(self.field(ADDRESS));
        address.reverse();
        address
    }

    /// The ten bytes after the address. Only [`Self::class`] is known.
    #[must_use]
    pub fn flags(&self) -> [u8; 10] {
        let mut flags = [0; 10];
        flags.copy_from_slice(self.field(FLAGS));
        flags
    }

    /// What kind of device it is, as a Bluetooth class number.
    #[must_use]
    pub fn class(&self) -> u32 {
        let [_, _, first, second, third, fourth, ..] = self.flags();
        u32::from_le_bytes([first, second, third, fourth])
    }

    fn field(&self, range: Range<usize>) -> &[u8] {
        self.bytes
            .get(range)
            .unwrap_or_else(|| unreachable!("a slot holds each field"))
    }

    fn put(&mut self, range: Range<usize>, value: &[u8]) {
        self.bytes
            .get_mut(range)
            .unwrap_or_else(|| unreachable!("a slot holds each field"))
            .copy_from_slice(value);
    }
}

/// The devices that are paired with the radio. The default is an empty list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct PairedDeviceList {
    slots: [Option<PairedDevice>; PAIRED_DEVICE_SLOTS],
}

impl PairedDeviceList {
    /// Where the list is in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        vec![PAIRED_DEVICE_LIST]
    }

    /// Read the list.
    ///
    /// # Errors
    ///
    /// Returns [`PairedDeviceError::NotRead`] when the list was not read, and
    /// [`PairedDeviceError::Entry`] for a device with a name that is no text.
    pub fn read(memory: &Configuration) -> Result<Self, PairedDeviceError> {
        let (stored, _rest) = memory.bytes(PAIRED_DEVICE_LIST)?.as_chunks();
        let mut list = Self::default();
        for (slot, (device, bytes)) in list.slots.iter_mut().zip(stored).enumerate() {
            *device =
                PairedDevice::from_slot(*bytes).map_err(|source| PairedDeviceError::Entry {
                    slot,
                    source: Box::new(source),
                })?;
        }
        Ok(list)
    }

    /// The device in `slot`, counted from 0, or `None` for an empty slot.
    #[must_use]
    pub fn get(&self, slot: usize) -> Option<&PairedDevice> {
        self.slots.get(slot)?.as_ref()
    }

    /// The devices, each with its slot.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (usize, &PairedDevice)> {
        let slots = self.slots.iter().enumerate();
        slots.filter_map(|(slot, device)| Some((slot, device.as_ref()?)))
    }

    /// Put `device` into `slot`, in place of the one that is there.
    ///
    /// # Errors
    ///
    /// Returns [`PairedDeviceError::SlotOutOfRange`] past the tenth slot.
    pub fn set(&mut self, slot: usize, device: PairedDevice) -> Result<(), PairedDeviceError> {
        *self.slot(slot)? = Some(device);
        Ok(())
    }

    /// Empty `slot`.
    ///
    /// # Errors
    ///
    /// Returns [`PairedDeviceError::SlotOutOfRange`] past the tenth slot.
    pub fn clear(&mut self, slot: usize) -> Result<(), PairedDeviceError> {
        *self.slot(slot)? = None;
        Ok(())
    }

    /// Store the list.
    ///
    /// # Errors
    ///
    /// Returns [`PairedDeviceError::NotRead`] when the list was not read;
    /// `memory` then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), PairedDeviceError> {
        let (stored, _rest) = memory.bytes_mut(PAIRED_DEVICE_LIST)?.as_chunks_mut();
        for (stored, device) in stored.iter_mut().zip(&self.slots) {
            *stored = device.as_ref().map_or(EMPTY_SLOT, |device| device.bytes);
        }
        Ok(())
    }

    fn slot(&mut self, slot: usize) -> Result<&mut Option<PairedDevice>, PairedDeviceError> {
        self.slots
            .get_mut(slot)
            .ok_or(PairedDeviceError::SlotOutOfRange { slot })
    }
}

/// Why the paired devices cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PairedDeviceError {
    /// The list was not read from the radio.
    #[error("the paired devices were not read: {0}")]
    NotRead(#[from] NotRead),
    /// A name has more than 20 bytes, a NUL in it, or is not UTF-8.
    #[error("the name of a paired device is not up to 20 bytes of UTF-8: {bytes:02X?}")]
    InvalidName {
        /// The bytes of the name.
        bytes: Vec<u8>,
    },
    /// The address `FF:FF:FF:FF:FF:FF` stands for an empty slot.
    #[error("no device has the address FF:FF:FF:FF:FF:FF")]
    InvalidAddress,
    /// A stored device cannot be read.
    #[error("paired device slot {slot}: {source}")]
    Entry {
        /// The slot, counted from 0.
        slot: usize,
        /// What is wrong with it.
        #[source]
        source: Box<Self>,
    },
    /// The list has only [`PAIRED_DEVICE_SLOTS`] slots.
    #[error("there is no paired device slot {slot}; the last one is 9")]
    SlotOutOfRange {
        /// The slot that was asked for.
        slot: usize,
    },
}

/// The text before the first NUL, unless something else follows it or it is
/// not UTF-8.
fn padded_utf8(bytes: &[u8]) -> Option<&str> {
    let length = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    let (text, padding) = bytes.split_at(length);
    if padding.iter().any(|&byte| byte != 0) {
        return None;
    }
    std::str::from_utf8(text).ok()
}
