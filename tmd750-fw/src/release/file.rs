//! A firmware file whose kind is found from its content.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, ErrorKind, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::archive::Member;
use super::{FirmwareKey, FirmwareVersion};
use crate::dtb::{FIP_KERNEL_DTB_OFFSET, FdtHeader, MAX_DTB_SIZE};
use crate::firmware::{
    FirmwareError, HeaderRecord, MAGIC, PANEL_CONTENT_OFFSET, PANEL_HEADER_LEN, PANEL_UUID_OFFSETS,
    PREFIX_LEN, PanelHeader, PrefixMask, decode_prefix, uuid_at,
};
use crate::image::ImageReader;
use crate::mcu::{self, DeckFirmware};
use crate::util::copy_stream;
use crate::{Error, Result};

/// Bytes that tell the kind of a file. The magic number of an ext4 filesystem
/// is the last one.
const START_LEN: u64 = 0x43A;
/// Bytes of the longest header of a device tree.
const TREE_HEADER_LEN: u64 = 40;

/// First bytes of a boot image, a firmware image package (FIP).
const BOOT_MAGIC: [u8; 4] = [0x01, 0x00, 0x64, 0xAA];
/// First bytes of a device tree.
const TREE_MAGIC: [u8; 4] = [0xD0, 0x0D, 0xFE, 0xED];
/// First bytes of a ZIP file, which an archive has after its prefix.
const ZIP_MAGIC: [u8; 4] = *b"PK\x03\x04";
/// Last bytes of the start of a root filesystem.
const EXT4_MAGIC: [u8; 2] = [0x53, 0xEF];

/// Longest panel image or root filesystem in bytes, the length of the partition
/// `rootfs`.
const MAX_PANEL: u64 = 1 << 30;
/// Longest deck image in bytes, the size of the main unit's flash memory.
const MAX_DECK: u64 = 32 << 20;

/// What a file is.
///
/// `Display` writes it in words, such as `deck image`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    /// A release: the panel image, the deck image, and in firmware 1.02 a second
    /// copy of both.
    Release,
    /// An update archive: a ZIP file behind an encoded prefix. It holds an
    /// encrypted release. Firmware 1.03 has this form.
    Archive,
    /// A panel image.
    Panel,
    /// A deck image.
    Deck,
    /// An image of a root filesystem, such as that of the partition `rootfs`.
    Rootfs,
    /// A boot image, such as that of the partition `fip-a`.
    Boot,
    /// A device tree.
    DeviceTree,
}

impl fmt::Display for FileKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Release => "release",
            Self::Archive => "update archive",
            Self::Panel => "panel image",
            Self::Deck => "deck image",
            Self::Rootfs => "root filesystem image",
            Self::Boot => "boot image",
            Self::DeviceTree => "device tree",
        })
    }
}

/// A part that a firmware file can have.
///
/// `Display` writes it in words, such as `deck image`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Part {
    /// The software of the operation panel: the next four parts, kernels, data
    /// and quick-boot images.
    Panel,
    /// The boot image of side A, a firmware image package (FIP).
    BootA,
    /// The boot image of side B.
    BootB,
    /// The root filesystem of the operation panel, an ext4 image, which
    /// [`crate::rootfs`] reads.
    Rootfs,
    /// The device tree of the kernel in the boot image of side A, which
    /// [`crate::dtb`] reads.
    DeviceTree,
    /// The firmware of the main unit, which [`crate::mcu`] reads.
    Deck,
}

impl Part {
    /// All parts, in the order of this type.
    pub const ALL: [Self; 6] = [
        Self::Panel,
        Self::BootA,
        Self::BootB,
        Self::Rootfs,
        Self::DeviceTree,
        Self::Deck,
    ];

    /// Short name: `panel`, `boot-a`, `boot-b`, `rootfs`, `dtb` or `deck`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Panel => "panel",
            Self::BootA => "boot-a",
            Self::BootB => "boot-b",
            Self::Rootfs => "rootfs",
            Self::DeviceTree => "dtb",
            Self::Deck => "deck",
        }
    }
}

