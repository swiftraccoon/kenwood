//! What is in a root filesystem of the operation panel, and what differs
//! between two of them.
//!
//! [`Inventory::read`] lists every file of an ext4 image, and
//! [`Inventory::compare`] compares two lists by path: type, permissions, user
//! and group, the SHA-256 digest of a file, and the target of a link. It does
//! not compare hard links, device numbers, ACLs, extended attributes, times and
//! the journal.
//!
//! The program `debugfs` of e2fsprogs reads the image. The caller names it and
//! trusts it. It gets a private copy of the image in a temporary directory and
//! an empty environment, apart from `LC_ALL=C`. The image is not mounted or
//! repaired, and changes that wait in its journal are not applied:
//! [`Geometry::needs_recovery`] tells whether there are any. Names in the image
//! are never used as commands or as paths of the host.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::time::{Duration, Instant};

use crate::artifact::{ArtifactDigest, Sha256Digest};
use crate::release::{FirmwareFile, Part};
#[cfg(unix)]
use crate::util::copy_stream;
use crate::{Error, Result};

/// Length of the output or of the messages of one `debugfs` run in bytes.
const MAX_OUTPUT: u64 = 16 << 20;
/// Number of entries in an inventory.
const MAX_ENTRIES: usize = 100_000;
/// Depth of a directory, with the root at depth 0.
const MAX_DEPTH: usize = 64;
/// Sum of the lengths of files and links over all paths in bytes. A file with
/// two hard links counts twice.
const MAX_LOGICAL_BYTES: u64 = 2 << 30;
/// Length of the target of a link in bytes.
const MAX_LINK_BYTES: u64 = 4096;
/// Time for one `debugfs` run.
const BATCH_TIMEOUT: Duration = Duration::from_secs(60);

fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidInput {
        reason: reason.into(),
    }
}

/// What the superblock of an image says. It tells nothing about the files.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Geometry {
    image_bytes: u64,
    filesystem_bytes: u64,
    block_bytes: u32,
    recorded_errors: u32,
    needs_recovery: bool,
    error_state: bool,
}

impl Geometry {
    /// Length of the image in bytes, with what follows the filesystem.
    #[must_use]
    pub const fn image_bytes(&self) -> u64 {
        self.image_bytes
    }

    /// Length of the filesystem in bytes.
    #[must_use]
    pub const fn filesystem_bytes(&self) -> u64 {
        self.filesystem_bytes
    }

    /// Length of a block in bytes.
    #[must_use]
    pub const fn block_bytes(&self) -> u32 {
        self.block_bytes
    }

    /// How many errors the kernel has counted in the life of the filesystem.
    #[must_use]
    pub const fn recorded_errors(&self) -> u32 {
        self.recorded_errors
    }

    /// Whether changes wait in the journal. The inventory does not show them.
    #[must_use]
    pub const fn needs_recovery(&self) -> bool {
        self.needs_recovery
    }

    /// Whether the filesystem is marked as faulty.
    #[must_use]
    pub const fn error_state(&self) -> bool {
        self.error_state
    }

    fn read(file: &mut File, path: &Path) -> Result<Self> {
        let image_bytes = file
            .metadata()
            .map_err(|error| Error::io(path, error))?
            .len();
        let _start = file
            .seek(SeekFrom::Start(1024))
            .map_err(|error| Error::io(path, error))?;
        let mut data = [0; 1024];
        file.read_exact(&mut data)
            .map_err(|error| Error::io(path, error))?;
        let word = |offset| {
            data.get(offset..)
                .and_then(|s| s.first_chunk())
                .copied()
                .map(u32::from_le_bytes)
                .ok_or_else(|| invalid("truncated superblock"))
        };
        let magic_state = word(0x38)?;
        if magic_state & 0xffff != 0xef53 {
            return Err(invalid("missing ext4 magic"));
        }
        let shift = word(0x18)?;
        if shift > 6 {
            return Err(invalid("invalid ext4 block size"));
        }
        let block_bytes = 1024_u32 << shift;
        let flags = word(0x60)?;
        let high = if flags & 0x80 != 0 { word(0x150)? } else { 0 };
        let blocks = u64::from(word(4)?) | (u64::from(high) << 32);
        let filesystem_bytes = blocks
            .checked_mul(u64::from(block_bytes))
            .filter(|size| *size > 0 && *size <= image_bytes)
            .ok_or_else(|| invalid("filesystem exceeds image or has no blocks"))?;
        Ok(Self {
            image_bytes,
            filesystem_bytes,
            block_bytes,
            recorded_errors: word(0x194)?,
            needs_recovery: flags & 4 != 0,
            error_state: magic_state & (2 << 16) != 0,
        })
    }
}

/// What is at a path.
///
/// `Display` writes `sha256=` with the digits of the digest, `-> "TARGET"` with
/// escapes for bytes that are not printable ASCII, `directory` or `special`.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum Content {
    /// A file, with the digest of its content.
    Regular(Sha256Digest),
    /// A symbolic link, with its target. The target need not be UTF-8.
    Link(Vec<u8>),
    /// A directory.
    Directory,
    /// A device, a pipe or a socket. The number of a device is not read.
    Special,
}

impl fmt::Display for Content {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Regular(digest) => write!(formatter, "sha256={digest}"),
            Self::Link(target) => write!(formatter, "-> \"{}\"", target.escape_ascii()),
            Self::Directory => formatter.write_str("directory"),
            Self::Special => formatter.write_str("special"),
        }
    }
}

/// One file, directory, link or device of an [`Inventory`].
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Entry {
    mode: u32,
    uid: u32,
    gid: u32,
    content: Content,
}

impl Entry {
    /// Type and permissions as Unix stores them: `0o100644` is a file that its
    /// owner can write.
    #[must_use]
    pub const fn mode(&self) -> u32 {
        self.mode
    }

    /// Number of the user.
    #[must_use]
    pub const fn uid(&self) -> u32 {
        self.uid
    }

    /// Number of the group.
    #[must_use]
    pub const fn gid(&self) -> u32 {
        self.gid
    }

