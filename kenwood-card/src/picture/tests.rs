use proptest::prelude::*;

use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const RED: [u8; RGB] = [255, 0, 0];
const GREEN: [u8; RGB] = [0, 255, 0];
const BLUE: [u8; RGB] = [0, 0, 255];
const WHITE: [u8; RGB] = [255; RGB];
const BLACK: [u8; RGB] = [0; RGB];

/// A file with these headers: `more` follows the 40 bytes that every picture
/// header has, as the rest of a longer one, color masks or a palette.
struct Sample<'a> {
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    compression: u32,
    header: u32,
    listed: u32,
    more: &'a [u8],
    /// Where the file says that its pixels begin, if not behind `more`.
    start: Option<u32>,
    pixels: &'a [u8],
}

impl Default for Sample<'_> {
    fn default() -> Self {
        Self {
            width: 2,
            height: 2,
            planes: 1,
            bits: 24,
            compression: UNCOMPRESSED,
            header: 40,
            listed: 0,
            more: &[],
            start: None,
            pixels: &[],
        }
    }
}

impl Sample<'_> {
    fn file(&self) -> Result<Vec<u8>, std::num::TryFromIntError> {
        let behind = u32::try_from(HEADERS + self.more.len())?;
        let start = self.start.unwrap_or(behind);
        let mut file = b"BM".to_vec();
        file.extend([0; 8]);
        file.extend(start.to_le_bytes());
        file.extend(self.header.to_le_bytes());
        file.extend(self.width.to_le_bytes());
        file.extend(self.height.to_le_bytes());
        file.extend(self.planes.to_le_bytes());
        file.extend(self.bits.to_le_bytes());
        file.extend(self.compression.to_le_bytes());
        file.extend([0; 12]);
        file.extend(self.listed.to_le_bytes());
        file.extend([0; 4]);
        file.extend(self.more);
        file.extend(self.pixels);
        Ok(file)
    }

    /// The pixels that are read from it.
    fn read(&self) -> Result<Vec<[u8; RGB]>, Box<dyn std::error::Error>> {
        let file = self.file()?;
        let rgb = Bmp::parse(&file)?.to_rgb()?;
        Ok(rgb.as_chunks::<RGB>().0.to_vec())
    }
}

/// Masks in the order of the file: red, green, blue and what else is given.
fn masks(bits: &[u32]) -> Vec<u8> {
    bits.iter().flat_map(|mask| mask.to_le_bytes()).collect()
}

#[test]
fn rows_come_from_the_top_whichever_way_they_are_stored() -> TestResult {
    // Two pixels take six bytes, and a row takes eight.
    let pixels = [
        0, 0, 255, 0, 255, 0, 9, 9, // red, green
        255, 0, 0, 255, 255, 255, 9, 9, // blue, white
    ];
    let from_bottom = Sample {
        pixels: &pixels,
        ..Sample::default()
    };
    assert_eq!(
        from_bottom.read()?,
        [BLUE, WHITE, RED, GREEN],
        "the last row comes first"
    );
    let from_top = Sample {
        height: -2,
        pixels: &pixels,
        ..Sample::default()
    };
    assert_eq!(
        from_top.read()?,
        [RED, GREEN, BLUE, WHITE],
        "a negative height turns the rows round"
    );
    Ok(())
}

#[test]
fn a_palette_names_the_colors() -> TestResult {
    let palette = [
        0, 0, 0, 0, // black
        0, 0, 255, 0, // red
        255, 0, 0, 0, // blue
    ];
    let sample = |bits, pixels| Sample {
        width: 3,
        height: -1,
        bits,
        listed: 3,
        more: &palette,
        pixels,
        ..Sample::default()
    };
    assert_eq!(
        sample(8, &[1, 2, 0, 9]).read()?,
        [RED, BLUE, BLACK],
        "a byte for each pixel"
    );
    assert_eq!(
        sample(4, &[0x12, 0x0F, 0, 0]).read()?,
        [RED, BLUE, BLACK],
        "the first pixel stands in the higher half"
    );
    assert_eq!(
        sample(1, &[0b1010_0000, 0, 0, 0]).read()?,
        [RED, BLACK, RED],
        "the first pixel stands in the highest bit"
    );
    assert_eq!(
        sample(4, &[0x7F, 0, 0, 0]).read()?,
        [BLACK; 3],
        "a color that the palette lacks is black"
    );
    let every_color: Vec<u8> = (0..=255)
        .flat_map(|level| [level, level, level, 0])
        .collect();
    let gray = Sample {
        width: 1,
        height: 1,
        bits: 8,
        more: &every_color,
        pixels: &[200, 0, 0, 0],
        ..Sample::default()
    };
    assert_eq!(gray.read()?, [[200; RGB]], "no count stands for all 256");
    Ok(())
}

