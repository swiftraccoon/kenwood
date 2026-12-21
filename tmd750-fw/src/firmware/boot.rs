//! What a radio stores about its boot images.

use super::crypto::crc32;
use super::{FirmwareError, array_at, version_at};

/// Length of [`BootMetadata`] in bytes.
pub const METADATA_LEN: usize = 512;
/// Length of [`BootInfo`] in bytes.
pub const BOOT_INFO_LEN: usize = 1252;

/// Which bank of boot images the radio starts: the first 512 bytes of the
/// partitions `metadata1` and `metadata2`.
///
/// The layout is version 2 of `fwu_mdata` in U-Boot, `include/fwu_mdata.h`: a
/// header of 32 bytes, a descriptor of 8 bytes, and one image entry of 80 bytes
/// with a record of 24 bytes for each bank.
///
/// ```no_run
/// use std::path::Path;
/// use tmd750_fw::firmware::{BootMetadata, METADATA_LEN};
/// use tmd750_fw::image::read_range;
///
/// let start = read_range(Path::new("metadata1.img"), 0, METADATA_LEN)?;
/// println!("active bank: {}", BootMetadata::parse(&start)?.active_index());
/// # Ok::<(), tmd750_fw::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootMetadata {
    crc32: u32,
    version: u32,
    active_index: u32,
    previous_active_index: u32,
    metadata_size: u32,
    descriptor_offset: u16,
    bank_states: [u8; 4],
    bank_count: u8,
    num_images: u16,
}

impl BootMetadata {
    /// Parse and check the first 512 bytes. More bytes are ignored.
    ///
    /// # Errors
    /// Returns the first of these that holds:
    ///
    /// - [`FirmwareError::TooShort`]: there are fewer bytes.
    /// - [`FirmwareError::InvalidMetadataSize`]: the stored size is below 32 or
    ///   above 512 bytes.
    /// - [`FirmwareError::CrcMismatch`]: the CRC-32 is not that of the bytes from
    ///   4 up to the stored size.
    /// - [`FirmwareError::UnknownMetadata`]: the version is not 2.
    /// - [`FirmwareError::InvalidBootSide`]: the active or the previous index is
    ///   not 0 or 1.
    /// - [`FirmwareError::InvalidMetadataDescriptorOffset`]: the descriptor is
    ///   not between the header and the stored size.
    /// - [`FirmwareError::UnknownMetadata`]: the descriptor does not name two
    ///   banks, one image and the lengths above, or the stored size is not that
    ///   of the header, the descriptor and the entry.
    pub fn parse(bytes: &[u8]) -> Result<Self, FirmwareError> {
        const WHAT: &str = "boot metadata";
        const HEADER_LEN: usize = 32;
        const DESCRIPTOR_LEN: u16 = 8;
        const ENTRY_LEN: u16 = 80;

        let block: [u8; METADATA_LEN] = array_at(bytes, 0, WHAT)?;
        let word = |offset| array_at(&block, offset, WHAT).map(u32::from_le_bytes);
        let half = |offset| array_at(&block, offset, WHAT).map(u16::from_le_bytes);
        let known = |what, actual, expected| {
            if actual == expected {
                Ok(())
            } else {
                Err(FirmwareError::UnknownMetadata {
                    what,
                    actual,
                    expected,
                })
            }
        };

        let metadata_size = word(16)?;
        let size = usize::try_from(metadata_size).unwrap_or(usize::MAX);
        let covered = block.get(4..size).filter(|_| size >= HEADER_LEN).ok_or(
            FirmwareError::InvalidMetadataSize {
                size: metadata_size,
            },
        )?;
        let expected = word(0)?;
        let actual = crc32(covered);
        if actual != expected {
            return Err(FirmwareError::CrcMismatch { expected, actual });
        }
        let version = word(4)?;
        known("version", version, 2)?;
        let [active_index, previous_active_index] = [word(8)?, word(12)?];
        for value in [active_index, previous_active_index] {
            if value > 1 {
                return Err(FirmwareError::InvalidBootSide { value });
            }
        }

        let descriptor_offset = half(20)?;
        let descriptor = usize::from(descriptor_offset);
        if descriptor < HEADER_LEN || descriptor + usize::from(DESCRIPTOR_LEN) > size {
            return Err(FirmwareError::InvalidMetadataDescriptorOffset {
                offset: descriptor_offset,
                metadata_size,
            });
        }
        let [bank_count] = array_at(&block, descriptor, WHAT)?;
        let num_images = half(descriptor + 2)?;
        known("number of banks", bank_count.into(), 2)?;
        known("number of images", num_images.into(), 1)?;
        known(
            "length of an image entry",
            half(descriptor + 4)?.into(),
            ENTRY_LEN.into(),
        )?;
        known("length of a bank record", half(descriptor + 6)?.into(), 24)?;
        known(
            "size",
            metadata_size,
            u32::from(descriptor_offset) + u32::from(DESCRIPTOR_LEN + ENTRY_LEN),
        )?;
        Ok(Self {
            crc32: expected,
            version,
            active_index,
            previous_active_index,
            metadata_size,
            descriptor_offset,
            bank_states: array_at(&block, 24, WHAT)?,
            bank_count,
            num_images,
        })
    }

