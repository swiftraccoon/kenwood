//! Headers and records of the firmware, and the map of the flash memory.
//!
//! | Items | What they describe |
//! | --- | --- |
//! | [`PanelHeader`], [`DeckHeader`] | the headers of the two images in a release |
//! | [`PrefixMask`], [`HeaderRecord`] | the prefix of an update archive |
//! | [`PARTITIONS`], [`PartitionNumber`], [`PartitionId`] | the 20 partitions of the flash memory |
//! | [`BootMetadata`], [`BootInfo`] | the records in the partitions `metadata1`, `metadata2` and `data1` |
//! | [`UPDATE_STAGES`] | the partitions that an update writes, in order |
//!
//! [`FirmwareFile`](crate::release::FirmwareFile) reads the headers and the
//! prefix from a file.

mod boot;
mod crypto;
mod headers;
mod partition;
mod prefix;

pub use boot::{BOOT_INFO_LEN, BootInfo, BootMetadata, METADATA_LEN};
#[cfg(any(test, feature = "testing"))]
pub(crate) use crypto::encrypt;
pub(crate) use crypto::{crc32, decrypt_blocks};
pub(crate) use headers::{
    DECK_HEADER_LEN, PANEL_CONTENT_OFFSET, PANEL_HEADER_LEN, PANEL_UUID_OFFSETS, uuid_at,
};
pub use headers::{DeckHeader, PanelHeader};
pub use partition::{
    BOOT_INFO_PARTITION, PARTITION_DATA1, PARTITION_DATA2, PARTITION_DATA3, PARTITION_DATA4,
    PARTITION_DATA5, PARTITION_DATA6, PARTITION_FIP_A, PARTITION_FIP_B, PARTITION_KERNEL,
    PARTITION_KERNEL2, PARTITION_METADATA1, PARTITION_METADATA2, PARTITION_OVERLAY,
    PARTITION_QBBANK1, PARTITION_QBBANK2, PARTITION_RESERVE, PARTITION_ROOTFS, PARTITION_ROOTFS2,
    PARTITION_VENDORFS, PARTITION_WORK, PARTITIONS, Partition, PartitionId, PartitionNumber,
    SECTOR_BYTES, UPDATE_STAGES, UpdateStage, partition, partition_by_device_number,
};
pub use prefix::{HeaderRecord, PrefixMask};
pub(crate) use prefix::{MAGIC, PREFIX_LEN, decode_prefix};
#[cfg(any(test, feature = "testing"))]
pub(crate) use prefix::{MODEL, encode_prefix};

