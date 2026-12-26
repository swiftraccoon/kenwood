//! The partition table (GPT) in an image of the whole flash memory.
//!
//! [`parse_disk`] reads it. [`PARTITIONS`](crate::firmware::PARTITIONS) lists
//! the partitions that a TM-D750 has. An LBA is the number of a sector of 512
//! bytes.

use std::fmt;

use crate::firmware::{FirmwareError, array_at, crc32};

/// Length of a sector in bytes.
const SECTOR: usize = 512;
/// The lowest revision of the header, 1.0.
const REVISION_1_0: u32 = 0x0001_0000;
/// Bytes of the header that this module knows. A header can be longer.
const HEADER_LEN: usize = 92;
/// Bytes of an entry that have a meaning. An entry can be longer.
const ENTRY_LEN: u32 = 128;

/// Read the used entries of the partition table, by their number.
///
/// `image` is an image of the whole memory. Only its start is needed: the table
/// has its header at LBA 1, and its entries usually end at LBA 33.
///
/// The CRC-32 of the header and of the entries are checked. Whether partitions
/// overlap or lie outside the usable range is not, and the second copy of the
/// table at the end of the memory is not read.
///
/// ```no_run
/// use std::path::Path;
/// use tmd750_fw::gpt::parse_disk;
/// use tmd750_fw::image::read_range;
///
/// let start = read_range(Path::new("flash.img"), 0, 34 * 512)?;
/// for partition in parse_disk(&start)? {
///     println!("p{} {}", partition.index(), partition.name());
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
/// - [`FirmwareError::TooShort`]: `image` ends before the entries do.
/// - [`FirmwareError::InvalidGptSignature`]: there is no table.
/// - [`FirmwareError::InvalidGptHeader`]: the header is shorter than 92 bytes
///   or longer than a sector, or the entries are at an impossible place.
/// - [`FirmwareError::InvalidGptHeaderCrc`] and
///   [`FirmwareError::InvalidGptEntryCrc`]: a CRC-32 is wrong.
/// - [`FirmwareError::UnsupportedGptRevision`]: the revision is below 1.0.
/// - [`FirmwareError::InvalidGptEntrySize`]: an entry does not have 128 bytes,
///   nor 128 times a power of two in a revision above 1.0.
/// - [`FirmwareError::InvalidGptEntryRange`]: a used entry ends before it
///   starts.
/// - [`FirmwareError::InvalidGptNamePadding`] and
///   [`FirmwareError::InvalidUtf16`]: the name of a used entry is malformed.
pub fn parse_disk(image: &[u8]) -> Result<Vec<GptPartitionEntry>, FirmwareError> {
    let table = Table::parse(&array_at(image, SECTOR, "GPT disk image")?)?;
    let invalid = |_| FirmwareError::InvalidGptHeader;
    let entry_size = usize::try_from(table.entry_size).map_err(invalid)?;
    let count = usize::try_from(table.entry_count).map_err(invalid)?;
    let start = usize::try_from(table.entries_lba).map_err(invalid)?;
    let range = start
        .checked_mul(SECTOR)
        .zip(entry_size.checked_mul(count))
        .and_then(|(start, length)| Some(start..start.checked_add(length)?))
        .ok_or(FirmwareError::InvalidGptHeader)?;
    let entries = image.get(range.clone()).ok_or(FirmwareError::TooShort {
        what: "GPT partition entry array",
        actual: image.len(),
        minimum: range.end,
    })?;
    let actual = crc32(entries);
    if actual != table.entries_crc32 {
        return Err(FirmwareError::InvalidGptEntryCrc {
            expected: table.entries_crc32,
            actual,
        });
    }
    (1..=table.entry_count)
        .zip(entries.chunks_exact(entry_size))
        .filter_map(|(index, entry)| GptPartitionEntry::parse(entry, index).transpose())
        .collect()
}

/// What the header of the table says about its entries.
struct Table {
    entries_lba: u64,
    entry_count: u32,
    entry_size: u32,
    entries_crc32: u32,
}

