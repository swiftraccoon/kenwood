//! Pictures: the screen captures of both radios, in the folder `CAPTURE`, and
//! the BMP files that other programs write.

use thiserror::Error;

use crate::value::Radio;

#[cfg(test)]
mod tests;

/// Bytes of the file header.
const FILE_HEADER: usize = 14;
/// Bytes of the file header and the shortest picture header that follows it.
const HEADERS: usize = FILE_HEADER + 40;
/// Bytes of a pixel in the lists that this module takes and gives: red, green
/// and blue.
const RGB: usize = 3;

/// Pixels are stored as they are.
const UNCOMPRESSED: u32 = 0;
/// Pixels are stored as they are, and the file says which bits hold a color.
const MASKS: u32 = 3;
/// [`MASKS`] with a fourth mask, for the opacity.
const MASKS_AND_OPACITY: u32 = 6;

/// Why a picture is not read or not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PictureError {
    /// The file is no BMP file, or its headers make no sense.
    #[error("this is no BMP file")]
    NotBmp,
    /// The pixels are compressed or in another form that is not read.
    #[error("the pixels of the BMP file are compressed or in an unusual form")]
    Unsupported,
    /// The file ends before the last pixel.
    #[error("the BMP file ends before the last pixel")]
    Incomplete,
    /// The picture is no screen capture: it has another size or color depth.
    #[error(
        "{width} by {height} pixels with {bits_per_pixel} bits are no screen capture; \
         a TH-D75 has 240 by 180 and a TM-D750 320 by 240, with 24 bits"
    )]
    NotCapture {
        /// Pixels in a row.
        width: u32,
        /// Rows.
        height: u32,
        /// Bits per pixel.
        bits_per_pixel: u16,
    },
    /// The number of bytes given is not that of the pixels, three for each.
    #[error("{found} bytes are given for the pixels, which take {expected}")]
    Length {
        /// The bytes of a picture with this size.
        expected: usize,
        /// The bytes given.
        found: usize,
    },
}

/// A BMP file whose headers are read.
///
/// It takes what common programs write: 1, 4 and 8 bits per pixel with a
/// palette, 16, 24 and 32 bits with or without color masks, and rows in either
/// order. The size is known before memory is set aside for the pixels, so a
/// program can refuse a picture that it does not want.
///
/// ```
/// use kenwood_card::picture::{Bmp, write_bmp};
///
/// let red_and_blue = [255, 0, 0, 0, 0, 255];
/// let file = write_bmp(2, 1, &red_and_blue)?;
/// let picture = Bmp::parse(&file)?;
/// assert_eq!((picture.width(), picture.height()), (2, 1));
/// assert_eq!(picture.to_rgb()?, red_and_blue);
/// # Ok::<(), kenwood_card::picture::PictureError>(())
/// ```
#[derive(Debug)]
pub struct Bmp<'a> {
    width: u32,
    height: u32,
    bits_per_pixel: u16,
    /// Whether the first row is the topmost.
    from_top: bool,
    colors: Colors,
    /// The file from its first pixel on.
    pixels: &'a [u8],
}

/// What the number stored for a pixel stands for.
#[derive(Debug)]
enum Colors {
    /// A place in this list.
    Palette(Vec<[u8; RGB]>),
    /// The colors themselves.
    Direct {
        colors: [Mask; RGB],
        opacity: Option<Mask>,
    },
}

/// The bits of a pixel that hold one color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mask {
    shift: u32,
    /// The largest value.
    full: u32,
}

impl Mask {
    /// The mask made of the bits that `bits` sets, which stand side by side.
    fn new(bits: u32) -> Option<Self> {
        let shift = bits.trailing_zeros();
        let full = bits.checked_shr(shift)?;
        full.checked_add(1)
            .is_none_or(u32::is_power_of_two)
            .then_some(Self { shift, full })
    }

