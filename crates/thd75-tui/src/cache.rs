//! The copy of the radio's memory that stays on disk for the next session.
//!
//! The file begins with a line that names the radio, such as `SYN00001,K01`:
//! its serial number and its model code. The bytes of the memory follow.

use std::fmt;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use durable_file::Access;
use kenwood_thd75::memory::MemoryImage;
use kenwood_thd75::protocol::programming::TOTAL_SIZE;
use kenwood_thd75::{ModelCode, SerialInformation, SerialNumber};

/// Bytes of the first line, with the comma and the line feed.
const LINE_SIZE: usize = SerialNumber::WIRE_LEN + 1 + ModelCode::WIRE_LEN + 1;
/// Bytes of the file.
const FILE_SIZE: usize = LINE_SIZE + TOTAL_SIZE;

/// The file with the copy of the memory of one radio.
#[derive(Debug, Clone)]
pub(crate) struct StoredCopy {
    path: PathBuf,
    radio: SerialInformation,
}

/// What the file has.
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
    /// The file does not have the name of a radio and a whole memory.
    Incomplete,
    /// The copy is from this other radio.
    OtherRadio(SerialInformation),
}

impl fmt::Display for CacheError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Incomplete => {
                formatter.write_str("it is not complete or does not name its radio")
            }
            Self::OtherRadio(radio) => write!(
                formatter,
                "it is from another radio, with serial number {}",
                radio.serial_number()
            ),
        }
    }
}
impl std::error::Error for CacheError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Incomplete | Self::OtherRadio(_) => None,
        }
    }
}

impl StoredCopy {
    /// The copy of `radio` in the file `path`.
    pub(crate) const fn new(path: PathBuf, radio: SerialInformation) -> Self {
        Self { path, radio }
    }

    /// The copy of `radio` in `thd75-tui/mcp.bin` in the cache directory of the
    /// user, `None` if the system names none.
    pub(crate) fn for_user(radio: SerialInformation) -> Option<Self> {
        let path = cache_dir()?.join("thd75-tui").join("mcp.bin");
        Some(Self::new(path, radio))
    }

    /// The file.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Read the copy, `None` if there is no file.
    pub(crate) fn load(&self) -> Result<Option<CachedImage>, CacheError> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(CacheError::Io(error)),
        };
        let written = file.metadata().and_then(|metadata| metadata.modified());
        let (radio, image) = read_copy(file)?;
        if radio != self.radio {
            return Err(CacheError::OtherRadio(radio));
        }
        let age = written
            .ok()
            .and_then(|time| SystemTime::now().duration_since(time).ok());
        Ok(Some(CachedImage { image, age }))
    }

    /// Store the copy, and create missing directories.
    ///
    /// The old copy stays until the new one is complete on the disk. The memory
    /// has callsigns, messages and positions, so on Unix only the user can read
    /// the file.
    pub(crate) fn save(&self, image: &MemoryImage) -> Result<(), durable_file::Error> {
        if let Some(parent) = self.path.parent() {
            durable_file::create_directories(parent, Access::Private)?;
        }
        let (serial_number, model_code) = (self.radio.serial_number(), self.radio.model_code());
        let mut bytes = format!("{serial_number},{model_code}\n").into_bytes();
        bytes.extend_from_slice(image.as_raw());
        durable_file::replace(&self.path, &bytes, Access::Private)
    }

    /// Remove the file, if there is one.
    pub(crate) fn remove(&self) -> Result<(), durable_file::Error> {
        match durable_file::remove_file(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

/// The cache directory of the user: `~/Library/Caches` on macOS,
/// `%LOCALAPPDATA%` on Windows, else `$XDG_CACHE_HOME` or `~/.cache`.
fn cache_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Caches"))
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
    }
}

/// Read a file with a copy.
///
/// It reads at most one byte more than such a file has, so that a file that
/// grows meanwhile is refused.
fn read_copy(mut reader: impl io::Read) -> Result<(SerialInformation, MemoryImage), CacheError> {
    let mut bytes = vec![0; FILE_SIZE];
    match reader.read_exact(&mut bytes) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            return Err(CacheError::Incomplete);
        }
        result => result.map_err(CacheError::Io)?,
    }
    let mut more = Vec::new();
    let count = reader
        .take(1)
        .read_to_end(&mut more)
        .map_err(CacheError::Io)?;
    if count > 0 {
        return Err(CacheError::Incomplete);
    }
    parse(&bytes).ok_or(CacheError::Incomplete)
}

