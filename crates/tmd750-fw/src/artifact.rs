//! Lists of firmware files with their digests: manifests.
//!
//! A [`FirmwareSet`] names files below one directory, each with its length, its
//! SHA-256 digest and where it came from. [`FirmwareSet::store`] saves it as
//! JSON, and [`FirmwareSet::verify`] compares the files with it later.
//!
//! The directory is trusted; it can be a symbolic link. Nothing on the way from
//! it to a file can be one: that is [`ArtifactError::InvalidPath`]. A file is
//! hashed as it is stored, so the digest of a gzip-compressed image is that of
//! the compressed file.
//!
//! ```
//! use tmd750_fw::artifact::{Artifact, ArtifactKind, ArtifactOrigin, FirmwareSet};
//! use tmd750_fw::release::FirmwareVersion;
//!
//! let directory = tempfile::tempdir()?;
//! let root = directory.path();
//! std::fs::write(root.join("kernel"), b"synthetic input")?;
//!
//! let mut set = FirmwareSet::new(FirmwareVersion::V102);
//! let origin = ArtifactOrigin::Synthetic;
//! set.insert(Artifact::from_file(root, ArtifactKind::Kernel, "kernel", origin)?)?;
//! set.store(&root.join("manifest.json"))?;
//!
//! let verified = FirmwareSet::load(&root.join("manifest.json"))?.verify(root)?;
//! let kernel = verified.get(ArtifactKind::Kernel).ok_or("no kernel")?;
//! assert_eq!(kernel.digest().length, 15);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;

use checked_newtype::checked_string_traits;
use durable_file::Access;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::firmware::PartitionNumber;
use crate::release::FirmwareVersion;
use crate::{FileError, hex};

/// Version of the JSON format, the only one that is written and read.
const MANIFEST_VERSION: u32 = 1;

/// Length in bytes above which a manifest is neither written nor read.
const MAX_MANIFEST_BYTES: usize = 1_048_576;

/// A SHA-256 digest. Its text form has 64 hexadecimal digits, which `Display`
/// writes in lower case and `FromStr` reads in either case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Sha256Digest([u8; 32]);

impl Sha256Digest {
    /// Take the bytes of a digest.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for Sha256Digest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&hex::encode(&self.0))
    }
}

impl FromStr for Sha256Digest {
    type Err = ArtifactError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        // In 64 bytes, a prefix or white space leaves too few digits.
        Some(text)
            .filter(|text| text.len() == 64)
            .and_then(|text| hex::decode(text).ok()?.try_into().ok())
            .map(Self)
            .ok_or_else(|| ArtifactError::InvalidDigest(text.to_owned()))
    }
}

impl From<Sha256Digest> for String {
    fn from(digest: Sha256Digest) -> Self {
        digest.to_string()
    }
}

impl TryFrom<String> for Sha256Digest {
    type Error = ArtifactError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

/// The path of a file below the directory of a manifest.
///
/// The names in it are separated by `/`, on Windows too. It is UTF-8 text
/// without a backslash, a colon and a NUL character, does not start or end with
/// `/`, and has no empty name, no `.` and no `..`.
///
/// ```
/// use tmd750_fw::artifact::ArtifactPath;
///
/// let path = ArtifactPath::new("partitions/rootfs.img")?;
/// assert_eq!(path.as_str(), "partitions/rootfs.img");
/// assert!(ArtifactPath::new("../rootfs.img").is_err());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ArtifactPath(String);

impl ArtifactPath {
    /// Take a path. The file need not exist.
    ///
    /// # Errors
    /// Returns [`ArtifactError::InvalidPath`] when `path` does not have the form
    /// that [`ArtifactPath`] describes.
    pub fn new(path: impl AsRef<Path>) -> Result<Self, ArtifactError> {
        let path = path.as_ref();
        let Some(text) = path.to_str() else {
            return Err(ArtifactError::InvalidPath(path.to_path_buf()));
        };
        Self::validate(text)?;
        Ok(Self(text.to_owned()))
    }

    fn validate(text: &str) -> Result<(), ArtifactError> {
        let invalid = || ArtifactError::InvalidPath(PathBuf::from(text));
        if text.is_empty()
            || text.contains('\0')
            || text.contains('\\')
            || text.contains(':')
            || text.starts_with('/')
            || text.ends_with('/')
        {
            return Err(invalid());
        }
        for component in text.split('/') {
            if component.is_empty() || component == "." || component == ".." {
                return Err(invalid());
            }
        }
        let path = Path::new(text);
        if path.is_absolute()
            || !path
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
        {
            return Err(invalid());
        }
        Ok(())
    }

    /// The path as text.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// The path as a [`Path`].
    #[must_use]
    pub fn as_path(&self) -> &Path {
        Path::new(self.0.as_str())
    }
}

checked_string_traits!(ArtifactPath, ArtifactError);

/// What a file in a [`FirmwareSet`] is. A set has at most one file of each
/// kind.
///
/// `Display` writes a name for a person, such as `partition 6` or
/// `1.02 release`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    /// Image of a partition of the operation panel.
    Partition(PartitionNumber),
    /// Release file of firmware 1.02. Only a set of version 1.02 can have one.
    V102Release,
    /// Update archive of firmware 1.03. Only a set of version 1.03 can have one.
    V103Archive,
    /// Image of the root filesystem.
    Rootfs,
    /// Deck image: the firmware of the main unit with its header.
    Deck,
    /// Linux kernel.
    Kernel,
    /// Device tree of the kernel.
    Dtb,
    /// Boot image (FIP) with TF-A, OP-TEE and U-Boot.
    Fip,
    /// Main program of the operation panel.
    LinuxHead,
}

impl fmt::Display for ArtifactKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Partition(number) => return write!(formatter, "partition {number}"),
            Self::V102Release => "1.02 release",
            Self::V103Archive => "1.03 archive",
            Self::Rootfs => "root filesystem",
            Self::Deck => "deck image",
            Self::Kernel => "kernel",
            Self::Dtb => "device tree",
            Self::Fip => "boot image",
            Self::LinuxHead => "Linux head",
        })
    }
}

