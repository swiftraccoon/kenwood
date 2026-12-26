//! The copy of the radio's memory that stays on disk for the next session.

use std::fmt;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::Path;
use std::time::{Duration, SystemTime};

use durable_file::Access;
use kenwood_thd75::memory::{MemoryError, MemoryImage};
use kenwood_thd75::protocol::programming::TOTAL_SIZE;

/// The stored copy.
#[derive(Debug)]
pub(crate) struct CachedImage {
    pub(crate) image: MemoryImage,
    /// Time since it was written, `None` if the system does not know it.
    pub(crate) age: Option<Duration>,
}

/// Why the stored copy is not used.
#[derive(Debug)]
pub(crate) enum CacheError {
    /// The file cannot be read.
    Io(io::Error),
    /// The file does not hold a complete memory.
    Image(MemoryError),
    /// The file is larger than the memory.
    TooLarge { actual: u64 },
    /// This system cannot count the bytes of a memory.
    SizeRepresentation,
}

impl fmt::Display for CacheError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Image(error) => error.fmt(formatter),
            Self::TooLarge { actual } => {
                write!(formatter, "it has {actual} bytes and not {TOTAL_SIZE}")
            }
            Self::SizeRepresentation => {
                formatter.write_str("this system cannot read a file of its size")
            }
        }
    }
}
impl std::error::Error for CacheError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Image(error) => Some(error),
            Self::TooLarge { .. } | Self::SizeRepresentation => None,
        }
    }
}

/// Read the stored copy, `None` if there is no file.
///
/// It reads at most one byte more than a memory has, so that a file that grows
/// meanwhile is refused.
pub(crate) fn load(path: &Path) -> Result<Option<CachedImage>, CacheError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(CacheError::Io(error)),
    };
    let metadata = file.metadata().map_err(CacheError::Io)?;
    let maximum = u64::try_from(TOTAL_SIZE).map_err(|_error| CacheError::SizeRepresentation)?;
    if metadata.len() > maximum {
        return Err(CacheError::TooLarge {
            actual: metadata.len(),
        });
    }
    let image = read_image(file, maximum)?;
    let age = metadata
        .modified()
        .ok()
        .and_then(|time| SystemTime::now().duration_since(time).ok());
    Ok(Some(CachedImage { image, age }))
}

fn read_image(reader: impl io::Read, maximum: u64) -> Result<MemoryImage, CacheError> {
    let read_bound = maximum
        .checked_add(1)
        .ok_or(CacheError::SizeRepresentation)?;
    let mut bytes = Vec::new();
    let _read = reader
        .take(read_bound)
        .read_to_end(&mut bytes)
        .map_err(CacheError::Io)?;
    MemoryImage::from_raw(bytes).map_err(CacheError::Image)
}

/// Store the copy, and create missing directories.
///
/// The old copy stays until the new one is complete on the disk. Other users
/// of the computer can read the file, if the directory lets them.
pub(crate) fn save(path: &Path, image: &MemoryImage) -> Result<(), durable_file::Error> {
    if let Some(parent) = path.parent() {
        durable_file::create_directories(parent, Access::Standard)?;
    }
    durable_file::replace(path, image.as_raw(), Access::Standard)
}

#[cfg(test)]
mod tests {
    use super::{CacheError, load, read_image, save};
    use kenwood_thd75::memory::MemoryImage;
    use kenwood_thd75::protocol::programming::TOTAL_SIZE;
    use std::io::{Cursor, Read};
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use tempfile::TempDir;