#[test]
fn colors_stand_where_the_masks_say() -> TestResult {
    let read = |bits, compression, header, more: &[u8], pixels: &[u8]| {
        Sample {
            width: 1,
            height: 1,
            bits,
            compression,
            header,
            more,
            pixels,
            ..Sample::default()
        }
        .read()
    };
    assert_eq!(
        read(16, 0, 40, &[], &[0x00, 0x7C, 0, 0])?,
        [RED],
        "without masks a color has 5 bits"
    );
    assert_eq!(
        read(16, 0, 40, &[], &[0x10, 0x80, 0, 0])?,
        [[0, 0, 132]],
        "and the highest bit says nothing"
    );
    let rgb565 = masks(&[0xF800, 0x07E0, 0x001F]);
    assert_eq!(
        read(16, MASKS, 40, &rgb565, &[0xE0, 0x07, 0, 0])?,
        [GREEN],
        "with masks green has 6 bits here"
    );
    assert_eq!(
        read(32, 0, 40, &[], &[0, 0, 255, 0])?,
        [RED],
        "a fourth byte that no mask claims says nothing"
    );
    let swapped = masks(&[0xFF, 0xFF00, 0xFF_0000]);
    assert_eq!(
        read(32, MASKS, 40, &swapped, &[255, 0, 0, 0])?,
        [RED],
        "the masks give the order"
    );
    Ok(())
}

#[test]
fn black_shows_through_where_a_picture_is_transparent() -> TestResult {
    let masks = masks(&[0xFF_0000, 0xFF00, 0xFF, 0xFF00_0000]);
    let pixels = [
        255, 255, 255, 255, // opaque
        255, 255, 255, 0, // transparent
        255, 0, 0, 128, // half of each
    ];
    // The header of 124 bytes always has the fourth mask.
    let mut long_header = masks.clone();
    long_header.resize(84, 0);
    for (compression, header, more) in [(MASKS_AND_OPACITY, 40, &masks), (MASKS, 124, &long_header)]
    {
        let sample = Sample {
            width: 3,
            height: 1,
            bits: 32,
            compression,
            header,
            more,
            pixels: &pixels,
            ..Sample::default()
        };
        assert_eq!(sample.read()?, [WHITE, BLACK, [0, 0, 128]], "{header}");
    }
    Ok(())
}

#[test]
fn what_is_not_read_is_refused() -> TestResult {
    let refusal = |file: &[u8]| Bmp::parse(file).err();
    let whole = Sample::default().file()?;
    let (_, cut) = whole.split_last().ok_or("a file has bytes")?;
    for (why, file) in [
        ("its headers are cut", cut),
        ("a PNG file", b"\x89PNG"),
        ("nothing", &[]),
    ] {
        assert_eq!(refusal(file), Some(PictureError::NotBmp), "{why}");
    }
    let sample = |width, height, planes, start| Sample {
        width,
        height,
        planes,
        start,
        ..Sample::default()
    };
    for (why, sample) in [
        ("a negative width", sample(-2, 2, 1, None)),
        ("no width", sample(0, i32::MAX, 1, None)),
        ("no height", sample(2, 0, 1, None)),
        ("no plane", sample(2, 2, 0, None)),
        ("two planes", sample(2, 2, 2, None)),
        ("pixels in the file header", sample(2, 2, 1, Some(13))),
        ("pixels in the picture header", sample(2, 2, 1, Some(53))),
    ] {
        assert_eq!(
            refusal(&sample.file()?),
            Some(PictureError::NotBmp),
            "{why}"
        );
    }
    let gaps = masks(&[0b101, 0xFF00, 0xFF_0000]);
    let missing = masks(&[0, 0xFF00, 0xFF_0000]);
    for (why, sample) in [
        (
            "the header of OS/2",
            Sample {
                header: 12,
                ..Sample::default()
            },
        ),
        (
            "run lengths",
            Sample {
                bits: 8,
                compression: 1,
                ..Sample::default()
            },
        ),
        (
            "a color without bits",
            Sample {
                bits: 32,
                compression: MASKS,
                more: &missing,
                ..Sample::default()
            },
        ),
        (
            "a color in bits apart from each other",
            Sample {
                bits: 32,
                compression: MASKS,
                more: &gaps,
                ..Sample::default()
            },
        ),
        (
            "a palette that ends early",
            Sample {
                bits: 8,
                more: &[0; 100],
                ..Sample::default()
            },
        ),
    ] {
        assert_eq!(
            refusal(&sample.file()?),
            Some(PictureError::Unsupported),
            "{why}"
        );
    }
    Ok(())
}