/// Where a file came from. This is a statement of whoever made the manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactOrigin {
    /// Made up, without firmware.
    Synthetic,
    /// Published by the manufacturer.
    Factory,
    /// Read from a radio.
    Capture,
}

/// Length and SHA-256 digest of a file as it is stored. A gzip-compressed file
/// is not decompressed.
///
/// `Display` writes them as `bytes=15 sha256=…`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDigest {
    /// Length in bytes.
    pub length: u64,
    /// SHA-256 digest of the bytes.
    pub sha256: Sha256Digest,
}

impl fmt::Display for ArtifactDigest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "bytes={} sha256={}", self.length, self.sha256)
    }
}

impl ArtifactDigest {
    /// Length and digest of bytes in memory.
    #[must_use]
    pub fn of_bytes(data: &[u8]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(data);
        let digest: [u8; 32] = hasher.finalize().into();
        Self {
            length: u64::try_from(data.len()).unwrap_or(u64::MAX),
            sha256: Sha256Digest(digest),
        }
    }

    /// Length and digest of a file.
    ///
    /// # Errors
    /// Returns [`ArtifactError::MissingFile`] when there is no file,
    /// [`ArtifactError::InvalidPath`] when `path` is no regular file, and
    /// [`ArtifactError::Io`] when it cannot be read.
    pub fn of_file(path: &Path) -> Result<Self, ArtifactError> {
        Self::of_reader(open_file(path)?).map_err(|error| io_error(path, error))
    }

    /// Length and digest of everything that `reader` gives.
    ///
    /// # Errors
    /// Returns the error of the reader.
    pub fn of_reader(mut reader: impl Read) -> io::Result<Self> {
        let mut hasher = Sha256::new();
        let mut length = 0_u64;
        let mut buffer = [0_u8; 16_384];
        loop {
            let read = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            let chunk = buffer
                .get(..read)
                .ok_or_else(|| io::Error::other("read length exceeds buffer"))?;
            hasher.update(chunk);
            length = length.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
        }
        let digest: [u8; 32] = hasher.finalize().into();
        Ok(Self {
            length,
            sha256: Sha256Digest(digest),
        })
    }

    /// Compare a file with this length and digest.
    ///
    /// # Errors
    /// Returns the errors of [`Self::of_file`], and [`ArtifactError::Mismatch`]
    /// when the file is another one.
    pub fn verify_file(&self, path: &Path) -> Result<(), ArtifactError> {
        let actual = Self::of_file(path)?;
        if actual != *self {
            return Err(ArtifactError::Mismatch(path.to_path_buf(), *self, actual));
        }
        Ok(())
    }
}

/// One file in a [`FirmwareSet`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    kind: ArtifactKind,
    path: ArtifactPath,
    digest: ArtifactDigest,
    origin: ArtifactOrigin,
}

impl Artifact {
    /// Compute the digest of the file at `path` below the directory `root`.
    ///
    /// # Errors
    /// Returns [`ArtifactError::InvalidPath`] when `path` does not have the form
    /// of an [`ArtifactPath`] or leads through a symbolic link, and the errors of
    /// [`ArtifactDigest::of_file`].
    pub fn from_file(
        root: &Path,
        kind: ArtifactKind,
        path: impl AsRef<Path>,
        origin: ArtifactOrigin,
    ) -> Result<Self, ArtifactError> {
        let path = ArtifactPath::new(path)?;
        let digest = ArtifactDigest::of_file(&project_path(root, &path)?)?;
        Ok(Self {
            kind,
            path,
            digest,
            origin,
        })
    }

    /// What the file is.
    #[must_use]
    pub const fn kind(&self) -> ArtifactKind {
        self.kind
    }

    /// Path below the directory of the manifest.
    #[must_use]
    pub const fn path(&self) -> &ArtifactPath {
        &self.path
    }

    /// Length and digest that the file must have.
    #[must_use]
    pub const fn digest(&self) -> ArtifactDigest {
        self.digest
    }

    /// Where the file came from.
    #[must_use]
    pub const fn origin(&self) -> ArtifactOrigin {
        self.origin
    }
}

/// A manifest: the files of one firmware version. The
/// [module](crate::artifact) shows how to make and use one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmwareSet {
    version: FirmwareVersion,
    artifacts: BTreeMap<ArtifactKind, Artifact>,
}

impl FirmwareSet {
    /// A manifest without files.
    #[must_use]
    pub const fn new(version: FirmwareVersion) -> Self {
        Self {
            version,
            artifacts: BTreeMap::new(),
        }
    }

    /// The firmware version.
    #[must_use]
    pub const fn version(&self) -> FirmwareVersion {
        self.version
    }

    /// Add a file.
    ///
    /// # Errors
    /// Returns [`ArtifactError::DuplicateArtifact`] when the set has a file of
    /// this kind with the same digest, [`ArtifactError::ConflictingArtifact`]
    /// when it has one with another digest or when this version has no such file,
    /// and [`ArtifactError::InvalidPath`] when a file of another kind has the
    /// same path.
    pub fn insert(&mut self, artifact: Artifact) -> Result<(), ArtifactError> {
        ensure_kind_allowed(self.version, artifact.kind())?;
        if let Some(existing) = self.artifacts.get(&artifact.kind()) {
            if existing.digest() == artifact.digest() {
                return Err(ArtifactError::DuplicateArtifact(artifact.kind()));
            }
            return Err(ArtifactError::ConflictingArtifact(artifact.kind()));
        }
        if self
            .artifacts
            .values()
            .any(|existing| existing.path() == artifact.path())
        {
            return Err(ArtifactError::InvalidPath(
                artifact.path().as_path().to_path_buf(),
            ));
        }
        let _previous = self.artifacts.insert(artifact.kind(), artifact);
        Ok(())
    }

