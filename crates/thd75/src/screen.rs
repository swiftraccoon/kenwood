//! The picture on the screen of the radio.
//!
//! [`AutomationSession::capture_screen`](crate::radio::automation::AutomationSession::capture_screen)
//! reads it from a radio with the firmware `1.03.AZM`. [`ui`] finds the
//! selected row of a menu in it, and [`vision`] reads its text on macOS.

use kenwood_card::picture::ScreenCapture;
use thiserror::Error;

pub mod ui;
#[cfg(any(target_os = "macos", doc))]
pub mod vision;

/// The width of the screen in pixels.
pub const SCREEN_WIDTH: usize = 240;
/// The height of the screen in pixels.
pub const SCREEN_HEIGHT: usize = 180;
/// The number of bytes in a row of pixels.
pub const SCREEN_STRIDE: usize = SCREEN_WIDTH * 2;
/// The number of bytes in a [`ScreenFrame`].
pub const SCREEN_BYTES: usize = SCREEN_STRIDE * SCREEN_HEIGHT;

const fn zero_extend_rgb565(pixel: u16) -> [u8; 3] {
    let [low, high] = pixel.to_le_bytes();
    let red = high & 0xF8;
    let green = ((high & 0x07) << 5) | ((low & 0xE0) >> 3);
    let blue = (low & 0x1F) << 3;
    [red, green, blue]
}

/// Why some bytes are no picture, or there is no such pixel.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScreenError {
    /// There are not [`SCREEN_BYTES`] bytes.
    #[error("a picture of the screen has {expected} bytes, not {actual}")]
    InvalidLength {
        /// The number of bytes.
        actual: usize,
        /// The right number.
        expected: usize,
    },
    /// The pixel is outside the screen.
    #[error("the pixel ({x}, {y}) is outside the screen, which has {width} x {height} pixels")]
    CoordinateOutOfRange {
        /// Its column.
        x: usize,
        /// Its row.
        y: usize,
        /// The width of the screen.
        width: usize,
        /// The height of the screen.
        height: usize,
    },
}

/// A picture of the screen in the format of the radio.
///
/// The pixels are RGB565, two bytes each with the low byte first, row by row
/// from the top left.
///
/// ```
/// use kenwood_thd75::screen::{SCREEN_BYTES, ScreenFrame};
///
/// let white = ScreenFrame::from_rgb565_le(vec![0xFF; SCREEN_BYTES])?;
/// assert_eq!(white.pixel(239, 179)?, 0xFFFF);
/// assert_eq!(white.to_rgb888().first_chunk(), Some(&[248, 252, 248]));
/// # Ok::<(), kenwood_thd75::screen::ScreenError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenFrame {
    rgb565_le: Box<[u8; SCREEN_BYTES]>,
}

impl ScreenFrame {
    /// Takes the bytes of a picture.
    ///
    /// # Errors
    ///
    /// Returns [`ScreenError::InvalidLength`] unless there are [`SCREEN_BYTES`]
    /// bytes.
    pub fn from_rgb565_le(bytes: Vec<u8>) -> Result<Self, ScreenError> {
        let actual = bytes.len();
        let rgb565_le =
            bytes
                .into_boxed_slice()
                .try_into()
                .map_err(|_bytes| ScreenError::InvalidLength {
                    actual,
                    expected: SCREEN_BYTES,
                })?;
        Ok(Self { rgb565_le })
    }

    /// Returns the bytes of the picture.
    #[must_use]
    pub fn rgb565_le(&self) -> &[u8] {
        self.rgb565_le.as_slice()
    }

