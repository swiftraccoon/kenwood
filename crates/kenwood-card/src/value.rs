//! The values that more than one kind of file has, and what all values share.

use std::fmt;
use std::str::FromStr;

use crate::field::ValueError;
use crate::field::sealed::Value;

#[cfg(test)]
mod tests;

/// The radio that a file is for. The two write a few files in different forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Radio {
    /// The TH-D75.
    ThD75,
    /// The TM-D750.
    TmD750,
}

/// Make an enum of the texts that a column can have. A value is written with
/// its first text, and read with any of them.
macro_rules! spellings {
    (
        $(#[$doc:meta])*
        pub enum $name:ident: $expected:literal {
            $($(#[$variant_doc:meta])* $variant:ident = $text:literal $(| $other:literal)*,)+
        }
    ) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$variant_doc])* $variant,)+
        }

        impl $name {
            /// Every value.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The text that a new cell gets.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text,)+
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.pad(self.as_str())
            }
        }

        impl std::str::FromStr for $name {
            type Err = $crate::field::ValueError;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                match text {
                    $($text $(| $other)* => Ok(Self::$variant),)+
                    _ => Err($crate::value::error::<Self>()),
                }
            }
        }

        impl $crate::field::sealed::Value for $name {
            const EXPECTED: &'static str = $expected;
        }
    };
}
pub(crate) use spellings;

/// The error for a text or number that is no `T`.
pub(crate) const fn error<T: Value>() -> ValueError {
    ValueError {
        expected: T::EXPECTED,
    }
}

/// The number that `text` spells in decimal digits alone.
pub(crate) fn whole<T: FromStr>(text: &str) -> Option<T> {
    let digits = text.bytes().all(|byte| byte.is_ascii_digit());
    digits.then(|| text.parse().ok()).flatten()
}

/// The number that `text` spells with at most `places` digits after a point,
/// as a multiple of the last of these places.
pub(crate) fn decimal(text: &str, places: u32) -> Option<u32> {
    let (units, fraction) = match text.split_once('.') {
        Some((_, "")) => return None,
        Some((units, fraction)) => (units, fraction),
        None => (text, "0"),
    };
    let missing = places.checked_sub(u32::try_from(fraction.len()).ok()?)?;
    let fraction = whole::<u32>(fraction)?.checked_mul(10_u32.checked_pow(missing)?)?;
    let units = whole::<u32>(units)?.checked_mul(10_u32.checked_pow(places)?)?;
    units.checked_add(fraction)
}

/// Write a multiple of the last of `places` digits after a point, without zeros
/// at the end.
pub(crate) fn write_decimal(
    formatter: &mut fmt::Formatter<'_>,
    number: u32,
    places: u32,
) -> fmt::Result {
    let unit = 10_u32.saturating_pow(places);
    let (mut fraction, mut width) = (number % unit, usize::try_from(places).unwrap_or_default());
    if fraction == 0 {
        return write!(formatter, "{}", number / unit);
    }
    while fraction.is_multiple_of(10) {
        fraction /= 10;
        width -= 1;
    }
    write!(formatter, "{}.{fraction:0width$}", number / unit)
}

/// A callsign: 1 to 8 characters of printable ASCII other than a double quote.
///
/// The callsign of a repeater has its module letter in the eighth place, as in
/// `N0CALL B`. Spaces at the end say nothing and are left out.
///
/// ```
/// use kenwood_card::Callsign;
///
/// let callsign: Callsign = "N0CALL B".parse()?;
/// assert_eq!(callsign.as_str(), "N0CALL B");
/// assert!("N0CALL BC".parse::<Callsign>().is_err());
/// # Ok::<(), kenwood_card::ValueError>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Callsign {
    /// The characters, with spaces behind them.
    text: [u8; 8],
}

impl Callsign {
    /// The callsign, without spaces at its end.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        match std::str::from_utf8(self.text.trim_ascii_end()) {
            Ok(text) => text,
            // Its characters are ASCII.
            Err(_) => "",
        }
    }
}

impl FromStr for Callsign {
    type Err = ValueError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim_end_matches(' ');
        let fits = (1..=8).contains(&text.len());
        let printable = |byte| matches!(byte, b' '..=b'~') && byte != b'"';
        if !fits || !text.bytes().all(printable) {
            return Err(error::<Self>());
        }
        let mut padded = [b' '; 8];
        let places = padded.iter_mut().zip(text.bytes());
        places.for_each(|(place, byte)| *place = byte);
        Ok(Self { text: padded })
    }
}

impl fmt::Display for Callsign {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(self.as_str())
    }
}

impl fmt::Debug for Callsign {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("Callsign")
            .field(&self.as_str())
            .finish()
    }
}

impl Value for Callsign {
    const EXPECTED: &'static str = "a callsign of 1 to 8 characters";
}
