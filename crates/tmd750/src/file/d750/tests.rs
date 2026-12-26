use super::*;
use crate::memory::restore::{OperatingModes, RestorePlan};
use crate::memory::{ConfigurationError, NotRead};
use crate::types::{Address, IMAGE_LENGTH_U32, Page, Profile};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const LAYOUTS: [D750Layout; 2] = [D750Layout::Program, D750Layout::Radio];

fn identity(firmware: &str, radio_type: &str) -> Result<Identity, ValidationError> {
    Ok(Identity {
        model: RadioModel::TmD750,
        firmware: FirmwareIdentity::new(firmware)?,
        radio_type: RadioType::new(radio_type)?,
    })
}

/// A value for each address of `page`.
fn pattern(page: Page) -> Vec<u8> {
    (page.address().as_u32()..)
        .take(page.len())
        .map(|address| u8::try_from(address % 251).unwrap_or_default())
        .collect()
}

/// What a standard backup reads of a radio, each byte with the value of its
/// address, and `others`.
fn memory_of(
    identity: Identity,
    others: &[(u32, Vec<u8>)],
) -> Result<Configuration, Box<dyn std::error::Error>> {
    let standard = menu_regions().into_iter().flat_map(Region::pages);
    let mut pages: Vec<(Page, Vec<u8>)> = standard.map(|page| (page, pattern(page))).collect();
    for (address, bytes) in others {
        let page = Page::new(Address::new(*address)?, bytes.len())?;
        pages.push((page, bytes.clone()));
    }
    Ok(Configuration::from_pages(identity, pages)?)
}

fn memory(others: &[(u32, Vec<u8>)]) -> Result<Configuration, Box<dyn std::error::Error>> {
    memory_of(identity("1.02", "K,2,1")?, others)
}

/// Black start-up pictures, as pages.
fn pictures() -> Vec<(u32, Vec<u8>)> {
    let pages = STARTUP_BITMAP.pages().into_iter();
    pages
        .map(|page| (page.address().as_u32(), vec![0; page.len()]))
        .collect()
}

/// A header of `0xFF` with `fields` at their offsets.
fn header_with(
    fields: &[(usize, &[u8])],
) -> Result<[u8; D750Header::SIZE], Box<dyn std::error::Error>> {
    let mut bytes = [0xFF; D750Header::SIZE];
    for (offset, field) in fields {
        bytes
            .get_mut(*offset..offset + field.len())
            .ok_or("a field in the header")?
            .copy_from_slice(field);
    }
    Ok(bytes)
}

/// A header of `layout` in which every byte without a known meaning is `0xA5`.
fn odd_header(layout: D750Layout) -> Result<[u8; D750Header::SIZE], Box<dyn std::error::Error>> {
    let signature = match layout {
        D750Layout::Program => b"MCP-D750".as_slice(),
        D750Layout::Radio => b"TM-D750".as_slice(),
    };
    let mut bytes = [0xA5; D750Header::SIZE];
    for (offset, field) in [(0, signature), (16, b"TM-D750"), (32, &[0])] {
        bytes
            .get_mut(offset..offset + field.len())
            .ok_or("a field in the header")?
            .copy_from_slice(field);
    }
    Ok(bytes)
}

/// The bytes of a file with [`odd_header`], in which no two places that lie
/// close together have the same value.
fn odd_file(layout: D750Layout) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut bytes = odd_header(layout)?.to_vec();
    for address in 0..layout.image_size() {
        bytes.push(u8::try_from(address % 251)?);
    }
    Ok(bytes)
}

