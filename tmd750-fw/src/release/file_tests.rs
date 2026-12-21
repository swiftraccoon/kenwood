//! Tests with made-up files.

use std::io::{Seek, SeekFrom};

use tempfile::NamedTempFile;

use super::*;
use crate::firmware::{DECK_HEADER_LEN, encode_prefix};
use crate::testing::{Release, archive_of, device_tree};
use crate::util::gzip;

type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const MASK_BYTES: [u8; 8] = [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF];
const MASK: PrefixMask = PrefixMask::from_bytes(MASK_BYTES);
const KEY: FirmwareKey = FirmwareKey::from_bytes([0x42; 32]);

/// A release with a short boot image, which has no device tree.
fn small(version: FirmwareVersion) -> Release {
    let mut release = Release::new(version);
    release.boot[0] = [BOOT_MAGIC.as_slice(), &[0xB1; 0x40]].concat();
    release
}

/// Write a file and open it. The file is there as long as the first value is.
fn open(bytes: &[u8]) -> TestResult<(NamedTempFile, Result<FirmwareFile>)> {
    let mut file = NamedTempFile::new()?;
    file.write_all(bytes)?;
    let opened = FirmwareFile::open(file.path());
    Ok((file, opened))
}

/// The reason why a file is refused.
fn refused(bytes: &[u8]) -> TestResult<String> {
    match open(bytes)? {
        (file, Err(Error::InvalidFile { path, reason })) if path == file.path() => Ok(reason),
        (_, other) => Err(format!("expected InvalidFile, got {other:?}").into()),
    }
}

/// The reason why an archive stays locked although mask and key are right.
fn stays_locked(archive: &[u8]) -> TestResult<String> {
    let (_file, opened) = open(archive)?;
    let mut firmware = opened?;
    let result = firmware.unlock(MASK, KEY);
    assert!(firmware.is_locked(), "{result:?}");
    match result {
        Err(Error::InvalidFile { reason, .. }) => Ok(reason),
        other => Err(format!("expected InvalidFile, got {other:?}").into()),
    }
}

/// Change the decoded prefix of an archive.
fn change_prefix(
    archive: &[u8],
    change: impl FnOnce(&mut [u8]) -> TestResult,
) -> TestResult<Vec<u8>> {
    let mut bytes = archive.to_vec();
    let prefix: &mut [u8; PREFIX_LEN] = bytes.first_chunk_mut().ok_or("prefix")?;
    let mut decoded = *prefix;
    for (byte, mask) in decoded.iter_mut().zip(MASK_BYTES.iter().cycle()) {
        *byte = byte.reverse_bits() ^ mask;
    }
    change(&mut decoded)?;
    *prefix = encode_prefix(decoded, MASK);
    Ok(bytes)
}

/// Write a number over a field.
fn put(bytes: &mut [u8], offset: usize, value: u32) -> TestResult {
    *bytes
        .get_mut(offset..)
        .and_then(<[u8]>::first_chunk_mut)
        .ok_or("offset")? = value.to_le_bytes();
    Ok(())
}

