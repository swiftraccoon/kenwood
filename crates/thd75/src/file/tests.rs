use super::*;
use crate::memory::ChannelEntry;
use crate::test_folder::TestFolder;
use crate::types::RegularChannel;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// An image without channels, with a mark in its last byte.
fn image() -> Result<MemoryImage, Box<dyn std::error::Error>> {
    let mut image = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
    let mut channels = image.channels_mut();
    for number in RegularChannel::all() {
        channels.set(&ChannelEntry::empty(number))?;
    }
    image.write_region(TOTAL_SIZE - 1, &[0x5A])?;
    Ok(image)
}

/// A header with the identifier of the TH-D75E, and made-up bytes after it.
fn header() -> Result<ConfigHeader, FileError> {
    let mut raw = [0xA5; HEADER_SIZE];
    for (byte, stored) in raw.iter_mut().zip(*b"Data For TH-D75E") {
        *byte = stored;
    }
    ConfigHeader::try_from(raw)
}

#[test]
fn a_header_names_its_model() -> TestResult {
    for (model, identifier, text) in [
        (
            ConfigFileModel::ThD75A,
            *b"Data For TH-D75A",
            "Data For TH-D75A",
        ),
        (
            ConfigFileModel::ThD75E,
            *b"Data For TH-D75E",
            "Data For TH-D75E",
        ),
        (
            ConfigFileModel::RegionNeutral,
            *b"Data For TH-D75\0",
            "Data For TH-D75",
        ),
    ] {
        assert_eq!(model.identifier(), identifier, "{model:?}");
        assert_eq!(model.to_string(), text, "{model:?}");
        let header = ConfigHeader::new(model);
        assert_eq!(header.model(), model, "of a new header");
        let (name, rest) = header.as_bytes().split_at(MODEL_IDENTIFIER_SIZE);
        assert_eq!(name, identifier, "at the start of the header");
        assert!(rest.iter().all(|&byte| byte == 0), "the rest is zero");
        assert_eq!(ConfigHeader::try_from(*header.as_bytes())?, header);
    }
    assert_eq!(
        format!("{:>18}", ConfigFileModel::ThD75A),
        "  Data For TH-D75A"
    );
    Ok(())
}

#[test]
fn a_header_of_another_radio_is_refused() {
    for found in [*b"Data For TH-D74A", *b"Data For TH-D75\xFF", [0; 16]] {
        let mut raw = [0; HEADER_SIZE];
        for (byte, stored) in raw.iter_mut().zip(found) {
            *byte = stored;
        }
        let expected = FileError::Model { found };
        assert_eq!(ConfigHeader::try_from(raw), Err(expected.clone()));
        let mut file = raw.to_vec();
        file.resize(FILE_SIZE, 0);
        assert_eq!(RadioConfig::from_bytes(&file).err(), Some(expected));
    }
}

#[test]
fn a_file_keeps_every_byte() -> TestResult {
    let header = header()?;
    let config = RadioConfig::new(header.clone(), image()?);
    let file = config.to_bytes();
    assert_eq!(file.len(), FILE_SIZE);
    assert_eq!(
        file,
        [header.as_bytes().as_slice(), image()?.as_raw()].concat(),
        "the header, then the image"
    );

    let mut again = RadioConfig::from_bytes(&file)?;
    assert_eq!(again.header(), &header);
    assert_eq!(again.to_bytes(), file);

    again.memory_image_mut().write_region(0x639, &[0x40])?;
    let changed = again.to_bytes();
    let differences: Vec<usize> = (0..FILE_SIZE)
        .filter(|&at| changed.get(at) != file.get(at))
        .collect();
    assert_eq!(differences, [HEADER_SIZE + 0x639], "only the changed byte");
    let (kept, memory) = again.into_parts();
    assert_eq!(kept, header);
    assert_eq!(memory.read_region(0x639, 1), Some([0x40].as_slice()));
    Ok(())
}

#[test]
fn a_damaged_channel_does_not_hide_the_others() -> TestResult {
    let mut memory = image()?;
    // A programmed channel whose step has a value that the radio does not know.
    memory.write_region(0x2000, &[0, 0, 0, 0xFF])?;
    memory.write_region(0x4000, &[1, 0, 0, 0, 0, 0, 0, 0, 0xF0])?;
    let file = RadioConfig::new(header()?, memory).to_bytes();
    let config = RadioConfig::from_bytes(&file)?;
    let channels = config.memory_image().channels();
    let damaged = channels.get(RegularChannel::new(0)?);
    assert!(damaged.is_err(), "{damaged:?}");
    let next = RegularChannel::new(1)?;
    assert_eq!(channels.get(next)?, ChannelEntry::empty(next));
    Ok(())
}

