#![no_main]
//! Checks that a start-up picture is the same after a round trip through a file,
//! whatever form of BMP file it came from.

use kenwood_tmd750::StartupPicture;
use libfuzzer_sys::fuzz_target;

/// Bytes of the longest form of the pixels, with 32 bits each.
const PIXELS: usize = 320 * 240 * 4;

fuzz_target!(|data: &[u8]| {
    let _any_size = StartupPicture::from_bmp(data);

    // The same headers, but with the size that the radio shows, and with enough
    // pixels behind them. The first byte says whether the rows begin at the top.
    let Some((order, file)) = data.split_first() else {
        return;
    };
    let mut file = file.to_vec();
    let height: i32 = if order % 2 == 0 { 240 } else { -240 };
    if let Some(size) = file.get_mut(18..26) {
        size.copy_from_slice([320_i32.to_le_bytes(), height.to_le_bytes()].as_flattened());
    }
    file.resize(file.len() + PIXELS, 0);
    if let Ok(picture) = StartupPicture::from_bmp(&file) {
        assert_eq!(
            StartupPicture::from_bmp(&picture.to_bmp()).ok().as_ref(),
            Some(&picture),
            "a written file gives the same picture"
        );
    }
});