    /// This color in `pixel`, from 0 to 255.
    fn of(self, pixel: u32) -> u8 {
        let value = u64::from((pixel >> self.shift) & self.full);
        let full = u64::from(self.full);
        u8::try_from((value * 255 + full / 2) / full).unwrap_or(u8::MAX)
    }
}

impl Colors {
    /// The color of the pixel that is stored as `pixel`. Black shows through where
    /// a picture is transparent, and stands for a color that the palette lacks.
    fn of(&self, pixel: u32) -> [u8; RGB] {
        match self {
            Self::Palette(colors) => usize::try_from(pixel)
                .ok()
                .and_then(|place| colors.get(place).copied())
                .unwrap_or_default(),
            Self::Direct { colors, opacity } => {
                let opacity = opacity.map_or(255, |mask| u32::from(mask.of(pixel)));
                colors.map(|mask| {
                    let color = u32::from(mask.of(pixel)) * opacity;
                    u8::try_from((color + 127) / 255).unwrap_or(u8::MAX)
                })
            }
        }
    }
}

impl<'a> Bmp<'a> {
    /// Read the headers of `file`, and the palette.
    ///
    /// # Errors
    ///
    /// Returns [`PictureError::NotBmp`] for another kind of file or headers
    /// that make no sense, and [`PictureError::Unsupported`] for pixels in a
    /// form that is not read.
    pub fn parse(file: &'a [u8]) -> Result<Self, PictureError> {
        if !file.starts_with(b"BM") || file.len() < HEADERS {
            return Err(PictureError::NotBmp);
        }
        let number = |at: usize| long(file, at).ok_or(PictureError::NotBmp);
        let place = |at: usize| usize::try_from(number(at)?).map_err(|_| PictureError::NotBmp);
        let (pixels, header) = (place(10)?, place(14)?);
        if header < HEADERS - FILE_HEADER {
            return Err(PictureError::Unsupported);
        }
        let width = u32::try_from(number(18)?.cast_signed()).map_err(|_| PictureError::NotBmp)?;
        let height = number(22)?.cast_signed();
        // A picture has one plane, and its pixels stand behind the headers.
        let planes = short(file, 26);
        let after_headers = pixels.checked_sub(FILE_HEADER) >= Some(header);
        if width == 0 || height == 0 || planes != Some(1) || !after_headers {
            return Err(PictureError::NotBmp);
        }
        let bits_per_pixel = short(file, 28).ok_or(PictureError::NotBmp)?;
        let colors = match (bits_per_pixel, number(30)?) {
            (1 | 4 | 8, UNCOMPRESSED) => {
                let most = 1 << bits_per_pixel;
                let listed = place(46)?;
                let entries = if listed == 0 { most } else { listed.min(most) };
                let after_header = file.get(FILE_HEADER + header..);
                palette(after_header.unwrap_or_default(), entries)
            }
            (16, UNCOMPRESSED) => direct([0x7C00, 0x3E0, 0x1F], 0),
            (24 | 32, UNCOMPRESSED) => direct([0xFF_0000, 0xFF00, 0xFF], 0),
            (16 | 32, compression @ (MASKS | MASKS_AND_OPACITY)) => {
                let has_opacity = compression == MASKS_AND_OPACITY || header >= 56;
                let opacity = if has_opacity { number(66)? } else { 0 };
                direct([number(54)?, number(58)?, number(62)?], opacity)
            }
            _ => None,
        };
        Ok(Self {
            width,
            height: height.unsigned_abs(),
            bits_per_pixel,
            from_top: height < 0,
            colors: colors.ok_or(PictureError::Unsupported)?,
            pixels: file.get(pixels..).unwrap_or_default(),
        })
    }

    /// Pixels in a row.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Rows.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Bits that the file has for each pixel.
    #[must_use]
    pub const fn bits_per_pixel(&self) -> u16 {
        self.bits_per_pixel
    }

    /// The pixels in rows from the top: red, green and blue of each, from 0 to
    /// 255. A transparent picture stands on black.
    ///
    /// # Errors
    ///
    /// Returns [`PictureError::Incomplete`] if the file ends before the last
    /// pixel. No memory is set aside for the pixels then.
    pub fn to_rgb(&self) -> Result<Vec<u8>, PictureError> {
        self.unpack().ok_or(PictureError::Incomplete)
    }

