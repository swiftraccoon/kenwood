//! What real firmware files and images of a radio hold.
//!
//! Every test needs a file that is not part of this repository, so all are
//! ignored. `AGENTS.md` tells which variables name the files.

use checked_newtype as _;
use durable_file as _;
use flate2 as _;
use serde as _;
use serde_json as _;
use thiserror as _;

use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::PathBuf;

use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use tmd750_fw::dtb::parse_dtb_info;
use tmd750_fw::firmware::{
    BOOT_INFO_LEN, BootInfo, BootMetadata, HeaderRecord, METADATA_LEN, PrefixMask,
};
use tmd750_fw::image::{copy_into, read_range};
use tmd750_fw::mcu::DeckFirmware;
use tmd750_fw::release::{FileKind, FirmwareFile, FirmwareKey, FirmwareVersion, Part};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Length of the panel image of firmware 1.02.
const PANEL_LEN: u64 = 0x1B73_F5A0;
/// Length of the deck image of firmware 1.02.
const DECK_LEN: u64 = 0x00F8_0270;
/// Offset of the second copies in the release of firmware 1.02.
const COPIES_OFFSET: u64 = 0x3C00_0000;

fn local_input(name: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(std::env::var_os(name)
        .ok_or_else(|| format!("set {name}"))?
        .into())
}

/// Read a hexadecimal secret. The error names the variable, never its value.
fn local_secret(name: &str) -> Result<String, Box<dyn std::error::Error>> {
    Ok(std::env::var(name).map_err(|_| format!("set {name} to hexadecimal text"))?)
}

fn records(records: &[HeaderRecord; 3]) -> [(&str, u32); 3] {
    records
        .each_ref()
        .map(|record| (record.version.as_str(), record.size))
}

fn record_total(records: &[HeaderRecord; 3]) -> u64 {
    records.iter().map(|record| u64::from(record.size)).sum()
}

/// What one of the [`Pieces`] holds.
#[derive(Debug, PartialEq, Eq)]
struct Content {
    sha256: [u8; 32],
    only_zeros: bool,
}

/// Receives an image that consists of pieces with known lengths.
struct Pieces {
    /// What is left of the current piece, then the lengths of the later ones.
    lengths: VecDeque<u64>,
    hasher: Sha256,
    only_zeros: bool,
    complete: Vec<Content>,
}

impl Pieces {
    fn new(lengths: impl IntoIterator<Item = u64>) -> Self {
        Self {
            lengths: lengths.into_iter().collect(),
            hasher: Sha256::new(),
            only_zeros: true,
            complete: Vec::new(),
        }
    }
}

