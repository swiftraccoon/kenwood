//! The ZIP file in an update archive.
//!
//! It follows a prefix of [`PREFIX_LEN`] bytes and begins with the local file
//! header of its only member, the encrypted release. The central directory and
//! other entries are not examined.

use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;

use flate2::read::DeflateDecoder;

use crate::firmware::{PREFIX_LEN, crc32};
use crate::util::read_exact_vec;
use crate::{Error, Result};

/// Name of the member.
const MEMBER_NAME: &str = "EX-5240_Release.bin";
/// Length of a local file header without the name and the extra field.
const LOCAL_HEADER_LEN: usize = 30;
/// Flag of an encrypted member.
const ENCRYPTED: u16 = 1 << 0;
/// Flag of a member whose lengths follow its data.
const DATA_DESCRIPTOR: u16 = 1 << 3;
/// Compression method of a member stored as it is.
const STORED: u16 = 0;
/// Compression method Deflate.
const DEFLATE: u16 = 8;

/// The member of an archive, as its local file header describes it.
///
/// It is stored or Deflate-compressed, and the header has its lengths.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Member {
    method: u16,
    crc32: u32,
    /// Offset of the data in the archive.
    start: u64,
    /// Length of the data in the archive.
    compressed: u32,
    /// Length of the member itself.
    length: u32,
}

impl Member {
    /// Read and check the header. The data are not read.
    ///
    /// A member of more than `limit` bytes is refused.
    pub(crate) fn find(path: &Path, limit: u64) -> Result<Self> {
        let mut archive = File::open(path).map_err(|error| Error::io(path, error))?;
        let file = &mut archive;
        let _prefix = read_part(file, PREFIX_LEN, "the prefix", path)?;
        let header = read_part(file, LOCAL_HEADER_LEN, "the local file header", path)?;
        if !header.starts_with(b"PK\x03\x04") {
            return Err(invalid("no ZIP file after the prefix"));
        }
        let flags = u16::from_le_bytes(field(&header, 6)?);
        if flags & ENCRYPTED != 0 {
            return Err(Error::Unsupported {
                feature: "encrypted ZIP member",
            });
        }
        if flags & DATA_DESCRIPTOR != 0 {
            return Err(Error::Unsupported {
                feature: "ZIP member without lengths in its local file header",
            });
        }
        let mut member = Self {
            method: u16::from_le_bytes(field(&header, 8)?),
            crc32: u32::from_le_bytes(field(&header, 14)?),
            start: 0,
            compressed: u32::from_le_bytes(field(&header, 18)?),
            length: u32::from_le_bytes(field(&header, 22)?),
        };
        let name_length = u16::from_le_bytes(field(&header, 26)?);
        let extra_length = u16::from_le_bytes(field(&header, 28)?);
        let name = read_part(file, name_length.into(), "the member name", path)?;
        if name != MEMBER_NAME.as_bytes() {
            return Err(invalid(format!(
                "the member is {:?} instead of {MEMBER_NAME:?}",
                String::from_utf8_lossy(&name)
            )));
        }
        let _extra = read_part(file, extra_length.into(), "the extra field", path)?;
        member.start = file
            .stream_position()
            .map_err(|error| Error::io(path, error))?;
        if u64::from(member.length) > limit {
            return Err(invalid(format!(
                "the member would have {} bytes, more than {limit}",
                member.length
            )));
        }
        let archive = file.metadata().map_err(|error| Error::io(path, error))?;
        if archive.len().saturating_sub(member.start) < u64::from(member.compressed) {
            return Err(ends_within("the member"));
        }
        Ok(member)
    }

    /// Read the member. Its length and its CRC-32 must be those of the header.
    pub(crate) fn read(&self, path: &Path) -> Result<Vec<u8>> {
        let mut file = File::open(path).map_err(|error| Error::io(path, error))?;
        let _start = file
            .seek(SeekFrom::Start(self.start))
            .map_err(|error| Error::io(path, error))?;
        let data = file.take(u64::from(self.compressed));
        let bytes = match self.method {
            STORED => read_to_end(data, path)?,
            DEFLATE => self.inflate(data, path)?,
            _ => {
                return Err(Error::Unsupported {
                    feature: "ZIP compression method other than stored or Deflate",
                });
            }
        };
        if u64::try_from(bytes.len()).ok() != Some(u64::from(self.length)) {
            return Err(invalid(format!(
                "the member does not have the {} bytes of its header",
                self.length
            )));
        }
        if crc32(&bytes) != self.crc32 {
            return Err(invalid("the CRC-32 of the member differs from its header"));
        }
        Ok(bytes)
    }

