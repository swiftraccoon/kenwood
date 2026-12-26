use super::*;
use crate::file::{D750File, D750Layout, UnreadFill};
use crate::memory::configuration::fixture::{filled, identity, standard};
use crate::radio::programming::PageReplacement;
use crate::types::PAGE_SIZE;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A picture in which hardly any pixel is like its neighbor.
fn picture() -> Result<StartupPicture, StartupPictureError> {
    let pixels: Vec<u8> = (0..PIXELS)
        .flat_map(|pixel| [pixel, pixel / 320, pixel * 7])
        .map(|color| u8::try_from(color % 256).unwrap_or_default())
        .collect();
    StartupPicture::from_rgb(&pixels)
}

/// A radio of which only the picture of `profile` was read, and holds `byte`.
fn radio(profile: Profile, byte: u8) -> Result<Configuration, Box<dyn std::error::Error>> {
    filled(&StartupPicture::regions(profile), byte)
}

/// The pages that a radio is sent for `picture`.
fn pages(
    held: &Configuration,
    picture: &StartupPicture,
    profile: Profile,
) -> Result<Vec<PageReplacement>, Box<dyn std::error::Error>> {
    let mut after = held.clone();
    picture.store(&mut after, profile)?;
    assert_eq!(StartupPicture::read(&after, profile)?, *picture);
    Ok(held.replacements(&after)?)
}

#[test]
fn two_bytes_hold_a_pixel() {
    for (pixel, stored) in [
        ([0, 0, 0], [0x00, 0x00]),
        ([255, 255, 255], [0xFF, 0xFF]),
        ([255, 0, 0], [0x00, 0xF8]),
        ([0, 255, 0], [0xE0, 0x07]),
        ([0, 0, 255], [0x1F, 0x00]),
        // The nearest level, up or down.
        ([4, 2, 4], [0x00, 0x00]),
        ([5, 3, 5], [0x21, 0x08]),
    ] {
        assert_eq!(store(pixel), stored, "{pixel:?}");
    }
    // 4 of 31 is 32.9 of 255, and 62 of 63 is 250.95.
    assert_eq!(show([0xC4, 0x27]), [33, 251, 33]);
}

#[test]
fn every_stored_pixel_is_shown_as_what_is_stored_for_it() {
    for bits in 0..=u16::MAX {
        let stored = bits.to_le_bytes();
        assert_eq!(store(show(stored)), stored, "{bits:#06x}");
    }
}

#[test]
fn a_file_keeps_the_picture() -> TestResult {
    let picture = picture()?;
    assert_eq!(StartupPicture::from_bmp(&picture.to_bmp())?, picture);
    assert_eq!(StartupPicture::from_rgb(&picture.to_rgb())?, picture);
    Ok(())
}

#[test]
fn the_first_pixel_is_at_the_top_left() -> TestResult {
    let mut pixels = vec![0; PIXELS * RGB];
    if let Some(first) = pixels.first_chunk_mut::<RGB>() {
        *first = [255, 0, 0];
    }
    let picture = StartupPicture::from_rgb(&pixels)?;
    assert_eq!(
        picture.stored.first_chunk(),
        Some(&[0x00, 0xF8, 0x00, 0x00])
    );
    let file = picture.to_bmp();
    let last_row = file.len() - 320 * RGB;
    assert_eq!(
        file.get(last_row..last_row + 4),
        Some([0, 0, 255, 0].as_slice()),
        "a file begins with the row at the bottom"
    );
    Ok(())
}

