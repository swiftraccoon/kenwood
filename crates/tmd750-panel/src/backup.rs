//! A backup of configuration files and the plan that restores it.
//!
//! The binary forms of a [`Backup`] and a [`RestorePlan`] belong to this crate;
//! no program of the panel reads them.
//!
//! ```
//! use tmd750_panel::backup::{Backup, Content, File, Mode, RestorePlan, Source};
//!
//! let path = "/etc/ntp.conf".parse()?;
//! let file = File {
//!     content: Content::Regular(b"server 192.0.2.1\n".to_vec()),
//!     mode: Mode::new(0o644)?,
//!     source: Source::EtcOverlay,
//! };
//! let mut backup = Backup::default();
//! let _none = backup.files.insert(path, file);
//!
//! let mut current = Backup::default();
//! let plan = RestorePlan::new(&backup, &current);
//! assert_eq!(plan.writes(), &backup.files);
//! plan.apply(&mut current);
//! assert_eq!(current, backup);
//! # Ok::<(), tmd750_panel::Error>(())
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::Error;
use crate::binary::{Binary, decode, encode, read_choice, write_choice};
use crate::overlay::Overlay;
use crate::value::{checked_text, in_range, text_enum};

checked_text! {
    /// The path of a file: it starts with `/`, has no `/` at its end and no
    /// empty, `.` or `..` component. Only the root directory is a `/` alone.
    pub struct AbsolutePath:
        "path",
        "an absolute path in its shortest form",
        |path| {
            let known = |name: &str| !matches!(name, "" | "." | "..") && !name.contains('\0');
            let names = path.strip_prefix('/').map(|names| names.split('/'));
            path == "/" || names.is_some_and(|mut names| names.all(known))
        };
}

impl AbsolutePath {
    /// Takes a path that this crate defines and that its tests check.
    pub(crate) fn known(path: impl Into<String>) -> Self {
        Self(path.into())
    }
}

impl Binary for AbsolutePath {
    fn write(&self, data: &mut Vec<u8>) {
        self.0.write(data);
    }

    fn read(data: &mut &[u8]) -> Result<Self, Error> {
        String::read(data)?.parse()
    }
}

checked_text! {
    /// The path to which a symbolic link points.
    pub struct LinkTarget:
        "link target",
        "a text without NUL that is not empty",
        |target| !target.is_empty() && !target.contains('\0');
}

/// The permission bits of a file. `Display` writes them in octal digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mode(u32);

impl Mode {
    /// Takes permission bits.
    ///
    /// # Errors
    ///
    /// Returns [`Error::OutOfRange`] when they are more than `0o7777`.
    pub fn new(mode: u32) -> Result<Self, Error> {
        in_range("file mode", mode.into(), &(0..=0o7777)).map(Self)
    }

    /// The permission bits.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:04o}", self.0)
    }
}

text_enum! {
    /// The layer of the file system that has a file.
    pub enum Source: "source" {
        /// The root file system, which is read-only. It has the files of a new
        /// radio.
        Rootfs = "rootfs",
        /// The changed files of `/etc`, in the directory of [`Overlay::Etc`].
        EtcOverlay = "etc-overlay",
        /// The changed files of `/var/lib/bluetooth`, in the directory of
        /// [`Overlay::Bluetooth`].
        BluetoothOverlay = "bluetooth-overlay",
        /// A directory for running programs, such as `/run` or `/tmp`.
        Runtime = "runtime",
    }
}

impl Source {
    /// The directory in which a layer with changed files lies.
    #[must_use]
    pub const fn directory(self) -> Option<&'static str> {
        match self {
            Self::EtcOverlay => Some(Overlay::Etc.upper()),
            Self::BluetoothOverlay => Some(Overlay::Bluetooth.upper()),
            Self::Rootfs | Self::Runtime => None,
        }
    }
}

/// What a file is.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Content {
    /// A regular file with its bytes.
    Regular(Vec<u8>),
    /// A symbolic link.
    Link(LinkTarget),
}

/// Shows the length of a regular file and not its bytes, which can have a
/// password.
impl fmt::Debug for Content {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Regular(bytes) => write!(formatter, "Regular({} bytes)", bytes.len()),
            Self::Link(target) => write!(formatter, "Link({target:?})"),
        }
    }
}

/// A file with everything that a restored one has to have.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct File {
    /// What the file is.
    pub content: Content,
    /// The permission bits; `0o777` for a symbolic link.
    pub mode: Mode,
    /// The layer that has the file.
    pub source: Source,
}