    /// What is there.
    #[must_use]
    pub const fn content(&self) -> &Content {
        &self.content
    }
}

/// All files of a root filesystem. The [module](crate::rootfs) tells how they
/// are read.
///
/// ```no_run
/// use std::path::Path;
/// use tmd750_fw::release::FirmwareFile;
/// use tmd750_fw::rootfs::Inventory;
///
/// let debugfs = Path::new("debugfs");
/// let old = Inventory::read(&FirmwareFile::open("release.bin")?, debugfs)?;
/// let new = Inventory::read(&FirmwareFile::open("rootfs.img")?, debugfs)?;
/// for path in old.compare(&new).content {
///     println!("{path} was changed");
/// }
/// # Ok::<(), tmd750_fw::Error>(())
/// ```
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Inventory {
    geometry: Geometry,
    entries: BTreeMap<String, Entry>,
}

/// What [`Inventory::compare`] found, as paths in sorted order. A path can be
/// in both `content` and `metadata`.
#[derive(Debug, Default, Clone, Eq, PartialEq)]
pub struct Difference {
    /// Paths that only the first inventory has.
    pub missing: Vec<String>,
    /// Paths that only the second inventory has.
    pub added: Vec<String>,
    /// Paths with another type, another content or another link target.
    pub content: Vec<String>,
    /// Paths with another type, other permissions, another user or another
    /// group.
    pub metadata: Vec<String>,
}

impl Inventory {
    /// What the superblock of the image says.
    #[must_use]
    pub const fn geometry(&self) -> &Geometry {
        &self.geometry
    }

    /// The entries by path. Each path starts with `/`, and `/` is one of them.
    #[must_use]
    pub const fn entries(&self) -> &BTreeMap<String, Entry> {
        &self.entries
    }

    /// What differs in `candidate`. The [module](crate::rootfs) tells what is
    /// compared.
    #[must_use]
    pub fn compare(&self, candidate: &Self) -> Difference {
        let mut diff = Difference::default();
        for (path, left) in &self.entries {
            let Some(right) = candidate.entries.get(path) else {
                diff.missing.push(path.clone());
                continue;
            };
            if left.content != right.content || left.mode >> 12 != right.mode >> 12 {
                diff.content.push(path.clone());
            }
            if (left.mode, left.uid, left.gid) != (right.mode, right.uid, right.gid) {
                diff.metadata.push(path.clone());
            }
        }
        diff.added.extend(
            candidate
                .entries
                .keys()
                .filter(|p| !self.entries.contains_key(*p))
                .cloned(),
        );
        diff
    }

    /// List the files of the root filesystem in a firmware file.
    ///
    /// `debugfs` is a name that is looked up in `PATH`, or a path. The image is
    /// copied and every file in it is written to a temporary directory, which
    /// needs up to 3 GiB. These limits apply:
    ///
    /// | What | Limit |
    /// | --- | --- |
    /// | files, directories and links | 100,000 |
    /// | directories inside each other | 64 |
    /// | all files and links together, a hard link counted again | 2 GiB |
    /// | target of a link | 4096 bytes |
    /// | one run of `debugfs`, of which there are several | 60 seconds |
    /// | output and messages of a run | 16 MiB each |
    ///
    /// # Errors
    /// Returns the errors of [`FirmwareFile::write_part`],
    /// [`Error::MissingTool`] when `PATH` has no program with that name,
    /// [`Error::Io`] when the program cannot be started, [`Error::Stream`],
    /// [`Error::Io`] or [`Error::Artifact`] when a temporary file fails, and
    /// [`Error::InvalidFile`] when the image is no ext4 filesystem or ends before
    /// the filesystem does, when a name is not UTF-8 or has a control character,
    /// when `debugfs` reports a problem or answers something unexpected, and
    /// above a limit.
    pub fn read(file: &FirmwareFile, debugfs: &Path) -> Result<Self> {
        Self::run(file, debugfs, |_, _, _| Ok(())).map_err(|error| error.in_file(file.path()))
    }

    /// Do as [`Self::read`] does, and write the files to the new directory
    /// `output`.
    ///
    /// Files get their permissions (`0o777`). Directories and links are made
    /// too. Owners, set-ID bits, devices and extended attributes are left out.
    /// The links keep their targets, so an absolute one leads out of `output` on
    /// this computer: use the directory as the root of an emulator or a
    /// container.
    ///
    /// Firmware 1.02 has names that differ only in upper and lower case, so
    /// `output` must be on a file system that keeps them apart.
    ///
    /// # Errors
    /// Returns the errors of [`Self::read`], [`Error::Io`] when `output` exists
    /// or a file cannot be written, and [`Error::InvalidFile`] when the file
    /// system does not keep names apart that differ in case. An error can leave
    /// a part of the files.
    ///
    /// ```no_run
    /// # #[cfg(unix)] {
    /// use std::path::Path;
    /// use tmd750_fw::release::FirmwareFile;
    /// use tmd750_fw::rootfs::Inventory;
    ///
    /// let release = FirmwareFile::open("release.bin")?;
    /// let output = Path::new("rootfs");
    /// let files = Inventory::extract(&release, Path::new("debugfs"), output)?;
    /// println!("{} entries", files.entries().len());
    /// # }
    /// # Ok::<(), tmd750_fw::Error>(())
    /// ```
    #[cfg(unix)]
    pub fn extract(file: &FirmwareFile, debugfs: &Path, output: &Path) -> Result<Self> {
        Self::run(file, debugfs, |reader, names, entries| {
            reader.extract(output, names, entries)
        })
        .map_err(|error| error.in_file(file.path()))
    }