    /// The CRC-32 of the bytes from 4 up to [`Self::metadata_size`].
    #[must_use]
    pub const fn crc32(&self) -> u32 {
        self.crc32
    }

    /// Version of the layout.
    #[must_use]
    pub const fn version(&self) -> u32 {
        self.version
    }

    /// The active bank, 0 or 1.
    #[must_use]
    pub const fn active_index(&self) -> u32 {
        self.active_index
    }

    /// The bank that was active before, 0 or 1.
    #[must_use]
    pub const fn previous_active_index(&self) -> u32 {
        self.previous_active_index
    }

    /// Length of the header, the descriptor and the image entry in bytes.
    #[must_use]
    pub const fn metadata_size(&self) -> u32 {
        self.metadata_size
    }

    /// Offset of the descriptor.
    #[must_use]
    pub const fn descriptor_offset(&self) -> u16 {
        self.descriptor_offset
    }

    /// The states of up to four banks, one byte each. A radio from the factory
    /// has `0xFC` for its two banks and `0xFF` for the two that do not exist.
    #[must_use]
    pub const fn bank_states(&self) -> [u8; 4] {
        self.bank_states
    }

    /// Number of banks.
    #[must_use]
    pub const fn bank_count(&self) -> u8 {
        self.bank_count
    }

    /// Number of images.
    #[must_use]
    pub const fn num_images(&self) -> u16 {
        self.num_images
    }
}

/// Which boot side is active and which versions both sides have: the first 1252
/// bytes of the partition `data1`.
///
/// The boot side, a little-endian `u32`, is followed by 608 bytes for each
/// side. They begin with six versions of 12 bytes, one every 16 bytes.
///
/// ```no_run
/// use std::path::Path;
/// use tmd750_fw::firmware::{BOOT_INFO_LEN, BootInfo};
/// use tmd750_fw::image::read_range;
///
/// let start = read_range(Path::new("data1.img"), 0, BOOT_INFO_LEN)?;
/// let info = BootInfo::parse(&start)?;
/// println!("active side: {}", info.boot_side());
/// println!("versions: {:?}", info.versions());
/// # Ok::<(), tmd750_fw::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootInfo {
    boot_side: u8,
    versions: [[String; 6]; 2],
}

impl BootInfo {
    /// Parse the first 1252 bytes. More bytes are ignored.
    ///
    /// # Errors
    /// Returns [`FirmwareError::TooShort`] for fewer bytes,
    /// [`FirmwareError::InvalidBootSide`] when the boot side is not 0 or 1, and
    /// [`FirmwareError::InvalidVersion`] when a version is no UTF-8.
    pub fn parse(bytes: &[u8]) -> Result<Self, FirmwareError> {
        const WHAT: &str = "boot information";
        let block: [u8; BOOT_INFO_LEN] = array_at(bytes, 0, WHAT)?;
        let value = array_at(&block, 0, WHAT).map(u32::from_le_bytes)?;
        let boot_side = match value {
            0 => 0,
            1 => 1,
            _ => return Err(FirmwareError::InvalidBootSide { value }),
        };
        let mut versions = <[[String; 6]; 2]>::default();
        for (side, versions) in versions.iter_mut().enumerate() {
            for (slot, version) in versions.iter_mut().enumerate() {
                *version = version_at(&block, 4 + side * 608 + slot * 16)?;
            }
        }
        Ok(Self {
            boot_side,
            versions,
        })
    }

    /// The active boot side, 0 or 1.
    #[must_use]
    pub const fn boot_side(&self) -> u8 {
        self.boot_side
    }

