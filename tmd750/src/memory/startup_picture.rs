//! The picture for the screen that the radio shows when it is turned on.
//!
//! Each profile has one, PM Off included. The radio shows the one of the
//! profile in use while
//! [`Setting::CustomStartupScreen`](crate::Setting::CustomStartupScreen) is on
//! there, and a built-in one otherwise.
//!
//! [`UsbRadio::change_startup_picture`](crate::UsbRadio::change_startup_picture)
//! stores a picture in a radio and turns the setting on. This module makes the
//! picture, and reads and stores it in memory that was read:
//!
//! ```
//! use kenwood_tmd750::memory::{Configuration, StartupPicture};
//! use kenwood_tmd750::types::Profile;
//!
//! fn copy_to_pm1(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let picture = StartupPicture::read(memory, Profile::PmOff)?;
//!     picture.store(memory, Profile::Pm1)?;
//!     Ok(())
//! }
//! ```
//!
//! A standard backup does not hold the pictures; they are one of the
//! [extras](crate::radio::backup::BackupExtra) that a backup can take.
//!
//! # Stored format
//!
//! The picture of PM Off has 153,600 bytes from `0x60000` on, and that of each
//! other profile begins 256,000 bytes after the one before it. The rows follow
//! one another from the top, each with 320 pixels from the left. A pixel has
//! two bytes, the lower first: 5 bits of red, 6 of green and 5 of blue.

use std::fmt;

use kenwood_card::picture::{Bmp, PictureError, write_bmp};

use super::{Configuration, NotRead};
use crate::error::debug_is_message;
use crate::protocol::mcp::regions::startup_picture;
use crate::types::{Profile, Region};

#[cfg(test)]
#[path = "startup_picture_tests.rs"]
mod tests;

/// The pixels of a picture.
const PIXELS: usize = 320 * 240;
/// The bytes of a stored picture.
const STORED: usize = 2 * PIXELS;
/// The bytes of a pixel in a list of pixels: red, green and blue.
const RGB: usize = 3;

/// A picture for the screen that the radio shows when it is turned on, with 320
/// by 240 pixels.
///
/// It comes from a BMP file, such as a picture saved by a paint program or a
/// screen capture of the radio, or from a list of pixels:
///
/// ```
/// use kenwood_tmd750::StartupPicture;
///
/// // A blue screen that gets darker towards the bottom.
/// let pixels: Vec<u8> = (0..240_u8)
///     .flat_map(|row| [0, 0, 255 - row].repeat(320))
///     .collect();
/// let picture = StartupPicture::from_rgb(&pixels)?;
///
/// let file = picture.to_bmp();
/// assert_eq!(StartupPicture::from_bmp(&file)?, picture);
/// # Ok::<(), kenwood_tmd750::StartupPictureError>(())
/// ```
///
/// The radio stores 32 levels of red and blue and 64 of green. Each color
/// becomes the nearest of them when the picture is made, so that what
/// [`Self::to_rgb`] and [`Self::to_bmp`] give is what the radio gets.
#[derive(Clone, PartialEq, Eq)]
pub struct StartupPicture {
    stored: Box<[u8; STORED]>,
}

impl fmt::Debug for StartupPicture {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StartupPicture")
            .finish_non_exhaustive()
    }
}

impl StartupPicture {
    /// The pixels in a row.
    pub const WIDTH: u32 = 320;
    /// The rows.
    pub const HEIGHT: u32 = 240;

    /// Take the picture from the bytes of a BMP file.
    ///
    /// Any file with 320 by 240 pixels will do unless its pixels are compressed.
    /// Black shows through where the picture is transparent.
    ///
    /// # Errors
    ///
    /// Returns [`StartupPictureError`], which says what is wrong with the file.
    pub fn from_bmp(file: &[u8]) -> Result<Self, StartupPictureError> {
        let file = Bmp::parse(file).map_err(|error| match error {
            PictureError::NotBmp => StartupPictureError::NotBmp,
            _ => StartupPictureError::Unsupported,
        })?;
        let (width, height) = (file.width(), file.height());
        if (width, height) != (Self::WIDTH, Self::HEIGHT) {
            return Err(StartupPictureError::Size { width, height });
        }
        let pixels = file.to_rgb();
        Self::from_rgb(&pixels.map_err(|_missing| StartupPictureError::Incomplete)?)
    }

