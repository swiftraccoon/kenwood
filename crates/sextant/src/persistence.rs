// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The directory of the files, and how the settings and the heard stations are
//! read and saved.

use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use durable_file::Access;

/// The largest file that is read or saved: 1 MiB.
const MAX_BYTES: usize = 1024 * 1024;

/// Why a file was not read or saved.
#[derive(Debug)]
pub(crate) enum FileError {
    /// The platform names no configuration directory for this account.
    NoConfigurationDirectory,
    /// The file or the text for it has more than 1 MiB.
    TooLarge,
    /// The file cannot be opened or read.
    Io(io::Error),
    /// The file is not UTF-8.
    Encoding(std::string::FromUtf8Error),
    /// The file or its directory was not saved.
    Save(durable_file::Error),
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoConfigurationDirectory => f.write_str("there is no configuration directory"),
            Self::TooLarge => write!(f, "the file has more than {MAX_BYTES} bytes"),
            Self::Io(error) => write!(f, "the file cannot be read: {error}"),
            Self::Encoding(error) => write!(f, "the file is no UTF-8 text: {error}"),
            Self::Save(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for FileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoConfigurationDirectory | Self::TooLarge => None,
            Self::Io(error) => Some(error),
            Self::Encoding(error) => Some(error),
            Self::Save(error) => Some(error),
        }
    }
}

/// The directory of the settings, the heard stations and the recordings, or
/// `None` if the platform names no configuration directory for this account.
pub(crate) fn config_dir() -> Option<PathBuf> {
    dirs_next::config_dir().map(|directory| directory.join("sextant"))
}

/// Reads the text of a file. It reads no more than one byte past the limit.
pub(crate) fn read_file(path: &Path) -> Result<String, FileError> {
    let file = File::open(path).map_err(FileError::Io)?;
    let mut bytes = Vec::new();
    let _read = file
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(FileError::Io)?;
    if bytes.len() > MAX_BYTES {
        return Err(FileError::TooLarge);
    }
    String::from_utf8(bytes).map_err(FileError::Encoding)
}

/// Replaces a file in one step, or creates it and its directories. After a
/// [`FileError::TooLarge`] the old file is as it was.
pub(crate) fn save_file(path: &Path, contents: &str) -> Result<(), FileError> {
    if contents.len() > MAX_BYTES {
        return Err(FileError::TooLarge);
    }
    path.parent()
        .map_or(Ok(()), |directory| {
            durable_file::create_directories(directory, Access::Standard)
        })
        .and_then(|()| durable_file::replace(path, contents, Access::Standard))
        .map_err(FileError::Save)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_file_above_the_limit_is_neither_saved_nor_read() -> TestResult {
        let root = tempfile::tempdir()?;
        let path = root.path().join("settings.toml");
        std::fs::write(&path, b"previous")?;
        let result = save_file(&path, &"x".repeat(MAX_BYTES + 1));
        assert!(
            matches!(result, Err(FileError::TooLarge)),
            "saved: {result:?}"
        );
        assert_eq!(std::fs::read(&path)?, b"previous", "the old file");
        File::create(&path)?.set_len((MAX_BYTES + 1) as u64)?;
        let result = read_file(&path);
        assert!(
            matches!(result, Err(FileError::TooLarge)),
            "read: {:?}",
            result.map(|text| text.len())
        );
        Ok(())
    }

    #[test]
    fn a_file_is_saved_in_place_of_the_previous_one() -> TestResult {
        let root = tempfile::tempdir()?;
        let directory = root.path().join("config").join("sextant");
        let path = directory.join("settings.toml");
        for contents in ["first", "second"] {
            save_file(&path, contents)?;
            assert_eq!(read_file(&path)?, contents, "saved text");
        }
        assert_eq!(
            std::fs::read_dir(&directory)?.count(),
            1,
            "a temporary file is left"
        );
        Ok(())
    }
}