    /// Decompress the member, at most one byte more than its header says.
    fn inflate(&self, data: impl Read, path: &Path) -> Result<Vec<u8>> {
        let mut decoder = DeflateDecoder::new(data);
        let limit = u64::from(self.length).saturating_add(1);
        let bytes = read_to_end(decoder.by_ref().take(limit), path)?;
        let used = decoder.total_in();
        if used != u64::from(self.compressed) {
            return Err(invalid(format!(
                "the member uses {used} of its {} compressed bytes",
                self.compressed
            )));
        }
        Ok(bytes)
    }
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidInput {
        reason: reason.into(),
    }
}

fn ends_within(what: &str) -> Error {
    invalid(format!("the archive ends within {what}"))
}

/// Read the next `length` bytes of the archive, which hold `what`.
fn read_part(file: &mut File, length: usize, what: &str, path: &Path) -> Result<Vec<u8>> {
    read_exact_vec(file, length, path).map_err(|error| match error {
        Error::Io(error) if error.source.kind() == ErrorKind::UnexpectedEof => ends_within(what),
        other => other,
    })
}

fn read_to_end(mut reader: impl Read, path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let _length = reader
        .read_to_end(&mut bytes)
        .map_err(|error| Error::io(path, error))?;
    Ok(bytes)
}