    fn unpack(&self) -> Option<Vec<u8>> {
        let bits = usize::from(self.bits_per_pixel);
        let width = usize::try_from(self.width).ok()?;
        let height = usize::try_from(self.height).ok()?;
        // A row takes a multiple of four bytes.
        let row_length = width.checked_mul(bits)?.div_ceil(32).checked_mul(4)?;
        let rows = self.pixels.get(..row_length.checked_mul(height)?)?;
        let mut rgb = Vec::with_capacity(width.checked_mul(height)?.checked_mul(RGB)?);
        for row in 0..height {
            let stored = if self.from_top { row } else { height - 1 - row };
            let row = rows.get(row_length * stored..row_length * (stored + 1))?;
            for column in 0..width {
                rgb.extend(self.colors.of(stored_pixel(row, column, bits)?));
            }
        }
        Some(rgb)
    }
}

/// The number that `row` holds for the pixel in `column`.
fn stored_pixel(row: &[u8], column: usize, bits: usize) -> Option<u32> {
    let first = column * bits / 8;
    if bits < 8 {
        // The leftmost pixel stands in the highest bits.
        let shift = 8 - bits - column * bits % 8;
        return Some(u32::from(row.get(first)? >> shift) & ((1 << bits) - 1));
    }
    let bytes = row.get(first..first + bits / 8)?.iter().rev();
    Some(bytes.fold(0, |number, byte| (number << 8) | u32::from(*byte)))
}

/// The palette of `entries` colors that `stored` begins with, each blue, green,
/// red and one byte without a meaning.
fn palette(stored: &[u8], entries: usize) -> Option<Colors> {
    let (stored, _) = stored.get(..4 * entries)?.as_chunks::<4>();
    let colors = stored
        .iter()
        .map(|[blue, green, red, _]| [*red, *green, *blue]);
    Some(Colors::Palette(colors.collect()))
}

/// Pixels that hold red, green and blue in these bits, and the opacity in
/// others unless `opacity` sets none.
fn direct([red, green, blue]: [u32; RGB], opacity: u32) -> Option<Colors> {
    Some(Colors::Direct {
        colors: [Mask::new(red)?, Mask::new(green)?, Mask::new(blue)?],
        opacity: Mask::new(opacity),
    })
}

/// Write a BMP file in its plainest form, with 24 bits per pixel and rows from
/// the bottom.
///
/// `rgb` has the pixels in rows from the top: red, green and blue of each.
///
/// # Errors
///
/// Returns [`PictureError::Length`] unless `rgb` has three bytes for each of
/// the `width` times `height` pixels.
pub fn write_bmp(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>, PictureError> {
    let long = |number: usize| u32::try_from(number).unwrap_or(u32::MAX).to_le_bytes();
    let bytes = |number: u32| usize::try_from(number).unwrap_or(usize::MAX);
    let row = bytes(width).saturating_mul(RGB);
    let expected = row.saturating_mul(bytes(height));
    if rgb.len() != expected {
        return Err(PictureError::Length {
            expected,
            found: rgb.len(),
        });
    }
    let padding = row.next_multiple_of(4) - row;
    let pixels = (row + padding) * bytes(height);
    let mut file = Vec::with_capacity(HEADERS + pixels);
    file.extend(b"BM");
    file.extend(long(HEADERS + pixels));
    file.extend([0; 4]);
    file.extend(long(HEADERS));
    file.extend(long(HEADERS - FILE_HEADER));
    file.extend(width.to_le_bytes());
    file.extend(height.to_le_bytes());
    // One plane of 24 bits.
    file.extend([1, 0, 24, 0]);
    file.extend(UNCOMPRESSED.to_le_bytes());
    file.extend(long(pixels));
    file.extend([0; 16]);
    for row in rgb.chunks_exact(row.max(1)).rev() {
        let (pixels, _) = row.as_chunks::<RGB>();
        for [red, green, blue] in pixels {
            file.extend([blue, green, red]);
        }
        file.extend(std::iter::repeat_n(0, padding));
    }
    Ok(file)
}

/// The two bytes at `at`, the lower first.
fn short(file: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*file.get(at..)?.first_chunk()?))
}