    /// The files, sorted by kind.
    pub fn iter(&self) -> std::collections::btree_map::Values<'_, ArtifactKind, Artifact> {
        self.artifacts.values()
    }

    /// Read all files below the directory `root` and compare them with their
    /// digests.
    ///
    /// # Errors
    /// Returns [`ArtifactError::EmptyManifest`] when the set has no file,
    /// [`ArtifactError::InvalidPath`] when a path leads through a symbolic link,
    /// and the errors of [`ArtifactDigest::verify_file`] for the first file that is
    /// not as the set says.
    pub fn verify(&self, root: &Path) -> Result<VerifiedSet, ArtifactError> {
        if self.artifacts.is_empty() {
            return Err(ArtifactError::EmptyManifest);
        }
        let mut artifacts = Vec::with_capacity(self.artifacts.len());
        for artifact in self.artifacts.values() {
            let resolved = project_path(root, artifact.path())?;
            artifact.digest().verify_file(&resolved)?;
            artifacts.push(VerifiedArtifact {
                kind: artifact.kind(),
                path: artifact.path().clone(),
                resolved,
                digest: artifact.digest(),
                origin: artifact.origin(),
            });
        }
        Ok(VerifiedSet {
            version: self.version,
            artifacts,
        })
    }

    /// Write the manifest to a new file.
    ///
    /// The file gets its name when it is complete and on the disk.
    ///
    /// # Errors
    /// Returns [`ArtifactError::ManifestTooLarge`] above 1 MiB, and
    /// [`ArtifactError::Save`] when the file exists, when its directory does not,
    /// or when it cannot be written.
    pub fn store(&self, path: &Path) -> Result<(), ArtifactError> {
        let manifest = ManifestFile {
            manifest_version: MANIFEST_VERSION,
            firmware_version: self.version.label().to_owned(),
            artifacts: self.artifacts.values().cloned().collect(),
        };
        let text = serde_json::to_string_pretty(&manifest).map_err(ArtifactError::from)?;
        if text.len() > MAX_MANIFEST_BYTES {
            return Err(ArtifactError::ManifestTooLarge {
                length: text.len(),
                limit: MAX_MANIFEST_BYTES,
            });
        }
        durable_file::create_new(path, text, Access::Standard)?;
        Ok(())
    }

    /// Read a manifest. The files in it are not read.
    ///
    /// # Errors
    /// Returns [`ArtifactError::MissingFile`], [`ArtifactError::InvalidPath`] or
    /// [`ArtifactError::Io`] when `path` cannot be read as a file with UTF-8
    /// text, [`ArtifactError::ManifestTooLarge`] above 1 MiB,
    /// [`ArtifactError::UnsupportedManifestVersion`] for another version of the
    /// format than 1, [`ArtifactError::MalformedManifest`] for other JSON than
    /// [`Self::store`] writes, and the errors of [`Self::insert`].
    pub fn load(path: &Path) -> Result<Self, ArtifactError> {
        let file = open_file(path)?;
        let mut bytes = Vec::new();
        let limit = u64::try_from(MAX_MANIFEST_BYTES)
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        let _read = file
            .take(limit)
            .read_to_end(&mut bytes)
            .map_err(|error| io_error(path, error))?;
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ArtifactError::ManifestTooLarge {
                length: bytes.len(),
                limit: MAX_MANIFEST_BYTES,
            });
        }
        let text = String::from_utf8(bytes)
            .map_err(|error| io_error(path, io::Error::new(io::ErrorKind::InvalidData, error)))?;
        let envelope: ManifestVersion = serde_json::from_str(&text)
            .map_err(|error| ArtifactError::MalformedManifest(error.to_string()))?;
        if envelope.manifest_version != MANIFEST_VERSION {
            return Err(ArtifactError::UnsupportedManifestVersion(
                envelope.manifest_version,
                MANIFEST_VERSION,
            ));
        }
        let manifest: ManifestFile = serde_json::from_str(&text)
            .map_err(|error| ArtifactError::MalformedManifest(error.to_string()))?;
        let mut set = Self::new(parse_version(&manifest.firmware_version)?);
        for artifact in manifest.artifacts {
            set.insert(artifact)?;
        }
        Ok(set)
    }
}

impl<'a> IntoIterator for &'a FirmwareSet {
    type Item = &'a Artifact;
    type IntoIter = std::collections::btree_map::Values<'a, ArtifactKind, Artifact>;

    fn into_iter(self) -> Self::IntoIter {
        self.artifacts.values()
    }
}

/// The files of a [`FirmwareSet`] that had their digests when they were read.
///
/// The paths in it lead to the files themselves. Keep the directory as it is
/// while you use them, and check a copy again with
/// [`ArtifactDigest::verify_file`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSet {
    version: FirmwareVersion,
    artifacts: Vec<VerifiedArtifact>,
}

impl VerifiedSet {
    /// The firmware version.
    #[must_use]
    pub const fn version(&self) -> FirmwareVersion {
        self.version
    }

    /// Number of files.
    #[must_use]
    pub const fn count(&self) -> usize {
        self.artifacts.len()
    }

    /// The file of a kind.
    #[must_use]
    pub fn get(&self, kind: ArtifactKind) -> Option<&VerifiedArtifact> {
        self.artifacts
            .iter()
            .find(|artifact| artifact.kind() == kind)
    }

    /// The files, sorted by kind.
    pub fn iter(&self) -> std::slice::Iter<'_, VerifiedArtifact> {
        self.artifacts.iter()
    }
}

impl<'a> IntoIterator for &'a VerifiedSet {
    type Item = &'a VerifiedArtifact;
    type IntoIter = std::slice::Iter<'a, VerifiedArtifact>;

    fn into_iter(self) -> Self::IntoIter {
        self.artifacts.iter()
    }
}

/// One file of a [`VerifiedSet`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedArtifact {
    kind: ArtifactKind,
    path: ArtifactPath,
    resolved: PathBuf,
    digest: ArtifactDigest,
    origin: ArtifactOrigin,
}

impl VerifiedArtifact {
    /// What the file is.
    #[must_use]
    pub const fn kind(&self) -> ArtifactKind {
        self.kind
    }

    /// Path below the directory of the manifest.
    #[must_use]
    pub const fn path(&self) -> &ArtifactPath {
        &self.path
    }