/// A field of the local file header.
fn field<const LENGTH: usize>(header: &[u8], offset: usize) -> Result<[u8; LENGTH]> {
    header
        .get(offset..)
        .and_then(<[u8]>::first_chunk)
        .copied()
        .ok_or_else(|| ends_within("the local file header"))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::DeflateEncoder;

    use super::*;

    type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    const DATA: &[u8] = b"release member bytes";
    /// Longest member that the tests allow.
    const LIMIT: u64 = 100;

    fn deflate(data: &[u8]) -> TestResult<Vec<u8>> {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data)?;
        Ok(encoder.finish()?)
    }

    /// An archive to be changed before it is built.
    struct Archive {
        flags: u16,
        method: u16,
        crc32: u32,
        compressed: u32,
        length: u32,
        name: &'static [u8],
        extra: &'static [u8],
        data: Vec<u8>,
    }

    impl Archive {
        /// A well-formed archive with [`DATA`].
        fn new(method: u16) -> TestResult<Self> {
            let data = if method == DEFLATE {
                deflate(DATA)?
            } else {
                DATA.to_vec()
            };
            Ok(Self {
                flags: 0,
                method,
                crc32: crc32(DATA),
                compressed: u32::try_from(data.len())?,
                length: u32::try_from(DATA.len())?,
                name: MEMBER_NAME.as_bytes(),
                extra: b"",
                data,
            })
        }

        fn build(&self) -> TestResult<Vec<u8>> {
            let mut bytes = vec![0xA5; PREFIX_LEN];
            bytes.extend(b"PK\x03\x04\x14\x00");
            bytes.extend(self.flags.to_le_bytes());
            bytes.extend(self.method.to_le_bytes());
            bytes.extend([0; 4]);
            bytes.extend(self.crc32.to_le_bytes());
            bytes.extend(self.compressed.to_le_bytes());
            bytes.extend(self.length.to_le_bytes());
            bytes.extend(u16::try_from(self.name.len())?.to_le_bytes());
            bytes.extend(u16::try_from(self.extra.len())?.to_le_bytes());
            bytes.extend(self.name);
            bytes.extend(self.extra);
            bytes.extend(&self.data);
            Ok(bytes)
        }
    }

    fn read(bytes: &[u8]) -> TestResult<Result<Vec<u8>>> {
        let mut file = tempfile::NamedTempFile::new()?;
        file.write_all(bytes)?;
        Ok(Member::find(file.path(), LIMIT).and_then(|member| member.read(file.path())))
    }

    /// The reason why an archive is rejected.
    fn rejected(archive: &Archive) -> TestResult<String> {
        match read(&archive.build()?)? {
            Err(Error::InvalidInput { reason }) => Ok(reason),
            other => Err(format!("expected InvalidInput, got {other:?}").into()),
        }
    }

    #[test]
    fn a_stored_and_a_compressed_member_are_read() -> TestResult {
        for method in [STORED, DEFLATE] {
            let mut archive = Archive::new(method)?;
            archive.extra = b"extra";
            let mut bytes = archive.build()?;
            bytes.extend(b"central directory");
            assert_eq!(read(&bytes)??, DATA, "method {method}");
        }
        Ok(())
    }

    #[test]
    fn an_archive_that_ends_early_is_rejected_at_every_length() -> TestResult {
        for method in [STORED, DEFLATE] {
            let mut archive = Archive::new(method)?;
            archive.extra = b"extra";
            let bytes = archive.build()?;
            for length in 0..bytes.len() {
                let cut = read(bytes.get(..length).ok_or("length")?)?;
                assert!(
                    matches!(cut, Err(Error::InvalidInput { .. })),
                    "method {method}, {length} bytes: {cut:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_member_must_match_its_header() -> TestResult {
        let mut other_name = Archive::new(STORED)?;
        other_name.name = b"other.bin";
        let reason = rejected(&other_name)?;
        assert!(reason.contains("other.bin"), "{reason}");

        for method in [STORED, DEFLATE] {
            let mut wrong_crc = Archive::new(method)?;
            wrong_crc.crc32 ^= 1;
            let reason = rejected(&wrong_crc)?;
            assert!(reason.contains("CRC-32"), "method {method}: {reason}");

            for change in [-1, 1] {
                let mut wrong_length = Archive::new(method)?;
                wrong_length.length = wrong_length
                    .length
                    .checked_add_signed(change)
                    .ok_or("length")?;
                let reason = rejected(&wrong_length)?;
                assert!(
                    !reason.contains("CRC-32"),
                    "method {method}, length changed by {change}: {reason}"
                );
            }
        }

        let mut no_zip = Archive::new(STORED)?.build()?;
        *no_zip.get_mut(PREFIX_LEN).ok_or("signature")? = b'Q';
        let result = read(&no_zip)?;
        assert!(
            matches!(result, Err(Error::InvalidInput { .. })),
            "{result:?}"
        );
        Ok(())
    }

    #[test]
    fn a_compressed_member_must_use_all_its_data() -> TestResult {
        let mut trailing = Archive::new(DEFLATE)?;
        trailing.data.extend(b"trailing");
        trailing.compressed = u32::try_from(trailing.data.len())?;
        let reason = rejected(&trailing)?;
        assert!(reason.contains("compressed bytes"), "{reason}");
        Ok(())
    }

    #[test]
    fn a_member_above_the_limit_is_not_read() -> TestResult {
        for (above, expected) in [(0, "of its header"), (1, "would have 101 bytes")] {
            let mut long = Archive::new(DEFLATE)?;
            long.length = u32::try_from(LIMIT)? + above;
            let reason = rejected(&long)?;
            assert!(reason.contains(expected), "{above} above: {reason}");
        }
        Ok(())
    }

    #[test]
    fn other_kinds_of_members_are_unsupported() -> TestResult {
        let mut encrypted = Archive::new(STORED)?;
        encrypted.flags = ENCRYPTED;
        let mut later_lengths = Archive::new(STORED)?;
        later_lengths.flags = DATA_DESCRIPTOR;
        let bzip2 = Archive::new(12)?;
        for (label, archive) in [
            ("encryption", encrypted),
            ("lengths after the data", later_lengths),
            ("another method", bzip2),
        ] {
            let result = read(&archive.build()?)?;
            assert!(
                matches!(result, Err(Error::Unsupported { .. })),
                "{label}: {result:?}"
            );
        }
        Ok(())
    }
}