#[test]
fn a_release_and_an_archive_have_the_same_parts() -> TestResult {
    let release = Release::new(FirmwareVersion::V103);
    let [boot_a, boot_b] = &release.boot;
    let panel = release.panel_image();
    let deck = release.deck_image();
    let parts = [
        (Part::Panel, 0, panel.clone()),
        (Part::BootA, 0x2C4, boot_a.clone()),
        (Part::BootB, 0x2C4 + boot_a.len(), boot_b.clone()),
        (
            Part::Rootfs,
            0x2C4 + boot_a.len() + boot_b.len(),
            release.rootfs.clone(),
        ),
        (
            Part::DeviceTree,
            0x2C4 + 0x630FE,
            device_tree(&["test,board"]),
        ),
        (Part::Deck, panel.len(), deck.clone()),
    ];
    let archive = release.archive(MASK, KEY);
    for (name, bytes, kind) in [
        ("raw", release.file(), FileKind::Release),
        ("gzip", gzip(&release.file())?, FileKind::Release),
        ("one copy", [&*panel, &deck].concat(), FileKind::Release),
        ("archive", archive, FileKind::Archive),
    ] {
        let (file, opened) = open(&bytes)?;
        let mut firmware = opened?;
        assert_eq!(firmware.path(), file.path(), "{name}: path");
        assert_eq!(firmware.kind(), kind, "{name}: kind");
        if firmware.is_locked() {
            firmware.unlock(MASK, KEY)?;
        }
        assert_eq!(firmware.version(), Some(FirmwareVersion::V103), "{name}");
        assert_eq!(firmware.uuids(), Some(&release.uuids), "{name}: UUIDs");
        assert_eq!(
            firmware.panel(),
            Some(&PanelHeader::parse(&panel)?),
            "{name}: panel header"
        );
        let sections = firmware.deck().map(DeckFirmware::payload_range);
        assert_eq!(
            sections,
            Some(DeckFirmware::parse(&deck)?.payload_range()),
            "{name}: deck"
        );
        for (part, offset, content) in &parts {
            // Each image of an archive is filled up to a block with 1 to 16
            // bytes.
            let padding = match (kind, part) {
                (FileKind::Archive, Part::Deck) => 16 - panel.len() % 16,
                _ => 0,
            };
            let start = to_u64(offset + padding);
            assert_eq!(
                firmware.range(*part),
                Some(start..start + to_u64(content.len())),
                "{name}: place of the {part}"
            );
            assert!(firmware.read_part(*part)? == *content, "{name}: {part}");
        }
    }
    Ok(())
}