    /// Path of the file, starting with the directory that was given.
    #[must_use]
    pub fn resolved_path(&self) -> &Path {
        &self.resolved
    }

    /// Length and digest of the file.
    #[must_use]
    pub const fn digest(&self) -> ArtifactDigest {
        self.digest
    }

    /// Where the file came from.
    #[must_use]
    pub const fn origin(&self) -> ArtifactOrigin {
        self.origin
    }
}

/// Why a manifest or one of its files was refused.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ArtifactError {
    /// A file could not be read, or a manifest is no UTF-8 text.
    #[error(transparent)]
    Io(#[from] FileError),
    /// There is no such file.
    #[error("missing file: {0:?}")]
    MissingFile(PathBuf),
    /// The text is no SHA-256 digest of 64 hexadecimal digits.
    #[error("invalid SHA-256 digest: {0}")]
    InvalidDigest(String),
    /// The path does not have the form of an [`ArtifactPath`], leads through a
    /// symbolic link, is not that of a regular file, or belongs to a file of
    /// another kind already.
    #[error("invalid path: {0:?}")]
    InvalidPath(PathBuf),
    /// The set has a file of this kind with the same digest.
    #[error("duplicate artifact identity for {0}")]
    DuplicateArtifact(ArtifactKind),
    /// The set has a file of this kind with another digest, or its firmware
    /// version has no such file.
    #[error("conflicting artifact identity for {0}")]
    ConflictingArtifact(ArtifactKind),
    /// The set has no file to verify.
    #[error("manifest declares no artifacts")]
    EmptyManifest,
    /// The manifest is too long.
    #[error("manifest is {length} bytes, limit is {limit} bytes")]
    ManifestTooLarge {
        /// Length in bytes. When a file is read, reading stops one byte above
        /// the limit.
        length: usize,
        /// The limit in bytes.
        limit: usize,
    },
    /// A file does not have the digest that it must have, which is the first of
    /// the two.
    #[error("digest mismatch at {0:?}: expected {1}, got {2}")]
    Mismatch(PathBuf, ArtifactDigest, ArtifactDigest),
    /// A new file or its directory could not be saved.
    /// [`durable_file::Error::took_effect`] tells whether it is there all the
    /// same.
    #[error(transparent)]
    Save(#[from] durable_file::Error),
    /// The JSON is malformed or has unknown fields, or a path, a digest or a
    /// firmware version in it is not valid.
    #[error("malformed manifest: {0}")]
    MalformedManifest(String),
    /// The manifest has another version, the first number, than the one that
    /// this crate reads, the second number.
    #[error("unsupported manifest version {0}, expected {1}")]
    UnsupportedManifestVersion(u32, u32),
    /// The manifest could not be written as JSON.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    manifest_version: u32,
    firmware_version: String,
    artifacts: Vec<Artifact>,
}

#[derive(Debug, Deserialize)]
struct ManifestVersion {
    manifest_version: u32,
}

fn parse_version(label: &str) -> Result<FirmwareVersion, ArtifactError> {
    if label == FirmwareVersion::V102.label() {
        Ok(FirmwareVersion::V102)
    } else if label == FirmwareVersion::V103.label() {
        Ok(FirmwareVersion::V103)
    } else {
        Err(ArtifactError::MalformedManifest(format!(
            "unknown firmware version {label:?}"
        )))
    }
}

const fn ensure_kind_allowed(
    version: FirmwareVersion,
    kind: ArtifactKind,
) -> Result<(), ArtifactError> {
    if matches!(
        (version, kind),
        (FirmwareVersion::V102, ArtifactKind::V103Archive)
            | (FirmwareVersion::V103, ArtifactKind::V102Release)
    ) {
        return Err(ArtifactError::ConflictingArtifact(kind));
    }
    Ok(())
}

/// The path of `relative` below `root`, unless something below `root` on the
/// way to it is a symbolic link.
fn project_path(root: &Path, relative: &ArtifactPath) -> Result<PathBuf, ArtifactError> {
    let mut path = root.to_owned();
    for part in relative.as_path().components() {
        path.push(part);
        if path.is_symlink() {
            return Err(ArtifactError::InvalidPath(path));
        }
    }
    Ok(path)
}

fn open_file(path: &Path) -> Result<File, ArtifactError> {
    if path.exists() && !path.is_file() {
        return Err(ArtifactError::InvalidPath(path.to_owned()));
    }
    File::open(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            ArtifactError::MissingFile(path.to_path_buf())
        } else {
            io_error(path, error)
        }
    })
}

