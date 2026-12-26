//! What a radio keeps without a supply, and the program that runs in it.

use std::fmt;
use std::ops::Range;

use tmd750_fw::mcu::{DeckFirmware, FileOffset};

use super::flash::{ERASED, FLASH_BYTES};
use super::panel::PICTURE_BYTES;
use crate::error::{EmuError, Result};

/// What an emulated radio keeps while it has no supply: the settings, memory
/// channels and lists of its main unit, and the start-up pictures of its
/// operation panel.
///
/// The program is not part of it, so a storage can be used with another
/// firmware version. A new storage is that of a radio that was never switched
/// on: the firmware fills it with its own defaults.
///
/// A storage can hold callsigns, positions and passwords. Its `Debug` output
/// does not show them.
///
/// ```
/// use tmd750_emu::radio::Storage;
///
/// let storage = Storage::new();
/// let bytes = storage.to_bytes();
/// assert_eq!(bytes.len(), Storage::BYTES);
/// assert_eq!(Storage::from_bytes(&bytes)?, storage);
/// assert!(Storage::from_bytes(b"too short").is_err());
/// # Ok::<(), tmd750_emu::EmuError>(())
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct Storage {
    pub(super) flash: Vec<u8>,
    pub(super) pictures: Vec<u8>,
}

impl Storage {
    /// Length of [`Self::to_bytes`]: 32 MiB for the main unit's flash memory,
    /// then 1,536,000 bytes for six pictures.
    pub const BYTES: usize = FLASH_BYTES + PICTURE_BYTES;

    /// The storage of a radio that was never switched on.
    #[must_use]
    pub fn new() -> Self {
        Self {
            flash: vec![ERASED; FLASH_BYTES],
            pictures: vec![0; PICTURE_BYTES],
        }
    }

    /// The storage as bytes, for a file.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        [self.flash.as_slice(), &self.pictures].concat()
    }

    /// A storage from the bytes of [`Self::to_bytes`].
    ///
    /// # Errors
    /// Returns [`EmuError::InvalidStorage`] unless there are exactly
    /// [`Self::BYTES`] bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        match bytes.split_at_checked(FLASH_BYTES) {
            Some((flash, pictures)) if pictures.len() == PICTURE_BYTES => Ok(Self {
                flash: flash.to_vec(),
                pictures: pictures.to_vec(),
            }),
            _ => Err(EmuError::InvalidStorage {
                length: bytes.len(),
            }),
        }
    }
}

impl Default for Storage {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Storage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Storage").finish_non_exhaustive()
    }
}

/// Where a firmware update puts the sections in the flash: the number of the
/// section, and the range that it can fill. Sections 0 and 1 are there twice.
const PLACES: [(usize, Range<usize>); 5] = [
    (0, 0x20_0000..0x64_0000),
    (0, 0x64_0000..0xA8_0000),
    (1, 0xAA_0000..0xE0_0000),
    (1, 0xE0_0000..0x120_0000),
    (2, 0x120_0000..FLASH_BYTES),
];
/// Tells which copy of the program runs. Zeros stand for the first.
const RUNNING_COPY: Range<usize> = 0xA8_0000..0xA8_0004;

/// The program of the main unit.
#[derive(Debug)]
pub(super) struct Program {
    /// All sections, one after the other.
    bytes: Vec<u8>,
    /// Length of each section.
    lengths: Vec<usize>,
}

/// An offset or a length of an image as an index.
fn index(value: FileOffset) -> Result<usize> {
    value.to_usize().ok_or_else(|| EmuError::InvalidDeck {
        reason: format!("it is too large: {:#x}", value.get()),
    })
}

impl Program {
    /// Take the program out of a decrypted deck image with its header.
    pub(super) fn from_image(image: &[u8]) -> Result<Self> {
        let firmware = DeckFirmware::parse(image)?;
        let payload = firmware.payload_range();
        let bytes = image
            .get(index(payload.start)?..index(payload.end)?)
            .unwrap_or_default()
            .to_vec();
        let mut lengths = Vec::new();
        for section in firmware.sections() {
            lengths.push(index(FileOffset::new(section.length()))?);
        }
        let program = Self { bytes, lengths };
        for (section, place) in PLACES {
            let length = program.section(section).len();
            if length > place.len() {
                return Err(EmuError::InvalidDeck {
                    reason: format!(
                        "section {section} has {length} bytes, and its place in the flash {}",
                        place.len()
                    ),
                });
            }
        }
        Ok(program)
    }

    /// The section that runs in the memory. It reads the others from the flash.
    pub(super) fn code(&self) -> &[u8] {
        self.section(0)
    }