#[test]
fn a_part_alone_is_found_from_its_content() -> TestResult {
    let release = Release::new(FirmwareVersion::V102);
    let [boot, boot_without_tree] = release.boot.clone();
    let version = Some(FirmwareVersion::V102);
    let in_panel = [
        Part::Panel,
        Part::BootA,
        Part::BootB,
        Part::Rootfs,
        Part::DeviceTree,
    ];
    let tree = [Part::DeviceTree];
    for (kind, version, parts, bytes) in [
        (
            FileKind::Panel,
            version,
            in_panel.as_slice(),
            release.panel_image(),
        ),
        (FileKind::Deck, version, &[Part::Deck], release.deck_image()),
        (FileKind::Rootfs, None, &[Part::Rootfs], release.rootfs),
        (FileKind::Boot, None, &tree, boot),
        (FileKind::Boot, None, &[], boot_without_tree),
        (FileKind::DeviceTree, None, &tree, device_tree(&["test"])),
    ] {
        for (form, bytes) in [("gzip", gzip(&bytes)?), ("raw", bytes)] {
            let (_file, opened) = open(&bytes)?;
            let firmware = opened?;
            assert_eq!(firmware.kind(), kind, "{form}");
            assert_eq!(firmware.version(), version, "{form} {kind}");
            for part in Part::ALL {
                let result = firmware.read_part(part);
                if parts.contains(&part) {
                    let range = firmware.range(part).ok_or("no range")?;
                    assert_eq!(
                        to_u64(result?.len()),
                        range.end - range.start,
                        "{form} {kind}: {part}"
                    );
                } else {
                    assert_eq!(firmware.range(part), None, "{form} {kind}: {part}");
                    assert!(
                        matches!(result, Err(Error::MissingPart { .. })),
                        "{form} {kind}: {part}: {result:?}"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn other_files_are_refused() -> TestResult {
    let archive = small(FirmwareVersion::V103).archive(MASK, KEY);
    let zip = archive.get(PREFIX_LEN..).ok_or("archive")?;
    for (label, bytes) in [
        ("empty file", Vec::new()),
        ("text", b"KENWOOD".to_vec()),
        ("zeros", vec![0; 0x1000]),
        ("ZIP file without a prefix", zip.to_vec()),
        ("compressed archive", gzip(&archive)?),
    ] {
        let reason = refused(&bytes)?;
        assert!(
            reason.starts_with("it is no firmware file"),
            "{label}: {reason}"
        );
    }

    let directory = tempfile::tempdir()?;
    let opened = FirmwareFile::open(directory.path());
    assert!(
        matches!(&opened, Err(Error::InvalidFile { reason, .. }) if reason == "it is no regular file"),
        "{opened:?}"
    );
    let missing = FirmwareFile::open(directory.path().join("missing"));
    assert!(
        matches!(&missing, Err(Error::Io(error)) if error.source.kind() == ErrorKind::NotFound),
        "{missing:?}"
    );
    Ok(())
}

#[test]
fn another_version_or_model_is_refused() -> TestResult {
    for version in ["V1.04.000", "V1.02", "v1.02.000", ""] {
        let mut release = small(FirmwareVersion::V102);
        version.clone_into(&mut release.version);
        for bytes in [
            release.file(),
            release.panel_image(),
            release.deck_image(),
            gzip(&release.file())?,
        ] {
            let reason = refused(&bytes)?;
            assert!(
                reason.starts_with(&format!("it is firmware {version:?}, and only")),
                "{version:?}: {reason}"
            );
        }
        let reason = stays_locked(&release.archive(MASK, KEY))?;
        assert!(reason.contains(&format!("{version:?}")), "{reason}");
    }

    let panel = small(FirmwareVersion::V102).panel_image();
    let deck = small(FirmwareVersion::V103).deck_image();
    let reason = refused(&[&*panel, &deck].concat())?;
    assert!(reason.contains("different firmware versions"), "{reason}");

    for (label, start) in [("panel", 0), ("deck", panel.len())] {
        let mut other_model = small(FirmwareVersion::V102).file();
        *other_model.get_mut(start + 16).ok_or("model")? = b'X';
        let reason = refused(&other_model)?;
        assert!(reason.contains("XM-D750AES 2026"), "{label}: {reason}");
    }
    Ok(())
}

#[test]
fn a_file_that_ends_early_is_refused() -> TestResult {
    let release = small(FirmwareVersion::V102);
    let panel = release.panel_image();
    let images = [panel.clone(), release.deck_image()].concat();
    for (length, part, found_by_open) in [
        (panel.len() - 1, Part::Panel, true),
        (panel.len() + DECK_HEADER_LEN, Part::Deck, true),
        (images.len() - 1, Part::Deck, false),
    ] {
        let expected = format!("it ends within the {part}");
        let bytes = images.get(..length).ok_or("length")?;
        assert_eq!(refused(bytes)?, expected, "{length} raw bytes");

        // The length of a compressed file shows only when it is read.
        let (_file, opened) = open(&gzip(bytes)?)?;
        let result = match opened {
            Ok(firmware) if !found_by_open => firmware.read_part(part).map(drop),
            other => other.map(drop),
        };
        assert!(
            matches!(&result, Err(Error::InvalidFile { reason, .. }) if *reason == expected),
            "{length} compressed bytes: {result:?}"
        );
    }

    let mut rootfs = gzip(&release.rootfs)?;
    rootfs.truncate(rootfs.len() - 1);
    let (_file, opened) = open(&rootfs)?;
    assert!(matches!(opened, Err(Error::Io(_))), "{opened:?}");
    Ok(())
}

#[test]
fn lengths_that_do_not_fit_are_refused() -> TestResult {
    let release = Release::new(FirmwareVersion::V102);
    let file = release.file();
    let panel = release.panel_image().len();
    let tree = 0x2C4 + 0x630FE;
    for (label, offset, value, expected) in [
        (
            "boot image A",
            0x254,
            0x0100_0000,
            "no room for the boot image of side A",
        ),
        (
            "boot image B",
            0x258,
            0x0100_0000,
            "no room for the boot image of side B",
        ),
        (
            "root filesystem",
            0x25C,
            8193,
            "no room for the root filesystem",
        ),
        (
            "panel image",
            0x2C,
            0x4000_0000,
            "its panel image would have",
        ),
        (
            "deck image",
            panel + 0x2C,
            0x0400_0000,
            "its deck image would have",
        ),
        (
            "deck signature",
            panel + 0x264,
            1 << 31,
            "its deck image would have",
        ),
        (
            "device tree",
            tree + 4,
            0x0001_0000_u32.swap_bytes(),
            "it ends within the device tree",
        ),
        (
            "large device tree",
            tree + 4,
            0x0100_0001_u32.swap_bytes(),
            "its device tree would have",
        ),
    ] {
        let mut changed = file.clone();
        put(&mut changed, offset, value)?;
        let reason = refused(&changed)?;
        assert!(reason.contains(expected), "{label}: {reason}");
    }

    for uuid in [0x27C, 0x2A0] {
        let mut changed = file.clone();
        *changed.get_mut(uuid).ok_or("UUID")? = b'x';
        let reason = refused(&changed)?;
        assert!(reason.contains("UUID"), "{uuid:#x}: {reason}");
    }

    // One image without the other one behind it.
    let mut no_deck = file;
    *no_deck.get_mut(panel).ok_or("deck")? = 0;
    let reason = refused(&no_deck)?;
    assert!(reason.contains("no deck image"), "{reason}");
    Ok(())
}

/// No header makes the reader fail in another way than with a reason.
#[test]
fn a_changed_header_is_read_or_refused() -> TestResult {
    let release = small(FirmwareVersion::V102);
    let panel = release.panel_image().len();
    let mut file = NamedTempFile::new()?;
    file.write_all(&release.file())?;
    let mut refusals = 0;
    for start in [0, panel] {
        for offset in start..start + 0x310 {
            let mut old = [0];
            for value in [0, 0x7F, 0xFF] {
                let place = SeekFrom::Start(to_u64(offset));
                let _place = file.seek(place)?;
                if value == 0 {
                    file.read_exact(&mut old)?;
                    let _place = file.seek(place)?;
                }
                file.write_all(&[value])?;
                let read = FirmwareFile::open(file.path()).and_then(|firmware| {
                    Part::ALL
                        .into_iter()
                        .filter(|part| firmware.range(*part).is_some())
                        .try_for_each(|part| firmware.read_part(part).map(drop))
                });
                match read {
                    Ok(()) => {}
                    Err(Error::InvalidFile { .. }) => refusals += 1,
                    Err(other) => return Err(format!("{value} at {offset:#x}: {other:?}").into()),
                }
            }
            let _place = file.seek(SeekFrom::Start(to_u64(offset)))?;
            file.write_all(&old)?;
        }
    }
    assert!(refusals > 300, "{refusals} refusals");
    assert!(FirmwareFile::open(file.path()).is_ok(), "restored");
    Ok(())
}

#[test]
fn an_archive_needs_its_mask_and_its_key() -> TestResult {
    let release = small(FirmwareVersion::V103);
    let (_file, opened) = open(&release.archive(MASK, KEY))?;
    let mut firmware = opened?;
    assert_eq!(firmware.version(), None, "locked version");
    assert_eq!(firmware.range(Part::Deck), None, "locked deck");
    let locked = firmware.read_part(Part::Deck);
    assert!(matches!(locked, Err(Error::Locked { .. })), "{locked:?}");

    let records = firmware.prefix(MASK)?;
    let encrypted = |length: usize| length / 16 * 16 + 16;
    let panel = encrypted(release.panel_image().len());
    let deck = encrypted(release.deck_image().len());
    assert_eq!(
        records.map(|record| (record.version, usize::try_from(record.size))),
        [panel + deck, panel, deck].map(|length| ("V1.03.000".to_owned(), Ok(length))),
        "records of the prefix"
    );

    for index in 0..8 {
        let mut bytes = MASK_BYTES;
        *bytes.get_mut(index).ok_or("mask")? ^= 0x80;
        let mask = PrefixMask::from_bytes(bytes);
        for result in [firmware.prefix(mask).map(drop), firmware.unlock(mask, KEY)] {
            assert!(
                matches!(
                    result,
                    Err(Error::Firmware(FirmwareError::PrefixMaskMismatch))
                ),
                "wrong mask byte {index}: {result:?}"
            );
        }
    }
    let wrong_key = firmware.unlock(MASK, FirmwareKey::from_bytes([0x43; 32]));
    assert!(
        matches!(wrong_key, Err(Error::Firmware(FirmwareError::KeyMismatch))),
        "{wrong_key:?}"
    );
    assert!(firmware.is_locked(), "still locked");

    firmware.unlock(MASK, KEY)?;
    assert!(!firmware.is_locked(), "unlocked");
    let debug = format!("{firmware:?}");
    assert!(
        debug.contains("kind: Archive, parts: {Panel: 0..") && debug.ends_with("}, .. }"),
        "{debug}"
    );
    let full = firmware.write_part(Part::Deck, [0; 20].as_mut_slice());
    assert!(matches!(full, Err(Error::Stream(_))), "{full:?}");

    let (_file, opened) = open(&release.file())?;
    let mut no_archive = opened?;
    for result in [
        no_archive.prefix(MASK).map(drop),
        no_archive.unlock(MASK, KEY),
    ] {
        assert!(
            matches!(&result, Err(Error::InvalidFile { reason, .. })
                if reason == "it is no update archive but a release"),
            "{result:?}"
        );
    }
    Ok(())
}

#[test]
fn a_damaged_archive_stays_locked() -> TestResult {
    let release = small(FirmwareVersion::V103);
    let archive = release.archive(MASK, KEY);
    let encoded = archive.first_chunk().ok_or("prefix")?;
    let [total, panel, deck] = decode_prefix(encoded, MASK)?
        .records
        .map(|record| record.size);
    for (label, lengths, expected) in [
        ("total", [total + 16, panel, deck], "lengths in its prefix"),
        ("panel", [total, panel + 16, deck], "lengths in its prefix"),
        (
            "total and deck",
            [total + 16, panel, deck + 16],
            "lengths in its prefix",
        ),
        (
            "a longer panel image",
            [total, panel + 16, deck - 16],
            "its panel image does not end",
        ),
        (
            "a shorter panel image",
            [total, panel - 16, deck + 16],
            "its panel image does not end",
        ),
        (
            "no whole blocks",
            [total, panel - 1, deck + 1],
            "its panel image does not end",
        ),
    ] {
        let changed = change_prefix(&archive, |prefix| {
            for (offset, length) in [0x2C, 0x3C, 0x4C].into_iter().zip(lengths) {
                put(prefix, offset, length)?;
            }
            Ok(())
        })?;
        let reason = stays_locked(&changed)?;
        assert!(reason.contains(expected), "{label}: {reason}");
    }

    let not_encrypted = change_prefix(&archive, |prefix| put(prefix, 0x60, 1))?;
    let reason = stays_locked(&not_encrypted)?;
    assert!(reason.contains("not encrypted"), "{reason}");

    let mut damaged = archive;
    let last = damaged.last_mut().ok_or("last byte")?;
    *last ^= 0xFF;
    assert!(!stays_locked(&damaged)?.is_empty(), "damaged data");
    Ok(())
}

#[test]
fn an_archive_with_other_images_stays_locked() -> TestResult {
    let release = small(FirmwareVersion::V103);
    let panel = release.panel_image();
    let deck = release.deck_image();
    let longer_panel = [panel.as_slice(), &[0]].concat();
    let longer_deck = [deck.as_slice(), &[0]].concat();
    for (label, images, expected) in [
        ("no panel image", [&deck, &panel], "is no panel image"),
        ("no deck image", [&panel, &release.rootfs], "no deck image"),
        (
            "a longer panel image",
            [&longer_panel, &deck],
            "its panel image does not end",
        ),
        (
            "a longer deck image",
            [&panel, &longer_deck],
            "its deck image does not end",
        ),
    ] {
        let archive = archive_of("V1.03.000", images.map(Vec::as_slice), MASK, KEY);
        let reason = stays_locked(&archive)?;
        assert!(reason.contains(expected), "{label}: {reason}");
    }
    Ok(())
}