fn io_error(path: &Path, source: io::Error) -> ArtifactError {
    FileError::new(path, source).into()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn write_file(
        root: &Path,
        relative: &str,
        data: &[u8],
    ) -> Result<ArtifactDigest, Box<dyn std::error::Error>> {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, data)?;
        Ok(ArtifactDigest::of_bytes(data))
    }

    /// An entry for a file that need not exist.
    fn entry(
        kind: ArtifactKind,
        path: impl AsRef<Path>,
        digest: ArtifactDigest,
        origin: ArtifactOrigin,
    ) -> Result<Artifact, ArtifactError> {
        Ok(Artifact {
            kind,
            path: ArtifactPath::new(path)?,
            digest,
            origin,
        })
    }

    /// Whether `result` failed because a new file could not be saved, and why.
    fn not_saved<T>(result: &Result<T, ArtifactError>) -> Option<io::ErrorKind> {
        match result {
            Err(ArtifactError::Save(error)) => Some(error.kind()),
            _ => None,
        }
    }

    fn manifest_text(path: &str) -> Result<String, Box<dyn std::error::Error>> {
        let digest = ArtifactDigest::of_bytes(b"test");
        let value = serde_json::json!({
            "manifest_version": MANIFEST_VERSION,
            "firmware_version": "v102",
            "artifacts": [{
                "kind": "rootfs",
                "path": path,
                "digest": digest,
                "origin": "synthetic"
            }]
        });
        Ok(serde_json::to_string_pretty(&value)?)
    }

    #[test]
    fn a_digest_is_64_digits() -> TestResult {
        let text = "0123456789abcdef".repeat(4);
        for digits in [text.clone(), text.to_uppercase()] {
            let digest: Sha256Digest = digits.parse()?;
            assert_eq!(digest.to_string(), text, "digits {digits}");
        }
        let digits = text.get(..62).ok_or("62 digits")?;
        for other in [
            digits.to_owned(),
            format!("0x{digits}"),
            format!(" {digits}\n"),
            format!("{digits}0g"),
            format!("0x{text}"),
            format!(" {text}"),
        ] {
            assert!(
                matches!(
                    other.parse::<Sha256Digest>(),
                    Err(ArtifactError::InvalidDigest(text)) if text == other
                ),
                "accepted {other:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn messages_name_a_partition_by_its_number_and_a_digest_by_its_digits() -> TestResult {
        let partition = ArtifactKind::Partition(PartitionNumber::new(6)?);
        assert_eq!(
            ArtifactError::DuplicateArtifact(partition).to_string(),
            "duplicate artifact identity for partition 6",
            "partition number"
        );
        let [expected, actual] = [[0x0F; 32], [0xF0; 32]].map(|sha256| ArtifactDigest {
            length: 9,
            sha256: Sha256Digest::from_bytes(sha256),
        });
        assert_eq!(
            ArtifactError::Mismatch("p6.img".into(), expected, actual).to_string(),
            format!(
                "digest mismatch at \"p6.img\": expected bytes=9 sha256={}, got bytes=9 sha256={}",
                "0f".repeat(32),
                "f0".repeat(32)
            ),
            "both digests"
        );
        Ok(())
    }

    #[test]
    fn partition_and_manifest_round_trip() -> TestResult {
        assert!(
            matches!(
                PartitionNumber::new(0),
                Err(crate::firmware::FirmwareError::InvalidPartitionNumber(0))
            ),
            "zero rejected"
        );
        assert!(
            matches!(
                PartitionNumber::new(21),
                Err(crate::firmware::FirmwareError::InvalidPartitionNumber(21))
            ),
            "21 rejected"
        );
        let kind = ArtifactKind::Partition(PartitionNumber::new(6)?);
        let json = serde_json::to_string(&kind)?;
        assert_eq!(json, "{\"partition\":6}", "partition kind JSON");
        assert_eq!(
            serde_json::from_str::<ArtifactKind>(&json)?,
            kind,
            "partition round trip"
        );
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let archive = write_file(root, "partitions/archive.bin", b"archive")?;
        let rootfs = write_file(root, "partitions/rootfs.img", b"rootfs")?;
        let mut set = FirmwareSet::new(FirmwareVersion::V103);
        set.insert(entry(
            ArtifactKind::V103Archive,
            "partitions/archive.bin",
            archive,
            ArtifactOrigin::Factory,
        )?)?;
        set.insert(entry(
            ArtifactKind::Rootfs,
            "partitions/rootfs.img",
            rootfs,
            ArtifactOrigin::Capture,
        )?)?;
        let manifest = root.join("manifest.json");
        set.store(&manifest)?;
        let loaded = FirmwareSet::load(&manifest)?;
        assert_eq!(loaded, set, "manifest round trip");
        assert_eq!(loaded.version(), FirmwareVersion::V103, "version preserved");
        let verified = loaded.verify(root)?;
        assert_eq!(verified.count(), 2, "verified artifact count");
        Ok(())
    }

    #[test]
    fn a_set_has_one_file_of_a_kind_and_of_a_path() -> TestResult {
        let [a, b] = [b"a", b"b"].map(|data| ArtifactDigest::of_bytes(data));
        let origin = ArtifactOrigin::Factory;
        let deck = entry(ArtifactKind::Deck, "deck.bin", a, origin)?;
        let mut set = FirmwareSet::new(FirmwareVersion::V102);
        set.insert(deck.clone())?;
        let again = set.insert(deck.clone());
        assert!(
            matches!(
                again,
                Err(ArtifactError::DuplicateArtifact(ArtifactKind::Deck))
            ),
            "the same file: {again:?}"
        );
        let other = set.insert(entry(ArtifactKind::Deck, "deck2.bin", b, origin)?);
        assert!(
            matches!(
                other,
                Err(ArtifactError::ConflictingArtifact(ArtifactKind::Deck))
            ),
            "another file of the kind: {other:?}"
        );
        let taken = set.insert(entry(ArtifactKind::Kernel, "deck.bin", b, origin)?);
        assert!(
            matches!(&taken, Err(ArtifactError::InvalidPath(path)) if path == Path::new("deck.bin")),
            "another kind at the path: {taken:?}"
        );
        let kernel = entry(ArtifactKind::Kernel, "kernel.bin", a, origin)?;
        set.insert(kernel.clone())?;
        let files: Vec<_> = set.iter().collect();
        assert_eq!(files, [&deck, &kernel], "the refused files are not there");
        assert_eq!((&set).into_iter().count(), 2, "set into iterator");
        Ok(())
    }

    #[test]
    fn a_set_has_only_the_release_of_its_version() -> TestResult {
        let digest = ArtifactDigest::of_bytes(b"release");
        for (version, own, other) in [
            (
                FirmwareVersion::V102,
                ArtifactKind::V102Release,
                ArtifactKind::V103Archive,
            ),
            (
                FirmwareVersion::V103,
                ArtifactKind::V103Archive,
                ArtifactKind::V102Release,
            ),
        ] {
            let mut set = FirmwareSet::new(version);
            let result = set.insert(entry(other, "file", digest, ArtifactOrigin::Factory)?);
            assert!(
                matches!(result, Err(ArtifactError::ConflictingArtifact(kind)) if kind == other),
                "{other} in a set of {version}: {result:?}"
            );
            set.insert(entry(own, "file", digest, ArtifactOrigin::Factory)?)?;
        }
        Ok(())
    }

    #[test]
    fn malformed_manifests() -> TestResult {
        let a = ArtifactDigest::of_bytes(b"a");
        let b = ArtifactDigest::of_bytes(b"b");
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let path = root.join("manifest.json");
        fs::write(&path, "{not json")?;
        assert!(
            matches!(
                FirmwareSet::load(&path),
                Err(ArtifactError::MalformedManifest(_))
            ),
            "malformed JSON rejected"
        );
        fs::write(
            &path,
            r#"{"manifest_version":2,"firmware_version":"v102","artifacts":[]}"#,
        )?;
        assert!(
            matches!(
                FirmwareSet::load(&path),
                Err(ArtifactError::UnsupportedManifestVersion(
                    2,
                    MANIFEST_VERSION
                ))
            ),
            "unsupported version rejected"
        );
        fs::write(
            &path,
            r#"{"manifest_version":1,"firmware_version":"v999","artifacts":[]}"#,
        )?;
        assert!(
            matches!(
                FirmwareSet::load(&path),
                Err(ArtifactError::MalformedManifest(_))
            ),
            "unknown firmware version rejected"
        );
        let conflict = serde_json::json!({
            "manifest_version": 1,
            "firmware_version": "v102",
            "artifacts": [
                {"kind": "deck", "path": "deck.bin", "digest": a, "origin": "factory"},
                {"kind": "deck", "path": "deck2.bin", "digest": b, "origin": "capture"}
            ]
        });
        fs::write(&path, conflict.to_string())?;
        assert!(
            matches!(
                FirmwareSet::load(&path),
                Err(ArtifactError::ConflictingArtifact(ArtifactKind::Deck))
            ),
            "conflicting manifest rejected"
        );
        let bad_partition = r#"{"manifest_version":1,"firmware_version":"v102","artifacts":[{"kind":{"partition":0},"path":"p.img","digest":{"length":0,"sha256":"0000000000000000000000000000000000000000000000000000000000000000"},"origin":"factory"}]}"#;
        fs::write(&path, bad_partition)?;
        assert!(
            matches!(
                FirmwareSet::load(&path),
                Err(ArtifactError::MalformedManifest(_))
            ),
            "invalid partition rejected"
        );
        let bad_path = serde_json::json!({
            "manifest_version": 1,
            "firmware_version": "v102",
            "artifacts": [
                {"kind": "deck", "path": "../deck.bin", "digest": a, "origin": "factory"}
            ]
        });
        fs::write(&path, bad_path.to_string())?;
        assert!(
            matches!(
                FirmwareSet::load(&path),
                Err(ArtifactError::MalformedManifest(_))
            ),
            "invalid path rejected by serde"
        );
        Ok(())
    }

    #[test]
    fn an_empty_set_cannot_be_verified() -> TestResult {
        let dir = tempfile::tempdir()?;
        let empty = FirmwareSet::new(FirmwareVersion::V102);
        for root in [dir.path().to_owned(), dir.path().join("absent")] {
            let result = empty.verify(&root);
            assert!(
                matches!(result, Err(ArtifactError::EmptyManifest)),
                "{}: {result:?}",
                root.display()
            );
        }
        Ok(())
    }

    #[test]
    fn files_are_verified_by_their_content() -> TestResult {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let digest = write_file(root, "rootfs.img", b"rootfs")?;
        let origin = ArtifactOrigin::Factory;
        let mut set = FirmwareSet::new(FirmwareVersion::V102);
        set.insert(entry(ArtifactKind::Rootfs, "rootfs.img", digest, origin)?)?;
        let verified = set.verify(root)?;
        assert_eq!(
            verified.version(),
            FirmwareVersion::V102,
            "verified version"
        );
        assert_eq!(verified.count(), 1, "verified count");
        let rootfs = verified
            .get(ArtifactKind::Rootfs)
            .ok_or("verified rootfs absent")?;
        assert_eq!(rootfs.kind(), ArtifactKind::Rootfs, "verified kind");
        assert_eq!(
            rootfs.path().as_str(),
            "rootfs.img",
            "verified relative path"
        );
        let expected_path = root.join("rootfs.img");
        assert_eq!(
            rootfs.resolved_path(),
            expected_path.as_path(),
            "verified resolved path"
        );
        assert_eq!(rootfs.digest(), digest, "verified digest");
        assert_eq!(rootfs.origin(), origin, "verified origin");
        assert_eq!(verified.get(ArtifactKind::Deck), None, "another kind");
        assert_eq!(verified.iter().count(), 1, "iterator count");
        assert_eq!((&verified).into_iter().count(), 1, "into iterator count");
        fs::write(root.join("rootfs.img"), b"rootfx")?;
        assert!(
            matches!(set.verify(root), Err(ArtifactError::Mismatch(..))),
            "digest mismatch detected"
        );
        fs::remove_file(root.join("rootfs.img"))?;
        assert!(
            matches!(set.verify(root), Err(ArtifactError::MissingFile(_))),
            "missing file detected"
        );
        Ok(())
    }

    #[test]
    fn manifest_size_limit_matches_encoded_json() -> TestResult {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let digest = ArtifactDigest::of_bytes(b"test");
        let base = manifest_text("")?.len();
        let exact_path = "a".repeat(MAX_MANIFEST_BYTES - base);
        let exact_text = manifest_text(&exact_path)?;
        assert_eq!(
            exact_text.len(),
            MAX_MANIFEST_BYTES,
            "encoded size at limit"
        );
        let mut set = FirmwareSet::new(FirmwareVersion::V102);
        set.insert(entry(
            ArtifactKind::Rootfs,
            exact_path.as_str(),
            digest,
            ArtifactOrigin::Synthetic,
        )?)?;
        let output = root.join("exact.json");
        set.store(&output)?;
        assert_eq!(
            fs::metadata(&output)?.len(),
            u64::try_from(MAX_MANIFEST_BYTES)?,
            "stored size"
        );
        let loaded = FirmwareSet::load(&output)?;
        assert_eq!(loaded, set, "limit manifest round trip");
        let over_path = "a".repeat(MAX_MANIFEST_BYTES - base + 1);
        let over_text = manifest_text(&over_path)?;
        assert_eq!(
            over_text.len(),
            MAX_MANIFEST_BYTES + 1,
            "encoded size over limit"
        );
        let mut over = FirmwareSet::new(FirmwareVersion::V102);
        over.insert(entry(
            ArtifactKind::Rootfs,
            over_path.as_str(),
            digest,
            ArtifactOrigin::Synthetic,
        )?)?;
        let over_output = root.join("over.json");
        let result = over.store(&over_output);
        assert!(
            matches!(
                result,
                Err(ArtifactError::ManifestTooLarge { length, limit })
                    if length == MAX_MANIFEST_BYTES + 1 && limit == MAX_MANIFEST_BYTES
            ),
            "over limit rejected: {result:?}"
        );
        assert!(!over_output.exists(), "no file on over limit");
        Ok(())
    }

    #[test]
    fn manifest_size_counts_json_escaping() -> TestResult {
        let dir = tempfile::tempdir()?;
        let digest = ArtifactDigest::of_bytes(b"test");
        let base = manifest_text("")?.len();
        let quotes = (MAX_MANIFEST_BYTES - base) / 2 + 1;
        let path = "\"".repeat(quotes);
        let text = manifest_text(&path)?;
        assert!(path.len() < MAX_MANIFEST_BYTES, "raw path below limit");
        assert!(text.len() > MAX_MANIFEST_BYTES, "encoded JSON above limit");
        let mut set = FirmwareSet::new(FirmwareVersion::V102);
        set.insert(entry(
            ArtifactKind::Rootfs,
            path.as_str(),
            digest,
            ArtifactOrigin::Synthetic,
        )?)?;
        let output = dir.path().join("escaped.json");
        let result = set.store(&output);
        assert!(
            matches!(result, Err(ArtifactError::ManifestTooLarge { .. })),
            "escaped size rejected: {result:?}"
        );
        assert!(!output.exists(), "no file on escaped over limit");
        Ok(())
    }

    #[test]
    fn manifest_load_enforces_limit_and_reports_path_errors() -> TestResult {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let digest = ArtifactDigest::of_bytes(b"test");
        let mut set = FirmwareSet::new(FirmwareVersion::V102);
        set.insert(entry(
            ArtifactKind::Rootfs,
            "rootfs.img",
            digest,
            ArtifactOrigin::Synthetic,
        )?)?;
        let output = root.join("manifest.json");
        set.store(&output)?;
        let text = fs::read_to_string(&output)?;
        let padding = MAX_MANIFEST_BYTES - text.len();
        let exact = root.join("exact.json");
        let exact_padding = " ".repeat(padding);
        fs::write(&exact, format!("{text}{exact_padding}"))?;
        assert_eq!(FirmwareSet::load(&exact)?, set, "exact limit load");
        let over = root.join("over.json");
        let over_padding = " ".repeat(padding + 1);
        fs::write(&over, format!("{text}{over_padding}"))?;
        let result = FirmwareSet::load(&over);
        assert!(
            matches!(
                result,
                Err(ArtifactError::ManifestTooLarge { length, limit })
                    if length == MAX_MANIFEST_BYTES + 1 && limit == MAX_MANIFEST_BYTES
            ),
            "over limit load: {result:?}"
        );
        let invalid = root.join("invalid.json");
        fs::write(&invalid, [0xff, 0xfe])?;
        let result = FirmwareSet::load(&invalid);
        assert!(
            matches!(&result, Err(ArtifactError::Io(error)) if error.path == invalid),
            "invalid UTF-8 keeps path: {result:?}"
        );
        let missing = root.join("missing.json");
        let result = FirmwareSet::load(&missing);
        assert!(
            matches!(&result, Err(ArtifactError::MissingFile(path)) if path == &missing),
            "missing file reported: {result:?}"
        );
        let future = root.join("future.json");
        fs::write(
            &future,
            r#"{"manifest_version":2,"firmware_version":"v102","artifacts":[],"new_field":true}"#,
        )?;
        let result = FirmwareSet::load(&future);
        assert!(
            matches!(
                result,
                Err(ArtifactError::UnsupportedManifestVersion(
                    2,
                    MANIFEST_VERSION
                ))
            ),
            "future version reported: {result:?}"
        );
        let unknown = root.join("unknown.json");
        fs::write(
            &unknown,
            r#"{"manifest_version":1,"firmware_version":"v102","artifacts":[],"extra":true}"#,
        )?;
        let result = FirmwareSet::load(&unknown);
        assert!(
            matches!(result, Err(ArtifactError::MalformedManifest(_))),
            "unknown field rejected: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn manifest_store_errors_keep_destination() -> TestResult {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let digest = ArtifactDigest::of_bytes(b"test");
        let mut set = FirmwareSet::new(FirmwareVersion::V102);
        set.insert(entry(
            ArtifactKind::Rootfs,
            "rootfs.img",
            digest,
            ArtifactOrigin::Synthetic,
        )?)?;
        let output = root.join("manifest.json");
        fs::write(&output, b"existing")?;
        let result = set.store(&output);
        assert_eq!(
            not_saved(&result),
            Some(io::ErrorKind::AlreadyExists),
            "existing destination rejected: {result:?}"
        );
        assert_eq!(
            fs::read(&output)?,
            b"existing",
            "existing destination preserved"
        );
        let missing_parent = root.join("absent").join("manifest.json");
        let result = set.store(&missing_parent);
        assert_eq!(
            not_saved(&result),
            Some(io::ErrorKind::NotFound),
            "missing parent reported: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn artifact_paths_are_validated_and_round_trip() -> TestResult {
        let unicode = ArtifactPath::new("目录/файл.bin")?;
        assert_eq!(unicode.as_str(), "目录/файл.bin", "unicode path preserved");
        assert_eq!(unicode.as_path(), Path::new("目录/файл.bin"), "path view");
        assert_eq!(unicode.to_string(), "目录/файл.bin", "display text");
        let str_ref: &str = unicode.as_ref();
        assert_eq!(str_ref, "目录/файл.bin", "AsRef<str>");
        let text: String = unicode.clone().into();
        assert_eq!(text, "目录/файл.bin", "owned string");
        let from_string = ArtifactPath::try_from(String::from("目录/файл.bin"))?;
        assert_eq!(from_string, unicode, "TryFrom<String>");
        let from_str = ArtifactPath::try_from("目录/файл.bin")?;
        assert_eq!(from_str, unicode, "TryFrom<&str>");
        let parsed: ArtifactPath = "目录/файл.bin".parse()?;
        assert_eq!(parsed, unicode, "FromStr");
        let json = serde_json::to_string(&unicode)?;
        assert_eq!(json, "\"目录/файл.bin\"", "unicode JSON");
        assert_eq!(
            serde_json::from_str::<ArtifactPath>(&json)?,
            unicode,
            "unicode round trip"
        );
        for invalid in [
            "",
            ".",
            "..",
            "./a",
            "a/./b",
            "a/.",
            "../a",
            "a/../b",
            "a//b",
            "a/",
            "/a",
            "a\0b",
            "C:/a",
            "C:\\a",
            "\\\\server\\share",
            "//server/share",
            "a:b",
        ] {
            let result = ArtifactPath::new(invalid);
            assert!(
                matches!(result, Err(ArtifactError::InvalidPath(_))),
                "invalid path {invalid:?}: {result:?}"
            );
        }
        let bad_json = "\"../escape\"";
        let result = serde_json::from_str::<ArtifactPath>(bad_json);
        assert!(result.is_err(), "serde rejects parent path: {result:?}");
        let non_string = "42";
        let result = serde_json::from_str::<ArtifactPath>(non_string);
        assert!(result.is_err(), "serde rejects non-string: {result:?}");
        Ok(())
    }

    #[test]
    fn an_entry_round_trips_and_its_path_is_checked() -> TestResult {
        let unicode = ArtifactPath::new("目录/файл.bin")?;
        let digest = ArtifactDigest::of_bytes(b"data");
        let artifact = entry(
            ArtifactKind::Rootfs,
            unicode.as_path(),
            digest,
            ArtifactOrigin::Synthetic,
        )?;
        let artifact_json = serde_json::to_string(&artifact)?;
        assert_eq!(
            serde_json::from_str::<Artifact>(&artifact_json)?,
            artifact,
            "artifact round trip"
        );
        let invalid_artifact = serde_json::json!({
            "kind": "rootfs",
            "path": "../escape",
            "digest": digest,
            "origin": "synthetic"
        });
        let result = serde_json::from_value::<Artifact>(invalid_artifact);
        assert!(
            result.is_err(),
            "artifact serde rejects parent path: {result:?}"
        );
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn non_utf8_artifact_path_rejected() -> TestResult {
        use std::os::unix::ffi::OsStringExt;

        let _control = ArtifactPath::new("valid.bin")?;
        let path = PathBuf::from(std::ffi::OsString::from_vec(vec![b'a', 0xff]));
        let result = ArtifactPath::new(&path);
        assert!(
            matches!(&result, Err(ArtifactError::InvalidPath(rejected)) if rejected == &path),
            "non-UTF-8 rejected: {result:?}"
        );
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn project_path_rejects_symlink_components() -> TestResult {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let real = root.join("real");
        fs::create_dir(&real)?;
        fs::write(real.join("rootfs.img"), b"rootfs")?;
        symlink(&real, root.join("link"))?;
        let digest = ArtifactDigest::of_bytes(b"rootfs");
        let mut set = FirmwareSet::new(FirmwareVersion::V102);
        set.insert(entry(
            ArtifactKind::Rootfs,
            "link/rootfs.img",
            digest,
            ArtifactOrigin::Synthetic,
        )?)?;
        let result = set.verify(root);
        assert!(
            matches!(&result, Err(ArtifactError::InvalidPath(path)) if path.ends_with("link")),
            "symlink component rejected: {result:?}"
        );
        let result = Artifact::from_file(
            root,
            ArtifactKind::Rootfs,
            "link/rootfs.img",
            ArtifactOrigin::Synthetic,
        );
        assert!(
            matches!(result, Err(ArtifactError::InvalidPath(_))),
            "from_file rejects symlink: {result:?}"
        );
        symlink(real.join("rootfs.img"), root.join("linked.img"))?;
        let result = Artifact::from_file(
            root,
            ArtifactKind::Rootfs,
            "linked.img",
            ArtifactOrigin::Synthetic,
        );
        assert!(
            matches!(result, Err(ArtifactError::InvalidPath(_))),
            "symlink file rejected: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn a_digest_covers_all_that_a_reader_gives() -> TestResult {
        // Longer than one read, in pieces and with an interruption.
        let data: Vec<u8> = (0..40_000_u32)
            .map(|index| index.to_le_bytes()[0])
            .collect();
        let (first, rest) = data.split_at(7);
        let reader = first.chain(Interrupted(false)).chain(rest);
        assert_eq!(
            ArtifactDigest::of_reader(reader)?,
            ArtifactDigest::of_bytes(&data),
            "digest of the pieces"
        );
        Ok(())
    }

    /// A reader that is interrupted once and then at its end.
    struct Interrupted(bool);

    impl Read for Interrupted {
        fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
            if std::mem::replace(&mut self.0, true) {
                Ok(0)
            } else {
                Err(io::ErrorKind::Interrupted.into())
            }
        }
    }

    #[test]
    fn digest_of_file_and_verify_file() -> TestResult {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("data.bin");
        fs::write(&path, b"data")?;
        let digest = ArtifactDigest::of_file(&path)?;
        assert_eq!(digest.length, 4, "file length");
        assert_eq!(
            digest.sha256,
            ArtifactDigest::of_bytes(b"data").sha256,
            "file digest"
        );
        assert_eq!(digest.sha256.as_bytes().len(), 32, "digest byte accessor");
        digest.verify_file(&path)?;
        fs::write(&path, b"date")?;
        let result = digest.verify_file(&path);
        assert!(
            matches!(result, Err(ArtifactError::Mismatch(..))),
            "mismatch detected: {result:?}"
        );
        Ok(())
    }
}
