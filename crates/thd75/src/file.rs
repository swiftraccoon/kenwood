//! The configuration of the radio in a file.
//!
//! [`RadioConfig`] is a `.d75` file: a header of 256 bytes and a memory image.
//! The radio writes such a file to its microSD card with Menu 800 and takes one
//! over with Menu 810, in the folder `KENWOOD/TH-D75/SETTING/DATA`. MCP-D75
//! uses the same files.
//!
//! [`MemoryImage::open`] reads a backup, whether it is such a file or only the
//! [bytes](MemoryImage::as_raw) of an image that
//! [`Radio::read_memory_image`](crate::Radio::read_memory_image) returned:
//!
//! ```rust,no_run
//! use kenwood_thd75::MemoryImage;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let backup = MemoryImage::open("radio.d75")?;
//! for channel in backup.channels().all()? {
//!     println!("{} {}", channel.number(), channel.name());
//! }
//! # Ok(())
//! # }
//! ```
//!
//! The crate [`kenwood_card`] has the other files of the card, and
//! [`nmea_codec::read_log`] reads the GPS logs in `KENWOOD/TH-D75/GPS_LOG`.
//!
//! # The card
//!
//! None of this needs programming mode: a computer sees the card as a removable
//! disk while Menu 980 is set to `Mass Storage`. The radio then neither
//! receives nor transmits nor records.
//!
//! The radio takes microSD cards of 2 GB and microSDHC cards of 4 to 32 GB, but
//! no microSDXC cards. The file system is FAT32 with at most 255 files in a
//! folder. Menu 830 formats the card, which erases it, and Menu 820 unmounts it
//! before it is taken out (user manual, chapter 19).
//!
//! A firmware update can reset the settings, so export them before one
//! (Operating Tips, section 5.14.3).

use std::fmt;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::memory::MemoryImage;
use crate::protocol::programming::TOTAL_SIZE;

/// Bytes of the header of a `.d75` file.
pub const HEADER_SIZE: usize = 256;

/// Bytes of a `.d75` file.
pub const FILE_SIZE: usize = HEADER_SIZE + TOTAL_SIZE;

/// Bytes at the start of the header that name the model.
pub const MODEL_IDENTIFIER_SIZE: usize = 16;

/// Why bytes are not taken for the configuration of a TH-D75.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum FileError {
    /// The length is not that of a `.d75` file.
    #[error("a .d75 file has {size} bytes, not {actual}", size = FILE_SIZE)]
    Length {
        /// The bytes that there are.
        actual: usize,
    },
    /// The length is neither that of a `.d75` file nor that of a memory image.
    #[error(
        "a backup has {file} bytes as a .d75 file and {image} as a memory image, not {actual}",
        file = FILE_SIZE,
        image = TOTAL_SIZE
    )]
    BackupLength {
        /// The bytes that there are.
        actual: usize,
    },
    /// The header names no TH-D75.
    #[error("the header names no TH-D75: {}", found.escape_ascii())]
    Model {
        /// The bytes in place of the model.
        found: [u8; MODEL_IDENTIFIER_SIZE],
    },
}

/// Why [`MemoryImage::open`] gives no image.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum OpenError {
    /// The file cannot be read.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// What the system reports.
        source: io::Error,
    },
    /// The file is longer than any backup of a TH-D75.
    #[error("{} is no backup of a TH-D75: it has more than {size} bytes", path.display(), size = FILE_SIZE)]
    TooLong {
        /// The file.
        path: PathBuf,
    },
    /// The file is no backup of a TH-D75.
    #[error("{} is no backup of a TH-D75: {source}", path.display())]
    Contents {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        source: FileError,
    },
}

/// The model in the header of a `.d75` file.
///
/// Displayed as in the file, for example `Data For TH-D75A`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfigFileModel {
    /// The TH-D75A.
    ThD75A,
    /// The TH-D75E.
    ThD75E,
    /// The TH-D75 of any region.
    RegionNeutral,
}

impl ConfigFileModel {
    /// Every model.
    pub const ALL: [Self; 3] = [Self::ThD75A, Self::ThD75E, Self::RegionNeutral];

    /// The first bytes of the header; a shorter name is followed by NUL bytes.
    #[must_use]
    pub const fn identifier(self) -> [u8; MODEL_IDENTIFIER_SIZE] {
        match self {
            Self::ThD75A => *b"Data For TH-D75A",
            Self::ThD75E => *b"Data For TH-D75E",
            Self::RegionNeutral => *b"Data For TH-D75\0",
        }
    }

    /// The model that `header` names.
    fn of(header: &[u8; HEADER_SIZE]) -> Result<Self, FileError> {
        let mut found = [0; MODEL_IDENTIFIER_SIZE];
        for (byte, &stored) in found.iter_mut().zip(header) {
            *byte = stored;
        }
        Self::ALL
            .into_iter()
            .find(|model| model.identifier() == found)
            .ok_or(FileError::Model { found })
    }
}

impl fmt::Display for ConfigFileModel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(match self {
            Self::ThD75A => "Data For TH-D75A",
            Self::ThD75E => "Data For TH-D75E",
            Self::RegionNeutral => "Data For TH-D75",
        })
    }
}

/// The header of a `.d75` file.
///
/// It names the model. The meaning of its other bytes is not known, so they are
/// kept as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigHeader {
    model: ConfigFileModel,
    raw: [u8; HEADER_SIZE],
}