#[test]
fn a_file_of_another_length_is_refused() -> TestResult {
    let file = RadioConfig::new(header()?, image()?).to_bytes();
    let longer = [file.as_slice(), &[0]].concat();
    let shorter = file.get(..FILE_SIZE - 1).ok_or("a shorter file")?;
    for part in [&[][..], &[0; HEADER_SIZE - 1], shorter, &longer] {
        let expected = FileError::Length { actual: part.len() };
        assert_eq!(RadioConfig::from_bytes(part).err(), Some(expected));
    }
    Ok(())
}

#[test]
fn the_length_and_the_name_tell_the_form_of_a_backup() -> TestResult {
    let memory = image()?;
    let raw = memory.as_raw().to_vec();
    let file = RadioConfig::new(header()?, memory).to_bytes();
    for (name, bytes) in [
        ("memory.bin", &raw),
        ("d75", &raw),
        ("memory.bin", &file),
        ("radio.d75", &file),
        ("radio.D75", &file),
    ] {
        let backup = MemoryImage::from_backup(name, bytes.clone())?;
        assert_eq!(backup.as_raw(), raw, "{name}, {} bytes", bytes.len());
    }
    let refused = |name: &str, bytes: &[u8]| MemoryImage::from_backup(name, bytes.to_vec()).err();
    let cut = file.get(..TOTAL_SIZE).ok_or("a cut file")?;
    let actual = TOTAL_SIZE;
    assert_eq!(
        refused("radio.D75", cut),
        Some(FileError::Length { actual }),
        "a file that lost its end is no memory image"
    );
    for actual in [0, TOTAL_SIZE - 1, TOTAL_SIZE + 1, FILE_SIZE - 1] {
        let part = file.get(..actual).ok_or("a part of the file")?;
        let length = FileError::BackupLength { actual };
        assert_eq!(refused("memory.bin", part), Some(length));
        let length = FileError::Length { actual };
        assert_eq!(refused("radio.d75", part), Some(length));
    }
    let found = [0; MODEL_IDENTIFIER_SIZE];
    assert_eq!(
        refused("memory.bin", &vec![0; FILE_SIZE]),
        Some(FileError::Model { found }),
        "a header has to name the radio, whatever the name of the file"
    );
    Ok(())
}

#[test]
fn a_backup_is_opened_by_its_path() -> TestResult {
    let folder = TestFolder::new()?;
    let path = folder.path().join("radio.d75");
    let memory = image()?;

    let missing = MemoryImage::open(&path);
    assert!(
        matches!(&missing, Err(OpenError::Read { path: named, source })
            if *named == path && source.kind() == io::ErrorKind::NotFound),
        "{missing:?}"
    );

    std::fs::write(&path, memory.as_raw())?;
    let Err(cut) = MemoryImage::open(&path) else {
        return Err("a file that lost its end was taken for an image".into());
    };
    assert_eq!(
        cut.to_string(),
        format!(
            "{} is no backup of a TH-D75: a .d75 file has 500736 bytes, not 500480",
            path.display()
        )
    );

    let mut file = RadioConfig::new(header()?, memory.clone()).to_bytes();
    std::fs::write(&path, &file)?;
    assert_eq!(MemoryImage::open(&path)?.as_raw(), memory.as_raw());

    file.push(0);
    std::fs::write(&path, &file)?;
    let longer = MemoryImage::open(&path);
    assert!(
        matches!(&longer, Err(OpenError::TooLong { path: named }) if *named == path),
        "{longer:?}"
    );
    Ok(())
}

#[test]
fn errors_tell_what_is_wrong() {
    for (error, text) in [
        (
            FileError::Length { actual: 100 },
            "a .d75 file has 500736 bytes, not 100",
        ),
        (
            FileError::BackupLength { actual: 100 },
            "a backup has 500736 bytes as a .d75 file and 500480 as a memory image, not 100",
        ),
        (
            FileError::Model {
                found: *b"Data For TH-D75\xFF",
            },
            "the header names no TH-D75: Data For TH-D75\\xff",
        ),
    ] {
        assert_eq!(error.to_string(), text);
    }
}