impl fmt::Display for Part {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Panel => "panel image",
            Self::BootA => "boot image of side A",
            Self::BootB => "boot image of side B",
            Self::Rootfs => "root filesystem",
            Self::DeviceTree => "device tree",
            Self::Deck => "deck image",
        })
    }
}

/// A firmware file, and access to its parts.
///
/// [`open`](Self::open) finds out from the content what the file is.
///
/// ```no_run
/// use tmd750_fw::release::{FirmwareFile, Part};
///
/// let release = FirmwareFile::open("release.bin")?;
/// std::fs::write("deck.bin", release.read_part(Part::Deck)?)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// An update archive is locked until it gets its mask and its key:
///
/// ```no_run
/// use tmd750_fw::firmware::PrefixMask;
/// use tmd750_fw::release::{FirmwareFile, FirmwareKey, Part};
///
/// let mask: PrefixMask = std::env::var("MASK")?.parse()?;
/// let key: FirmwareKey = std::env::var("KEY")?.parse()?;
///
/// let mut archive = FirmwareFile::open("update.zip")?;
/// if archive.is_locked() {
///     archive.unlock(mask, key)?;
/// }
/// std::fs::write("deck.bin", archive.read_part(Part::Deck)?)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct FirmwareFile {
    path: PathBuf,
    kind: FileKind,
    archive: Option<Archive>,
    /// What an archive holds, after [`Self::unlock`].
    encrypted: Option<Encrypted>,
    layout: Layout,
}

/// What an archive shows without its mask and its key.
struct Archive {
    prefix: [u8; PREFIX_LEN],
    member: Member,
}

/// The images of an archive in memory, each encrypted from the same IV on.
struct Encrypted {
    images: Vec<u8>,
    /// Length of the encrypted panel image, which is the first one.
    panel: usize,
    iv: [u8; 16],
    key: FirmwareKey,
}

/// What the headers say.
#[derive(Default)]
struct Layout {
    version: Option<FirmwareVersion>,
    panel: Option<PanelHeader>,
    uuids: Option<[String; 2]>,
    deck: Option<DeckFirmware>,
    parts: BTreeMap<Part, Range<u64>>,
}

/// Reads bytes of a release from an offset on: fewer where it ends, and `None`
/// when it ends before the offset.
type ReadAt<'a> = &'a dyn Fn(u64, u64) -> Result<Option<Vec<u8>>>;

impl fmt::Debug for FirmwareFile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FirmwareFile")
            .field("path", &self.path)
            .field("kind", &self.kind)
            .field("parts", &self.layout.parts)
            .finish_non_exhaustive()
    }
}