impl Table {
    /// Parse and check the sector with the header.
    fn parse(sector: &[u8; SECTOR]) -> Result<Self, FirmwareError> {
        const WHAT: &str = "GPT header";
        let word = |offset| array_at(sector, offset, WHAT).map(u32::from_le_bytes);
        if !sector.starts_with(b"EFI PART") {
            return Err(FirmwareError::InvalidGptSignature);
        }
        let header = usize::try_from(word(12)?)
            .ok()
            .filter(|length| *length >= HEADER_LEN)
            .and_then(|length| sector.get(..length))
            .ok_or(FirmwareError::InvalidGptHeader)?;
        // The CRC-32 is that of the header with zeros in its own place.
        let covered: Vec<u8> = header
            .iter()
            .enumerate()
            .map(|(offset, byte)| if (16..20).contains(&offset) { 0 } else { *byte })
            .collect();
        let expected = word(16)?;
        let actual = crc32(&covered);
        if actual != expected {
            return Err(FirmwareError::InvalidGptHeaderCrc { expected, actual });
        }
        let revision = word(8)?;
        if revision < REVISION_1_0 {
            return Err(FirmwareError::UnsupportedGptRevision { revision });
        }
        let entry_size = word(84)?;
        let longer = revision > REVISION_1_0
            && entry_size.is_multiple_of(ENTRY_LEN)
            && (entry_size / ENTRY_LEN).is_power_of_two();
        if entry_size != ENTRY_LEN && !longer {
            return Err(FirmwareError::InvalidGptEntrySize { size: entry_size });
        }
        Ok(Self {
            entries_lba: array_at(sector, 72, WHAT).map(u64::from_le_bytes)?,
            entry_count: word(80)?,
            entry_size,
            entries_crc32: word(88)?,
        })
    }
}

/// A used entry of a partition table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GptPartitionEntry {
    index: u32,
    type_guid: Guid,
    unique_guid: Guid,
    first_lba: u64,
    last_lba: u64,
    attributes: u64,
    name: String,
}

impl GptPartitionEntry {
    /// Parse the entry with number `index`. An unused one has no type.
    fn parse(entry: &[u8], index: u32) -> Result<Option<Self>, FirmwareError> {
        const WHAT: &str = "GPT partition entry";
        let long = |offset| array_at(entry, offset, WHAT).map(u64::from_le_bytes);
        let type_guid = Guid(array_at(entry, 0, WHAT)?);
        if type_guid == Guid([0; 16]) {
            return Ok(None);
        }
        let [first_lba, last_lba] = [long(32)?, long(40)?];
        if first_lba > last_lba {
            return Err(FirmwareError::InvalidGptEntryRange {
                index,
                first_lba,
                last_lba,
            });
        }
        let name: [u8; 72] = array_at(entry, 56, WHAT)?;
        let (pairs, _) = name.as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
        let mut parts = units.splitn(2, |unit| *unit == 0);
        let name = parts.next().unwrap_or_default();
        if parts.flatten().any(|unit| *unit != 0) {
            return Err(FirmwareError::InvalidGptNamePadding { index });
        }
        Ok(Some(Self {
            index,
            type_guid,
            unique_guid: Guid(array_at(entry, 16, WHAT)?),
            first_lba,
            last_lba,
            attributes: long(48)?,
            name: String::from_utf16(name).map_err(|_| FirmwareError::InvalidUtf16)?,
        }))
    }

    /// Number of the entry, from one, as in `/dev/mmcblk1pN`.
    #[must_use]
    pub const fn index(&self) -> u32 {
        self.index
    }

    /// GUID of the partition's type.
    #[must_use]
    pub const fn type_guid(&self) -> Guid {
        self.type_guid
    }

    /// GUID of this partition.
    #[must_use]
    pub const fn unique_guid(&self) -> Guid {
        self.unique_guid
    }

    /// First LBA of the partition.
    #[must_use]
    pub const fn first_lba(&self) -> u64 {
        self.first_lba
    }

    /// Last LBA of the partition.
    #[must_use]
    pub const fn last_lba(&self) -> u64 {
        self.last_lba
    }

    /// Attribute bits.
    #[must_use]
    pub const fn attributes(&self) -> u64 {
        self.attributes
    }

