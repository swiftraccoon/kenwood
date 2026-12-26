#![doc = include_str!("../README.md")]

pub mod artifact;
pub mod dtb;
pub mod firmware;
pub mod gpt;
pub mod hex;
pub mod image;
pub mod mcu;
pub mod release;
pub mod rootfs;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod util;

use std::path::{Path, PathBuf};

use firmware::FirmwareError;

/// A file operation that failed, with the path of the file.
#[derive(Debug, thiserror::Error)]
#[error("I/O error at {path}: {source}")]
pub struct FileError {
    /// The file or directory.
    pub path: PathBuf,
    /// The error of the operating system.
    pub source: std::io::Error,
}

impl FileError {
    /// Join an error with the path of its file.
    pub fn new(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self {
            path: path.into(),
            source,
        }
    }
}

/// Why a function of this crate failed.
///
/// The parsers of [`firmware`] and [`gpt`] return [`firmware::FirmwareError`],
/// and the functions of [`artifact`] return [`artifact::ArtifactError`]. Both
/// convert to this type. No error shows a key or a mask.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A file operation failed.
    #[error(transparent)]
    Io(#[from] FileError),
    /// An external program is not in `PATH`.
    #[error("no program {path} in PATH")]
    MissingTool {
        /// Name of the program.
        path: PathBuf,
    },
    /// The writer of the caller failed, or a temporary directory could not be
    /// created.
    #[error(transparent)]
    Stream(#[from] std::io::Error),
    /// A function of [`artifact`] failed.
    #[error(transparent)]
    Artifact(#[from] artifact::ArtifactError),
    /// An image, an archive or a root filesystem is invalid.
    #[error("invalid input: {reason}")]
    InvalidInput {
        /// What is wrong.
        reason: String,
    },
    /// A file is no firmware file, damaged, or of a version that is not known.
    #[error("{path}: {reason}")]
    InvalidFile {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        reason: String,
    },
    /// A firmware file does not have this part.
    #[error("{path}: there is no {part} in this {kind}")]
    MissingPart {
        /// The file.
        path: PathBuf,
        /// What the file is.
        kind: release::FileKind,
        /// The part.
        part: release::Part,
    },
    /// [`release::FirmwareFile::unlock`] did not get the mask and the key of an
    /// update archive.
    #[error("{path}: this update archive is encrypted and needs its mask and its key")]
    Locked {
        /// The archive.
        path: PathBuf,
    },
    /// A header or a table is invalid, or a mask or a key is the wrong one.
    #[error(transparent)]
    Firmware(#[from] FirmwareError),
    /// A [`release::FirmwareKey`] needs 32 bytes.
    #[error("expected 32 key bytes, got {actual}")]
    InvalidKeyLength {
        /// Length of the input in bytes.
        actual: usize,
    },
    /// A [`firmware::PrefixMask`] needs eight bytes.
    #[error("expected 8 mask bytes, got {actual}")]
    InvalidMaskLength {
        /// Length of the input in bytes.
        actual: usize,
    },
    /// A key or a mask is no hexadecimal text.
    #[error("invalid hexadecimal input: {0}")]
    InvalidHex(#[from] hex::HexError),
    /// A deck image is malformed behind its header.
    #[error("invalid deck image: {reason}")]
    InvalidDeck {
        /// What is wrong.
        reason: String,
    },
    /// A device tree is malformed.
    #[error("invalid device tree: {reason}")]
    InvalidDtb {
        /// What is wrong.
        reason: String,
    },
    /// An update archive uses a feature of ZIP that is not read.
    #[error("unsupported: {feature}")]
    Unsupported {
        /// The feature.
        feature: &'static str,
    },
}

impl Error {
    fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io(FileError::new(path, source))
    }

    /// Say in which file the content is wrong. Other errors stay as they are, and
    /// so does the error for a wrong mask or key, which is not in the file.
    fn in_file(self, path: &Path) -> Self {
        let reason = match self {
            Self::InvalidInput { reason } => reason,
            Self::Firmware(FirmwareError::PrefixMaskMismatch | FirmwareError::KeyMismatch) => {
                return self;
            }
            Self::Firmware(_)
            | Self::InvalidDeck { .. }
            | Self::InvalidDtb { .. }
            | Self::Unsupported { .. } => self.to_string(),
            other => return other,
        };
        Self::InvalidFile {
            path: path.to_owned(),
            reason,
        }
    }
}

/// Result of a function of this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;