/// The radio and its memory in the bytes of a file, `None` if the file is not
/// from this program.
fn parse(bytes: &[u8]) -> Option<(SerialInformation, MemoryImage)> {
    let (line, memory) = bytes.split_at_checked(LINE_SIZE)?;
    let line = std::str::from_utf8(line).ok()?.strip_suffix('\n')?;
    let (serial_number, model_code) = line.split_once(',')?;
    let radio = SerialInformation::new(serial_number.parse().ok()?, model_code.parse().ok()?);
    Some((radio, MemoryImage::from_raw(memory.to_vec()).ok()?))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{Cursor, Read};
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use kenwood_thd75::error::ValidationError;
    use kenwood_thd75::memory::MemoryImage;
    use kenwood_thd75::protocol::programming::TOTAL_SIZE;
    use kenwood_thd75::{ModelCode, SerialInformation, SerialNumber};
    use tempfile::TempDir;

    use super::{CacheError, FILE_SIZE, StoredCopy, read_copy};
    use crate::app::{App, Message};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The file `mcp.bin` in `directory`, for a radio with this serial number.
    pub(crate) fn stored_copy(
        directory: &Path,
        serial_number: &str,
    ) -> Result<StoredCopy, ValidationError> {
        let radio =
            SerialInformation::new(SerialNumber::new(serial_number)?, ModelCode::new("K01")?);
        Ok(StoredCopy::new(directory.join("mcp.bin"), radio))
    }

    /// A memory that has this byte everywhere.
    fn memory(byte: u8) -> Result<MemoryImage, Box<dyn std::error::Error>> {
        Ok(MemoryImage::from_raw(vec![byte; TOTAL_SIZE])?)
    }

    /// The first byte of the memory in the file.
    fn stored_byte(copy: &StoredCopy) -> Result<Option<u8>, CacheError> {
        let stored = copy.load()?;
        Ok(stored.and_then(|stored| stored.image.as_raw().first().copied()))
    }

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
    fn growing_cache_read_stops_after_one_detection_byte() {
        let count = Arc::new(AtomicUsize::new(0));
        let input = CountingRead {
            input: Cursor::new(vec![0; FILE_SIZE * 2]),
            count: Arc::clone(&count),
        };
        let result = read_copy(input);
        assert!(matches!(result, Err(CacheError::Incomplete)), "{result:?}");
        assert_eq!(
            count.load(Ordering::Acquire),
            FILE_SIZE + 1,
            "bytes that were read"
        );
    }

    #[test]
    fn comparison_input_is_never_replaced_by_a_cache_update() -> TestResult {
        let directory = TempDir::new()?;
        let copy = stored_copy(directory.path(), "SYN00001")?;
        let backup = vec![0; TOTAL_SIZE];
        std::fs::write(copy.path(), &backup)?;
        #[cfg(unix)]
        let alias = directory.path().join("alias.bin");
        #[cfg(unix)]
        std::os::unix::fs::symlink(copy.path(), &alias)?;
        #[cfg(not(unix))]
        let alias = directory.path().join(".").join("mcp.bin");
        for input in [copy.path(), &alias] {
            let mut app = App::new(String::new(), Some(copy.clone()));
            app.protect_backup(input);
            assert!(app.update(Message::McpReadComplete(memory(1)?)));
            assert!(
                std::fs::read(input)? == backup,
                "the copy was written over the backup {}",
                input.display()
            );
        }
        let other = directory.path().join("other.bin");
        std::fs::write(&other, &backup)?;
        let mut app = App::new(String::new(), Some(copy.clone()));
        app.protect_backup(&other);
        assert!(app.update(Message::McpReadComplete(memory(2)?)));
        assert_eq!(
            stored_byte(&copy)?,
            Some(2),
            "a backup in another file stops nothing"
        );
        Ok(())
    }

    #[test]
    fn a_copy_of_another_radio_is_never_shown() -> TestResult {
        let directory = TempDir::new()?;
        let first = stored_copy(directory.path(), "SYN00001")?;
        let second = stored_copy(directory.path(), "SYN00002")?;
        first.save(&memory(1)?)?;
        assert!(
            App::new(String::new(), Some(first.clone()))
                .confirmed_image()
                .is_some(),
            "the radio that the copy is from"
        );
        let mut app = App::new(String::new(), Some(second.clone()));
        assert!(app.confirmed_image().is_none(), "another radio");
        assert_eq!(
            app.status_message.as_deref(),
            Some(
                "The stored copy of the memory is not used: it is from another radio, with \
                 serial number SYN00001"
            )
        );
        assert!(app.update(Message::McpReadComplete(memory(2)?)));
        assert_eq!(stored_byte(&second)?, Some(2), "the new copy");
        let refused = stored_byte(&first);
        assert!(
            matches!(&refused, Err(CacheError::OtherRadio(radio)) if *radio == second.radio),
            "{refused:?}"
        );
        Ok(())
    }

    #[test]
    fn only_a_whole_copy_that_names_its_radio_is_used() -> TestResult {
        let directory = TempDir::new()?;
        let copy = stored_copy(directory.path(), "SYN00001")?;
        assert!(copy.load()?.is_none(), "there is no file");
        copy.save(&memory(1)?)?;
        let whole = std::fs::read(copy.path())?;
        assert!(whole.starts_with(b"SYN00001,K01\n"), "the first line");
        let changed = |index: usize, byte: u8| {
            let mut bytes = whole.clone();
            if let Some(place) = bytes.get_mut(index) {
                *place = byte;
            }
            bytes
        };
        for (bytes, problem) in [
            (Vec::new(), "nothing"),
            (vec![0; TOTAL_SIZE], "a memory without the first line"),
            (vec![0; FILE_SIZE], "another first line"),
            (changed(8, b';'), "no comma"),
            (changed(12, b' '), "no line feed"),
            (changed(0, 0x07), "a control character"),
            (whole.iter().copied().skip(1).collect(), "a byte missing"),
            ([whole.as_slice(), &[0]].concat(), "a byte too many"),
        ] {
            std::fs::write(copy.path(), bytes)?;
            let result = copy.load();
            assert!(
                matches!(result, Err(CacheError::Incomplete)),
                "{problem}: {result:?}"
            );
            let app = App::new(String::new(), Some(copy.clone()));
            assert!(app.confirmed_image().is_none(), "{problem} is shown");
        }
        copy.save(&memory(2)?)?;
        assert_eq!(stored_byte(&copy)?, Some(2), "in place of such a file");
        Ok(())
    }

    #[test]
    fn a_saved_cache_creates_its_directory_and_replaces_the_previous_one() -> TestResult {
        let directory = TempDir::new()?;
        let copy = stored_copy(&directory.path().join("thd75-tui"), "SYN00001")?;
        for byte in [0x11, 0x22] {
            let image = memory(byte)?;
            copy.save(&image)?;
            let stored = copy.load()?.ok_or("nothing was stored")?;
            assert_eq!(stored.image.as_raw(), image.as_raw());
        }
        Ok(())
    }

    #[test]
    fn a_cache_is_removed_once_and_need_not_exist() -> TestResult {
        let directory = TempDir::new()?;
        let copy = stored_copy(directory.path(), "SYN00001")?;
        copy.save(&memory(0x11)?)?;
        copy.remove()?;
        assert!(copy.load()?.is_none(), "the copy is still there");
        copy.remove()?;
        stored_copy(&directory.path().join("missing"), "SYN00001")?.remove()?;
        std::fs::create_dir(copy.path())?;
        assert!(copy.remove().is_err(), "a directory is no stored copy");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_a_saved_cache() -> TestResult {
        use std::fs::{Permissions, set_permissions};
        use std::os::unix::fs::PermissionsExt;

        let directory = TempDir::new()?;
        let created = directory.path().join("thd75-tui");
        let copy = stored_copy(&created, "SYN00001")?;
        let mode = |path: &Path| {
            std::fs::metadata(path).map(|metadata| metadata.permissions().mode() & 0o777)
        };
        copy.save(&memory(0x11)?)?;
        assert_eq!(mode(&created)?, 0o700, "the new directory");
        assert_eq!(mode(copy.path())?, 0o600, "the new file");
        set_permissions(copy.path(), Permissions::from_mode(0o644))?;
        copy.save(&memory(0x11)?)?;
        assert_eq!(
            mode(copy.path())?,
            0o600,
            "in place of a file that others can read"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_save_keeps_the_previous_cache() -> TestResult {
        use std::fs::{Permissions, set_permissions};
        use std::os::unix::fs::PermissionsExt;

        let directory = TempDir::new()?;
        let copy = stored_copy(directory.path(), "SYN00001")?;
        copy.save(&memory(0x11)?)?;
        set_permissions(directory.path(), Permissions::from_mode(0o500))?;
        let unrestricted = std::fs::File::create(directory.path().join("probe")).is_ok();
        let result = copy.save(&memory(0x22)?);
        let kept = stored_byte(&copy);
        set_permissions(directory.path(), Permissions::from_mode(0o700))?;
        if !unrestricted {
            assert!(
                result.is_err(),
                "a save into a read-only directory succeeded"
            );
            assert_eq!(kept?, Some(0x11), "the previous cache stays");
        }
        Ok(())
    }
}
