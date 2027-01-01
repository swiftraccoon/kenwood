//! The devices that are paired with the radio over Bluetooth.

use std::fmt;
use std::ops::Range;

use super::{Configuration, NotRead};
use crate::protocol::mcp::regions::PAIRED_DEVICE_LIST;
use crate::types::Region;

/// The devices that the list has room for.
pub const PAIRED_DEVICE_SLOTS: usize = 10;

const SLOT_SIZE: usize = 36;
const NAME: Range<usize> = 0..20;
/// The bytes of a name that the radio keeps.
const NAME_LENGTH: usize = 19;
const ADDRESS: Range<usize> = 20..26;
const FLAGS: Range<usize> = 26..36;
const EMPTY_SLOT: [u8; SLOT_SIZE] = [0xFF; SLOT_SIZE];

/// A device that is paired with the radio.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PairedDevice {
    bytes: [u8; SLOT_SIZE],
}

impl PairedDevice {
    /// A device with this name and address, and the ten bytes that the radio
    /// stores after them.
    ///
    /// # Errors
    ///
    /// Returns [`PairedDeviceError::InvalidName`] as [`Self::set_name`] does, and
    /// [`PairedDeviceError::InvalidAddress`] for the address
    /// `FF:FF:FF:FF:FF:FF`, which stands for an empty slot.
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
    fn from_slot(bytes: [u8; SLOT_SIZE]) -> Option<Self> {
        let device = Self { bytes };
        (device.field(ADDRESS) != [0xFF; 6]).then_some(device)
    }

    /// The name that the device gave when it was paired. The radio keeps its first
    /// 19 bytes; a character that was cut is left out.
    #[must_use]
    pub fn name(&self) -> String {
        let stored = self.field(NAME);
        let end = stored.iter().position(|byte| matches!(byte, 0 | b'\n'));
        let mut name = end.and_then(|end| stored.get(..end)).unwrap_or(stored);
        if let Err(error) = std::str::from_utf8(name)
            && error.error_len().is_none()
        {
            name = name.get(..error.valid_up_to()).unwrap_or(name);
        }
        String::from_utf8_lossy(name).into_owned()
    }

    /// Give the device another name in the radio's list.
    ///
    /// # Errors
    ///
    /// Returns [`PairedDeviceError::InvalidName`] for a name of more than 19 bytes
    /// and for one with a NUL or a line feed in it.
    pub fn set_name(&mut self, name: &str) -> Result<(), PairedDeviceError> {
        if name.len() > NAME_LENGTH || name.contains(['\0', '\n']) {
            return Err(PairedDeviceError::InvalidName {
                name: name.to_owned(),
            });
        }
        let line = name.bytes().chain(*b"\n").take(NAME_LENGTH);
        let mut stored = [0; 20];
        for (stored, byte) in stored.iter_mut().zip(line) {
            *stored = byte;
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

impl fmt::Debug for PairedDevice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let class = self.class();
        formatter
            .debug_struct("PairedDevice")
            .field("name", &self.name())
            .field("class", &format_args!("{class:#08x}"))
            .finish_non_exhaustive()
    }
}

/// The devices that are paired with the radio over Bluetooth, up to ten, the
/// newest first. The default is an empty list.
///
/// ```
/// use kenwood_tmd750::memory::{Configuration, PairedDeviceList};
///
/// fn forget_the_last(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
///     let mut devices = PairedDeviceList::read(memory)?;
///     if let Some(last) = devices.len().checked_sub(1) {
///         let _device = devices.remove(last);
///     }
///     devices.store(memory)?;
///     Ok(())
/// }
/// ```
///
/// [`TmD750::change_memory_with`](crate::TmD750::change_memory_with) gives such
/// a function the memory of the radio when
/// [`MemoryPart::PairedDevices`](super::MemoryPart::PairedDevices) is asked
/// for: a standard backup does not hold the list. The file that the radio saves
/// with Menu 800 does.
///
/// Menus 931 to 934 pair and connect the devices. What the radio needs to
/// connect to a device again is in another place, which this list does not
/// change.
///
/// Change the list while no device can connect. When one does, the operation
/// panel may store the list as it was once more. Nobody tried that on a radio.
///
/// # Stored format
///
/// Ten slots of 36 bytes from `0x51200` on:
///
/// | Offset | Bytes | Field |
/// |---|---|---|
/// | 0 | 20 | name in UTF-8, cut after 19 bytes; a shorter one ends with a line feed |
/// | 20 | 6 | address, last byte first |
/// | 26 | 2 | unknown |
/// | 28 | 4 | class of the device, little-endian |
/// | 32 | 4 | unknown |
///
/// A slot is empty when the six bytes of its address are `0xFF`; the radio
/// fills all of it with `0xFF`. The radio reads the slots up to the first empty
/// one. The bytes `0x51368..0x51400` after the slots have no known meaning and
/// are kept.
///
/// With firmware 1.02, the ten bytes after the address of a paired computer
/// were `00 00 30 01 0e 00 00 00 00 00`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
#[doc(alias = "PIN Code")]
#[doc(alias = "Passkey")]
pub struct PairedDeviceList {
    devices: Vec<PairedDevice>,
}

impl PairedDeviceList {
    /// Where the list is in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        vec![PAIRED_DEVICE_LIST]
    }