    fn section(&self, number: usize) -> &[u8] {
        let start = self.lengths.iter().take(number).sum::<usize>();
        let length = self.lengths.get(number).copied().unwrap_or(0);
        self.bytes.get(start..start + length).unwrap_or_default()
    }

    /// Put the sections into the contents of a flash.
    pub(super) fn install(&self, flash: &mut [u8]) {
        for (section, place) in PLACES {
            if let Some(place) = flash.get_mut(place) {
                for (stored, byte) in place.iter_mut().zip(self.section(section)) {
                    *stored = *byte;
                }
            }
        }
        if let Some(copy) = flash.get_mut(RUNNING_COPY)
            && copy.iter().all(|byte| *byte == ERASED)
        {
            copy.fill(0);
        }
    }

    /// Erase the sections in the contents of a flash.
    pub(super) fn remove(&self, flash: &mut [u8]) {
        for (section, place) in PLACES {
            let length = self.section(section).len();
            if let Some(place) = flash.get_mut(place) {
                place
                    .iter_mut()
                    .take(length)
                    .for_each(|byte| *byte = ERASED);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tmd750_fw::mcu::PAYLOAD_OFFSET;

    use super::*;
    use crate::radio::test_image::release;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn program(lengths: [usize; 3]) -> Program {
        let bytes = lengths
            .iter()
            .zip(1..)
            .flat_map(|(length, value)| vec![value; *length])
            .collect();
        Program {
            bytes,
            lengths: lengths.to_vec(),
        }
    }

    #[test]
    fn a_storage_survives_as_bytes_and_hides_what_it_holds() -> TestResult {
        let mut storage = Storage::new();
        drop(storage.flash.splice(..4, *b"CALL"));
        drop(storage.pictures.splice(..4, *b"FACE"));
        let bytes = storage.to_bytes();
        assert_eq!(Storage::from_bytes(&bytes)?, storage, "the same again");
        assert_eq!(format!("{storage:?}"), "Storage { .. }", "nothing shown");
        let error = Storage::from_bytes(b"short").err().ok_or("accepted")?;
        assert_eq!(
            error.to_string(),
            "an emulated radio stores 35090432 bytes, not 5",
            "too short"
        );
        let short = bytes.get(1..).ok_or("empty")?;
        assert!(Storage::from_bytes(short).is_err(), "one byte is missing");
        Ok(())
    }

    #[test]
    fn a_program_is_put_into_the_flash_and_taken_out_again() {
        let mut flash = Storage::new().flash;
        let program = program([3, 2, 1]);
        program.install(&mut flash);
        let expected: [(usize, &[u8]); 6] = [
            (0x20_0000, &[1, 1, 1, ERASED]),
            (0x64_0000, &[1, 1, 1, ERASED]),
            (0xAA_0000, &[2, 2, ERASED]),
            (0xE0_0000, &[2, 2, ERASED]),
            (0x120_0000, &[3, ERASED]),
            (0xA8_0000, &[0, 0, 0, 0, ERASED]),
        ];
        for (address, bytes) in expected {
            assert_eq!(
                flash.get(address..address + bytes.len()),
                Some(bytes),
                "at {address:#x}"
            );
        }
        program.remove(&mut flash);
        let left = flash.iter().filter(|byte| **byte != ERASED).count();
        assert_eq!(left, 4, "only the choice of the copy");
        if let Some(copy) = flash.get_mut(RUNNING_COPY) {
            copy.fill(0x55);
        }
        program.install(&mut flash);
        assert_eq!(flash.get(RUNNING_COPY), Some(&[0x55; 4][..]), "kept");
    }

    #[test]
    fn the_sections_of_an_image_become_the_program() -> TestResult {
        let image = release([0x200, 0x300, 0x400], &[0xAB; 4]).deck_image();
        let program = Program::from_image(&image)?;
        assert_eq!(program.lengths, [0x200, 0x300, 0x400], "the sections");
        let payload = image.get(index(PAYLOAD_OFFSET)?..).ok_or("no payload")?;
        assert_eq!(program.bytes, payload, "nothing follows here");
        assert_eq!(Some(program.code()), payload.get(..0x200), "the first");
        let too_long = release([0x200, 0x36_0004, 0x100], &[]).deck_image();
        let result = Program::from_image(&too_long);
        assert!(
            matches!(&result, Err(EmuError::InvalidDeck { reason })
                if reason == "section 1 has 3538948 bytes, and its place in the flash 3538944"),
            "section 1 does not fit between its neighbors: {result:?}"
        );
        assert!(Program::from_image(b"short").is_err(), "no image");
        Ok(())
    }
}