impl Write for Pieces {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let left = self
            .lengths
            .front_mut()
            .ok_or_else(|| io::Error::other("bytes after the last piece"))?;
        let count = usize::try_from(*left).map_or(bytes.len(), |left| left.min(bytes.len()));
        let piece = bytes.get(..count).unwrap_or_default();
        self.hasher.update(piece);
        self.only_zeros &= piece.iter().all(|byte| *byte == 0);
        *left -= u64::try_from(count).map_err(io::Error::other)?;
        if *left == 0 {
            let _length = self.lengths.pop_front();
            self.complete.push(Content {
                sha256: self.hasher.finalize_reset().into(),
                only_zeros: self.only_zeros,
            });
            self.only_zeros = true;
        }
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn release_102_has_its_parts_at_known_places() -> TestResult {
    const BOOT_MAGIC: &[u8] = &[0x01, 0x00, 0x64, 0xAA];
    let path = local_input("TMD750_V102_RELEASE")?;
    let release = FirmwareFile::open(&path)?;
    assert_eq!(release.kind(), FileKind::Release, "kind");
    assert_eq!(release.version(), Some(FirmwareVersion::V102), "version");
    for (part, start, length, magic_at, magic) in [
        (Part::Panel, 0, PANEL_LEN, 0, b"KENWOOD".as_slice()),
        (Part::BootA, 0x2C4, 0x0007_6C92, 0, BOOT_MAGIC),
        (Part::BootB, 0x0007_6F56, 0x0007_6C92, 0, BOOT_MAGIC),
        (Part::Rootfs, 0x000E_DBE8, 0x1090_D000, 0x438, &[0x53, 0xEF]),
        (Part::Deck, PANEL_LEN, DECK_LEN, 0, b"KENWOOD"),
    ] {
        assert_eq!(release.range(part), Some(start..start + length), "{part}");
        let found = read_range(&path, start + magic_at, magic.len())?;
        assert_eq!(found, magic, "{part}: magic number");
    }
    let [first, second] = release.uuids().ok_or("no UUIDs")?;
    assert_ne!(first, second, "UUIDs of the boot sides");
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn headers_of_release_102_describe_all_images() -> TestResult {
    let release = FirmwareFile::open(local_input("TMD750_V102_RELEASE")?)?;
    let panel = release.panel().ok_or("no panel header")?;
    assert_eq!(
        records(&panel.records),
        [
            ("V1.02.000", 0x1B53_F324),
            ("V1.00.000", 0x0010_0000),
            ("V1.00.000", 0x0010_0000)
        ],
        "panel records"
    );
    assert!(panel.rsa_public_key.is_empty(), "panel key area");
    assert!(panel.skip_rsa, "panel skip RSA");
    assert_eq!(panel.signature_length, 0, "panel signature length");
    let [_, data2, data3] = &panel.records;
    let images = [
        panel.boot_size_a,
        panel.boot_size_b,
        panel.rootfs_size,
        panel.kernel_size_a,
        panel.kernel_size_b,
        data2.size,
        data3.size,
        panel.quick_boot_size_a,
        panel.quick_boot_size_b,
    ];
    assert_eq!(
        0x2C4 + images.into_iter().map(u64::from).sum::<u64>(),
        PANEL_LEN,
        "the images fill the panel image behind its header and the UUIDs"
    );
    assert_eq!(
        0x27C + record_total(&panel.records),
        PANEL_LEN,
        "so do the records behind the header"
    );

    let deck = release.deck().ok_or("no deck header")?.header();
    assert_eq!(
        records(&deck.records),
        [
            ("V1.02.000", 0x0028_0000),
            ("TM1.00.00R00", 0x0010_0000),
            ("V1.00.000", 0x00C0_0000)
        ],
        "deck records"
    );
    assert!(deck.rsa_public_key.is_empty(), "deck key area");
    assert!(deck.skip_rsa, "deck skip RSA");
    assert_eq!(deck.signature_length, 0, "deck signature length");
    assert_eq!(0x270 + record_total(&deck.records), DECK_LEN, "deck length");
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn release_102_holds_two_identical_copies_of_each_image() -> TestResult {
    let length = COPIES_OFFSET + DECK_LEN + PANEL_LEN;
    let gap = COPIES_OFFSET - PANEL_LEN - DECK_LEN;
    let mut pieces = Pieces::new([PANEL_LEN, DECK_LEN, gap, DECK_LEN, PANEL_LEN]);
    let path = local_input("TMD750_V102_RELEASE")?;
    assert_eq!(copy_into(&path, &mut pieces, length)?, length, "length");
    let [panel, deck, gap, deck_copy, panel_copy] = pieces.complete.as_slice() else {
        return Err("another number of pieces".into());
    };
    assert!(gap.only_zeros, "zeros between the copies");
    assert!(
        !panel.only_zeros && !deck.only_zeros,
        "both images hold data"
    );
    assert_eq!(deck_copy, deck, "deck copy");
    assert_eq!(panel_copy, panel, "panel copy");
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn both_boot_images_of_release_102_hold_a_device_tree() -> TestResult {
    let release = FirmwareFile::open(local_input("TMD750_V102_RELEASE")?)?;
    for side in [Part::BootA, Part::BootB] {
        let file = NamedTempFile::new()?;
        let _length = release.write_part(side, &file)?;
        let boot = FirmwareFile::open(file.path())?;
        assert_eq!(boot.kind(), FileKind::Boot, "{side}");
        let tree = boot.read_part(Part::DeviceTree)?;
        if side == Part::BootA {
            let same = release.read_part(Part::DeviceTree)? == tree;
            assert!(same, "the device tree of a release is that of side A");
        }
        let info = parse_dtb_info(&tree)?;
        assert!(info.model().is_some(), "{side}: model");
        assert!(!info.compatible().is_empty(), "{side}: compatible");
        assert!(info.memory_size().is_some(), "{side}: memory");
    }
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V102_RELEASE"]
fn deck_image_102_starts_its_payload_after_the_header() -> TestResult {
    let release = FirmwareFile::open(local_input("TMD750_V102_RELEASE")?)?;
    let deck = DeckFirmware::parse(&release.read_part(Part::Deck)?)?;
    assert_eq!(release.deck(), Some(&deck), "parsed from the release");
    assert!(deck.vector_table().is_deck_table(), "vector table");
    assert_eq!(
        deck.vector_table().reset_target(),
        Some(0xC017_EF8C),
        "reset target"
    );
    assert_eq!(deck.marker(), Some("EX-5240 Firmware"), "marker");
    assert_eq!(
        deck.sections()
            .each_ref()
            .map(|section| section.offset().get()),
        [0x270, 0x0028_0270, 0x0038_0270],
        "sections"
    );
    assert_eq!(
        deck.payload_range().end.get(),
        DECK_LEN,
        "the payload ends with the image"
    );
    Ok(())
}

#[test]
#[ignore = "requires TMD750_METADATA_IMAGE"]
fn boot_metadata_of_a_radio_is_known() -> TestResult {
    let path = local_input("TMD750_METADATA_IMAGE")?;
    let metadata = BootMetadata::parse(&read_range(&path, 0, METADATA_LEN)?)?;
    assert_eq!(metadata.version(), 2, "version");
    assert_eq!(metadata.metadata_size(), 0x78, "size");
    assert_eq!(metadata.descriptor_offset(), 0x20, "descriptor offset");
    assert_eq!(metadata.bank_count(), 2, "banks");
    assert_eq!(metadata.num_images(), 1, "images");
    Ok(())
}

#[test]
#[ignore = "requires TMD750_BOOT_INFO_IMAGE"]
fn boot_information_of_a_radio_names_the_version_of_its_side() -> TestResult {
    let path = local_input("TMD750_BOOT_INFO_IMAGE")?;
    let boot = BootInfo::parse(&read_range(&path, 0, BOOT_INFO_LEN)?)?;
    let [version, ..] = boot
        .versions()
        .get(usize::from(boot.boot_side()))
        .ok_or("no versions of the boot side")?;
    assert!(version.starts_with('V'), "firmware version {version:?}");
    Ok(())
}

#[test]
#[ignore = "requires TMD750_V103_ZIP, TMD750_V103_PREFIX_MASK and TMD750_V103_KEY"]
fn archive_103_has_the_lengths_that_its_prefix_says() -> TestResult {
    const PANEL_LEN: u32 = 471_201_456;
    const DECK_LEN: u32 = 16_253_824;
    let mask: PrefixMask = local_secret("TMD750_V103_PREFIX_MASK")?.parse()?;
    let key: FirmwareKey = local_secret("TMD750_V103_KEY")?.parse()?;
    let mut archive = FirmwareFile::open(local_input("TMD750_V103_ZIP")?)?;
    assert_eq!(archive.kind(), FileKind::Archive, "kind");
    assert_eq!(
        archive.prefix(mask)?.map(|record| record.size),
        [PANEL_LEN + DECK_LEN, PANEL_LEN, DECK_LEN],
        "release, panel image and deck image"
    );
    archive.unlock(mask, key)?;
    assert_eq!(archive.version(), Some(FirmwareVersion::V103), "version");
    // A block of padding follows each image.
    for (part, start, length) in [
        (Part::Panel, 0, PANEL_LEN - 16),
        (Part::Rootfs, 0x000E_DBE8, 0x1090_D000),
        (Part::Deck, PANEL_LEN, DECK_LEN - 16),
    ] {
        let start = u64::from(start);
        let range = start..start + u64::from(length);
        assert_eq!(archive.range(part), Some(range), "{part}");
    }
    Ok(())
}