impl FirmwareFile {
    /// Find out what a file is and where its parts are.
    ///
    /// Every kind except the archive can be raw or gzip-compressed. The name of
    /// the file does not matter.
    ///
    /// The headers are read and checked: the model, the version, which is 1.02
    /// or 1.03, and that the parts fit into each other. A raw file has to be long
    /// enough for them. The second copy of the images in a release is not looked
    /// at. A compressed root filesystem is read to its end to find its length.
    ///
    /// # Errors
    /// Returns [`Error::Io`] when the file cannot be read, and
    /// [`Error::InvalidFile`] when it is none of the [`FileKind`]s, damaged, or
    /// from another version or model.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let (kind, archive, layout) = examine(&path).map_err(|error| error.in_file(&path))?;
        Ok(Self {
            path,
            kind,
            archive,
            encrypted: None,
            layout,
        })
    }

    /// The path that [`Self::open`] got.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What the file is.
    #[must_use]
    pub const fn kind(&self) -> FileKind {
        self.kind
    }

    /// Firmware version in the headers of the images. `None` for a file without
    /// such a header and for a locked archive.
    #[must_use]
    pub const fn version(&self) -> Option<FirmwareVersion> {
        self.layout.version
    }

    /// Whether the file is an archive that [`Self::unlock`] did not open yet.
    #[must_use]
    pub const fn is_locked(&self) -> bool {
        self.archive.is_some() && self.encrypted.is_none()
    }

    /// Decode the prefix of an archive: the versions and the lengths of the
    /// release, of the encrypted panel image and of the encrypted deck image.
    ///
    /// # Errors
    /// Returns [`Error::Firmware`] with [`FirmwareError::PrefixMaskMismatch`] for
    /// a wrong mask, and [`Error::InvalidFile`] when a field is malformed, when
    /// the prefix says that the images are not encrypted, which no known archive
    /// does, and when the file is no archive.
    pub fn prefix(&self, mask: PrefixMask) -> Result<[HeaderRecord; 3]> {
        self.archive()
            .and_then(|archive| Ok(decode_prefix(&archive.prefix, mask)?))
            .map(|prefix| prefix.records)
            .map_err(|error| error.in_file(&self.path))
    }

    /// Read the encrypted release of an archive into memory and decrypt its
    /// headers.
    ///
    /// The parts are decrypted when they are read. The checksum of the release
    /// and the ends of both images are checked.
    ///
    /// # Errors
    /// Returns [`Error::Firmware`] with [`FirmwareError::PrefixMaskMismatch`] for
    /// a wrong mask and [`FirmwareError::KeyMismatch`] for a wrong key,
    /// [`Error::Io`] when the file cannot be read, and [`Error::InvalidFile`]
    /// when it is damaged or no archive. The file stays locked then.
    pub fn unlock(&mut self, mask: PrefixMask, key: FirmwareKey) -> Result<()> {
        let (encrypted, layout) = self
            .archive()
            .and_then(|archive| decrypt_headers(&self.path, archive, mask, key))
            .map_err(|error| error.in_file(&self.path))?;
        self.encrypted = Some(encrypted);
        self.layout = layout;
        Ok(())
    }

    /// Header of the panel image.
    #[must_use]
    pub const fn panel(&self) -> Option<&PanelHeader> {
        self.layout.panel.as_ref()
    }

    /// UUIDs of the boot sides 0 and 1, which follow the panel header.
    #[must_use]
    pub const fn uuids(&self) -> Option<&[String; 2]> {
        self.layout.uuids.as_ref()
    }

    /// Header, vectors and sections of the deck image.
    #[must_use]
    pub const fn deck(&self) -> Option<&DeckFirmware> {
        self.layout.deck.as_ref()
    }

    /// Place of a part in the raw file. In an archive it is that in the release:
    /// the parts of the panel image count from its start, and the deck image
    /// begins where the encrypted panel image ends.
    #[must_use]
    pub fn range(&self, part: Part) -> Option<Range<u64>> {
        self.layout.parts.get(&part).cloned()
    }

    /// Read a part into memory.
    ///
    /// # Errors
    /// Returns the errors of [`Self::write_part`], except [`Error::Stream`].
    pub fn read_part(&self, part: Part) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let _length = self.write_part(part, &mut bytes)?;
        Ok(bytes)
    }

    /// Write a part to `writer` and return its length in bytes.
    ///
    /// Discard the output when an error comes. The writer is not flushed; pass a
    /// mutable reference to use it again.
    ///
    /// # Errors
    /// Returns [`Error::MissingPart`] when the file does not have this part,
    /// [`Error::Locked`] for a locked archive, [`Error::Io`] when the file cannot
    /// be read, [`Error::InvalidFile`] when a compressed file ends within the
    /// part, and [`Error::Stream`] when the writer fails.
    pub fn write_part(&self, part: Part, writer: impl Write) -> Result<u64> {
        if self.is_locked() {
            return Err(Error::Locked {
                path: self.path.clone(),
            });
        }
        let range = self.range(part).ok_or_else(|| Error::MissingPart {
            path: self.path.clone(),
            kind: self.kind,
            part,
        })?;
        let written = match &self.encrypted {
            Some(encrypted) => encrypted.write(range.clone(), writer)?,
            None => write_range(&self.path, range.clone(), writer)?,
        };
        if written == range.end - range.start {
            Ok(written)
        } else {
            Err(ends_within(part).in_file(&self.path))
        }
    }

    fn archive(&self) -> Result<&Archive> {
        self.archive
            .as_ref()
            .ok_or_else(|| invalid(format!("it is no update archive but a {}", self.kind)))
    }
}

