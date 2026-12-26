//! Image files, raw or gzip-compressed.
//!
//! The caller names each file. Its first two bytes tell whether it is
//! compressed, so its name does not matter. Offsets and lengths count bytes of
//! the raw image.
//!
//! A partial read of a compressed file stops after the last requested byte. It
//! does not verify the trailer, the CRC-32 or a later member beyond that point.
//! A copy of the whole image verifies every member and every trailer.

use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::Path;

use flate2::read::MultiGzDecoder;

use crate::util::{copy_stream, read_exact_vec};
use crate::{Error, Result};

/// The first bytes of a gzip member.
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// The raw bytes of an image file, from the first one on.
pub(crate) enum ImageReader {
    /// The file is the image.
    Raw(File),
    /// The file holds the image in gzip members.
    Gzip(Box<MultiGzDecoder<File>>),
}

impl ImageReader {
    /// Open an image and find out whether it is compressed.
    pub(crate) fn open(path: &Path) -> Result<Self> {
        Self::detect(path).map_err(|error| Error::io(path, error))
    }

    fn detect(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let mut start = Vec::new();
        let _length = (&mut file).take(2).read_to_end(&mut start)?;
        file.rewind()?;
        Ok(if start == GZIP_MAGIC {
            Self::Gzip(Box::new(MultiGzDecoder::new(file)))
        } else {
            Self::Raw(file)
        })
    }

    /// Length of the raw image, if it is known without reading all of it.
    pub(crate) fn known_length(&self) -> io::Result<Option<u64>> {
        match self {
            Self::Raw(file) => Ok(Some(file.metadata()?.len())),
            Self::Gzip(_) => Ok(None),
        }
    }

    /// Move `count` bytes ahead. An image that ends before that is an error of
    /// kind [`ErrorKind::UnexpectedEof`].
    pub(crate) fn skip(&mut self, count: u64) -> io::Result<()> {
        let left = match self {
            Self::Raw(file) => {
                let position = file.stream_position()?;
                let left = file.metadata()?.len().saturating_sub(position);
                let target = position.saturating_add(count.min(left));
                let _position = file.seek(SeekFrom::Start(target))?;
                left
            }
            Self::Gzip(decoder) => io::copy(&mut decoder.take(count), &mut io::sink())?,
        };
        if left < count {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        Ok(())
    }
}

impl Read for ImageReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Raw(file) => file.read(buffer),
            Self::Gzip(decoder) => decoder.read(buffer),
        }
    }
}

/// Read `length` bytes of an image from `offset` on.
///
/// ```no_run
/// use std::path::Path;
/// use tmd750_fw::image::read_range;
///
/// let start = read_range(Path::new("kernel.img"), 0, 64)?;
/// assert_eq!(start.len(), 64);
/// # Ok::<(), tmd750_fw::Error>(())
/// ```
///
/// # Errors
/// Returns [`Error::Io`] when the file cannot be read, and when the image ends
/// before `offset` or before the last byte.
pub fn read_range(path: &Path, offset: u64, length: usize) -> Result<Vec<u8>> {
    let mut image = ImageReader::open(path)?;
    image.skip(offset).map_err(|error| Error::io(path, error))?;
    read_exact_vec(image, length, path)
}

