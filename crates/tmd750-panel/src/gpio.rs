//! The GPIO lines of the panel's processor.
//!
//! The programs of the panel use version 1 of the interface in `linux/gpio.h`:
//! they open the [device](Chip::device) of a chip and get a handle for one
//! [`Line`] with [`GET_LINE_HANDLE`]. To read the line they request it with
//! [`REQUEST_INPUT`] and use [`GET_LINE_VALUES`]; to set it they request it
//! with [`REQUEST_OUTPUT`] and use [`SET_LINE_VALUES`].

use std::fmt;

use crate::Error;
use crate::value::{in_range, text_enum};

/// The request number of `GPIO_GET_LINEHANDLE_IOCTL`.
pub const GET_LINE_HANDLE: u32 = 0xC16C_B403;
/// The request number of `GPIOHANDLE_GET_LINE_VALUES_IOCTL`.
pub const GET_LINE_VALUES: u32 = 0xC040_B408;
/// The request number of `GPIOHANDLE_SET_LINE_VALUES_IOCTL`.
pub const SET_LINE_VALUES: u32 = 0xC040_B409;
/// The flag `GPIOHANDLE_REQUEST_INPUT` of a line handle.
pub const REQUEST_INPUT: u32 = 1;
/// The flag `GPIOHANDLE_REQUEST_OUTPUT` of a line handle.
pub const REQUEST_OUTPUT: u32 = 2;

text_enum! {
    /// A GPIO chip, which is one port of the processor. The text is the label
    /// of the chip. [`Self::ALL`] has the chips in the order of their numbers.
    pub enum Chip: "GPIO chip" {
        /// Chip 0.
        A = "GPIOA",
        /// Chip 1.
        B = "GPIOB",
        /// Chip 2.
        C = "GPIOC",
        /// Chip 3.
        D = "GPIOD",
        /// Chip 4.
        E = "GPIOE",
        /// Chip 5.
        F = "GPIOF",
        /// Chip 6.
        G = "GPIOG",
        /// Chip 7.
        H = "GPIOH",
        /// Chip 8.
        I = "GPIOI",
        /// Chip 9.
        Z = "GPIOZ",
    }
}

impl Chip {
    /// The number of the chip.
    #[must_use]
    pub const fn number(self) -> u8 {
        self as u8
    }

    /// The path of the chip's device.
    #[must_use]
    pub fn device(self) -> String {
        format!("/dev/gpiochip{}", self.number())
    }

    /// How many lines the chip has.
    #[must_use]
    pub const fn line_count(self) -> u8 {
        match self {
            Self::I => 12,
            Self::Z => 8,
            _ => 16,
        }
    }
}

/// One line of a chip. `Display` writes the name of the pin.
///
/// ```
/// use tmd750_panel::gpio::{Chip, Line};
///
/// let line = Line::new(Chip::H, 5)?;
/// assert_eq!(line.to_string(), "PH5");
/// assert_eq!(line.chip().device(), "/dev/gpiochip7");
/// # Ok::<(), tmd750_panel::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Line {
    chip: Chip,
    offset: u8,
}

impl Line {
    /// The reset of the GNSS receiver, which is active while the line is low.
    pub const GNSS_RESET: Self = Self {
        chip: Chip::H,
        offset: 5,
    };
    /// The line that is low from the start of the GNSS receiver until it
    /// answers. That it switches the power of the receiver is unverified.
    pub const GNSS_POWER: Self = Self {
        chip: Chip::Z,
        offset: 1,
    };

    /// Takes a chip and the offset of a line in it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::OutOfRange`] when the chip has no such line.
    pub fn new(chip: Chip, offset: u8) -> Result<Self, Error> {
        let offset = in_range("GPIO line", offset.into(), &(0..=chip.line_count() - 1))?;
        Ok(Self { chip, offset })
    }

    /// The chip.
    #[must_use]
    pub const fn chip(self) -> Chip {
        self.chip
    }

    /// The offset of the line in the chip.
    #[must_use]
    pub const fn offset(self) -> u8 {
        self.offset
    }
}

impl fmt::Display for Line {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let port = self.chip.as_str().trim_start_matches("GPIO");
        write!(formatter, "P{port}{}", self.offset)
    }
}

#[cfg(test)]
mod tests;