    /// Name of the partition.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// A GUID in a partition table. `Display` writes the usual text, such as
/// `0FC63DAF-8483-4772-8E79-3D69D8477DE4`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Guid([u8; 16]);

impl Guid {
    /// The 16 bytes as the table stores them, the first three groups
    /// little-endian.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; 16] {
        self.0
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a0, a1, a2, a3, b0, b1, c0, c1, d0, d1, e @ ..] = self.0;
        write!(
            formatter,
            "{:08X}-{:04X}-{:04X}-{:04X}-",
            u32::from_le_bytes([a0, a1, a2, a3]),
            u16::from_le_bytes([b0, b1]),
            u16::from_le_bytes([c0, c1]),
            u16::from_be_bytes([d0, d1]),
        )?;
        e.iter()
            .try_for_each(|byte| write!(formatter, "{byte:02X}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    /// `0FC63DAF-8483-4772-8E79-3D69D8477DE4`, the type of a Linux filesystem.
    const LINUX: [u8; 16] = [
        0xAF, 0x3D, 0xC6, 0x0F, 0x83, 0x84, 0x72, 0x47, 0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D,
        0xE4,
    ];

    fn put(bytes: &mut [u8], offset: usize, value: &[u8]) -> TestResult {
        bytes
            .get_mut(offset..offset + value.len())
            .ok_or("offset")?
            .copy_from_slice(value);
        Ok(())
    }

    /// An entry of `size` bytes with the name `metadata1`.
    fn entry(size: usize) -> TestResult<Vec<u8>> {
        let mut entry = vec![0; size];
        put(&mut entry, 0, &LINUX)?;
        put(&mut entry, 16, &[0x11; 16])?;
        put(&mut entry, 32, &2048_u64.to_le_bytes())?;
        put(&mut entry, 40, &4095_u64.to_le_bytes())?;
        put(&mut entry, 48, &4_u64.to_le_bytes())?;
        put(&mut entry, 56, &name("metadata1"))?;
        Ok(entry)
    }

    fn name(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    /// A disk whose table has this revision and these entries, all of `size`
    /// bytes.
    fn disk(revision: u32, size: u32, entries: &[Vec<u8>]) -> TestResult<Vec<u8>> {
        let entries_bytes = entries.concat();
        let mut disk = vec![0; 1024];
        put(&mut disk, 512, b"EFI PART")?;
        for (offset, value) in [
            (8, revision),
            (12, 92),
            (72, 2),
            (80, u32::try_from(entries.len())?),
            (84, size),
            (88, crc32(&entries_bytes)),
        ] {
            put(&mut disk, 512 + offset, &value.to_le_bytes())?;
        }
        sign(&mut disk)?;
        disk.extend(entries_bytes);
        Ok(disk)
    }

    /// Store the CRC-32 of the header.
    fn sign(disk: &mut [u8]) -> TestResult {
        put(disk, 512 + 16, &[0; 4])?;
        let length = usize::try_from(array_at(disk, 512 + 12, "length").map(u32::from_le_bytes)?)?;
        let crc = crc32(disk.get(512..512 + length).ok_or("header")?);
        put(disk, 512 + 16, &crc.to_le_bytes())
    }

    #[test]
    fn the_used_entries_are_read() -> TestResult {
        let mut second = entry(128)?;
        put(&mut second, 32, &4096_u64.to_le_bytes())?;
        put(&mut second, 40, &4096_u64.to_le_bytes())?;
        let full = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        put(&mut second, 56, &name(full))?;
        // Without a type, the rest of an entry has no meaning.
        let mut unused = entry(128)?;
        put(&mut unused, 0, &[0; 16])?;
        put(&mut unused, 40, &[0; 8])?;
        put(&mut unused, 56, &[0, 0, 0, 0xD8])?;
        let table = parse_disk(&disk(REVISION_1_0, 128, &[entry(128)?, unused, second])?)?;
        let [first, second] = table.as_slice() else {
            return Err(format!("two entries are used: {table:?}").into());
        };
        assert_eq!(first.index(), 1, "number");
        assert_eq!(first.name(), "metadata1", "name");
        assert_eq!((first.first_lba(), first.last_lba()), (2048, 4095), "place");
        assert_eq!(first.attributes(), 4, "attributes");
        assert_eq!(first.type_guid().to_bytes(), LINUX, "bytes of the type");
        assert_eq!(
            [first.type_guid(), first.unique_guid()].map(|guid| guid.to_string()),
            [
                "0FC63DAF-8483-4772-8E79-3D69D8477DE4",
                "11111111-1111-1111-1111-111111111111"
            ],
            "GUIDs"
        );
        assert_eq!(second.index(), 3, "number after an unused entry");
        assert_eq!(second.name(), full, "a name without a NUL");
        assert_eq!((second.first_lba(), second.last_lba()), (4096, 4096), "one");
        Ok(())
    }

    #[test]
    fn a_wrong_entry_is_refused() -> TestResult {
        for (offset, value, expected) in [
            (
                40,
                2047_u64.to_le_bytes().to_vec(),
                FirmwareError::InvalidGptEntryRange {
                    index: 2,
                    first_lba: 2048,
                    last_lba: 2047,
                },
            ),
            (
                56 + 10 * 2,
                name("x"),
                FirmwareError::InvalidGptNamePadding { index: 2 },
            ),
            (
                56,
                0xD800_u16.to_le_bytes().to_vec(),
                FirmwareError::InvalidUtf16,
            ),
        ] {
            let mut wrong = entry(128)?;
            put(&mut wrong, offset, &value)?;
            let result = parse_disk(&disk(REVISION_1_0, 128, &[entry(128)?, wrong])?);
            assert_eq!(result, Err(expected), "{value:x?} at {offset}");
        }
        Ok(())
    }

    #[test]
    fn a_wrong_checksum_and_a_cut_table_are_refused() -> TestResult {
        let good = disk(REVISION_1_0, 128, &[entry(128)?, entry(128)?])?;
        for (offset, name) in [(512, "signature"), (512 + 24, "header"), (1024, "entry")] {
            let mut damaged = good.clone();
            *damaged.get_mut(offset).ok_or("offset")? ^= 1;
            let result = parse_disk(&damaged);
            assert!(
                match name {
                    "signature" => matches!(result, Err(FirmwareError::InvalidGptSignature)),
                    "header" => matches!(result, Err(FirmwareError::InvalidGptHeaderCrc { .. })),
                    _ => matches!(result, Err(FirmwareError::InvalidGptEntryCrc { .. })),
                },
                "damaged {name}: {result:?}"
            );
        }
        for (length, what, minimum) in [
            (1023, "GPT disk image", 1024),
            (1279, "GPT partition entry array", 1280),
        ] {
            assert_eq!(
                parse_disk(good.get(..length).ok_or("length")?),
                Err(FirmwareError::TooShort {
                    what,
                    actual: length,
                    minimum,
                }),
                "{length} bytes"
            );
        }
        Ok(())
    }

    #[test]
    fn a_header_with_an_impossible_field_is_refused() -> TestResult {
        let good = disk(REVISION_1_0, 128, &[entry(128)?])?;
        for length in [91_u32, 513, u32::MAX] {
            let mut wrong = good.clone();
            put(&mut wrong, 512 + 12, &length.to_le_bytes())?;
            let result = parse_disk(&wrong);
            assert_eq!(
                result,
                Err(FirmwareError::InvalidGptHeader),
                "a header of {length} bytes"
            );
        }
        let mut longest = good.clone();
        put(&mut longest, 512 + 12, &512_u32.to_le_bytes())?;
        sign(&mut longest)?;
        assert_eq!(parse_disk(&longest)?.len(), 1, "a header of 512 bytes");

        let mut far = good;
        put(&mut far, 512 + 72, &u64::MAX.to_le_bytes())?;
        sign(&mut far)?;
        assert_eq!(
            parse_disk(&far),
            Err(FirmwareError::InvalidGptHeader),
            "entries at the last LBA"
        );
        Ok(())
    }

    #[test]
    fn the_length_of_an_entry_depends_on_the_revision() -> TestResult {
        for (revision, size) in [
            (REVISION_1_0, 128),
            (0x0002_0000, 128),
            (0x0002_0000, 256),
            (0x0002_0000, 1024),
        ] {
            let entry = entry(usize::try_from(size)?)?;
            let table = parse_disk(&disk(revision, size, &[entry.clone(), entry])?)?;
            assert_eq!(table.len(), 2, "{size} bytes in revision {revision:#x}");
        }
        for (revision, size) in [
            (REVISION_1_0, 0),
            (REVISION_1_0, 64),
            (REVISION_1_0, 129),
            (REVISION_1_0, 256),
            (0x0002_0000, 0),
            (0x0002_0000, 64),
            (0x0002_0000, 384),
        ] {
            assert_eq!(
                parse_disk(&disk(revision, size, &[entry(1024)?])?),
                Err(FirmwareError::InvalidGptEntrySize { size }),
                "{size} bytes in revision {revision:#x}"
            );
        }
        for revision in [0, 0xFFFF] {
            assert_eq!(
                parse_disk(&disk(revision, 128, &[entry(128)?])?),
                Err(FirmwareError::UnsupportedGptRevision { revision }),
                "revision {revision:#x}"
            );
        }
        Ok(())
    }
}