    /// Read the list. It has the devices after an empty slot too, which the radio
    /// does not see.
    ///
    /// # Errors
    ///
    /// Returns [`PairedDeviceError::NotRead`] when `memory` does not hold it.
    pub fn read(memory: &Configuration) -> Result<Self, PairedDeviceError> {
        let (stored, _rest) = memory.bytes(PAIRED_DEVICE_LIST)?.as_chunks();
        let slots = stored.iter().take(PAIRED_DEVICE_SLOTS).copied();
        Ok(Self {
            devices: slots.filter_map(PairedDevice::from_slot).collect(),
        })
    }

    /// How many devices there are.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.devices.len()
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }

    /// The devices, the newest first.
    pub fn iter(
        &self,
    ) -> impl DoubleEndedIterator<Item = &PairedDevice> + ExactSizeIterator + Clone {
        self.devices.iter()
    }

    /// The device with this number, counted from 0 for the newest.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&PairedDevice> {
        self.devices.get(index)
    }

    /// Take out the device with this number, counted from 0 for the newest.
    /// Returns `None` past the last device.
    pub fn remove(&mut self, index: usize) -> Option<PairedDevice> {
        (index < self.len()).then(|| self.devices.remove(index))
    }

    /// Put `device` before the one with the number `index`, or after the last one
    /// if `index` is [`Self::len`]. The radio puts a new device at 0.
    ///
    /// # Errors
    ///
    /// Returns [`PairedDeviceError::Full`] when there are ten devices, and
    /// [`PairedDeviceError::IndexOutOfRange`] beyond the end of the list.
    pub fn insert(&mut self, index: usize, device: PairedDevice) -> Result<(), PairedDeviceError> {
        let len = self.len();
        if len >= PAIRED_DEVICE_SLOTS {
            return Err(PairedDeviceError::Full);
        }
        if index > len {
            return Err(PairedDeviceError::IndexOutOfRange { index, len });
        }
        self.devices.insert(index, device);
        Ok(())
    }

    /// Store the list.
    ///
    /// The devices go into the first slots. The radio does not see a device after
    /// an empty slot, so no gap is left. A list that was not changed alters no
    /// byte.
    ///
    /// # Errors
    ///
    /// Returns [`PairedDeviceError::NotRead`] when `memory` does not hold the list;
    /// it then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), PairedDeviceError> {
        if Self::read(memory)? == *self {
            return Ok(());
        }
        let (stored, _rest) = memory.bytes_mut(PAIRED_DEVICE_LIST)?.as_chunks_mut();
        let mut devices = self.devices.iter();
        for stored in stored.iter_mut().take(PAIRED_DEVICE_SLOTS) {
            *stored = devices.next().map_or(EMPTY_SLOT, |device| device.bytes);
        }
        Ok(())
    }
}

/// Why the paired devices cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PairedDeviceError {
    /// The list was not read from the radio.
    #[error("the paired devices were not read: {0}")]
    NotRead(#[from] NotRead),
    /// A name has more than 19 bytes, or a NUL or a line feed in it.
    #[error("the name of a paired device is not up to 19 bytes without a line feed: {name:?}")]
    InvalidName {
        /// The name.
        name: String,
    },
    /// The address `FF:FF:FF:FF:FF:FF` stands for an empty slot.
    #[error("no device has the address FF:FF:FF:FF:FF:FF")]
    InvalidAddress,
    /// The list has only [`PAIRED_DEVICE_SLOTS`] slots.
    #[error("the radio keeps ten paired devices; remove one first")]
    Full,
    /// The list ends before that number.
    #[error("the list has {len} paired devices, so none can go in at {index}")]
    IndexOutOfRange {
        /// The number that was asked for.
        index: usize,
        /// The number of devices.
        len: usize,
    },
}

#[cfg(test)]
mod tests {
    use super::super::configuration::fixture;
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const FLAGS: [u8; 10] = [0, 0, 0x30, 0x01, 0x0E, 0, 0, 0, 0, 0];

    fn device(number: u8) -> Result<PairedDevice, PairedDeviceError> {
        PairedDevice::new(&format!("Device {number}"), [0, 0, 0, 0, 0, number], FLAGS)
    }