#[test]
fn a_new_header_is_the_one_that_the_program_or_the_radio_writes() -> TestResult {
    let program = header_with(&[
        (0, b"MCP-D750"),
        (8, b"V1.00"),
        (16, b"TM-D750"),
        (32, &[0]),
        (128, b"K21"),
    ])?;
    let radio = header_with(&[
        (0, b"TM-D750"),
        (8, b"V1.02"),
        (16, b"TM-D750"),
        (32, &[0]),
        (128, b"K21"),
    ])?;
    for (layout, expected) in LAYOUTS.into_iter().zip([program, radio]) {
        let header = D750Header::new(layout, &identity("1.02", "K,2,1")?)?;
        assert_eq!(header.as_bytes(), &expected, "{layout:?}");
        assert_eq!(header.layout(), layout, "it says whose file it is");
        assert_eq!(D750Header::try_from(expected)?, header, "{layout:?} read");
    }
    Ok(())
}

#[test]
fn a_header_of_the_radio_has_room_for_seven_characters_of_firmware() -> TestResult {
    for (firmware, expected) in [
        ("2", b"V2\xFF\xFF\xFF\xFF\xFF\xFF"),
        ("1.02.AZ", b"V1.02.AZ"),
    ] {
        let header = D750Header::new(D750Layout::Radio, &identity(firmware, "K,2,1")?)?;
        assert_eq!(
            header.as_bytes().get(8..16),
            Some(expected.as_slice()),
            "firmware {firmware}"
        );
        assert_eq!(
            header.as_bytes().get(16..23),
            Some(b"TM-D750".as_slice()),
            "the model follows"
        );
    }
    let longest = identity("1.02.AZM", "K,2,1")?;
    assert_eq!(
        D750Header::new(D750Layout::Radio, &longest),
        Err(FileError::UnsupportedFirmware {
            payload: "1.02.AZM".to_owned()
        }),
        "eight characters and the V have no room"
    );
    assert!(
        D750Header::new(D750Layout::Program, &longest).is_ok(),
        "a file of the program does not name the firmware"
    );
    Ok(())
}

