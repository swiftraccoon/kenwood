//! Values and their texts: numbers with a range, enums with a text, texts with
//! a condition and lines with a name and a value.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use crate::Error;

/// Defines a number type that holds only the numbers of a range. `Display`
/// writes a decimal number and `FromStr` reads one.
macro_rules! ranged_number {
    (
        $(#[$attribute:meta])*
        pub struct $name:ident($integer:ty): $field:literal, $range:expr;
    ) => {
        $(#[$attribute])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name($integer);

        impl $name {
            /// The numbers that the type holds.
            pub const RANGE: std::ops::RangeInclusive<$integer> = $range;

            /// Takes a number of [`Self::RANGE`].
            ///
            /// # Errors
            ///
            /// Returns [`Error::OutOfRange`](crate::Error::OutOfRange) for any
            /// other number.
            pub fn new(number: $integer) -> Result<Self, crate::Error> {
                crate::value::in_range($field, number.into(), &Self::RANGE).map(Self)
            }

            /// The number.
            #[must_use]
            pub const fn get(self) -> $integer {
                self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Display::fmt(&self.0, formatter)
            }
        }

        impl std::str::FromStr for $name {
            type Err = crate::Error;

            fn from_str(text: &str) -> Result<Self, crate::Error> {
                crate::value::number($field, text, Self::RANGE).map(Self)
            }
        }

        impl TryFrom<$integer> for $name {
            type Error = crate::Error;

            fn try_from(number: $integer) -> Result<Self, crate::Error> {
                Self::new(number)
            }
        }
    };
}
pub(crate) use ranged_number;

/// Defines an enum of which every variant has one text. `Display` writes the
/// text and `FromStr` reads it.
macro_rules! text_enum {
    (
        $(#[$attribute:meta])*
        pub enum $name:ident: $field:literal {
            $($(#[$variant_attribute:meta])* $variant:ident = $text:literal,)+
        }
    ) => {
        $(#[$attribute])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $(
                $(#[$variant_attribute])*
                #[doc = ""]
                #[doc = concat!("Text: `", $text, "`.")]
                $variant,
            )+
        }

        impl $name {
            /// Every value, in the order of the definition.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The text of the value.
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
            type Err = crate::Error;

            fn from_str(text: &str) -> Result<Self, crate::Error> {
                match text {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(crate::value::invalid(
                        $field,
                        text,
                        concat!("one of" $(, " ", $text)+),
                    )),
                }
            }
        }
    };
}
pub(crate) use text_enum;

/// Defines a text type that holds only the texts for which a condition is true.
/// `Display` writes the text and `FromStr` takes one.
macro_rules! checked_text {
    (
        $(#[$attribute:meta])*
        pub struct $name:ident: $field:literal, $expected:literal, $condition:expr;
    ) => {
        $(#[$attribute])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            #[doc = concat!("Takes ", $expected, ".")]
            ///
            /// # Errors
            ///
            /// Returns [`Error::InvalidValue`](crate::Error::InvalidValue) for
            /// any other text.
            pub fn new(text: &str) -> Result<Self, crate::Error> {
                let condition: fn(&str) -> bool = $condition;
                if condition(text) {
                    Ok(Self(text.to_owned()))
                } else {
                    Err(crate::value::invalid($field, text, $expected))
                }
            }

            /// The text.
            #[must_use]
            pub const fn as_str(&self) -> &str {
                self.0.as_str()
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.pad(&self.0)
            }
        }

        impl std::str::FromStr for $name {
            type Err = crate::Error;

            fn from_str(text: &str) -> Result<Self, crate::Error> {
                Self::new(text)
            }
        }
    };
}
pub(crate) use checked_text;

/// The error for a text that is not a value of its field.
pub(crate) fn invalid(field: &'static str, value: &str, expected: &'static str) -> Error {
    Error::InvalidValue {
        field,
        value: value.to_owned(),
        expected,
    }
}

/// Reads a decimal number of a range: digits, after a `-` for a negative
/// number.
pub(crate) fn number<T>(
    field: &'static str,
    text: &str,
    range: RangeInclusive<T>,
) -> Result<T, Error>
where
    T: Copy + Into<i64> + TryFrom<i64>,
{
    let number = (!text.starts_with('+')).then(|| text.parse().ok());
    let number = number
        .flatten()
        .ok_or_else(|| invalid(field, text, "a decimal number"))?;
    in_range(field, number, &range)
}

/// Reads a hexadecimal number of a range. It can start with `0x`.
pub(crate) fn hexadecimal<T>(
    field: &'static str,
    text: &str,
    range: RangeInclusive<T>,
) -> Result<T, Error>
where
    T: Copy + Into<i64> + TryFrom<i64>,
{
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    let number = (!digits.starts_with(['+', '-'])).then(|| i64::from_str_radix(digits, 16).ok());
    let number = number
        .flatten()
        .ok_or_else(|| invalid(field, text, "a hexadecimal number"))?;
    in_range(field, number, &range)
}

/// Takes a number of a range.
pub(crate) fn in_range<T>(
    field: &'static str,
    number: i64,
    range: &RangeInclusive<T>,
) -> Result<T, Error>
where
    T: Copy + Into<i64> + TryFrom<i64>,
{
    let (minimum, maximum) = ((*range.start()).into(), (*range.end()).into());
    T::try_from(number)
        .ok()
        .filter(|_number| (minimum..=maximum).contains(&number))
        .ok_or(Error::OutOfRange {
            field,
            value: number,
            minimum,
            maximum,
        })
}

/// Reads `0` or `1`.
pub(crate) fn switch(field: &'static str, text: &str) -> Result<bool, Error> {
    match text {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(invalid(field, text, "0 or 1")),
    }
}

/// Values with a name. Of two values with the same name the last one counts.
pub(crate) struct Fields<'a>(BTreeMap<&'a str, &'a str>);

impl<'a> Fields<'a> {
    /// Reads lines of the form `name: value`; any other line is ignored.
    pub(crate) fn from_lines(text: &'a str) -> Self {
        text.lines()
            .filter_map(|line| line.split_once(':'))
            .collect()
    }

    /// The value, if there is one.
    pub(crate) fn get(&self, name: &str) -> Option<&'a str> {
        self.0.get(name).copied()
    }

    /// The value, or the error that it is missing.
    pub(crate) fn required(&self, name: &'static str) -> Result<&'a str, Error> {
        self.get(name).ok_or(Error::Missing { field: name })
    }
}

/// White space around names and values is not a part of them.
impl<'a> FromIterator<(&'a str, &'a str)> for Fields<'a> {
    fn from_iter<T: IntoIterator<Item = (&'a str, &'a str)>>(fields: T) -> Self {
        let fields = fields.into_iter();
        Self(
            fields
                .map(|(name, value)| (name.trim(), value.trim()))
                .collect(),
        )
    }
}