    /// Returns the color of a pixel as RGB565.
    ///
    /// The column `x` and the row `y` count from 0 at the top left.
    ///
    /// # Errors
    ///
    /// Returns [`ScreenError::CoordinateOutOfRange`] if the pixel is outside the
    /// screen.
    pub fn pixel(&self, x: usize, y: usize) -> Result<u16, ScreenError> {
        if x >= SCREEN_WIDTH || y >= SCREEN_HEIGHT {
            return Err(ScreenError::CoordinateOutOfRange {
                x,
                y,
                width: SCREEN_WIDTH,
                height: SCREEN_HEIGHT,
            });
        }
        let offset = y * SCREEN_STRIDE + x * 2;
        let pair = self
            .rgb565_le
            .get(offset..offset + 2)
            .and_then(|bytes| <&[u8; 2]>::try_from(bytes).ok())
            .ok_or(ScreenError::CoordinateOutOfRange {
                x,
                y,
                width: SCREEN_WIDTH,
                height: SCREEN_HEIGHT,
            })?;
        Ok(u16::from_le_bytes(*pair))
    }

    /// Returns the picture with three bytes per pixel: red, green and blue.
    ///
    /// The low bits that RGB565 does not have are 0, as in a screen capture that
    /// the radio saves.
    #[must_use]
    pub fn to_rgb888(&self) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(SCREEN_WIDTH * SCREEN_HEIGHT * 3);
        let (pixels, _remainder) = self.rgb565_le.as_slice().as_chunks::<2>();
        for pair in pixels {
            rgb.extend_from_slice(&zero_extend_rgb565(u16::from_le_bytes(*pair)));
        }
        rgb
    }

    /// Returns the picture with four bytes per pixel: red, green, blue and an alpha
    /// of 255.
    ///
    /// Many image views take this format. The colors are those of
    /// [`to_rgb888`](Self::to_rgb888).
    #[must_use]
    pub fn to_rgba8888(&self) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(SCREEN_WIDTH * SCREEN_HEIGHT * 4);
        let (pixels, _remainder) = self.rgb565_le.as_slice().as_chunks::<2>();
        for pair in pixels {
            rgba.extend_from_slice(&zero_extend_rgb565(u16::from_le_bytes(*pair)));
            rgba.push(0xFF);
        }
        rgba
    }

    /// Returns the picture as a screen capture, as the radio saves it on its card.
    ///
    /// [`ScreenCapture::to_bmp`] makes the file. The colors are those of
    /// [`to_rgb888`](Self::to_rgb888).
    #[must_use]
    pub fn to_capture(&self) -> ScreenCapture {
        ScreenCapture::new(kenwood_card::Radio::ThD75, self.to_rgb888())
            .unwrap_or_else(|error| unreachable!("a frame has every pixel of the screen: {error}"))
    }

    /// Returns the CRC-32 (IEEE) of the bytes.
    ///
    /// The firmware `1.03.AZM` sends the same number with a picture.
    #[must_use]
    pub fn crc32(&self) -> u32 {
        let mut crc = u32::MAX;
        for byte in self.rgb565_le.as_slice() {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                let low_bit_mask = 0_u32.wrapping_sub(crc & 1);
                crc = (crc >> 1) ^ (0xEDB8_8320 & low_bit_mask);
            }
        }
        !crc
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SCREEN_BYTES, SCREEN_HEIGHT, SCREEN_STRIDE, SCREEN_WIDTH, ScreenError, ScreenFrame,
        zero_extend_rgb565,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn rejects_noncanonical_length() {
        let error = ScreenFrame::from_rgb565_le(vec![0; SCREEN_BYTES - 1]);
        assert_eq!(
            error,
            Err(ScreenError::InvalidLength {
                actual: SCREEN_BYTES - 1,
                expected: SCREEN_BYTES,
            })
        );
    }

    #[test]
    fn reads_top_down_little_endian_pixels() -> TestResult {
        let mut bytes = vec![0; SCREEN_BYTES];
        let offset = 7 * SCREEN_STRIDE + 11 * 2;
        let destination = bytes
            .get_mut(offset..offset + 2)
            .ok_or("test pixel destination is out of range")?;
        destination.copy_from_slice(&0xF81F_u16.to_le_bytes());
        let frame = ScreenFrame::from_rgb565_le(bytes)?;
        assert_eq!(frame.pixel(11, 7)?, 0xF81F);
        assert!(matches!(
            frame.pixel(SCREEN_WIDTH, 0),
            Err(ScreenError::CoordinateOutOfRange { .. })
        ));
        assert!(matches!(
            frame.pixel(0, SCREEN_HEIGHT),
            Err(ScreenError::CoordinateOutOfRange { .. })
        ));
        Ok(())
    }

    #[test]
    fn rgb565_zero_extension_preserves_every_component_boundary() {
        assert_eq!(zero_extend_rgb565(0x0000), [0x00, 0x00, 0x00]);
        assert_eq!(zero_extend_rgb565(0xF800), [0xF8, 0x00, 0x00]);
        assert_eq!(zero_extend_rgb565(0x07E0), [0x00, 0xFC, 0x00]);
        assert_eq!(zero_extend_rgb565(0x001F), [0x00, 0x00, 0xF8]);
        assert_eq!(zero_extend_rgb565(0xFFFF), [0xF8, 0xFC, 0xF8]);
    }

    #[test]
    fn rgb_and_capture_match_stock_zero_extended_conversion() -> TestResult {
        let mut bytes = vec![0; SCREEN_BYTES];
        bytes
            .get_mut(..2)
            .ok_or("test frame is missing its first pixel")?
            .copy_from_slice(&0xFFFF_u16.to_le_bytes());
        let bottom_left = (SCREEN_HEIGHT - 1) * SCREEN_STRIDE;
        bytes
            .get_mut(bottom_left..bottom_left + 2)
            .ok_or("test frame is missing its bottom-left pixel")?
            .copy_from_slice(&0xF800_u16.to_le_bytes());
        let frame = ScreenFrame::from_rgb565_le(bytes)?;

        assert_eq!(
            frame.to_rgb888().get(..3),
            Some([0xF8, 0xFC, 0xF8].as_slice())
        );
        let capture = frame.to_capture();
        assert_eq!(capture.rgb(), frame.to_rgb888());
        let bmp = capture.to_bmp();
        assert_eq!(bmp.len(), 129_654);
        assert_eq!(bmp.get(54..57), Some([0, 0, 0xF8].as_slice()));
        Ok(())
    }

    #[test]
    fn crc32_matches_standard_check_vector() -> TestResult {
        let mut bytes = vec![0; SCREEN_BYTES];
        bytes
            .get_mut(..9)
            .ok_or("test frame cannot hold CRC check vector")?
            .copy_from_slice(b"123456789");
        let frame = ScreenFrame::from_rgb565_le(bytes)?;

        assert_eq!(frame.crc32(), 0x9877_0B66);
        Ok(())
    }

    #[test]
    fn rgba8888_is_rgb888_with_opaque_alpha() -> TestResult {
        let mut bytes = vec![0_u8; SCREEN_BYTES];
        // The first pixel is red.
        bytes
            .get_mut(..2)
            .ok_or("test frame cannot hold one pixel")?
            .copy_from_slice(&0xF800_u16.to_le_bytes());
        let frame = ScreenFrame::from_rgb565_le(bytes)?;

        let rgb = frame.to_rgb888();
        let rgba = frame.to_rgba8888();
        assert_eq!(rgba.len(), SCREEN_WIDTH * SCREEN_HEIGHT * 4);
        for (pixel_rgb, pixel_rgba) in rgb.as_chunks::<3>().0.iter().zip(rgba.as_chunks::<4>().0) {
            assert_eq!(
                pixel_rgba.get(..3),
                Some(pixel_rgb.as_slice()),
                "color bytes must match to_rgb888"
            );
            assert_eq!(pixel_rgba.get(3), Some(&0xFF), "alpha must be opaque");
        }
        Ok(())
    }
}