impl ConfigHeader {
    /// A header that holds only the model; its other bytes are zero.
    ///
    /// Whether the radio or MCP-D75 takes a file with such a header has not been
    /// tried. The header of a file from either of them can be kept instead.
    #[must_use]
    pub fn new(model: ConfigFileModel) -> Self {
        let mut raw = [0; HEADER_SIZE];
        for (byte, stored) in raw.iter_mut().zip(model.identifier()) {
            *byte = stored;
        }
        Self { model, raw }
    }

    /// The model.
    #[must_use]
    pub const fn model(&self) -> ConfigFileModel {
        self.model
    }

    /// Every byte, as in the file.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; HEADER_SIZE] {
        &self.raw
    }
}

impl TryFrom<[u8; HEADER_SIZE]> for ConfigHeader {
    type Error = FileError;

    /// Fails with [`FileError::Model`] unless the header names a TH-D75.
    fn try_from(raw: [u8; HEADER_SIZE]) -> Result<Self, Self::Error> {
        let model = ConfigFileModel::of(&raw)?;
        Ok(Self { model, raw })
    }
}

/// A `.d75` file.
///
/// The settings and the channels are in its [`MemoryImage`]. A channel or a
/// setting with a value that the radio does not know does not make the file
/// unusable: reading that channel or setting reports it.
///
/// ```
/// use kenwood_thd75::file::{ConfigFileModel, ConfigHeader};
/// use kenwood_thd75::protocol::programming::TOTAL_SIZE;
/// use kenwood_thd75::{MemoryImage, RadioConfig};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
/// let config = RadioConfig::new(ConfigHeader::new(ConfigFileModel::ThD75E), image);
/// let file = config.to_bytes();
/// let again = RadioConfig::from_bytes(&file)?;
/// assert_eq!(again.header().model(), ConfigFileModel::ThD75E);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct RadioConfig {
    header: ConfigHeader,
    memory_image: MemoryImage,
}

impl RadioConfig {
    /// Puts a header in front of a memory image.
    #[must_use]
    pub const fn new(header: ConfigHeader, memory_image: MemoryImage) -> Self {
        Self {
            header,
            memory_image,
        }
    }

    /// Reads a complete file.
    ///
    /// # Errors
    ///
    /// [`FileError::Length`] unless there are [`FILE_SIZE`] bytes, and
    /// [`FileError::Model`] if the header names no TH-D75.
    pub fn from_bytes(file: &[u8]) -> Result<Self, FileError> {
        let length = FileError::Length { actual: file.len() };
        let Some((header, image)) = file.split_first_chunk() else {
            return Err(length);
        };
        let Ok(memory_image) = MemoryImage::from_raw(image.to_vec()) else {
            return Err(length);
        };
        Ok(Self::new(ConfigHeader::try_from(*header)?, memory_image))
    }

    /// The header.
    #[must_use]
    pub const fn header(&self) -> &ConfigHeader {
        &self.header
    }

    /// The memory of the radio.
    #[must_use]
    pub const fn memory_image(&self) -> &MemoryImage {
        &self.memory_image
    }

    /// The memory of the radio, to change it.
    #[must_use]
    pub const fn memory_image_mut(&mut self) -> &mut MemoryImage {
        &mut self.memory_image
    }

    /// The header and the memory.
    #[must_use]
    pub fn into_parts(self) -> (ConfigHeader, MemoryImage) {
        (self.header, self.memory_image)
    }

    /// Every byte of the file.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        [self.header.as_bytes(), self.memory_image.as_raw()].concat()
    }
}

/// Backups in files.
impl MemoryImage {
    /// Reads a backup from a disk: a `.d75` file or a memory image alone.
    ///
    /// [`from_backup`](Self::from_backup) has the rule that tells them apart.
    ///
    /// # Errors
    ///
    /// [`OpenError`] names the file and says whether it cannot be read or is no
    /// backup. A longer file is not read to its end.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, OpenError> {
        let name = path.as_ref();
        let path = || name.to_owned();
        let bytes = read(name).map_err(|source| OpenError::Read {
            path: path(),
            source,
        })?;
        if bytes.len() > FILE_SIZE {
            return Err(OpenError::TooLong { path: path() });
        }
        Self::from_backup(name, bytes).map_err(|source| OpenError::Contents {
            path: path(),
            source,
        })
    }

    /// Takes the bytes of a backup: a `.d75` file or a memory image alone.
    ///
    /// The length tells them apart. A file whose `name` ends in `.d75`, in either
    /// case, has to be a complete `.d75` file: one that lost its end could
    /// otherwise pass for a memory image. Nothing else of the name counts, and no
    /// file is opened.
    ///
    /// # Errors
    ///
    /// [`FileError::Length`] and [`FileError::BackupLength`] for another length,
    /// and [`FileError::Model`] if the header names no TH-D75.
    pub fn from_backup(name: impl AsRef<Path>, bytes: Vec<u8>) -> Result<Self, FileError> {
        let is_config = name
            .as_ref()
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("d75"));
        let actual = bytes.len();
        match actual {
            FILE_SIZE => RadioConfig::from_bytes(&bytes).map(|config| config.memory_image),
            _ if is_config => Err(FileError::Length { actual }),
            _ => Self::from_raw(bytes).map_err(|_error| FileError::BackupLength { actual }),
        }
    }
}

/// Reads a file up to one byte beyond the longest backup.
fn read(path: &Path) -> io::Result<Vec<u8>> {
    let limit = u64::try_from(FILE_SIZE + 1).map_err(io::Error::other)?;
    let mut bytes = Vec::new();
    let _length = File::open(path)?.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests;