    struct CountingRead {
        input: Cursor<Vec<u8>>,
        count: Arc<AtomicUsize>,
    }
    impl Read for CountingRead {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let count = self.input.read(buffer)?;
            let _previous = self.count.fetch_add(count, Ordering::AcqRel);
            Ok(count)
        }
    }

    #[test]
    fn growing_cache_read_stops_after_one_detection_byte() -> Result<(), Box<dyn std::error::Error>>
    {
        let count = Arc::new(AtomicUsize::new(0));
        let input = CountingRead {
            input: Cursor::new(vec![0; TOTAL_SIZE * 2]),
            count: Arc::clone(&count),
        };
        assert!(
            read_image(input, u64::try_from(TOTAL_SIZE)?).is_err(),
            "growing image was silently truncated"
        );
        assert_eq!(
            count.load(Ordering::Acquire),
            TOTAL_SIZE + 1,
            "cache growth escaped its read bound"
        );
        Ok(())
    }

    #[test]
    fn comparison_input_is_never_replaced_by_a_cache_update()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::app::{App, Message};
        let directory = TempDir::new()?;
        let path = directory.path().join("mcp.bin");
        let image = vec![0; TOTAL_SIZE];
        std::fs::write(&path, &image)?;
        #[cfg(unix)]
        let alias = directory.path().join("alias.bin");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&path, &alias)?;
        #[cfg(not(unix))]
        let alias = directory.path().join(".").join("mcp.bin");
        for input in [&path, &alias] {
            let mut app = App::with_cache_path(String::new(), Some(&path));
            app.protect_backup(input);
            assert!(
                app.confirmed_image().is_some(),
                "initial cache was discarded"
            );
            assert!(app.update(Message::McpReadComplete(vec![1; TOTAL_SIZE])));
            assert!(
                std::fs::read(input)? == image,
                "cache update overwrote the backup"
            );
        }
        let other = directory.path().join("other.bin");
        std::fs::write(&other, &image)?;
        let mut app = App::with_cache_path(String::new(), Some(&path));
        app.protect_backup(&other);
        assert!(app.update(Message::McpReadComplete(vec![2; TOTAL_SIZE])));
        assert!(
            std::fs::read(path)? == vec![2; TOTAL_SIZE],
            "distinct cache stopped updating"
        );
        Ok(())
    }

    #[test]
    fn bounded_read_rejects_oversized_and_malformed_cache() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = TempDir::new()?;
        let path = directory.path().join("mcp.bin");
        assert!(load(&path)?.is_none(), "missing cache was not absent");
        std::fs::write(&path, [0; 3])?;
        assert!(matches!(load(&path), Err(CacheError::Image(_))));
        let file = std::fs::File::create(&path)?;
        file.set_len(
            u64::try_from(TOTAL_SIZE)?
                .checked_add(1)
                .ok_or("length overflow")?,
        )?;
        assert!(matches!(load(&path), Err(CacheError::TooLarge { .. })));
        Ok(())
    }

    #[test]
    fn a_saved_cache_creates_its_directory_and_replaces_the_previous_one()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = TempDir::new()?;
        let path = directory.path().join("thd75-tui").join("mcp.bin");
        let original = MemoryImage::from_raw(vec![0x11; TOTAL_SIZE])?;
        let replacement = MemoryImage::from_raw(vec![0x22; TOTAL_SIZE])?;
        save(&path, &original)?;
        assert_eq!(
            load(&path)?.ok_or("cache disappeared")?.image.as_raw(),
            original.as_raw()
        );
        save(&path, &replacement)?;
        assert_eq!(
            load(&path)?.ok_or("cache disappeared")?.image.as_raw(),
            replacement.as_raw()
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_save_keeps_the_previous_cache() -> Result<(), Box<dyn std::error::Error>> {
        use std::fs::{Permissions, set_permissions};
        use std::os::unix::fs::PermissionsExt;

        let directory = TempDir::new()?;
        let path = directory.path().join("mcp.bin");
        let original = MemoryImage::from_raw(vec![0x11; TOTAL_SIZE])?;
        let replacement = MemoryImage::from_raw(vec![0x22; TOTAL_SIZE])?;
        save(&path, &original)?;
        set_permissions(directory.path(), Permissions::from_mode(0o500))?;
        let unrestricted = std::fs::File::create(directory.path().join("probe")).is_ok();
        let result = save(&path, &replacement);
        let kept = load(&path);
        set_permissions(directory.path(), Permissions::from_mode(0o700))?;
        if !unrestricted {
            assert!(
                result.is_err(),
                "a save into a read-only directory succeeded"
            );
            assert_eq!(
                kept?.ok_or("cache disappeared")?.image.as_raw(),
                original.as_raw(),
                "the previous cache stays"
            );
        }
        Ok(())
    }
}