#[test]
fn an_error_says_what_to_do() -> TestResult {
    let refusal = |file: &[u8]| StartupPicture::from_bmp(file).map_err(|error| error.to_string());
    assert_eq!(
        refusal(b"\x89PNG"),
        Err("this is no BMP file; save the picture as BMP, with 24 bits per pixel".to_owned())
    );
    let other_size = |width: u32, height: u32| {
        format!("the picture has {width} by {height} pixels; the radio shows 320 by 240")
    };
    for (width, height) in [(319, 240), (320, 239)] {
        let pixels = vec![0; usize::try_from(width * height)? * RGB];
        assert_eq!(
            refusal(&write_bmp(width, height, &pixels)?),
            Err(other_size(width, height))
        );
    }
    let file = picture()?.to_bmp();
    let mut large = file.clone();
    let size = large.get_mut(18..26).ok_or("the size in the header")?;
    size.copy_from_slice(&[8_000_u32.to_le_bytes(), 6_000_u32.to_le_bytes()].concat());
    assert_eq!(
        refusal(&large),
        Err(other_size(8_000, 6_000)),
        "the size counts, not the pixels that the file lacks"
    );
    let (_, cut) = file.split_last().ok_or("a file has bytes")?;
    assert_eq!(
        refusal(cut),
        Err("the BMP file ends before the last pixel".to_owned())
    );
    let mut compressed = file;
    if let Some(form) = compressed.get_mut(30) {
        *form = 1;
    }
    assert_eq!(
        refusal(&compressed),
        Err(
            "the pixels of the BMP file are compressed or in an unusual form; save the picture \
             with 24 bits per pixel"
                .to_owned()
        )
    );
    for length in [0, PIXELS * 3 - 1, PIXELS * 3 + 1, PIXELS * 4] {
        let error = StartupPicture::from_rgb(&vec![0; length]).err();
        assert_eq!(error, Some(StartupPictureError::Length { length }));
    }
    Ok(())
}

#[test]
fn only_pages_that_hold_something_else_are_written() -> TestResult {
    for profile in Profile::ALL {
        let white = StartupPicture::from_rgb(&vec![255; PIXELS * 3])?;
        let held = radio(profile, 0xFF)?;
        assert_eq!(StartupPicture::read(&held, profile)?, white);
        assert_eq!(pages(&held, &white, profile)?, []);

        // One black pixel, the first of the second page.
        let mut pixels = vec![255; PIXELS * 3];
        for color in pixels.iter_mut().skip(128 * 3).take(3) {
            *color = 0;
        }
        let dotted = StartupPicture::from_rgb(&pixels)?;
        let mut page = vec![0xFF; PAGE_SIZE];
        for byte in page.iter_mut().take(2) {
            *byte = 0;
        }
        let second = startup_picture(profile).pages().into_iter().nth(1);
        let second = second.ok_or("a picture takes many pages")?;
        assert_eq!(
            pages(&held, &dotted, profile)?,
            [PageReplacement::new(second, &[0xFF; PAGE_SIZE], &page)?]
        );
        assert_eq!(pages(&held, &picture()?, profile)?.len(), 600);
    }
    Ok(())
}

#[test]
fn a_picture_that_was_not_read_is_no_white_one() -> TestResult {
    let mut held = radio(Profile::PmOff, 0)?;
    let before = held.clone();
    let missing = NotRead {
        region: startup_picture(Profile::Pm1),
    };
    let refused = Err(StartupPictureError::NotRead(missing));
    assert_eq!(StartupPicture::read(&held, Profile::Pm1).map(drop), refused);
    assert_eq!(picture()?.store(&mut held, Profile::Pm1), refused);
    assert_eq!(held, before);
    Ok(())
}

#[test]
fn a_file_of_the_program_holds_the_pictures() -> TestResult {
    let picture = picture()?;
    let mut held = radio(Profile::Pm2, 0)?;
    picture.store(&mut held, Profile::Pm2)?;
    let standard = standard(0)?;
    let pages = standard.pages().chain(held.pages());
    let pages = pages.map(|(page, bytes)| (page, bytes.to_vec()));
    let configuration = Configuration::from_pages(identity()?, pages)?;
    for (layout, held) in [(D750Layout::Program, true), (D750Layout::Radio, false)] {
        let file = D750File::from_configuration(&configuration, layout, UnreadFill::Zero)?;
        let file = Configuration::from_d750(&file)?;
        let read = StartupPicture::read(&file, Profile::Pm2).ok();
        assert_eq!(read, held.then(|| picture.clone()), "{layout:?}");
        assert!(
            StartupPicture::read(&file, Profile::Pm1).is_err(),
            "{layout:?}: the pictures that were not read are only a fill"
        );
    }
    Ok(())
}