    /// A memory with these slots; `None` is an empty one.
    fn memory(slots: &[Option<u8>]) -> Result<Configuration, Box<dyn std::error::Error>> {
        let mut memory = fixture::whole(0x5A)?;
        let stored = memory.bytes_mut(PAIRED_DEVICE_LIST)?.as_chunks_mut().0;
        let slots = slots.iter().copied().chain(std::iter::repeat(None));
        for (stored, slot) in stored.iter_mut().take(PAIRED_DEVICE_SLOTS).zip(slots) {
            *stored = EMPTY_SLOT;
            if let Some(number) = slot {
                *stored = device(number)?.bytes;
            }
        }
        Ok(memory)
    }

    fn names(list: &PairedDeviceList) -> Vec<String> {
        list.iter().map(PairedDevice::name).collect()
    }

    #[test]
    fn a_change_leaves_no_gap_between_the_devices() -> TestResult {
        let mut three = memory(&[Some(1), Some(2), Some(3)])?;
        let mut list = PairedDeviceList::read(&three)?;
        assert_eq!(names(&list), ["Device 1", "Device 2", "Device 3"]);
        assert_eq!(list.remove(0), Some(device(1)?), "the newest one");
        assert_eq!(list.remove(2), None, "two are left");
        list.store(&mut three)?;
        assert!(three == memory(&[Some(2), Some(3)])?, "they moved up");

        list.insert(0, device(4)?)?;
        list.insert(3, device(5)?)?;
        list.store(&mut three)?;
        let four = memory(&[Some(4), Some(2), Some(3), Some(5)])?;
        assert!(three == four, "one at each end");
        Ok(())
    }

    #[test]
    fn devices_after_a_gap_are_read_and_an_unchanged_list_alters_nothing() -> TestResult {
        let mut memory_with_gap = memory(&[None, Some(1), None, Some(2)])?;
        let before = memory_with_gap.clone();
        let mut list = PairedDeviceList::read(&memory_with_gap)?;
        assert_eq!(names(&list), ["Device 1", "Device 2"]);
        list.store(&mut memory_with_gap)?;
        assert!(memory_with_gap == before, "the gaps stay in an old list");
        list.insert(2, device(3)?)?;
        list.store(&mut memory_with_gap)?;
        let closed = memory(&[Some(1), Some(2), Some(3)])?;
        assert!(memory_with_gap == closed, "a changed list has none");
        Ok(())
    }

    #[test]
    fn the_list_takes_ten_devices() -> TestResult {
        let mut list = PairedDeviceList::default();
        let beyond = list.insert(1, device(0)?);
        assert!(
            matches!(
                beyond,
                Err(PairedDeviceError::IndexOutOfRange { index: 1, len: 0 })
            ),
            "{beyond:?}"
        );
        for number in 0..10 {
            list.insert(0, device(number)?)?;
        }
        let eleventh = list.insert(0, device(10)?);
        assert!(
            matches!(eleventh, Err(PairedDeviceError::Full)),
            "{eleventh:?}"
        );
        assert_eq!(list.len(), 10, "the others stay");
        Ok(())
    }

    #[test]
    fn a_name_is_what_the_radio_keeps_of_a_line() -> TestResult {
        let mut one = device(1)?;
        for (stored, name) in [
            (b"Phone\n\0\0\0\0\0\0\0\0\0\0\0\0\0\0", "Phone"),
            (b"Phone\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0", "Phone"),
            (b"A name of 18 bytes\n\0", "A name of 18 bytes"),
            (b"A name of 19 bytes.\0", "A name of 19 bytes."),
            (b"\xFFPhone\0\0\0\0\0\0\0\0\0\0\0\0\0\0", "\u{FFFD}Phone"),
        ] {
            one.put(NAME, stored);
            assert_eq!(one.name(), name, "{stored:02X?}");
        }
        // The radio cuts the seventh character of this one after its first byte.
        let mut cut = [0; 20];
        for (cut, byte) in cut.iter_mut().zip("\u{30B0}".repeat(7).bytes().take(19)) {
            *cut = byte;
        }
        one.put(NAME, &cut);
        assert_eq!(one.name(), "\u{30B0}".repeat(6), "without the cut one");
        Ok(())
    }

    #[test]
    fn a_name_is_stored_as_the_radio_does() -> TestResult {
        let mut one = device(1)?;
        one.set_name("Car")?;
        assert_eq!(one.field(NAME), b"Car\n\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
        one.set_name("A name of 19 bytes.")?;
        assert_eq!(one.field(NAME), b"A name of 19 bytes.\0", "no line feed");
        for name in ["A name of 20 bytes..", "two\nlines", "a\0"] {
            let result = one.set_name(name);
            assert!(
                matches!(&result, Err(PairedDeviceError::InvalidName { .. })),
                "{name:?}: {result:?}"
            );
        }
        assert_eq!(one.name(), "A name of 19 bytes.", "it keeps its name");
        Ok(())
    }
}
