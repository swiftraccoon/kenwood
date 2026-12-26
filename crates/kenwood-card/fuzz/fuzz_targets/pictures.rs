#![no_main]
//! Checks that a picture has the same pixels after a round trip through a file,
//! whatever form of BMP file it came from.

use kenwood_card::picture::{Bmp, ScreenCapture, write_bmp};
use libfuzzer_sys::fuzz_target;

/// Bytes of the longest form of the pixels of a capture, with 32 bits each.
const PIXELS: usize = 320 * 240 * 4;

fuzz_target!(|data: &[u8]| {
    if let Ok(picture) = Bmp::parse(data)
        && let Ok(rgb) = picture.to_rgb()
    {
        let file = write_bmp(picture.width(), picture.height(), &rgb).unwrap_or_default();
        let again = Bmp::parse(&file).and_then(|picture| picture.to_rgb());
        assert_eq!(again, Ok(rgb), "a written file gives the same pixels");
    }

    // The same headers, but with the size of a screen, and with enough pixels
    // behind them. The first byte chooses the radio and the order of the rows.
    let Some((form, file)) = data.split_first() else {
        return;
    };
    let mut file = file.to_vec();
    let (width, height): (i32, i32) = if form % 2 == 0 {
        (240, 180)
    } else {
        (320, 240)
    };
    let height = if form % 4 < 2 { height } else { -height };
    if let Some(size) = file.get_mut(18..26) {
        size.copy_from_slice([width.to_le_bytes(), height.to_le_bytes()].as_flattened());
    }
    file.resize(file.len() + PIXELS, 0);
    if let Ok(capture) = ScreenCapture::parse(&file) {
        assert_eq!(
            ScreenCapture::parse(&capture.to_bmp()).as_ref(),
            Ok(&capture),
            "a written capture is the same"
        );
    }
});