/// Why bytes or a value are not a valid part of the firmware.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FirmwareError {
    /// The value is no [`PartitionId`]: it is above 19.
    #[error("invalid zero-based partition ID {0}")]
    InvalidPartitionId(u8),
    /// The value is no [`PartitionNumber`]: it is zero or above 20.
    #[error("invalid partition number {0}")]
    InvalidPartitionNumber(u8),
    /// The bytes end before the structure does.
    #[error("expected {what} of at least {minimum} bytes, got {actual}")]
    TooShort {
        /// Name of the structure.
        what: &'static str,
        /// Number of bytes that there are.
        actual: usize,
        /// Number of bytes that it takes.
        minimum: usize,
    },
    /// The mask does not decode the prefix of the archive.
    #[error("the mask does not decode the prefix of this archive")]
    PrefixMaskMismatch,
    /// The key does not decrypt the images of the archive.
    #[error("the key does not decrypt the images of this archive")]
    KeyMismatch,
    /// The prefix of the archive says that the images are not encrypted.
    #[error("its prefix says that the images are not encrypted, which no known archive does")]
    NotEncrypted,
    /// A header does not start with `KENWOODAMRBINARY`.
    #[error("firmware magic mismatch")]
    MagicMismatch,
    /// A header names another model than `TM-D750AES 2026`.
    #[error("unsupported firmware model label {model:?}")]
    ModelMismatch {
        /// The model in the header.
        model: String,
    },
    /// A version is no UTF-8.
    #[error("invalid version field at offset {offset}")]
    InvalidVersion {
        /// Offset of the version in the structure.
        offset: usize,
    },
    /// Another text is no UTF-8.
    #[error("invalid UTF-8 text at offset {offset}")]
    InvalidText {
        /// Offset of the text in the structure.
        offset: usize,
    },
    /// A UUID does not have the form 8-4-4-4-12.
    #[error("invalid UUID at offset {offset}")]
    InvalidUuid {
        /// Offset of the UUID in the image.
        offset: usize,
    },
    /// A boot side is not 0 or 1.
    #[error("boot side {value} is not 0 or 1")]
    InvalidBootSide {
        /// The boot side.
        value: u32,
    },
    /// The size in the boot metadata is below 32 or above 512 bytes.
    #[error("invalid metadata size {size}")]
    InvalidMetadataSize {
        /// The size.
        size: u32,
    },
    /// The descriptor of the boot metadata is not within its size.
    #[error("metadata descriptor offset {offset} does not fit metadata size {metadata_size}")]
    InvalidMetadataDescriptorOffset {
        /// Offset of the descriptor.
        offset: u16,
        /// The size in the boot metadata.
        metadata_size: u32,
    },
    /// The boot metadata has another version or layout than that of the radio.
    #[error("the {what} of the boot metadata is {actual}, not {expected}")]
    UnknownMetadata {
        /// Name of the field.
        what: &'static str,
        /// Value of the field.
        actual: u32,
        /// Value that the radio has.
        expected: u32,
    },
    /// The boot metadata does not have its CRC-32.
    #[error("metadata CRC32 is 0x{actual:08X}, expected 0x{expected:08X}")]
    CrcMismatch {
        /// The CRC-32 in the boot metadata.
        expected: u32,
        /// The CRC-32 of the bytes.
        actual: u32,
    },
    /// The name of a partition is no UTF-16.
    #[error("GPT partition name is not valid UTF-16LE")]
    InvalidUtf16,
    /// Characters follow the NUL that ends the name of a partition.
    #[error("GPT partition entry {index} has non-NUL data after its name terminator")]
    InvalidGptNamePadding {
        /// Number of the entry, from one.
        index: u32,
    },
    /// The header of the partition table does not start with `EFI PART`.
    #[error("GPT header lacks the EFI PART signature")]
    InvalidGptSignature,
    /// The header of the partition table has an impossible length or place.
    #[error("GPT header layout is invalid")]
    InvalidGptHeader,
    /// The revision of the partition table is below 1.0.
    #[error("unsupported GPT revision 0x{revision:08X}")]
    UnsupportedGptRevision {
        /// The revision.
        revision: u32,
    },
    /// The header of the partition table does not have its CRC-32.
    #[error("GPT header CRC32 is {actual:#010x}; stored value is {expected:#010x}")]
    InvalidGptHeaderCrc {
        /// The CRC-32 in the header.
        expected: u32,
        /// The CRC-32 of the bytes.
        actual: u32,
    },
    /// The entries of the partition table do not have their CRC-32.
    #[error("GPT entry array CRC32 is {actual:#010x}; stored value is {expected:#010x}")]
    InvalidGptEntryCrc {
        /// The CRC-32 in the header.
        expected: u32,
        /// The CRC-32 of the entries.
        actual: u32,
    },
    /// The revision of the partition table does not allow this length of an
    /// entry.
    #[error("GPT partition entry size {size} is invalid for the header revision")]
    InvalidGptEntrySize {
        /// The length in bytes.
        size: u32,
    },
    /// A partition ends before it starts.
    #[error("GPT partition entry {index} has first LBA {first_lba} after last LBA {last_lba}")]
    InvalidGptEntryRange {
        /// Number of the entry, from one.
        index: u32,
        /// First LBA.
        first_lba: u64,
        /// Last LBA.
        last_lba: u64,
    },
}

/// Read `N` bytes at `offset`. `what` names the structure in the error.
pub(crate) fn array_at<const N: usize>(
    bytes: &[u8],
    offset: usize,
    what: &'static str,
) -> Result<[u8; N], FirmwareError> {
    bytes
        .get(offset..)
        .and_then(<[u8]>::first_chunk)
        .copied()
        .ok_or_else(|| FirmwareError::TooShort {
            what,
            actual: bytes.len(),
            minimum: offset.saturating_add(N),
        })
}

/// Read the 12 bytes of a version, without trailing spaces and NUL bytes.
fn version_at(bytes: &[u8], offset: usize) -> Result<String, FirmwareError> {
    let field: [u8; 12] = array_at(bytes, offset, "version")?;
    let text = std::str::from_utf8(&field).map_err(|_| FirmwareError::InvalidVersion { offset })?;
    Ok(text.trim_end_matches([' ', '\0']).to_owned())
}