impl Layout {
    /// Take the header of a panel image at offset 0 and return where the image
    /// ends.
    fn add_panel(&mut self, uuids: [String; 2], start: &[u8], read: ReadAt<'_>) -> Result<u64> {
        let header = PanelHeader::parse(start)?;
        self.add_version(&header.records)?;
        let end = [to_u64(PANEL_HEADER_LEN), header.signature_length.into()]
            .into_iter()
            .chain(header.records.iter().map(|record| record.size.into()))
            .sum::<u64>();
        if end > MAX_PANEL {
            return Err(invalid(format!("its panel image would have {end} bytes")));
        }
        let mut offset = to_u64(PANEL_CONTENT_OFFSET);
        for (part, size) in [
            (Part::BootA, header.boot_size_a),
            (Part::BootB, header.boot_size_b),
            (Part::Rootfs, header.rootfs_size),
        ] {
            let range = offset..offset + u64::from(size);
            if range.end > end {
                return Err(invalid(format!(
                    "its panel header has no room for the {part}"
                )));
            }
            if part == Part::BootA {
                self.add_device_tree(range.clone(), read)?;
            }
            offset = range.end;
            let _previous = self.parts.insert(part, range);
        }
        let _previous = self.parts.insert(Part::Panel, 0..end);
        self.panel = Some(header);
        self.uuids = Some(uuids);
        Ok(end)
    }

    /// Take the start of a deck image at `offset` and return where the image ends.
    fn add_deck(&mut self, offset: u64, start: &[u8]) -> Result<u64> {
        if !start.starts_with(&MAGIC) {
            return Err(invalid("no deck image follows its panel image"));
        }
        if start.len() < mcu::START_LEN {
            return Err(ends_within(Part::Deck));
        }
        let deck = DeckFirmware::parse_start(start)?;
        self.add_version(&deck.header().records)?;
        let length = deck.payload_range().end.get() + u64::from(deck.header().signature_length);
        if length > MAX_DECK {
            return Err(invalid(format!("its deck image would have {length} bytes")));
        }
        let end = offset + length;
        let _previous = self.parts.insert(Part::Deck, offset..end);
        self.deck = Some(deck);
        Ok(end)
    }

    /// Look for the device tree in a boot image.
    fn add_device_tree(&mut self, boot: Range<u64>, read: ReadAt<'_>) -> Result<()> {
        let start = boot.start + FIP_KERNEL_DTB_OFFSET;
        if start >= boot.end {
            return Ok(());
        }
        let header = read(start, TREE_HEADER_LEN)?.unwrap_or_default();
        if header.starts_with(&TREE_MAGIC) {
            let tree = start..start + tree_length(&header)?;
            if tree.end > boot.end {
                return Err(ends_within(Part::DeviceTree));
            }
            let _previous = self.parts.insert(Part::DeviceTree, tree);
        }
        Ok(())
    }

    /// Take the version in the first record of a header. Both images of a file
    /// have the same one.
    fn add_version(&mut self, [first, ..]: &[HeaderRecord; 3]) -> Result<()> {
        let version = FirmwareVersion::of_record(first).ok_or_else(|| {
            invalid(format!(
                "it is firmware {:?}, and only 1.02 and 1.03 are known",
                first.version
            ))
        })?;
        match self.version.replace(version) {
            Some(other) if other != version => Err(invalid(
                "its two images are from different firmware versions",
            )),
            _ => Ok(()),
        }
    }
}

