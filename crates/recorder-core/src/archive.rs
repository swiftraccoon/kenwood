use crate::Error;

/// The first 16 bytes of an archive, which say what the records after it are.
///
/// All records of an archive have the same length. The header names no count:
/// it follows from the length of the file.
///
/// | Bytes | Content |
/// | --- | --- |
/// | 0 to 7 | `magic` |
/// | 8 and 9 | `version`, low byte first |
/// | 10 and 11 | `record_len`, low byte first |
/// | 12 to 15 | reserved: written as zero, ignored when read |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArchiveHeader {
    /// The name of the format.
    pub magic: [u8; 8],
    /// The version of the record layout.
    pub version: u16,
    /// The length of one record in bytes.
    pub record_len: u16,
}

impl ArchiveHeader {
    /// The length of the header in bytes.
    pub const LEN: usize = 16;

    /// Read a header. Every value is taken as it is; compare the result with
    /// the header of a known format.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; Self::LEN]) -> Self {
        let [m0, m1, m2, m3, m4, m5, m6, m7, v0, v1, r0, r1, _, _, _, _] = bytes;
        Self {
            magic: [m0, m1, m2, m3, m4, m5, m6, m7],
            version: u16::from_le_bytes([v0, v1]),
            record_len: u16::from_le_bytes([r0, r1]),
        }
    }

    /// The bytes of the header.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; Self::LEN] {
        let [m0, m1, m2, m3, m4, m5, m6, m7] = self.magic;
        let [v0, v1] = self.version.to_le_bytes();
        let [r0, r1] = self.record_len.to_le_bytes();
        [m0, m1, m2, m3, m4, m5, m6, m7, v0, v1, r0, r1, 0, 0, 0, 0]
    }

    /// Begin an archive: the header, with room for this many records behind it.
    ///
    /// The caller appends the records.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Allocation`] when there is no memory for an archive of
    /// this length.
    pub fn begin(self, records: usize) -> Result<Vec<u8>, Error> {
        let length = usize::from(self.record_len)
            .saturating_mul(records)
            .saturating_add(Self::LEN);
        let mut archive = Vec::new();
        archive.try_reserve_exact(length)?;
        archive.extend_from_slice(&self.to_bytes());
        Ok(archive)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const HEADER: ArchiveHeader = ArchiveHeader {
        magic: *b"EXAMPLE1",
        version: 0x0102,
        record_len: 13,
    };

    #[test]
    fn the_header_has_its_fields_low_byte_first_and_zeros_at_the_end() {
        assert_eq!(
            HEADER.to_bytes(),
            *b"EXAMPLE1\x02\x01\x0d\x00\x00\x00\x00\x00",
            "the layout is a contract with every reader of an archive"
        );
    }

    #[test]
    fn a_header_reads_back_whatever_the_reserved_bytes_are() {
        let mut bytes = HEADER.to_bytes();
        if let Some(reserved) = bytes.last_mut() {
            *reserved = 0xFF;
        }
        assert_eq!(
            ArchiveHeader::from_bytes(bytes),
            HEADER,
            "the reserved bytes are ignored"
        );
    }

    #[test]
    fn an_archive_begins_with_its_header_and_room_for_the_records() -> TestResult {
        let archive = HEADER.begin(3)?;
        assert_eq!(archive, HEADER.to_bytes(), "no record is there yet");
        assert!(
            archive.capacity() >= 16 + 3 * 13,
            "the records fit: {}",
            archive.capacity()
        );
        Ok(())
    }

    #[test]
    fn an_archive_larger_than_the_memory_is_an_error() {
        let result = HEADER.begin(usize::MAX);
        assert!(
            matches!(result, Err(Error::Allocation(_))),
            "a length that overflows is refused like one that is too large: {result:?}"
        );
    }
}