/// Write the raw image to `output`, up to `limit` bytes, and return its length.
///
/// The writer is taken by value and is not flushed. On success the output holds
/// the complete raw image, and every gzip member and trailer is verified. On
/// any error discard what was written: a longer image gives its first `limit`
/// bytes before the error.
///
/// ```no_run
/// use std::path::Path;
/// use tmd750_fw::image::copy_into;
///
/// let mut output = Vec::new();
/// let bytes = copy_into(Path::new("rootfs.img.gz"), &mut output, 1 << 30)?;
/// println!("the raw image has {bytes} bytes");
/// # Ok::<(), tmd750_fw::Error>(())
/// ```
///
/// # Errors
/// Returns [`Error::Io`] when the source cannot be read, a corrupt or truncated
/// gzip stream included. Returns [`Error::Stream`] when the writer fails and
/// [`Error::InvalidInput`] when the raw image is longer than `limit`.
pub fn copy_into(path: &Path, output: impl Write, limit: u64) -> Result<u64> {
    let mut image = ImageReader::open(path)?;
    let copied = copy_stream(image.by_ref().take(limit), output, path)?;
    // Reading on finds a longer image, or verifies the end of a compressed one.
    if copy_stream(image.take(1), io::sink(), path)? != 0 {
        return Err(Error::InvalidInput {
            reason: format!("image exceeds {limit} bytes"),
        });
    }
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::util::gzip;

    type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    /// One image in two files: as it is, and as one gzip member for each part.
    /// The names say the opposite.
    fn both_forms(directory: &Path, parts: &[&[u8]]) -> TestResult<[PathBuf; 2]> {
        let raw = directory.join("raw.gz");
        let compressed = directory.join("compressed.img");
        std::fs::write(&raw, parts.concat())?;
        let mut members = Vec::new();
        for part in parts {
            members.extend(gzip(part)?);
        }
        std::fs::write(&compressed, members)?;
        Ok([raw, compressed])
    }

    struct FailingWriter {
        written: usize,
        limit: usize,
    }

    impl Write for FailingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.written >= self.limit {
                return Err(io::Error::other("sink full"));
            }
            let count = buf.len().min(self.limit - self.written);
            self.written += count;
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn ranges_of_a_raw_and_of_a_compressed_image_are_the_same() -> TestResult {
        let temp = tempfile::tempdir()?;
        let data: Vec<u8> = (0..=250_u8).cycle().take(40_000).collect();
        for path in both_forms(temp.path(), &[&data])? {
            for (offset, length) in [(0, 4), (10, 20_000), (20_010, 0), (39_999, 1), (40_000, 0)] {
                let range = read_range(&path, u64::try_from(offset)?, length)?;
                assert_eq!(
                    Some(range.as_slice()),
                    data.get(offset..offset + length),
                    "{}: {length} bytes at {offset}",
                    path.display()
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_range_beyond_the_end_is_an_error() -> TestResult {
        let temp = tempfile::tempdir()?;
        for path in both_forms(temp.path(), &[b"0123456789"])? {
            let label = path.display();
            for (offset, length) in [
                (0, 11),
                (9, 2),
                (10, 1),
                (11, 0),
                (100, 1),
                (u64::MAX, usize::MAX),
            ] {
                let range = read_range(&path, offset, length);
                assert!(
                    matches!(&range, Err(Error::Io(error))
                        if error.source.kind() == ErrorKind::UnexpectedEof),
                    "{label}: {length} bytes at {offset}: {range:?}"
                );
            }
        }
        let missing = read_range(&temp.path().join("missing"), 0, 0);
        assert!(matches!(missing, Err(Error::Io(_))), "{missing:?}");
        Ok(())
    }

    #[test]
    fn a_file_shorter_than_the_gzip_magic_is_a_raw_image() -> TestResult {
        let temp = tempfile::tempdir()?;
        for (name, bytes) in [("empty", b"".as_slice()), ("one", b"\x1f")] {
            let path = temp.path().join(name);
            std::fs::write(&path, bytes)?;
            let mut copy = Vec::new();
            assert_eq!(
                copy_into(&path, &mut copy, 1)?,
                u64::try_from(bytes.len())?,
                "{name}: length"
            );
            assert_eq!(copy, bytes, "{name}: bytes");
        }
        Ok(())
    }

    #[test]
    fn a_range_can_cross_gzip_members() -> TestResult {
        let temp = tempfile::tempdir()?;
        for path in both_forms(temp.path(), &[b"one", b"", b"two"])? {
            let label = path.display();
            let mut full = Vec::new();
            assert_eq!(copy_into(&path, &mut full, 64)?, 6, "{label}: length");
            assert_eq!(full, b"onetwo", "{label}: bytes");
            assert_eq!(
                read_range(&path, 1, 4)?,
                b"netw",
                "{label}: a range across members"
            );
        }
        Ok(())
    }

    #[test]
    fn only_a_whole_copy_verifies_the_gzip_trailer() -> TestResult {
        let temp = tempfile::tempdir()?;
        let data = b"payload";
        let complete = gzip(data)?;
        let trailer = complete.len().checked_sub(8).ok_or("trailer")?;
        let mut bad_crc = complete.clone();
        *bad_crc.get_mut(trailer).ok_or("CRC byte")? ^= 0xff;
        let truncated = complete.get(..trailer).ok_or("truncated")?;
        for (name, bytes) in [("truncated", truncated), ("bad CRC", &bad_crc)] {
            let path = temp.path().join(name);
            std::fs::write(&path, bytes)?;
            assert_eq!(
                read_range(&path, 0, data.len())?,
                data,
                "{name}: partial read"
            );
            for limit in [7, 64] {
                let whole = copy_into(&path, io::sink(), limit);
                assert!(
                    matches!(whole, Err(Error::Io(_))),
                    "{name}: whole copy with limit {limit}: {whole:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_copy_keeps_to_its_limit_and_reports_a_failing_writer() -> TestResult {
        let temp = tempfile::tempdir()?;
        for path in both_forms(temp.path(), &[b"four"])? {
            let label = path.display();
            for (limit, written) in [(0, b"".as_slice()), (3, b"fou")] {
                let mut output = Vec::new();
                let copied = copy_into(&path, &mut output, limit);
                assert!(
                    matches!(copied, Err(Error::InvalidInput { .. })),
                    "{label}: limit {limit}: {copied:?}"
                );
                assert_eq!(output, written, "{label}: bytes at limit {limit}");
            }
            for limit in [4, 5] {
                let mut output = Vec::new();
                assert_eq!(copy_into(&path, &mut output, limit)?, 4, "{label}: length");
                assert_eq!(output, b"four", "{label}: bytes at limit {limit}");
            }
            let mut writer = FailingWriter {
                written: 0,
                limit: 2,
            };
            let failed = copy_into(&path, &mut writer, 64);
            assert!(
                matches!(failed, Err(Error::Stream(_))),
                "{label}: {failed:?}"
            );
            assert_eq!(writer.written, 2, "{label}: bytes before the failure");
        }
        let missing = copy_into(&temp.path().join("missing"), io::sink(), 64);
        assert!(matches!(missing, Err(Error::Io(_))), "{missing:?}");
        Ok(())
    }
}