/// The four bytes at `at`, the lowest first.
fn long(file: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*file.get(at..)?.first_chunk()?))
}

/// A picture of the screen, as either radio saves it on its card.
///
/// ```
/// use kenwood_card::Radio;
/// use kenwood_card::picture::ScreenCapture;
///
/// let black = vec![0; 320 * 240 * 3];
/// let capture = ScreenCapture::new(Radio::TmD750, black)?;
/// let read = ScreenCapture::parse(&capture.to_bmp())?;
/// assert_eq!(read, capture);
/// assert_eq!((read.width(), read.height()), (320, 240));
/// # Ok::<(), kenwood_card::picture::PictureError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenCapture {
    radio: Radio,
    rgb: Vec<u8>,
}

/// The pixels in a row and the rows on the screen of a radio.
const fn screen(radio: Radio) -> (u32, u32) {
    match radio {
        Radio::ThD75 => (240, 180),
        Radio::TmD750 => (320, 240),
    }
}

impl ScreenCapture {
    /// The capture with these pixels: red, green and blue of each, in rows from
    /// the top.
    ///
    /// # Errors
    ///
    /// Returns [`PictureError::Length`] unless `rgb` has three bytes for each
    /// pixel of the screen of `radio`.
    pub fn new(radio: Radio, rgb: Vec<u8>) -> Result<Self, PictureError> {
        let (width, height) = screen(radio);
        let expected = usize::try_from(width * height).unwrap_or(usize::MAX) * RGB;
        if rgb.len() != expected {
            return Err(PictureError::Length {
                expected,
                found: rgb.len(),
            });
        }
        Ok(Self { radio, rgb })
    }

    /// Read a BMP file from the card.
    ///
    /// # Errors
    ///
    /// Returns [`PictureError::NotCapture`] for a picture that has not the size
    /// of either screen with 24 bits per pixel, and the errors of
    /// [`Bmp::parse`] and [`Bmp::to_rgb`].
    pub fn parse(file: &[u8]) -> Result<Self, PictureError> {
        let bmp = Bmp::parse(file)?;
        let size = (bmp.width, bmp.height);
        let radio = [Radio::ThD75, Radio::TmD750]
            .into_iter()
            .find(|radio| screen(*radio) == size && bmp.bits_per_pixel == 24)
            .ok_or(PictureError::NotCapture {
                width: bmp.width,
                height: bmp.height,
                bits_per_pixel: bmp.bits_per_pixel,
            })?;
        Self::new(radio, bmp.to_rgb()?)
    }

    /// The capture as a BMP file with 24 bits per pixel and rows from the
    /// bottom. A TH-D75 writes the same headers; those of a TM-D750 are
    /// unverified.
    #[must_use]
    pub fn to_bmp(&self) -> Vec<u8> {
        write_bmp(self.width(), self.height(), &self.rgb)
            .unwrap_or_else(|_| unreachable!("a capture has all the pixels of its screen"))
    }

    /// The radio with a screen of this size.
    #[must_use]
    pub const fn radio(&self) -> Radio {
        self.radio
    }

    /// Pixels in a row.
    #[must_use]
    pub const fn width(&self) -> u32 {
        screen(self.radio).0
    }

    /// Rows.
    #[must_use]
    pub const fn height(&self) -> u32 {
        screen(self.radio).1
    }

    /// The pixels in rows from the top: red, green and blue of each.
    #[must_use]
    pub fn rgb(&self) -> &[u8] {
        &self.rgb
    }

    /// The pixels, without the capture.
    #[must_use]
    pub fn into_rgb(self) -> Vec<u8> {
        self.rgb
    }
}