impl Encrypted {
    /// Decrypt a range that lies in one of the images, padding included.
    fn write(&self, range: Range<u64>, writer: impl Write) -> Result<u64> {
        let range = index(range.start)..index(range.end);
        let (image, offset) = if range.start < self.panel {
            (self.images.get(..self.panel), 0)
        } else {
            (self.images.get(self.panel..), self.panel)
        };
        let length = self.key.decrypt(
            &self.iv,
            image.unwrap_or_default(),
            range.start - offset..range.end.saturating_sub(offset),
            writer,
        )?;
        Ok(u64::try_from(length).unwrap_or(u64::MAX))
    }

    fn read(&self, offset: u64, length: u64) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let _length = self.write(offset..offset.saturating_add(length), &mut bytes)?;
        Ok(bytes)
    }

    /// Check that nothing but the padding follows an image that ends at `end`.
    fn check_end(&self, part: Part, end: u64, encrypted_end: usize) -> Result<()> {
        let length = to_u64(encrypted_end).checked_sub(end);
        match length.and_then(|length| u8::try_from(length).ok()) {
            Some(length @ 1..=16) if self.read(end, 16)? == vec![length; length.into()] => Ok(()),
            _ => Err(invalid(format!(
                "its {part} does not end where the header of the image says"
            ))),
        }
    }
}

/// Find out what a file is.
fn examine(path: &Path) -> Result<(FileKind, Option<Archive>, Layout)> {
    let io = |error| Error::io(path, error);
    if !path.metadata().map_err(io)?.is_file() {
        return Err(invalid("it is no regular file"));
    }
    let raw_length = ImageReader::open(path)?.known_length().map_err(io)?;
    let read = |offset, length| read_at(path, offset, length);
    let start = read(0, START_LEN)?.unwrap_or_default();
    let mut layout = Layout::default();
    let kind = if start.starts_with(&MAGIC) {
        if let Some(uuids) = uuids(&start)? {
            let end = layout.add_panel(uuids, &start, &read)?;
            let deck =
                read(end, to_u64(mcu::START_LEN))?.ok_or_else(|| ends_within(Part::Panel))?;
            if deck.is_empty() {
                FileKind::Panel
            } else {
                let _end = layout.add_deck(end, &deck)?;
                FileKind::Release
            }
        } else {
            let _end = layout.add_deck(0, &start)?;
            FileKind::Deck
        }
    } else if start.starts_with(&BOOT_MAGIC) {
        layout.add_device_tree(0..raw_length.unwrap_or(u64::MAX), &read)?;
        FileKind::Boot
    } else if start.starts_with(&TREE_MAGIC) {
        let _previous = layout
            .parts
            .insert(Part::DeviceTree, 0..tree_length(&start)?);
        FileKind::DeviceTree
    } else if start.ends_with(&EXT4_MAGIC) && to_u64(start.len()) == START_LEN {
        let length = match raw_length {
            Some(length) => length,
            None => write_range(path, 0..MAX_PANEL + 1, io::sink())?,
        };
        if length > MAX_PANEL {
            return Err(invalid(format!("it is longer than {MAX_PANEL} bytes")));
        }
        let _previous = layout.parts.insert(Part::Rootfs, 0..length);
        FileKind::Rootfs
    } else if let Some((prefix, zip)) = start.split_first_chunk()
        && zip.starts_with(&ZIP_MAGIC)
        && raw_length.is_some()
    {
        let archive = Archive {
            prefix: *prefix,
            member: Member::find(path, MAX_PANEL + MAX_DECK)?,
        };
        return Ok((FileKind::Archive, Some(archive), layout));
    } else {
        return Err(invalid(
            "it is no firmware file of the TM-D750: neither a release nor an update \
             archive, and no panel, deck, boot, root filesystem or device tree image",
        ));
    };
    let cut = |range: &Range<u64>| raw_length.is_some_and(|length| length < range.end);
    match layout.parts.iter().find(|(_, range)| cut(range)) {
        Some((part, _)) => Err(ends_within(*part)),
        None => Ok((kind, None, layout)),
    }
}