    /// Read the entries, and give them to `then` while the private copy of the
    /// image is there.
    fn run<F>(file: &FirmwareFile, debugfs: &Path, then: F) -> Result<Self>
    where
        F: FnOnce(&Reader<'_>, &BTreeMap<String, Record>, &BTreeMap<String, Entry>) -> Result<()>,
    {
        let search_path = std::env::var_os("PATH");
        let tool = resolve_executable(debugfs, search_path.as_deref())?;
        let scratch = tempfile::tempdir()?;
        let image_path = scratch.path().join("image");
        let mut image =
            File::create_new(&image_path).map_err(|error| Error::io(&image_path, error))?;
        let _length = file
            .write_part(Part::Rootfs, &mut image)
            .map_err(|error| match error {
                Error::Stream(error) => Error::io(&image_path, error),
                other => other,
            })?;
        let geometry = Geometry::read(&mut image, file.path())?;
        drop(image);
        let reader = Reader {
            tool: &tool,
            scratch: scratch.path(),
        };
        let names = reader.list()?;
        let entries = reader.contents(&names)?;
        then(&reader, &names, &entries)?;
        Ok(Self { geometry, entries })
    }
}

fn resolve_executable(debugfs: &Path, search_path: Option<&OsStr>) -> Result<PathBuf> {
    if debugfs.components().count() > 1 || debugfs.is_absolute() {
        return std::fs::canonicalize(debugfs).map_err(|error| Error::io(debugfs, error));
    }
    let Some(search_path) = search_path else {
        return Err(Error::MissingTool {
            path: debugfs.to_path_buf(),
        });
    };
    for directory in std::env::split_paths(search_path) {
        let candidate = directory.join(debugfs);
        if is_executable_file(&candidate) {
            return std::fs::canonicalize(candidate.as_path())
                .map_err(|error| Error::io(&candidate, error));
        }
    }
    Err(Error::MissingTool {
        path: debugfs.to_path_buf(),
    })
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[derive(Clone, Copy, Debug)]
struct Record {
    inode: u32,
    mode: u32,
    uid: u32,
    gid: u32,
    size: u64,
}

impl Record {
    fn parse(line: &str) -> Result<(&str, Self)> {
        let fields = line.split('/').collect::<Vec<_>>();
        let ["", inode, mode, uid, gid, name, size, ""] = fields.as_slice() else {
            return Err(invalid("malformed debugfs listing"));
        };
        let number = |text: &str| text.parse().map_err(|_| invalid("invalid inode or owner"));
        let record = Self {
            inode: number(inode)?,
            mode: u32::from_str_radix(mode, 8).map_err(|_| invalid("invalid file mode"))?,
            uid: number(uid)?,
            gid: number(gid)?,
            size: if size.is_empty() {
                0
            } else {
                size.parse().map_err(|_| invalid("invalid file length"))?
            },
        };
        Ok((name, record))
    }
}

struct Reader<'a> {
    tool: &'a Path,
    scratch: &'a Path,
}

impl Reader<'_> {
    fn batch(&self, commands: &str) -> Result<Vec<u8>> {
        let mut input =
            tempfile::tempfile_in(self.scratch).map_err(|error| Error::io(self.scratch, error))?;
        input
            .write_all(commands.as_bytes())
            .map_err(|error| Error::io(self.scratch, error))?;
        input
            .rewind()
            .map_err(|error| Error::io(self.scratch, error))?;
        let mut out =
            tempfile::tempfile_in(self.scratch).map_err(|error| Error::io(self.scratch, error))?;
        let mut err =
            tempfile::tempfile_in(self.scratch).map_err(|error| Error::io(self.scratch, error))?;
        let mut child = Command::new(self.tool)
            .current_dir(self.scratch)
            .env_clear()
            .env("LC_ALL", "C")
            .args(["-f", "-", "image"])
            .stdin(input)
            .stdout(
                out.try_clone()
                    .map_err(|error| Error::io(self.scratch, error))?,
            )
            .stderr(
                err.try_clone()
                    .map_err(|error| Error::io(self.scratch, error))?,
            )
            .spawn()
            .map_err(|error| Error::io(self.tool, error))?;
        let start = Instant::now();
        let status = match self.wait_for_batch(&mut child, &out, &err, start) {
            Ok(status) => status,
            Err(error) => {
                let _killed = child.kill();
                let _waited = child.wait();
                return Err(error);
            }
        };
        if out
            .metadata()
            .map_err(|error| Error::io(self.scratch, error))?
            .len()
            > MAX_OUTPUT
        {
            return Err(invalid("debugfs exceeded output limit"));
        }
        if err
            .metadata()
            .map_err(|error| Error::io(self.scratch, error))?
            .len()
            > MAX_OUTPUT
        {
            return Err(invalid("debugfs exceeded diagnostic limit"));
        }
        err.rewind()
            .map_err(|error| Error::io(self.scratch, error))?;
        let mut diagnostic_bytes = Vec::new();
        let _bytes = err
            .take(MAX_OUTPUT)
            .read_to_end(&mut diagnostic_bytes)
            .map_err(|error| Error::io(self.scratch, error))?;
        let diagnostic = String::from_utf8_lossy(&diagnostic_bytes);
        if !status.success() || diagnostic.lines().any(|line| !line.starts_with("debugfs ")) {
            return Err(invalid(format!("debugfs {status}: {diagnostic}")));
        }
        out.rewind()
            .map_err(|error| Error::io(self.scratch, error))?;
        let mut data = Vec::new();
        let _bytes = out
            .take(MAX_OUTPUT + 1)
            .read_to_end(&mut data)
            .map_err(|error| Error::io(self.scratch, error))?;
        let length = u64::try_from(data.len())
            .map_err(|_| invalid("debugfs response length does not fit in u64"))?;
        if length > MAX_OUTPUT {
            return Err(invalid("oversize debugfs response"));
        }
        Ok(data)
    }