impl Binary for File {
    fn write(&self, data: &mut Vec<u8>) {
        self.mode.0.write(data);
        write_choice(&self.source, Source::ALL, data);
        write_choice(&matches!(self.content, Content::Link(_)), &IS_LINK, data);
        match &self.content {
            Content::Regular(bytes) => bytes.write(data),
            Content::Link(target) => target.0.write(data),
        }
    }

    fn read(data: &mut &[u8]) -> Result<Self, Error> {
        Ok(Self {
            mode: Mode::new(u32::read(data)?)?,
            source: read_choice("source", Source::ALL, data)?,
            content: if read_choice("kind of file", &IS_LINK, data)? {
                Content::Link(String::read(data)?.parse()?)
            } else {
                Content::Regular(Vec::read(data)?)
            },
        })
    }
}

/// The values of the byte for the kind of a file.
const IS_LINK: [bool; 2] = [false, true];

/// The files of a panel at one time.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Backup {
    /// The files by their paths.
    pub files: BTreeMap<AbsolutePath, File>,
}

impl Backup {
    const FORMAT: &str = "TMD750HB";

    /// Reads the binary form of a backup.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongFormat`], [`Error::Truncated`] or
    /// [`Error::TrailingBytes`] when the data is not one backup,
    /// [`Error::Duplicate`] when two files have the same path, and
    /// [`Error::InvalidValue`], [`Error::OutOfRange`] or
    /// [`Error::InvalidEncoding`] for a wrong version, path, mode, source,
    /// kind or link.
    pub fn from_bytes(data: &[u8]) -> Result<Self, Error> {
        decode(Self::FORMAT, data).map(|files| Self { files })
    }

    /// Writes the binary form of the backup.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        encode(Self::FORMAT, &self.files)
    }
}

/// The changes that restore a backup. No path is in more than one of its
/// lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePlan {
    writes: BTreeMap<AbsolutePath, File>,
    deletes: BTreeSet<AbsolutePath>,
    unchanged: BTreeSet<AbsolutePath>,
}

impl RestorePlan {
    const FORMAT: &str = "TMD750HR";

    /// Compares the current files with those of a backup. When there are no
    /// current files, the plan writes all files of the backup.
    #[must_use]
    pub fn new(backup: &Backup, current: &Backup) -> Self {
        let mut plan = Self {
            writes: backup.files.clone(),
            deletes: BTreeSet::new(),
            unchanged: BTreeSet::new(),
        };
        for (path, file) in &current.files {
            if backup.files.get(path) == Some(file) {
                let _same = plan.writes.remove(path);
                let _new = plan.unchanged.insert(path.clone());
            } else if !backup.files.contains_key(path) {
                let _new = plan.deletes.insert(path.clone());
            }
        }
        plan
    }

    /// The files to write: those that are missing or not the same.
    #[must_use]
    pub const fn writes(&self) -> &BTreeMap<AbsolutePath, File> {
        &self.writes
    }

    /// The files to delete: those that the backup does not have.
    #[must_use]
    pub const fn deletes(&self) -> &BTreeSet<AbsolutePath> {
        &self.deletes
    }

    /// The files that are the same as in the backup.
    #[must_use]
    pub const fn unchanged(&self) -> &BTreeSet<AbsolutePath> {
        &self.unchanged
    }

    /// The paths of the files to write and to delete.
    pub fn changes(&self) -> impl Iterator<Item = &AbsolutePath> {
        self.writes.keys().chain(&self.deletes)
    }

    /// Makes the changes in `current`, a copy of the files.
    pub fn apply(&self, current: &mut Backup) {
        current
            .files
            .retain(|path, _file| !self.deletes.contains(path));
        current.files.extend(self.writes.clone());
    }

    /// Reads the binary form of a plan.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Backup::from_bytes`], [`Error::Duplicate`] also
    /// when a path is in two lists.
    pub fn from_bytes(data: &[u8]) -> Result<Self, Error> {
        decode(Self::FORMAT, data)
    }

    /// Writes the binary form of the plan.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        encode(Self::FORMAT, self)
    }
}

impl Binary for RestorePlan {
    fn write(&self, data: &mut Vec<u8>) {
        self.writes.write(data);
        self.deletes.write(data);
        self.unchanged.write(data);
    }

    fn read(data: &mut &[u8]) -> Result<Self, Error> {
        let plan = Self {
            writes: Binary::read(data)?,
            deletes: Binary::read(data)?,
            unchanged: Binary::read(data)?,
        };
        let twice = plan
            .changes()
            .find(|path| plan.unchanged.contains(path))
            .or_else(|| {
                plan.deletes
                    .iter()
                    .find(|path| plan.writes.contains_key(path))
            });
        if let Some(path) = twice {
            let name = path.to_string();
            return Err(Error::Duplicate { name });
        }
        Ok(plan)
    }
}

#[cfg(test)]
mod tests;
