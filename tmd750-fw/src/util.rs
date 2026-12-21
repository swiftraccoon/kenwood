//! Byte streams.

use std::io::{ErrorKind, Read, Write};
use std::path::Path;

use crate::{Error, Result};

/// Read exactly `length` bytes. An error names `path`.
///
/// The buffer grows with the bytes that arrive, so a length from an untrusted
/// header reserves no more memory than the input fills.
pub(crate) fn read_exact_vec(reader: impl Read, length: usize, path: &Path) -> Result<Vec<u8>> {
    let limit = u64::try_from(length).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    let read = reader
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::io(path, error))?;
    if read == length {
        Ok(bytes)
    } else {
        Err(Error::io(path, ErrorKind::UnexpectedEof.into()))
    }
}

/// Copy a stream to its end and return its length.
///
/// An error of the reader names `path`. An error of the writer is
/// [`Error::Stream`].
pub(crate) fn copy_stream(
    mut reader: impl Read,
    mut writer: impl Write,
    path: &Path,
) -> Result<u64> {
    let mut buffer = [0_u8; 8192];
    let mut total = 0_u64;
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(Error::io(path, error)),
        };
        let bytes = buffer.get(..read).unwrap_or_default();
        if bytes.is_empty() {
            return Ok(total);
        }
        writer.write_all(bytes)?;
        total = total.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
    }
}

/// Compress `data` as one gzip member.
#[cfg(test)]
pub(crate) fn gzip(data: &[u8]) -> std::io::Result<Vec<u8>> {
    use flate2::{Compression, write::GzEncoder};

    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data)?;
    encoder.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    /// Gives its bytes one at a time, each after an interruption.
    struct Slow<'a> {
        left: &'a [u8],
        interrupted: bool,
    }

    impl Read for Slow<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.interrupted = !self.interrupted;
            if self.interrupted {
                return Err(ErrorKind::Interrupted.into());
            }
            let count = self.left.len().min(buffer.len()).min(1);
            let (now, later) = self.left.split_at(count);
            self.left = later;
            for (target, byte) in buffer.iter_mut().zip(now) {
                *target = *byte;
            }
            Ok(count)
        }
    }

    #[test]
    fn streams_are_read_in_whatever_pieces_they_come() -> TestResult {
        let path = Path::new("input");
        let slow = || Slow {
            left: b"abcdef",
            interrupted: false,
        };
        assert_eq!(read_exact_vec(slow(), 4, path)?, b"abcd", "a part");
        assert_eq!(read_exact_vec(slow(), 6, path)?, b"abcdef", "all of it");
        let short = read_exact_vec(slow(), 7, path);
        assert!(
            matches!(&short, Err(Error::Io(error)) if error.path == path
                && error.source.kind() == ErrorKind::UnexpectedEof),
            "{short:?}"
        );
        let mut copy = Vec::new();
        assert_eq!(copy_stream(slow(), &mut copy, path)?, 6, "length");
        assert_eq!(copy, b"abcdef", "copy");
        let full = copy_stream(slow(), [0_u8; 2].as_mut_slice(), path);
        assert!(matches!(full, Err(Error::Stream(_))), "{full:?}");
        Ok(())
    }
}