    fn wait_for_batch(
        &self,
        child: &mut Child,
        out: &File,
        err: &File,
        start: Instant,
    ) -> Result<ExitStatus> {
        loop {
            if start.elapsed() >= BATCH_TIMEOUT {
                return Err(invalid("debugfs exceeded batch time limit"));
            }
            if out
                .metadata()
                .map_err(|error| Error::io(self.scratch, error))?
                .len()
                > MAX_OUTPUT
            {
                return Err(invalid("debugfs exceeded output limit"));
            }
            if err
                .metadata()
                .map_err(|error| Error::io(self.scratch, error))?
                .len()
                > MAX_OUTPUT
            {
                return Err(invalid("debugfs exceeded diagnostic limit"));
            }
            if let Some(status) = child
                .try_wait()
                .map_err(|error| Error::io(self.tool, error))?
            {
                return Ok(status);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn list(&self) -> Result<BTreeMap<String, Record>> {
        let mut entries = BTreeMap::new();
        let mut dirs = BTreeMap::from([(2_u32, (String::new(), 2_u32))]);
        let mut visited = BTreeSet::new();
        let mut depth = 0_usize;
        loop {
            if depth > MAX_DEPTH {
                return Err(invalid("directory depth exceeded"));
            }
            let mut commands = String::new();
            for ino in dirs.keys() {
                use std::fmt::Write as _;
                writeln!(commands, "ls -p <{ino}>").map_err(|_| invalid("listing overflow"))?;
            }
            let output = self.batch(&commands)?;
            let text = std::str::from_utf8(&output)
                .map_err(|_| invalid("debugfs listing is not UTF-8"))?;
            let mut next = BTreeMap::new();
            let mut current = None;
            let mut listed = BTreeSet::new();
            let mut parents = BTreeSet::new();
            for line in text.lines().filter(|line| !line.is_empty()) {
                if let Some(ino) = inode_line(line, "debugfs: ls -p <") {
                    if !visited.insert(ino) {
                        return Err(invalid("repeated directory"));
                    }
                    current = dirs
                        .get(&ino)
                        .map(|(dir, parent)| (ino, *parent, dir.as_str()));
                    continue;
                }
                let (dir_inode, parent_inode, dir) =
                    current.ok_or_else(|| invalid("unexpected directory reply"))?;
                let (name, record) = Record::parse(line)?;
                if record.inode == 0 {
                    continue;
                }
                if name == ".." {
                    if record.inode != parent_inode || !parents.insert(dir_inode) {
                        return Err(invalid("invalid directory parent reference"));
                    }
                    continue;
                }
                if name == "." {
                    if record.inode != dir_inode || !listed.insert(dir_inode) {
                        return Err(invalid("invalid directory self reference"));
                    }
                    if dir_inode == 2 {
                        let _old = entries.insert("/".to_owned(), record);
                    }
                    continue;
                }
                if name.is_empty() || name.chars().any(char::is_control) {
                    return Err(invalid("unsupported directory entry"));
                }
                let path = format!("{dir}/{name}");
                if record.mode >> 12 == 4
                    && next
                        .insert(record.inode, (path.clone(), dir_inode))
                        .is_some()
                {
                    return Err(invalid("duplicate directory inode"));
                }
                if entries.insert(path, record).is_some() || entries.len() > MAX_ENTRIES {
                    return Err(invalid("duplicate path or inventory limit exceeded"));
                }
            }
            if listed.len() != dirs.len() || parents.len() != dirs.len() {
                return Err(invalid("incomplete directory reply"));
            }
            if next.is_empty() {
                return Ok(entries);
            }
            dirs = next;
            depth += 1;
        }
    }

    #[cfg(unix)]
    fn extract(
        &self,
        root: &Path,
        names: &BTreeMap<String, Record>,
        entries: &BTreeMap<String, Entry>,
    ) -> Result<()> {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::{PermissionsExt, symlink};
        let parent = root
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent).map_err(|error| Error::io(parent, error))?;
        let mut folded = BTreeMap::new();
        for name in entries.keys() {
            if let Some(previous) = folded.insert(name.to_ascii_lowercase(), name) {
                let probe =
                    tempfile::tempdir_in(parent).map_err(|error| Error::io(parent, error))?;
                let probe_file = probe.path().join("Case");
                drop(File::create_new(&probe_file).map_err(|error| Error::io(&probe_file, error))?);
                let lower = probe.path().join("case");
                if lower
                    .try_exists()
                    .map_err(|error| Error::io(&lower, error))?
                {
                    return Err(invalid(format!(
                        "extract to a case-sensitive volume to preserve {previous:?} and {name:?}"
                    )));
                }
                break;
            }
        }
        std::fs::create_dir(root).map_err(|error| Error::io(root, error))?;
        let mut links = Vec::new();
        for (path, entry) in entries {
            if path == "/" {
                continue;
            }
            let relative = path
                .strip_prefix('/')
                .ok_or_else(|| invalid("missing root"))?;
            if !relative
                .split('/')
                .all(|name| !matches!(name, "" | "." | ".."))
            {
                return Err(invalid("invalid guest path"));
            }
            let dest = root.join(relative);
            match &entry.content {
                Content::Directory => {
                    std::fs::create_dir(&dest).map_err(|error| Error::io(&dest, error))?;
                }
                Content::Regular(_) => {
                    let ino = names
                        .get(path)
                        .ok_or_else(|| invalid("missing inode"))?
                        .inode;
                    let source = self.scratch.join(ino.to_string());
                    let _bytes = copy_file(&source, &dest)?;
                    let permissions = std::fs::Permissions::from_mode(entry.mode & 0o777);
                    std::fs::set_permissions(&dest, permissions)
                        .map_err(|error| Error::io(&dest, error))?;
                }
                Content::Link(bytes) => links.push((bytes, dest)),
                Content::Special => {}
            }
        }
        for (bytes, dest) in links {
            symlink(OsStr::from_bytes(bytes), &dest).map_err(|error| Error::io(&dest, error))?;
        }
        Ok(())
    }

    fn contents(&self, names: &BTreeMap<String, Record>) -> Result<BTreeMap<String, Entry>> {
        use std::fmt::Write as _;
        let mut commands = String::new();
        let mut total = 0_u64;
        let mut seen = BTreeSet::new();
        let mut link_sizes = BTreeMap::new();
        for record in names.values() {
            let ino = record.inode;
            let kind = record.mode >> 12;
            if !matches!(kind, 8 | 10) {
                continue;
            }
            total = total
                .checked_add(record.size)
                .filter(|n| *n <= MAX_LOGICAL_BYTES)
                .ok_or_else(|| invalid("logical output bytes exceed 2 GiB"))?;
            if !seen.insert(ino) {
                continue;
            }
            if kind == 10 {
                if record.size > MAX_LINK_BYTES {
                    return Err(invalid("oversize link"));
                }
                let size = usize::try_from(record.size)
                    .map_err(|_| invalid("link length does not fit in usize"))?;
                let _old = link_sizes.insert(ino, size);
                writeln!(commands, "stat <{ino}>")
                    .map_err(|_| invalid("inode request overflow"))?;
            } else {
                writeln!(commands, "dump <{ino}> {ino}")
                    .map_err(|_| invalid("inode request overflow"))?;
            }
        }
        let output = if commands.is_empty() {
            Vec::new()
        } else {
            self.batch(&commands)?
        };
        let fast_links = parse_fast_links(&output, &link_sizes)?;
        let mut slow_commands = String::new();
        for &ino in link_sizes.keys() {
            if !fast_links.contains_key(&ino) {
                writeln!(slow_commands, "dump <{ino}> {ino}")
                    .map_err(|_| invalid("inode request overflow"))?;
            }
        }
        if !slow_commands.is_empty() {
            let _output = self.batch(&slow_commands)?;
        }
        let mut entries = BTreeMap::new();
        for (path, &record) in names {
            let Record {
                inode,
                mode,
                uid,
                gid,
                size,
            } = record;
            let dump = self.scratch.join(inode.to_string());
            let content = match mode >> 12 {
                4 => Content::Directory,
                8 => {
                    let digest = ArtifactDigest::of_file(&dump)?;
                    if digest.length != size {
                        return Err(invalid(format!(
                            "length mismatch at {path}: expected {size} bytes, got {}",
                            digest.length
                        )));
                    }
                    Content::Regular(digest.sha256)
                }
                10 => {
                    let bytes = if let Some(target) = fast_links.get(&inode) {
                        target.clone()
                    } else {
                        std::fs::read(&dump).map_err(|error| Error::io(&dump, error))?
                    };
                    let expected = usize::try_from(size)
                        .map_err(|_| invalid("link length does not fit in usize"))?;
                    if bytes.len() != expected {
                        return Err(invalid(format!("wrong link length at {path}")));
                    }
                    Content::Link(bytes)
                }
                _ => Content::Special,
            };
            let _old = entries.insert(
                path.clone(),
                Entry {
                    mode,
                    uid,
                    gid,
                    content,
                },
            );
        }
        Ok(entries)
    }
}

#[cfg(unix)]
fn copy_file(source: &Path, dest: &Path) -> Result<u64> {
    let input = File::open(source).map_err(|error| Error::io(source, error))?;
    let output = File::create_new(dest).map_err(|error| Error::io(dest, error))?;
    copy_stream(input, output, source).map_err(|error| match error {
        Error::Stream(error) => Error::io(dest, error),
        other => other,
    })
}

fn parse_fast_links(
    output: &[u8],
    link_sizes: &BTreeMap<u32, usize>,
) -> Result<BTreeMap<u32, Vec<u8>>> {
    const HEADER: &[u8] = b"debugfs: stat <";
    const FAST: &[u8] = b"Fast link dest: \"";
    let mut links = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut position = 0_usize;
    while let Some(header_rel) = find_bytes(output.get(position..).unwrap_or_default(), HEADER) {
        let header_start = position + header_rel;
        let after_prefix = header_start + HEADER.len();
        let rest = output
            .get(after_prefix..)
            .ok_or_else(|| invalid("truncated stat header"))?;
        let close_rel = rest
            .iter()
            .position(|&byte| byte == b'>')
            .ok_or_else(|| invalid("truncated stat header"))?;
        let inode_bytes = rest
            .get(..close_rel)
            .ok_or_else(|| invalid("truncated stat header"))?;
        let inode = std::str::from_utf8(inode_bytes)
            .ok()
            .and_then(|text| text.parse::<u32>().ok())
            .ok_or_else(|| invalid("invalid stat inode"))?;
        let size = link_sizes
            .get(&inode)
            .copied()
            .ok_or_else(|| invalid("unexpected stat reply"))?;
        if !seen.insert(inode) {
            return Err(invalid("duplicate stat reply"));
        }
        let block_start = after_prefix + close_rel + 1;
        let next_header = find_bytes(output.get(block_start..).unwrap_or_default(), HEADER)
            .map_or(output.len(), |rel| block_start + rel);
        let block = output
            .get(block_start..next_header)
            .ok_or_else(|| invalid("truncated stat reply"))?;
        if let Some(fast_rel) = find_bytes(block, FAST) {
            let target_start = block_start + fast_rel + FAST.len();
            let target_end = target_start
                .checked_add(size)
                .ok_or_else(|| invalid("link target overflow"))?;
            let target = output
                .get(target_start..target_end)
                .ok_or_else(|| invalid("truncated fast link destination"))?;
            if output.get(target_end) != Some(&b'"') {
                return Err(invalid("malformed fast link destination"));
            }
            let _old = links.insert(inode, target.to_vec());
            position = target_end + 1;
        } else {
            position = next_header;
        }
    }
    if seen.len() != link_sizes.len() {
        return Err(invalid("missing stat reply"));
    }
    Ok(links)
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn inode_line(line: &str, prefix: &str) -> Option<u32> {
    line.strip_prefix(prefix)?.strip_suffix('>')?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn contents_are_shown_as_a_person_reads_them() {
        for (content, expected) in [
            (
                Content::Regular(Sha256Digest::from_bytes([0x0F; 32])),
                format!("sha256={}", "0f".repeat(32)),
            ),
            (
                Content::Link(b"usr/\"bin\"\xFF".to_vec()),
                r#"-> "usr/\"bin\"\xff""#.to_owned(),
            ),
            (Content::Directory, "directory".to_owned()),
            (Content::Special, "special".to_owned()),
        ] {
            assert_eq!(content.to_string(), expected, "{content:?}");
        }
    }

    #[test]
    fn stat_replies_must_cover_each_requested_inode_once() -> TestResult {
        let sizes = BTreeMap::from([(10, 1), (11, 64)]);
        let valid = b"debugfs: stat <10>\nFast link dest: \"a\"\ndebugfs: stat <11>\n";
        let links = parse_fast_links(valid, &sizes)?;
        assert_eq!(
            links,
            BTreeMap::from([(10, b"a".to_vec())]),
            "only inline target"
        );
        for extra in [
            b"debugfs: stat <10>\nFast link dest: \"b\"\n".as_slice(),
            b"debugfs: stat <11>\n",
            b"debugfs: stat <12>\n",
        ] {
            let reply = [valid.as_slice(), extra].concat();
            assert!(
                matches!(
                    parse_fast_links(&reply, &sizes),
                    Err(Error::InvalidInput { .. })
                ),
                "unexpected or repeated stat record"
            );
        }
        assert!(
            matches!(
                parse_fast_links(b"debugfs: stat <11>\n", &sizes),
                Err(Error::InvalidInput { .. })
            ),
            "missing inline target record"
        );
        Ok(())
    }

    #[cfg(unix)]
    fn write_executable(path: &Path, script: &str) -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, script)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    #[cfg(unix)]
    fn depth_script(max_inode: u32, bad_parent: bool) -> String {
        let child_parent = if bad_parent {
            "parent=$((ino + 100))"
        } else {
            "parent=$((ino - 1))"
        };
        format!(
            "#!/bin/sh\nPATH=/usr/bin:/bin\nexport PATH\nwhile IFS= read -r line; do\n  case \"$line\" in\n    \"ls -p <\"*\">\")\n      ino=${{line#ls -p <}}\n      ino=${{ino%>}}\n      echo \"debugfs: ls -p <$ino>\"\n      echo \"/$ino/40755/0/0/./4096/\"\n      if [ \"$ino\" -eq 2 ]; then\n        parent=2\n      else\n        {child_parent}\n      fi\n      echo \"/$parent/40755/0/0/../4096/\"\n      if [ \"$ino\" -lt {max_inode} ]; then\n        child=$((ino + 1))\n        echo \"/$child/40755/0/0/d/4096/\"\n      fi\n      ;;\n  esac\ndone\n"
        )
    }

    #[cfg(unix)]
    #[derive(Clone, Copy)]
    struct SymlinkFixture<'a> {
        path: &'a str,
        target: &'a [u8],
        fast: bool,
    }

    const fn record(inode: u32, mode: u32, size: u64) -> Record {
        Record {
            inode,
            mode,
            uid: 0,
            gid: 0,
            size,
        }
    }

    #[cfg(unix)]
    const fn entry(mode: u32, content: Content) -> Entry {
        Entry {
            mode,
            uid: 0,
            gid: 0,
            content,
        }
    }

    #[cfg(unix)]
    fn add_symlink_fixture(
        names: &mut BTreeMap<String, Record>,
        expected: &mut BTreeMap<String, Vec<u8>>,
        script: &mut String,
        fixtures: &Path,
        inode: &mut u32,
        fixture: SymlinkFixture<'_>,
    ) -> TestResult {
        use std::fmt::Write as _;
        let current = *inode;
        *inode += 1;
        let fixture_path = fixtures.join(current.to_string());
        std::fs::write(&fixture_path, fixture.target)?;
        let fixture_text = fixture_path.display().to_string();
        let _old = names.insert(
            fixture.path.to_owned(),
            record(current, 0o120_777, u64::try_from(fixture.target.len())?),
        );
        let _old = expected.insert(fixture.path.to_owned(), fixture.target.to_vec());
        writeln!(script, "    \"stat <{current}>\")")?;
        if fixture.fast {
            writeln!(
                script,
                "      printf 'debugfs: stat <{current}>\\nFast link dest: \"'"
            )?;
            writeln!(script, "      cat '{fixture_text}'")?;
            writeln!(script, "      printf '\"\\n'")?;
        } else {
            writeln!(script, "      printf 'debugfs: stat <{current}>\\n'")?;
        }
        writeln!(script, "      ;;")?;
        if !fixture.fast {
            writeln!(script, "    \"dump <{current}> {current}\")")?;
            writeln!(script, "      cp '{fixture_text}' {current}")?;
            writeln!(script, "      ;;")?;
        }
        Ok(())
    }

    #[test]
    fn superblock_distinguishes_padding_errors_and_recovery() -> TestResult {
        let mut file = tempfile::tempfile()?;
        file.set_len(8192)?;
        assert!(
            Geometry::read(&mut file, Path::new("test-image")).is_err(),
            "no ext4 magic"
        );
        for (offset, value) in [(4, 4_u32), (0x38, 0x0002_ef53), (0x60, 4), (0x194, 42)] {
            let _start = file.seek(SeekFrom::Start(1024 + offset))?;
            file.write_all(&value.to_le_bytes())?;
        }
        let info = Geometry::read(&mut file, Path::new("test-image"))?;
        assert_eq!(info.image_bytes, 8192, "image length");
        assert_eq!(info.filesystem_bytes, 4096, "filesystem length");
        assert_eq!(info.recorded_errors, 42, "lifetime count");
        assert!(
            info.needs_recovery && info.error_state,
            "both independent flags"
        );
        file.set_len(2048)?;
        assert!(
            Geometry::read(&mut file, Path::new("test-image")).is_err(),
            "truncated filesystem"
        );
        Ok(())
    }

    #[test]
    fn compare_keeps_metadata_separate_from_contents() -> TestResult {
        let (name, record) = Record::parse("/17/120777/11/14/lib.so/7/")?;
        assert_eq!(name, "lib.so", "link name");
        let entry = Entry {
            mode: record.mode,
            uid: record.uid,
            gid: record.gid,
            content: Content::Link(b"lib.so.1".to_vec()),
        };
        let baseline = Inventory {
            geometry: Geometry {
                image_bytes: 8192,
                filesystem_bytes: 4096,
                block_bytes: 1024,
                recorded_errors: 0,
                needs_recovery: false,
                error_state: false,
            },
            entries: BTreeMap::from([
                ("/lib".to_owned(), entry.clone()),
                ("/gone".to_owned(), entry.clone()),
                ("/owner".to_owned(), entry.clone()),
            ]),
        };
        let mut candidate = baseline.clone();
        candidate.entries.get_mut("/lib").ok_or("link")?.content =
            Content::Link(b"lib.so.2".to_vec());
        candidate.entries.get_mut("/owner").ok_or("owner")?.gid = 15;
        let _old = candidate.entries.remove("/gone");
        let _new = candidate.entries.insert("/new".to_owned(), entry);
        let diff = baseline.compare(&candidate);
        assert_eq!(diff.missing, ["/gone"], "baseline only");
        assert_eq!(diff.added, ["/new"], "candidate only");
        assert_eq!(diff.content, ["/lib"], "link text");
        assert_eq!(diff.metadata, ["/owner"], "ownership");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn resolve_executable_searches_custom_path_and_canonicalizes() -> TestResult {
        let temp = tempfile::tempdir()?;
        let tool = temp.path().join("debugfs");
        write_executable(&tool, "#!/bin/sh\nexit 0\n")?;
        let search_path = temp.path().as_os_str();
        let resolved = resolve_executable(Path::new("debugfs"), Some(search_path))?;
        assert!(resolved.is_absolute(), "resolved path is absolute");
        assert_eq!(
            resolved,
            std::fs::canonicalize(tool.as_path())?,
            "custom search path result"
        );
        assert!(
            matches!(
                resolve_executable(Path::new("missing-debugfs"), Some(search_path)),
                Err(Error::MissingTool { .. })
            ),
            "missing tool is reported"
        );
        assert!(
            matches!(
                resolve_executable(Path::new("debugfs"), None),
                Err(Error::MissingTool { .. })
            ),
            "missing search path is reported"
        );
        let absolute = resolve_executable(&tool, None)?;
        assert_eq!(
            absolute,
            std::fs::canonicalize(tool.as_path())?,
            "absolute tool path"
        );
        let current = std::env::current_dir()?;
        let relative_dir = tempfile::Builder::new()
            .prefix("tmd750-rootfs-")
            .tempdir_in(&current)?;
        let relative_tool = relative_dir.path().join("debugfs");
        write_executable(&relative_tool, "#!/bin/sh\nexit 0\n")?;
        let relative = relative_tool.strip_prefix(&current)?;
        let resolved_relative = resolve_executable(relative, None)?;
        assert_eq!(
            resolved_relative,
            std::fs::canonicalize(relative_tool.as_path())?,
            "explicit relative path"
        );
        assert!(
            matches!(
                resolve_executable(Path::new("missing/debugfs"), None),
                Err(Error::Io(_))
            ),
            "missing explicit path is an I/O error"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn list_accepts_64_nested_directories_and_rejects_65() -> TestResult {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("image");
        std::fs::write(&path, crate::testing::root_filesystem())?;
        let image = FirmwareFile::open(&path)?;
        for (label, max_inode) in [("63", 65_u32), ("64", 66_u32)] {
            let script = temp.path().join(format!("debugfs-{label}"));
            write_executable(&script, &depth_script(max_inode, false))?;
            let inventory = Inventory::read(&image, &script)?;
            assert_eq!(
                inventory.entries.len(),
                usize::try_from(max_inode - 1)?,
                "{label} nested directory entries"
            );
        }
        for (label, max_inode, bad_parent, reason) in [
            ("65", 67, false, "directory depth exceeded"),
            ("bad-parent", 3, true, "invalid directory parent reference"),
        ] {
            let script = temp.path().join(format!("debugfs-{label}"));
            write_executable(&script, &depth_script(max_inode, bad_parent))?;
            let result = Inventory::read(&image, &script);
            assert!(
                matches!(&result, Err(Error::InvalidFile { path: named, reason: found })
                    if *named == path && found == reason),
                "{label}: {result:?}"
            );
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn contents_reads_fast_and_slow_symlinks_as_bytes() -> TestResult {
        let temp = tempfile::tempdir()?;
        let fixture_dir = temp.path().join("fixtures");
        std::fs::create_dir(&fixture_dir)?;
        let mut names = BTreeMap::new();
        let mut expected = BTreeMap::new();
        let mut script = String::from(
            "#!/bin/sh\nPATH=/usr/bin:/bin\nexport PATH\nwhile IFS= read -r line; do\n  case \"$line\" in\n",
        );
        let mut inode = 10_u32;
        let mut rel59 = b"dir/".to_vec();
        rel59.resize(59, b'a');
        let mut abs60 = b"/".to_vec();
        abs60.resize(60, b'b');
        let slow61 = [b'c'; 61];
        let short_slow = b"short";
        let long_fast = [b'd'; 61];
        let non_utf8 = [0xff, 0xfe, b'a', b'b', b'c'];
        let newline = b"a\nb\"c\ndebugfs: stat <99>\n";
        let absolute = b"/bin/sh";
        let relative = b"../lib/x";
        let fixtures = [
            ("/rel59", rel59.as_slice(), true),
            ("/abs60", abs60.as_slice(), true),
            ("/slow61", slow61.as_slice(), false),
            ("/short-slow", short_slow.as_slice(), false),
            ("/long-fast", long_fast.as_slice(), true),
            ("/non-utf8", non_utf8.as_slice(), true),
            ("/newline", newline.as_slice(), true),
            ("/absolute", absolute.as_slice(), true),
            ("/relative", relative.as_slice(), true),
        ];
        for (path, target, fast) in fixtures {
            add_symlink_fixture(
                &mut names,
                &mut expected,
                &mut script,
                &fixture_dir,
                &mut inode,
                SymlinkFixture { path, target, fast },
            )?;
        }
        script.push_str("  esac\ndone\n");
        let tool = temp.path().join("debugfs");
        write_executable(&tool, &script)?;
        let reader = Reader {
            tool: &tool,
            scratch: temp.path(),
        };
        let entries = reader.contents(&names)?;
        for (path, target) in &expected {
            match entries.get(path).map(|entry| &entry.content) {
                Some(Content::Link(bytes)) => {
                    assert_eq!(bytes, target, "link bytes at {path}");
                }
                other => {
                    return Err(format!("{path}: expected Link, got {other:?}").into());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn contents_counts_hard_links_before_deduplication() -> TestResult {
        let temp = tempfile::tempdir()?;
        let reader = Reader {
            tool: Path::new("unused"),
            scratch: temp.path(),
        };
        let hard_link = record(7, 0o100_644, MAX_LOGICAL_BYTES / 2 + 1);
        let names = BTreeMap::from([("/a".to_owned(), hard_link), ("/b".to_owned(), hard_link)]);
        let error = match reader.contents(&names) {
            Err(Error::InvalidInput { reason }) => reason,
            other => return Err(format!("expected InvalidInput, got {other:?}").into()),
        };
        assert!(
            error.contains("logical output bytes"),
            "unit is named: {error}"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn extract_round_trip_preserves_executable_and_symlink() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir()?;
        let scratch = temp.path().join("scratch");
        std::fs::create_dir(&scratch)?;
        let executable = b"#!/bin/sh\n";
        std::fs::write(scratch.join("10"), executable)?;
        let names = BTreeMap::from([
            ("/".to_owned(), record(2, 0o40755, 4096)),
            ("/bin".to_owned(), record(3, 0o40755, 4096)),
            ("/bin/link".to_owned(), record(11, 0o120_777, 2)),
            (
                "/bin/sh".to_owned(),
                record(10, 0o100_755, u64::try_from(executable.len())?),
            ),
        ]);
        let digest = Sha256Digest::from_bytes([0; 32]);
        let entries = BTreeMap::from([
            ("/".to_owned(), entry(0o40755, Content::Directory)),
            ("/bin".to_owned(), entry(0o40755, Content::Directory)),
            (
                "/bin/link".to_owned(),
                entry(0o120_777, Content::Link(b"sh".to_vec())),
            ),
            (
                "/bin/sh".to_owned(),
                entry(0o100_755, Content::Regular(digest)),
            ),
        ]);
        let reader = Reader {
            tool: Path::new("unused"),
            scratch: scratch.as_path(),
        };
        let output = temp.path().join("sysroot");
        reader.extract(&output, &names, &entries)?;
        let file = output.join("bin/sh");
        assert_eq!(std::fs::read(&file)?, executable, "executable bytes");
        let mode = std::fs::metadata(file.as_path())?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "executable permission bits");
        let link = output.join("bin/link");
        let metadata = std::fs::symlink_metadata(&link)?;
        assert!(metadata.file_type().is_symlink(), "symlink type");
        assert_eq!(
            std::fs::read_link(link.as_path())?,
            PathBuf::from("sh"),
            "symlink target"
        );
        assert!(output.join("bin").is_dir(), "directory created");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn batch_retains_late_diagnostics_and_lossy_utf8() -> TestResult {
        let temp = tempfile::tempdir()?;
        let script = temp.path().join("debugfs");
        write_executable(
            &script,
            "#!/bin/sh\nPATH=/usr/bin:/bin\nexport PATH\ni=0\nwhile [ $i -lt 5000 ]; do printf 'x'; i=$((i + 1)); done\nprintf '\\nlate error\\n' >&2\nexit 1\n",
        )?;
        let reader = Reader {
            tool: &script,
            scratch: temp.path(),
        };
        let error = match reader.batch("") {
            Err(Error::InvalidInput { reason }) => reason,
            other => return Err(format!("expected InvalidInput, got {other:?}").into()),
        };
        assert!(
            error.contains("late error"),
            "late diagnostic retained: {error}"
        );
        let lossy = temp.path().join("debugfs-lossy");
        write_executable(
            &lossy,
            "#!/bin/sh\nPATH=/usr/bin:/bin\nexport PATH\nprintf '\\377\\n' >&2\nexit 1\n",
        )?;
        let reader = Reader {
            tool: &lossy,
            scratch: temp.path(),
        };
        assert!(
            matches!(reader.batch(""), Err(Error::InvalidInput { .. })),
            "non-UTF-8 diagnostic is reported"
        );
        let oversize = temp.path().join("debugfs-oversize");
        write_executable(
            &oversize,
            "#!/bin/sh\nPATH=/usr/bin:/bin\nexport PATH\nhead -c 16777217 /dev/zero\nexit 0\n",
        )?;
        let reader = Reader {
            tool: &oversize,
            scratch: temp.path(),
        };
        assert!(
            matches!(reader.batch(""), Err(Error::InvalidInput { .. })),
            "post-exit output size violation is reported"
        );
        Ok(())
    }

    /// The root filesystem of a 1.02 release that the caller has.
    fn release_root(debugfs: &Path) -> std::result::Result<Inventory, Box<dyn std::error::Error>> {
        let release = std::env::var_os("TMD750_V102_RELEASE").ok_or("set TMD750_V102_RELEASE")?;
        Ok(Inventory::read(&FirmwareFile::open(release)?, debugfs)?)
    }

    /// The caller's `debugfs`, or the one in `PATH`.
    fn debugfs() -> PathBuf {
        std::env::var_os("TMD750_DEBUGFS").map_or_else(|| "debugfs".into(), PathBuf::from)
    }

    #[test]
    #[ignore = "requires TMD750_V102_RELEASE and debugfs"]
    fn release_holds_a_readable_root_filesystem() -> TestResult {
        let root = release_root(&debugfs())?;
        assert_eq!(root.geometry().image_bytes(), 0x1090_D000, "image length");
        let table = root.entries().get("/etc/fstab").ok_or("no /etc/fstab")?;
        assert!(
            matches!(table.content(), Content::Regular(_)),
            "{:?}",
            table.content()
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires TMD750_V102_RELEASE, TMD750_ROOTFS_IMAGE and debugfs"]
    fn unchanged_root_partition_equals_the_release() -> TestResult {
        let debugfs = debugfs();
        let image = std::env::var_os("TMD750_ROOTFS_IMAGE").ok_or("set TMD750_ROOTFS_IMAGE")?;
        let installed = Inventory::read(&FirmwareFile::open(image)?, &debugfs)?;
        assert_eq!(
            release_root(&debugfs)?.compare(&installed),
            Difference::default(),
            "changes since the release was installed"
        );
        Ok(())
    }
}