#[test]
fn a_file_that_ends_early_has_no_pixels() -> TestResult {
    let file = Sample {
        pixels: &[0; 15],
        ..Sample::default()
    }
    .file()?;
    let read = Bmp::parse(&file)?;
    assert_eq!(
        (read.width(), read.height(), read.bits_per_pixel()),
        (2, 2, 24),
        "the headers are whole"
    );
    assert_eq!(
        read.to_rgb(),
        Err(PictureError::Incomplete),
        "the last byte is missing"
    );
    let endless = Sample {
        width: i32::MAX,
        height: i32::MIN,
        bits: 32,
        ..Sample::default()
    }
    .file()?;
    let read = Bmp::parse(&endless)?;
    assert_eq!(
        read.to_rgb(),
        Err(PictureError::Incomplete),
        "nothing is set aside for its pixels"
    );
    Ok(())
}

#[test]
fn a_picture_is_written_with_three_bytes_for_each_pixel() {
    for (width, height, given, expected) in [
        (2, 2, 11, 12),
        (2, 2, 13, 12),
        (0, 5, 1, 0),
        (u32::MAX, u32::MAX, 3, usize::MAX),
    ] {
        let found = write_bmp(width, height, &vec![0; given]);
        let refusal = PictureError::Length {
            expected,
            found: given,
        };
        assert_eq!(found, Err(refusal), "{width} by {height}");
    }
}

/// Bytes that differ from pixel to pixel.
fn pattern(width: u32, height: u32) -> Vec<u8> {
    let pixels = (0..height).flat_map(|row| (0..width).map(move |column| (row, column)));
    pixels
        .flat_map(|(row, column)| [row, column, row + column])
        .map(|color| u8::try_from(color % 256).unwrap_or_default())
        .collect()
}

#[test]
fn a_capture_has_the_size_of_its_screen() -> TestResult {
    for (radio, width, height) in [(Radio::ThD75, 240, 180), (Radio::TmD750, 320, 240)] {
        let rgb = pattern(width, height);
        let file = write_bmp(width, height, &rgb)?;
        let capture = ScreenCapture::parse(&file)?;
        assert_eq!(capture.radio(), radio, "{width} by {height}");
        assert_eq!(
            (capture.width(), capture.height()),
            (width, height),
            "{radio:?}"
        );
        assert_eq!(capture.rgb(), rgb, "{radio:?} has the rows from the top");
        assert_eq!(
            capture.to_bmp(),
            file,
            "{radio:?} is written as it was read"
        );
        assert_eq!(
            ScreenCapture::new(radio, rgb.clone())?,
            capture,
            "{radio:?}"
        );
        assert_eq!(capture.into_rgb(), rgb, "{radio:?} gives its pixels back");

        let mut from_top = file.clone();
        let negative = (-i32::try_from(height)?).to_le_bytes();
        let places = from_top.iter_mut().skip(22).zip(negative);
        places.for_each(|(byte, other)| *byte = other);
        let mut rows: Vec<&[u8]> = file
            .get(HEADERS..)
            .ok_or("pixels")?
            .chunks_exact(usize::try_from(width * 3)?)
            .collect();
        rows.reverse();
        from_top.truncate(HEADERS);
        from_top.extend(rows.concat());
        let turned = ScreenCapture::parse(&from_top)?;
        assert_eq!(
            turned.rgb(),
            rgb,
            "{radio:?} with the rows in the other order"
        );
    }
    Ok(())
}