/// Read the release of an archive and decrypt the headers of its images.
fn decrypt_headers(
    path: &Path,
    archive: &Archive,
    mask: PrefixMask,
    key: FirmwareKey,
) -> Result<(Encrypted, Layout)> {
    let prefix = decode_prefix(&archive.prefix, mask)?;
    let [total, panel, deck] = prefix
        .records
        .each_ref()
        .map(|record| u64::from(record.size));
    let images = archive.member.read(path)?;
    if to_u64(images.len()) != total || panel + deck != total {
        return Err(invalid("the lengths in its prefix do not fit its content"));
    }
    let encrypted = Encrypted {
        images,
        panel: index(panel),
        iv: prefix.iv,
        key,
    };
    let start = encrypted.read(0, START_LEN)?;
    if !start.starts_with(&MAGIC) {
        return Err(FirmwareError::KeyMismatch.into());
    }
    let uuids = uuids(&start)?.ok_or_else(|| invalid("its first image is no panel image"))?;
    let mut layout = Layout::default();
    let read = |offset, length| encrypted.read(offset, length).map(Some);
    let end = layout.add_panel(uuids, &start, &read)?;
    encrypted.check_end(Part::Panel, end, encrypted.panel)?;
    let deck = encrypted.read(panel, to_u64(mcu::START_LEN))?;
    let end = layout.add_deck(panel, &deck)?;
    encrypted.check_end(Part::Deck, end, encrypted.images.len())?;
    Ok((encrypted, layout))
}

/// The two UUIDs that follow a panel header, or `None` when there is none, as
/// in a deck image.
fn uuids(start: &[u8]) -> Result<Option<[String; 2]>> {
    match PANEL_UUID_OFFSETS.map(|offset| uuid_at(start, offset)) {
        [Err(_), Err(_)] => Ok(None),
        [first, second] => Ok(Some([first?, second?])),
    }
}

/// Length of a device tree in bytes, from its header.
fn tree_length(header: &[u8]) -> Result<u64> {
    let length = FdtHeader::parse(header)?.total_len()?;
    if length > MAX_DTB_SIZE {
        return Err(invalid(format!(
            "its device tree would have {length} bytes"
        )));
    }
    Ok(to_u64(length))
}

/// Read bytes of a raw or compressed file, see [`ReadAt`].
fn read_at(path: &Path, offset: u64, length: u64) -> Result<Option<Vec<u8>>> {
    let mut image = ImageReader::open(path)?;
    match image.skip(offset) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(Error::io(path, error)),
    }
    let mut bytes = Vec::new();
    let _length = copy_stream(image.take(length), &mut bytes, path)?;
    Ok(Some(bytes))
}

/// Write bytes of a raw or compressed file and return how many there were.
fn write_range(path: &Path, range: Range<u64>, writer: impl Write) -> Result<u64> {
    let mut image = ImageReader::open(path)?;
    match image.skip(range.start) {
        Ok(()) => copy_stream(image.take(range.end - range.start), writer, path),
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(0),
        Err(error) => Err(Error::io(path, error)),
    }
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidInput {
        reason: reason.into(),
    }
}

fn ends_within(part: Part) -> Error {
    invalid(format!("it ends within the {part}"))
}

fn to_u64(length: usize) -> u64 {
    u64::try_from(length).unwrap_or(u64::MAX)
}

/// An offset as an index. One that does not fit is after the end of every
/// slice.
fn index(offset: u64) -> usize {
    usize::try_from(offset).unwrap_or(usize::MAX)
}

#[cfg(test)]
#[path = "file_tests.rs"]
mod tests;