    /// The six versions of side 0 and those of side 1, without trailing spaces
    /// and NUL bytes. An empty text is a slot that is not used.
    #[must_use]
    pub const fn versions(&self) -> &[[String; 6]; 2] {
        &self.versions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{boot_info, boot_metadata};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn put(bytes: &mut [u8], offset: usize, value: &[u8]) -> TestResult {
        bytes
            .get_mut(offset..offset + value.len())
            .ok_or("offset")?
            .copy_from_slice(value);
        Ok(())
    }

    #[test]
    fn the_metadata_of_both_banks_is_read() -> TestResult {
        for (active, previous) in [(0, 1), (1, 0), (1, 1)] {
            let mut block = boot_metadata(active, previous);
            block.extend([0xA5; 32]);
            let metadata = BootMetadata::parse(&block)?;
            assert_eq!(metadata.active_index(), active, "active bank");
            assert_eq!(metadata.previous_active_index(), previous, "previous bank");
            assert_eq!(metadata.version(), 2, "version");
            assert_eq!(metadata.metadata_size(), 0x78, "size");
            assert_eq!(metadata.descriptor_offset(), 0x20, "descriptor");
            assert_eq!(metadata.bank_states(), [0xFC, 0xFC, 0xFF, 0xFF], "states");
            assert_eq!(metadata.bank_count(), 2, "banks");
            assert_eq!(metadata.num_images(), 1, "images");
        }
        let new_radio = BootMetadata::parse(&boot_metadata(0, 1))?;
        assert_eq!(new_radio.crc32(), 0xD14B_08B4, "CRC-32 of a new radio");
        Ok(())
    }

    #[test]
    fn metadata_with_a_wrong_field_is_refused() -> TestResult {
        let descriptor = |offset, metadata_size| FirmwareError::InvalidMetadataDescriptorOffset {
            offset,
            metadata_size,
        };
        let length = |size| FirmwareError::InvalidMetadataSize { size };
        let bank = |value| FirmwareError::InvalidBootSide { value };
        let unknown = |what, actual, expected| FirmwareError::UnknownMetadata {
            what,
            actual,
            expected,
        };
        for (at, value, expected) in [
            (4, 3_u32.to_le_bytes().to_vec(), unknown("version", 3, 2)),
            (8, 2_u32.to_le_bytes().to_vec(), bank(2)),
            (8, vec![0xFF; 4], bank(u32::MAX)),
            (12, 2_u32.to_le_bytes().to_vec(), bank(2)),
            (16, vec![0], length(0)),
            (16, vec![0x1F], length(0x1F)),
            (16, vec![0x01, 0x02], length(0x201)),
            (16, vec![0xFF; 4], length(u32::MAX)),
            (16, vec![0x20], descriptor(0x20, 0x20)),
            (16, vec![0x77], unknown("size", 0x77, 0x78)),
            (16, vec![0x79], unknown("size", 0x79, 0x78)),
            (20, vec![0x1F], descriptor(0x1F, 0x78)),
            (20, vec![0x70], unknown("number of banks", 1, 2)),
            (20, vec![0x71], descriptor(0x71, 0x78)),
            (20, vec![0xFF, 0xFF], descriptor(u16::MAX, 0x78)),
            (32, vec![3], unknown("number of banks", 3, 2)),
            (34, vec![2], unknown("number of images", 2, 1)),
            (36, vec![79], unknown("length of an image entry", 79, 80)),
            (38, vec![23], unknown("length of a bank record", 23, 24)),
        ] {
            let mut block = boot_metadata(0, 1);
            put(&mut block, at, &value)?;
            // With the right CRC-32, as far as the size allows one.
            let stored = array_at(&block, 16, "size").map(u32::from_le_bytes)?;
            if let Some(covered) = block.get(4..usize::try_from(stored)?) {
                let crc = crc32(covered).to_le_bytes();
                put(&mut block, 0, &crc)?;
            }
            assert_eq!(
                BootMetadata::parse(&block),
                Err(expected),
                "{value:x?} at {at}"
            );
        }

        let mut block = boot_metadata(0, 1);
        put(&mut block, 0x77, &[1])?;
        let damaged = BootMetadata::parse(&block);
        assert!(
            matches!(damaged, Err(FirmwareError::CrcMismatch { .. })),
            "{damaged:?}"
        );
        let short = BootMetadata::parse(block.get(..511).ok_or("block")?);
        assert!(
            matches!(short, Err(FirmwareError::TooShort { actual: 511, .. })),
            "{short:?}"
        );
        Ok(())
    }

    #[test]
    fn the_versions_of_both_sides_are_read() -> TestResult {
        let versions = [
            ["V1.02.000", "", "A B", "FULL12345678", "V1.00.000", "\n"],
            ["V1.03.000", "V1.00.000", "", "", "", "TM1.00.00R00"],
        ];
        for side in [0, 1] {
            let mut block = boot_info(side, versions);
            block.extend([0xA5; 32]);
            let info = BootInfo::parse(&block)?;
            assert_eq!(u32::from(info.boot_side()), side, "active side");
            assert_eq!(
                info.versions(),
                &versions.map(|side| side.map(str::to_owned)),
                "versions"
            );
        }
        let mut zeros = boot_info(0, versions);
        put(&mut zeros, 4 + 608, b"V1\0\0\0\0\0\0\0\0\0\0")?;
        let [_, [first, ..]] = BootInfo::parse(&zeros)?.versions;
        assert_eq!(first, "V1", "a version that is filled up with zeros");
        Ok(())
    }

    #[test]
    fn boot_information_with_a_wrong_field_is_refused() -> TestResult {
        for value in [2, 0x0100_0001] {
            assert_eq!(
                BootInfo::parse(&boot_info(value, [[""; 6]; 2])),
                Err(FirmwareError::InvalidBootSide { value }),
                "side {value:#x}"
            );
        }
        for offset in [4, 4 + 5 * 16, 4 + 608 + 16] {
            let mut block = boot_info(0, [["V1.02.000"; 6]; 2]);
            put(&mut block, offset + 3, &[0xFF])?;
            assert_eq!(
                BootInfo::parse(&block),
                Err(FirmwareError::InvalidVersion { offset }),
                "no UTF-8 at {offset}"
            );
        }
        let short = BootInfo::parse(&[0; BOOT_INFO_LEN - 1]);
        assert!(
            matches!(short, Err(FirmwareError::TooShort { actual: 1251, .. })),
            "{short:?}"
        );
        Ok(())
    }
}