#[test]
fn a_capture_has_the_headers_that_a_th_d75_writes() -> TestResult {
    let file = ScreenCapture::new(Radio::ThD75, vec![0; 129_600])?.to_bmp();
    let headers = [
        b"BM".as_slice(),
        &129_654_u32.to_le_bytes(), // bytes of the file
        &[0; 4],
        &54_u32.to_le_bytes(), // bytes before the pixels
        &40_u32.to_le_bytes(), // bytes of the picture header
        &240_u32.to_le_bytes(),
        &180_u32.to_le_bytes(),
        &1_u16.to_le_bytes(),       // planes
        &24_u16.to_le_bytes(),      // bits per pixel
        &0_u32.to_le_bytes(),       // compression
        &129_600_u32.to_le_bytes(), // bytes of the pixels
        &[0; 16],                   // resolution and colors
    ]
    .concat();
    assert_eq!(file.len(), 129_654, "the pixels follow the headers");
    assert_eq!(file.get(..54), Some(headers.as_slice()), "every field");
    Ok(())
}

#[test]
fn a_picture_that_is_no_capture_is_refused() -> TestResult {
    let sample = |width, height, bits| Sample {
        width,
        height,
        bits,
        ..Sample::default()
    };
    for (width, height, bits) in [
        (240, 181, 24),
        (241, 180, 24),
        (319, 240, 24),
        (320, 239, 24),
        (240, 180, 32),
        (320, 240, 16),
        (8_000, 6_000, 24),
        (i32::MAX, i32::MAX, 32),
    ] {
        assert_eq!(
            ScreenCapture::parse(&sample(width, height, bits).file()?),
            Err(PictureError::NotCapture {
                width: width.unsigned_abs(),
                height: height.unsigned_abs(),
                bits_per_pixel: bits
            }),
            "the size counts before the missing pixels do"
        );
    }
    let file = write_bmp(320, 240, &pattern(320, 240))?;
    let (_, cut) = file.split_last().ok_or("a file has bytes")?;
    assert_eq!(
        ScreenCapture::parse(cut),
        Err(PictureError::Incomplete),
        "the last byte is missing"
    );
    assert_eq!(
        ScreenCapture::parse(b"short"),
        Err(PictureError::NotBmp),
        "another file"
    );
    for (radio, expected) in [(Radio::ThD75, 129_600), (Radio::TmD750, 230_400)] {
        assert_eq!(
            ScreenCapture::new(radio, vec![0; 3]),
            Err(PictureError::Length { expected, found: 3 }),
            "{radio:?} has more pixels than one"
        );
    }
    Ok(())
}

proptest! {
    #[test]
    fn what_is_written_is_read_back(
        (width, height, rgb) in (1_u32..9, 1_u32..9).prop_flat_map(|(width, height)| {
            let bytes = usize::try_from(width * height).unwrap_or_default() * RGB;
            (Just(width), Just(height), proptest::collection::vec(any::<u8>(), bytes))
        })
    ) {
        let error = |error: PictureError| TestCaseError::fail(error.to_string());
        let file = write_bmp(width, height, &rgb).map_err(error)?;
        let declared = long(&file, 2).map(usize::try_from);
        prop_assert_eq!(declared, Some(Ok(file.len())), "the file tells its length");
        let bmp = Bmp::parse(&file).map_err(error)?;
        prop_assert_eq!(
            (bmp.width(), bmp.height(), bmp.bits_per_pixel()),
            (width, height, 24)
        );
        prop_assert_eq!(bmp.to_rgb(), Ok(rgb));
    }

    #[test]
    fn no_file_ends_the_program(mut file in proptest::collection::vec(any::<u8>(), 0..200)) {
        for (byte, magic) in file.iter_mut().zip(b"BM") {
            *byte = *magic;
        }
        let _pixels = Bmp::parse(&file).and_then(|bmp| bmp.to_rgb());
        let _capture = ScreenCapture::parse(&file);
    }
}