    /// Take the picture from its pixels in rows from the top, each a byte of red,
    /// green and blue.
    ///
    /// This is the way for a picture in another format, which a crate such as
    /// `image` decodes and brings to the size of the screen.
    ///
    /// # Errors
    ///
    /// Returns [`StartupPictureError::Length`] unless there are three bytes for
    /// each of the 320 by 240 pixels.
    pub fn from_rgb(pixels: &[u8]) -> Result<Self, StartupPictureError> {
        let (pixels, rest) = pixels.as_chunks::<RGB>();
        if pixels.len() != PIXELS || !rest.is_empty() {
            return Err(StartupPictureError::Length {
                length: pixels.len() * RGB + rest.len(),
            });
        }
        let stored: Vec<u8> = pixels.iter().flat_map(|pixel| store(*pixel)).collect();
        Ok(Self::from_stored(&stored)
            .unwrap_or_else(|| unreachable!("each of the pixels becomes two bytes")))
    }

    /// The picture that these bytes of the memory store.
    fn from_stored(stored: &[u8]) -> Option<Self> {
        let stored = Box::<[u8]>::from(stored).try_into().ok()?;
        Some(Self { stored })
    }

    /// Where the picture of `profile` is in the memory.
    #[must_use]
    pub fn regions(profile: Profile) -> Vec<Region> {
        vec![startup_picture(profile)]
    }

    /// Read the picture of `profile`.
    ///
    /// # Errors
    ///
    /// Returns [`StartupPictureError::NotRead`] when it was not read.
    pub fn read(memory: &Configuration, profile: Profile) -> Result<Self, StartupPictureError> {
        let stored = memory.bytes(startup_picture(profile))?;
        Ok(Self::from_stored(stored)
            .unwrap_or_else(|| unreachable!("the region is as long as a picture")))
    }

    /// Store the picture in place of the one that `memory` holds for `profile`.
    ///
    /// # Errors
    ///
    /// Returns [`StartupPictureError::NotRead`] when `memory` does not hold it;
    /// `memory` then stays as it was.
    pub fn store(
        &self,
        memory: &mut Configuration,
        profile: Profile,
    ) -> Result<(), StartupPictureError> {
        memory
            .bytes_mut(startup_picture(profile))?
            .copy_from_slice(self.stored.as_slice());
        Ok(())
    }

    /// The pixels in rows from the top, each a byte of red, green and blue.
    #[must_use]
    pub fn to_rgb(&self) -> Vec<u8> {
        let (pixels, _) = self.stored.as_chunks::<2>();
        pixels.iter().flat_map(|pixel| show(*pixel)).collect()
    }

    /// The bytes of a BMP file with the picture, from which [`Self::from_bmp`]
    /// makes the same picture again.
    #[must_use]
    pub fn to_bmp(&self) -> Vec<u8> {
        write_bmp(Self::WIDTH, Self::HEIGHT, &self.to_rgb())
            .unwrap_or_else(|_| unreachable!("there are three bytes for each pixel"))
    }
}

/// The two bytes that stand for a pixel: five bits of red, six of green and
/// five of blue.
fn store([red, green, blue]: [u8; RGB]) -> [u8; 2] {
    let level = |color: u8, full: u16| (u16::from(color) * full + 127) / 255;
    ((level(red, 31) << 11) | (level(green, 63) << 5) | level(blue, 31)).to_le_bytes()
}

/// The pixel that two bytes stand for.
fn show(stored: [u8; 2]) -> [u8; RGB] {
    let bits = u16::from_le_bytes(stored);
    let color =
        |level: u16, full: u16| u8::try_from((level * 255 + full / 2) / full).unwrap_or(u8::MAX);
    [
        color(bits >> 11, 31),
        color((bits >> 5) & 63, 63),
        color(bits & 31, 31),
    ]
}

debug_is_message!(StartupPictureError);

/// Why there is no picture for the start-up screen.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StartupPictureError {
    /// The picture was not read from the radio.
    #[error("the start-up picture was not read: {0}")]
    NotRead(#[from] NotRead),
    /// The file is no BMP file.
    #[error("this is no BMP file; save the picture as BMP, with 24 bits per pixel")]
    NotBmp,
    /// The pixels of the BMP file are compressed, or in a form that is hardly used.
    #[error(
        "the pixels of the BMP file are compressed or in an unusual form; save the picture with \
         24 bits per pixel"
    )]
    Unsupported,
    /// The picture has another size.
    #[error("the picture has {width} by {height} pixels; the radio shows 320 by 240")]
    Size {
        /// The pixels in a row.
        width: u32,
        /// The rows.
        height: u32,
    },
    /// The file ends before the last pixel.
    #[error("the BMP file ends before the last pixel")]
    Incomplete,
    /// The list of pixels has another length.
    #[error("{length} bytes are given for the pixels, where 320 by 240 pixels take 230400")]
    Length {
        /// How many bytes were given.
        length: usize,
    },
}