#[test]
fn a_new_header_needs_a_type_of_three_characters() -> TestResult {
    for layout in LAYOUTS {
        let header = D750Header::new(layout, &identity("1.02", "J,0,1")?)?;
        assert_eq!(
            header.as_bytes().get(128..131),
            Some(b"J01".as_slice()),
            "{layout:?}: the characters in their order"
        );
        for payload in ["J", "K,22,1", "K,2", "K,2,1,0", ",,2,1", "K,,,1", "K,2,,"] {
            assert_eq!(
                D750Header::new(layout, &identity("1.02", payload)?),
                Err(FileError::UnsupportedRadioType {
                    payload: payload.to_owned(),
                }),
                "{layout:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_header_names_its_radio() -> TestResult {
    for (layout, firmware) in LAYOUTS.into_iter().zip(["1.00", "1.02"]) {
        let header = D750Header::new(layout, &identity("1.02", "K,2,1")?)?;
        assert_eq!(header.identity(), identity(firmware, "K,2,1"), "{layout:?}");
        for (offset, bytes) in [
            (8, b"1.02".as_slice()),
            (8, b"V\xFF".as_slice()),
            (8, b"V\xFF\xFF\xFF\xFF".as_slice()),
            (8, b"\xFF\xFF\xFF\xFF\xFF".as_slice()),
            (9, b" ".as_slice()),
            (13, b"\xFF2".as_slice()),
            (128, b"K\xFF1".as_slice()),
            (128, b"\0\0\0".as_slice()),
        ] {
            let mut odd = *header.as_bytes();
            odd.get_mut(offset..offset + bytes.len())
                .ok_or("a field of the header")?
                .copy_from_slice(bytes);
            let identity = D750Header::try_from(odd)?.identity();
            assert!(identity.is_err(), "{bytes:02X?} at {offset}: {identity:?}");
        }
    }
    Ok(())
}

#[test]
fn a_header_that_is_no_header_is_refused_with_its_bytes() -> TestResult {
    for (layout, signature) in LAYOUTS.into_iter().zip([0..8, 0..7]) {
        let changed = |offset: usize, change: u8| {
            let mut bytes = odd_header(layout)?;
            *bytes.get_mut(offset).ok_or("a byte of the header")? ^= change;
            Ok::<_, Box<dyn std::error::Error>>(bytes)
        };
        for offset in signature {
            let bytes = changed(offset, 1)?;
            let found = *bytes.first_chunk().ok_or("a signature")?;
            assert_eq!(
                D750Header::try_from(bytes),
                Err(FileError::InvalidSignature { found }),
                "{layout:?}: byte {offset} of the signature"
            );
        }
        for offset in 16..23 {
            let bytes = changed(offset, 1)?;
            let found = bytes.get(16..23).ok_or("a model")?.try_into()?;
            assert_eq!(
                D750Header::try_from(bytes),
                Err(FileError::InvalidModel { found }),
                "{layout:?}: byte {offset} of the model"
            );
        }
        for value in 1..=u8::MAX {
            assert_eq!(
                D750Header::try_from(changed(32, value)?),
                Err(FileError::NonzeroReservedByte { value }),
                "{layout:?}: a byte that is always zero"
            );
        }
        assert_eq!(
            D750File::from_bytes(&vec![0; layout.file_size()]),
            Err(FileError::InvalidSignature { found: [0; 8] }),
            "{layout:?}: the length alone makes no file"
        );
    }
    Ok(())
}

#[test]
fn a_header_keeps_the_bytes_without_a_known_meaning() -> TestResult {
    for (layout, signature) in LAYOUTS.into_iter().zip([8, 7]) {
        for offset in signature..D750Header::SIZE {
            if (16..23).contains(&offset) || offset == 32 {
                continue;
            }
            let mut bytes = odd_header(layout)?;
            *bytes.get_mut(offset).ok_or("a byte of the header")? = u8::try_from(offset)?;
            let header = D750Header::try_from(bytes)?;
            assert_eq!(header.as_bytes(), &bytes, "{layout:?}: byte {offset}");
            assert_eq!(header.layout(), layout, "byte {offset} changes no layout");
        }
    }
    Ok(())
}

#[test]
fn a_file_is_read_and_written_byte_for_byte() -> TestResult {
    let sizes = [(1_929_472, 1_929_728), (393_216, 393_472)];
    for (layout, (image_size, file_size)) in LAYOUTS.into_iter().zip(sizes) {
        assert_eq!(layout.image_size(), image_size, "{layout:?}: the memory");
        assert_eq!(layout.file_size(), file_size, "{layout:?}: the file");
        let bytes = odd_file(layout)?;
        let file = D750File::from_bytes(&bytes)?;
        assert_eq!(file.layout(), layout, "the header says whose file it is");
        assert_eq!(file.image_bytes().len(), image_size, "{layout:?}");
        // 1000 % 251 == 247
        assert_eq!(
            file.image_bytes().get(1000).copied(),
            Some(247),
            "{layout:?}: an address counts from the end of the header"
        );
        assert!(file.to_bytes() == bytes, "{layout:?}: every byte is kept");

        let (header, mut image) = file.into_parts();
        let last = image.last_mut().ok_or("a last byte")?;
        *last = 0xE2;
        let file = D750File::new(header, image)?;
        let mut expected = bytes;
        *expected.last_mut().ok_or("a last byte")? = 0xE2;
        assert!(
            file.to_bytes() == expected,
            "{layout:?}: put together again"
        );
    }
    Ok(())
}

#[test]
fn a_file_has_the_length_that_its_header_says() -> TestResult {
    for layout in LAYOUTS {
        let (file, image) = (layout.file_size(), layout.image_size());
        let others = LAYOUTS.into_iter().filter(|other| *other != layout);
        let lengths = others.map(D750Layout::file_size);
        for actual in lengths.chain([D750Header::SIZE, file - 1, file + 1]) {
            let mut bytes = odd_file(layout)?;
            bytes.resize(actual, 0);
            assert_eq!(
                D750File::from_bytes(&bytes),
                Err(FileError::Length {
                    actual,
                    expected: file,
                }),
                "{layout:?}"
            );
        }
        let header = D750Header::try_from(odd_header(layout)?)?;
        for actual in [0, image - 1, image + 1] {
            assert_eq!(
                D750File::new(header.clone(), vec![0; actual]),
                Err(FileError::ImageLength {
                    actual,
                    expected: image,
                }),
                "{layout:?}"
            );
        }
    }
    for actual in [0, 255] {
        assert_eq!(
            D750File::from_bytes(&vec![0; actual]),
            Err(FileError::HeaderTooShort {
                actual,
                minimum: 256,
            }),
            "less than a header"
        );
    }
    Ok(())
}

#[test]
fn a_new_file_has_what_was_read_and_the_fill() -> TestResult {
    assert_eq!(UnreadFill::Erased.byte(), 0xFF);
    assert_eq!(UnreadFill::Zero.byte(), 0x00);
    let memory = memory(&[])?;
    let page = Page::new(Address::new(56)?, 200)?;
    for fill in [UnreadFill::Erased, UnreadFill::Zero] {
        for (layout, first, unread) in [
            (
                D750Layout::Program,
                [0x02, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF].as_slice(),
                [48, 416, 86_016, 393_216, 1_929_471].as_slice(),
            ),
            (
                D750Layout::Radio,
                [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0xFF].as_slice(),
                [48, 416, 86_016, 0x2_0000, 393_215].as_slice(),
            ),
        ] {
            let file = D750File::from_configuration(&memory, layout, fill)?;
            let expected = D750Header::new(layout, &identity("1.02", "K,2,1")?)?;
            assert_eq!(file.header(), &expected, "{layout:?}");
            let image = file.image_bytes();
            assert_eq!(image.get(..first.len()), Some(first), "{layout:?}");
            assert_eq!(
                image.get(56..256),
                Some(pattern(page).as_slice()),
                "{layout:?}: a page that was read"
            );
            for address in unread {
                assert_eq!(
                    image.get(*address).copied(),
                    Some(fill.byte()),
                    "{layout:?}: byte {address} was not read"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn a_new_file_resets_no_profile() -> TestResult {
    let profiles = [0x5_0000, 0x5_2000, 0x5_4000, 0x5_6000, 0x5_8000, 0x5_A000];
    let before = |memory: &Configuration, layout, fill| -> Result<Vec<u8>, FileError> {
        let file = D750File::from_configuration(memory, layout, fill)?;
        let bytes = profiles
            .iter()
            .filter_map(|start| file.image_bytes().get(*start));
        Ok(bytes.copied().collect())
    };
    let backup = memory(&[])?;
    let read = memory(&[(0x5_0000, vec![1]), (0x5_4000, vec![0xFF])])?;
    for layout in LAYOUTS {
        for fill in [UnreadFill::Erased, UnreadFill::Zero] {
            assert_eq!(
                before(&backup, layout, fill)?,
                [0; 6],
                "{layout:?} {fill:?}: the byte before the settings of each"
            );
            assert_eq!(
                before(&read, layout, fill)?,
                [1, 0, 0xFF, 0, 0, 0],
                "{layout:?} {fill:?}: a byte that was read stays"
            );
        }
    }
    Ok(())
}

#[test]
fn a_new_file_has_first_bytes_of_its_own() -> TestResult {
    let memory = memory(&[(0, (0x10..0x18).collect()), (48, vec![0x11; 8])])?;
    for (layout, first) in [
        (
            D750Layout::Program,
            [0x02, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        ),
        (
            D750Layout::Radio,
            [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x16, 0x17],
        ),
    ] {
        let file = D750File::from_configuration(&memory, layout, UnreadFill::Zero)?;
        let image = file.image_bytes();
        assert_eq!(image.get(..8), Some(first.as_slice()), "{layout:?}");
        assert_eq!(
            image.get(48..56),
            Some([0x11; 8].as_slice()),
            "{layout:?}: bytes behind them are as they were read"
        );
        assert_eq!(
            layout.unread(&memory).first().copied(),
            Some(Region::new(416, 480)?),
            "{layout:?}: they do not count as unread"
        );
    }
    Ok(())
}

#[test]
fn what_was_not_read_is_listed() -> TestResult {
    let memory = memory(&[])?;
    let read: u32 = memory.regions().map(Region::len).sum();
    for (layout, first, last, own) in [
        (
            D750Layout::Program,
            Region::new(48, 56)?,
            Region::new(376_320, IMAGE_LENGTH_U32)?,
            8,
        ),
        (
            D750Layout::Radio,
            Region::new(6, 8)?,
            Region::new(376_320, 393_216)?,
            6,
        ),
    ] {
        let unread = layout.unread(&memory);
        assert_eq!(unread.first().copied(), Some(first), "{layout:?}");
        assert_eq!(unread.last().copied(), Some(last), "{layout:?}");
        for region in [Region::new(416, 480)?, Region::new(86_016, 150_784)?] {
            assert!(unread.contains(&region), "{layout:?}: {region:?}");
        }
        let unread_bytes: u32 = unread.iter().map(|region| region.len()).sum();
        assert_eq!(
            usize::try_from(read + unread_bytes + own)?,
            layout.image_size(),
            "{layout:?}: all bytes are read, unread or the file's own"
        );
        let mut read = memory.regions();
        assert!(
            read.all(|read| unread.iter().all(|unread| !unread.overlaps(read))),
            "{layout:?}: what was read is not in the list"
        );
    }
    Ok(())
}

#[test]
fn start_up_pictures_go_into_a_file_of_the_program() -> TestResult {
    let memory = memory(&pictures())?;
    let new = |layout| D750File::from_configuration(&memory, layout, UnreadFill::Erased);
    assert_eq!(
        D750Layout::Program.unread(&memory).last().copied(),
        Some(Region::new(1_929_216, 1_929_472)?),
        "only the last page is missing after them"
    );
    let program = new(D750Layout::Program)?;
    assert_eq!(
        program.image_bytes().get(393_215..393_217),
        Some([0xFF, 0x00].as_slice()),
        "the fill ends where the first picture begins"
    );
    let radio = new(D750Layout::Radio)?;
    assert_eq!(
        radio.image_bytes().len(),
        393_216,
        "the other one ends there"
    );
    assert_eq!(
        D750Layout::Radio.unread(&memory).last().copied(),
        Some(Region::new(376_320, 393_216)?),
        "and lists nothing beyond its end"
    );
    Ok(())
}

#[test]
fn a_new_file_needs_a_standard_backup() -> TestResult {
    let pages = menu_regions().into_iter().flat_map(Region::pages);
    let pages = pages
        .filter(|page| page.address().as_u32() != 8)
        .map(|page| (page, pattern(page)));
    let memory = Configuration::from_pages(identity("1.02", "K,2,1")?, pages)?;
    for layout in LAYOUTS {
        assert_eq!(
            D750File::from_configuration(&memory, layout, UnreadFill::Erased),
            Err(FileError::NotRead(NotRead {
                region: Region::new(8, 48)?
            })),
            "{layout:?}: the first region that is missing"
        );
    }
    Ok(())
}

#[test]
fn a_file_of_the_program_needs_a_known_type() -> TestResult {
    let new = |radio_type, layout| {
        let memory = memory_of(identity("1.02", radio_type)?, &[])?;
        let file = D750File::from_configuration(&memory, layout, UnreadFill::Erased);
        Ok::<_, Box<dyn std::error::Error>>(file)
    };
    assert_eq!(
        new("J,0,1", D750Layout::Program)?,
        Err(FileError::UnknownImageTypeCode {
            payload: "J,0,1".to_owned()
        }),
        "its code is not known"
    );
    assert!(
        new("J,0,1", D750Layout::Radio)?.is_ok(),
        "a file of the radio has no code"
    );
    for layout in LAYOUTS {
        assert_eq!(
            new("K,22,1", layout)?,
            Err(FileError::UnsupportedRadioType {
                payload: "K,22,1".to_owned()
            }),
            "{layout:?}: no header can name it"
        );
    }
    Ok(())
}

#[test]
fn a_new_file_can_be_read_and_restores_nothing() -> TestResult {
    let memory = memory(&[])?;
    for layout in LAYOUTS {
        for fill in [UnreadFill::Erased, UnreadFill::Zero] {
            let file = D750File::from_configuration(&memory, layout, fill)?;
            let bytes = file.to_bytes();
            assert_eq!(bytes.len(), layout.file_size(), "{layout:?}");
            assert_eq!(D750File::from_bytes(&bytes)?, file, "{layout:?}");
            let read = Configuration::from_d750(&file)?;
            let plan = RestorePlan::new(&memory, &read, &[], OperatingModes::Restore)?;
            assert_eq!(plan.replacements(), [], "{layout:?}: the radio holds it");
        }
    }
    Ok(())
}

/// The comment in the header of `file`, with its fill.
fn comment(file: &D750File) -> Option<&[u8]> {
    file.header().as_bytes().get(64..128)
}

/// Black start-up pictures and an empty list of Wi-Fi networks, each of one
/// value.
fn memory_with_parts() -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut others = pictures();
    let networks = MemoryPart::AccessPoints.pages().into_iter();
    others.extend(networks.map(|page| (page.address().as_u32(), vec![0; page.len()])));
    memory(&others)
}

#[test]
fn a_file_names_the_parts_that_it_holds() -> TestResult {
    let whole = memory_with_parts()?;
    let networks = [MemoryPart::AccessPoints];
    let pictures = Profile::ALL.map(MemoryPart::StartupPicture);
    let both = [networks.as_slice(), &pictures].concat();
    for (layout, note, parts) in [
        (
            D750Layout::Program,
            "With networks, pictures 012345",
            both.as_slice(),
        ),
        (D750Layout::Radio, "With networks", &networks),
    ] {
        for fill in [UnreadFill::Erased, UnreadFill::Zero] {
            let file = D750File::from_configuration(&whole, layout, fill)?;
            let mut expected = note.as_bytes().to_vec();
            expected.resize(64, 0xFF);
            assert_eq!(comment(&file), Some(expected.as_slice()), "{layout:?}");
            assert_eq!(file.header().parts().as_deref(), Some(parts), "{layout:?}");
            let read = Configuration::from_d750(&D750File::from_bytes(&file.to_bytes())?)?;
            assert_eq!(read.parts(), parts, "{layout:?}: though it is all zero");
        }
    }
    let standard = memory(&[])?;
    let file = D750File::from_configuration(&standard, D750Layout::Radio, UnreadFill::Zero)?;
    assert_eq!(comment(&file), Some([0xFF; 64].as_slice()), "no comment");
    assert_eq!(file.header().parts(), None);
    assert_eq!(Configuration::from_d750(&file)?.parts(), []);
    Ok(())
}

#[test]
fn a_file_with_a_note_names_what_is_stored_later() -> TestResult {
    let whole = memory_with_parts()?;
    let standard = memory(&[])?;
    for (comment_before, comment_after) in [
        (
            b"With positions".as_slice(),
            b"With networks, positions".as_slice(),
        ),
        (b"With love", b"With love"),
        (b"", b""),
    ] {
        let mut bytes =
            D750File::from_configuration(&standard, D750Layout::Radio, UnreadFill::Zero)?
                .to_bytes();
        for (place, byte) in bytes.iter_mut().skip(64).zip(comment_before) {
            *place = *byte;
        }
        let mut file = D750File::from_bytes(&bytes)?;
        whole.store(&mut file)?;
        let mut expected = comment_after.to_vec();
        expected.resize(64, 0xFF);
        assert_eq!(comment(&file), Some(expected.as_slice()));
    }
    Ok(())
}

#[test]
fn a_part_that_a_note_does_not_name_was_not_read() -> TestResult {
    let whole = memory_with_parts()?;
    let file = D750File::from_configuration(&whole, D750Layout::Radio, UnreadFill::Erased)?;
    let mut bytes = file.to_bytes();
    let [paired] = MemoryPart::PairedDevices.regions()[..] else {
        return Err("the list is one region".into());
    };
    *bytes
        .get_mut(D750Header::SIZE + paired.start() as usize)
        .ok_or("a byte of the list")? = 1;
    let read = Configuration::from_d750(&D750File::from_bytes(&bytes)?)?;
    assert_eq!(read.parts(), [MemoryPart::AccessPoints], "the note decides");

    // Another comment says nothing, and the bytes decide.
    *bytes.get_mut(64).ok_or("the comment")? = b'w';
    let read = Configuration::from_d750(&D750File::from_bytes(&bytes)?)?;
    assert_eq!(read.parts(), [MemoryPart::PairedDevices]);
    Ok(())
}

#[test]
fn a_changed_configuration_changes_nothing_else_in_a_file() -> TestResult {
    let changed = Region::new(0x1_0010, 0x1_0012)?;
    for layout in LAYOUTS {
        let (_header, image) = D750File::from_bytes(&odd_file(layout)?)?.into_parts();
        let header = D750Header::new(layout, &identity("1.02", "K,2,1")?)?;
        let mut file = D750File::new(header, image)?;
        let before = file.to_bytes();
        let mut memory = Configuration::from_d750(&file)?;
        memory.store(&mut file)?;
        assert!(file.to_bytes() == before, "{layout:?}: nothing was changed");

        memory.bytes_mut(changed)?.copy_from_slice(b"AB");
        memory.store(&mut file)?;
        let mut expected = before;
        expected
            .get_mut(0x1_0110..0x1_0112)
            .ok_or("bytes of the file")?
            .copy_from_slice(b"AB");
        assert!(file.to_bytes() == expected, "{layout:?}: two bytes changed");
    }
    Ok(())
}

#[test]
fn a_configuration_goes_into_a_file_as_far_as_it_reaches() -> TestResult {
    let mut others = pictures();
    others.push((0, vec![0x33; 8]));
    let memory = memory(&others)?;
    for (layout, own, picture) in [
        (D750Layout::Program, 8, true),
        (D750Layout::Radio, 6, false),
    ] {
        let header = D750Header::new(layout, &identity("1.01", "K,2,1")?)?;
        let mut file = D750File::new(header, vec![0x44; layout.image_size()])?;
        memory.store(&mut file)?;
        let mut first = vec![0x44; own];
        first.resize(8, 0x33);
        assert_eq!(
            file.image_bytes().get(..8),
            Some(first.as_slice()),
            "{layout:?}: the first bytes are the file's own"
        );
        assert_eq!(
            file.image_bytes().get(48).copied(),
            Some(0x44),
            "{layout:?}: what was not read stays"
        );
        assert_eq!(
            file.image_bytes().get(393_216).copied(),
            picture.then_some(0),
            "{layout:?}: the pictures"
        );
    }
    Ok(())
}

#[test]
fn a_configuration_does_not_go_into_the_file_of_another_radio() -> TestResult {
    let memory = memory(&[])?;
    for layout in LAYOUTS {
        let header = D750Header::new(layout, &identity("1.02", "E,2,1")?)?;
        let mut file = D750File::new(header, vec![0; layout.image_size()])?;
        let before = file.clone();
        let refused = memory.store(&mut file);
        assert!(
            matches!(refused, Err(ConfigurationError::IdentityMismatch { .. })),
            "{layout:?}: {refused:?}"
        );
        assert_eq!(file, before, "{layout:?}: the file stays as it was");

        let header = D750Header::try_from(odd_header(layout)?)?;
        let mut file = D750File::new(header, vec![0; layout.image_size()])?;
        let refused = memory.store(&mut file);
        assert!(
            matches!(refused, Err(ConfigurationError::FileHeader(_))),
            "{layout:?}: {refused:?}"
        );
    }
    Ok(())
}
