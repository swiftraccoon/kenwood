//! The cells of a list or log: their text, and what it stands for.

use std::borrow::Cow;
use std::fmt;

use thiserror::Error;

use crate::columns::{Cell, Cells, Columns};
use crate::error::Error;

#[cfg(test)]
mod tests;

/// The text of one cell: any text without a tab, `CR` or `LF`.
///
/// It can hold a NUL, with which the text ends for a radio. A TM-D750 can write
/// one behind a text that ends with `ā`.
///
/// ```
/// use kenwood_card::CardText;
///
/// let name = CardText::new("Akihabara")?;
/// assert_eq!(name.as_str(), "Akihabara");
/// assert!(CardText::new("two\tcells").is_err());
/// # Ok::<(), kenwood_card::CardTextError>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CardText(String);

impl CardText {
    /// Take `text` as the text of a cell.
    ///
    /// # Errors
    ///
    /// Returns [`CardTextError`] for a text with a tab, `CR` or `LF`.
    pub fn new(text: impl Into<String>) -> Result<Self, CardTextError> {
        let text = text.into();
        CardTextError::find(&text, &['\t', '\r', '\n'])?;
        Ok(Self(text))
    }

    /// The text.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// A character that the text of a cell cannot hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("a cell cannot hold {character:?}, here at byte {offset} of its text")]
pub struct CardTextError {
    /// The place of the character in the text, in bytes.
    pub offset: usize,
    /// The character.
    pub character: char,
}

impl CardTextError {
    /// Refuse a `text` that holds one of the `characters`.
    pub(crate) fn find(text: &str, characters: &[char]) -> Result<(), Self> {
        match text.match_indices(characters).next() {
            Some((offset, found)) => Err(Self {
                offset,
                character: found.chars().next().unwrap_or_default(),
            }),
            None => Ok(()),
        }
    }
}

macro_rules! text_conversions {
    ($text:ident) => {
        impl std::fmt::Display for $text {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.pad(self.as_str())
            }
        }

        impl AsRef<str> for $text {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl PartialEq<str> for $text {
            fn eq(&self, other: &str) -> bool {
                self.as_str() == other
            }
        }

        impl PartialEq<&str> for $text {
            fn eq(&self, other: &&str) -> bool {
                self.as_str() == *other
            }
        }

        impl std::str::FromStr for $text {
            type Err = $crate::field::CardTextError;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                Self::new(text)
            }
        }

        impl TryFrom<&str> for $text {
            type Error = $crate::field::CardTextError;

            fn try_from(text: &str) -> Result<Self, Self::Error> {
                Self::new(text)
            }
        }

        impl TryFrom<String> for $text {
            type Error = $crate::field::CardTextError;

            fn try_from(text: String) -> Result<Self, Self::Error> {
                Self::new(text)
            }
        }
    };
}
pub(crate) use text_conversions;

text_conversions!(CardText);

impl From<CardText> for String {
    fn from(text: CardText) -> Self {
        text.0
    }
}

impl Columns for CardText {
    fn read(cells: &mut Cells<'_>) -> Result<Self, Error> {
        let (column, text) = cells.next_cell();
        Self::new(text).map_err(|error| Error::Character {
            line: cells.line(),
            column,
            character: error.character,
        })
    }

    fn write<'a>(&'a self, cells: &mut Vec<Cell<'a>>) {
        cells.push(Cell::known(self.as_str()));
    }
}

/// What stands in a cell of a file, but is no value of its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("expected {expected}")]
pub struct ValueError {
    /// What the text or number has to be.
    pub expected: &'static str,
}

/// A value that a column of a card file can hold.
///
/// [`FromStr`](std::str::FromStr) reads the text of the file, and
/// [`Display`](fmt::Display) writes it as the radios do. The trait is sealed:
/// its types are those of this crate.
pub trait FieldValue: sealed::Value {}

impl<T: sealed::Value> FieldValue for T {}

pub(crate) mod sealed {
    use std::fmt::Display;
    use std::str::FromStr;

    use super::ValueError;

    /// What the reader of a cell needs to know about its value.
    pub trait Value: Copy + Display + FromStr<Err = ValueError> {
        /// What the text of the cell has to be, for a message.
        const EXPECTED: &'static str;
    }
}

/// A cell whose column holds values of type `T`.
///
/// The cell keeps its text exactly, so that a file is written as it was read.
/// A text that is no `T` is kept too: [`value`](Self::value) is then `None`,
/// and [`Table::unrecognized`](crate::Table::unrecognized) names the cell.
///
/// ```
/// use kenwood_card::repeater_list::{Shift, Switch};
/// use kenwood_card::Field;
///
/// let shift = Field::from(Shift::Plus);
/// assert_eq!(shift.text(), "+");
///
/// let unknown = Field::<Switch>::new("Maybe".parse()?);
/// assert_eq!((unknown.text(), unknown.value()), ("Maybe", None));
/// # Ok::<(), kenwood_card::CardTextError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Field<T> {
    text: String,
    value: Option<T>,
}

impl<T: FieldValue> Field<T> {
    /// The cell with this text, whether or not it is a `T`.
    #[must_use]
    pub fn new(text: CardText) -> Self {
        Self {
            value: text.as_str().parse().ok(),
            text: text.into(),
        }
    }

    /// The value, or `None` if the text is no `T`.
    #[must_use]
    pub const fn value(&self) -> Option<T> {
        self.value
    }

    /// The cell for the file. `possible` says whether the value can stand
    /// beside the others of its row.
    pub(crate) fn cell(&self, possible: impl FnOnce(T) -> bool) -> Cell<'_> {
        Cell {
            text: Cow::Borrowed(&self.text),
            expected: (!self.value.is_some_and(possible)).then_some(T::EXPECTED),
        }
    }
}

impl<T> Field<T> {
    /// The text, as it stands in the file.
    #[must_use]
    pub const fn text(&self) -> &str {
        self.text.as_str()
    }
}

impl<T: FieldValue> From<T> for Field<T> {
    fn from(value: T) -> Self {
        Self {
            text: value.to_string(),
            value: Some(value),
        }
    }
}

impl<T> fmt::Display for Field<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(&self.text)
    }
}

impl<T: FieldValue> Columns for Field<T> {
    fn read(cells: &mut Cells<'_>) -> Result<Self, Error> {
        CardText::read(cells).map(Self::new)
    }

    fn write<'a>(&'a self, cells: &mut Vec<Cell<'a>>) {
        cells.push(self.cell(|_value| true));
    }
}

/// A cell that holds none of the values that its column is known to have.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("line {line}, column {column}: expected {expected}, got {text:?}")]
pub struct Unrecognized {
    /// The line of the cell; the header is line 1.
    pub line: usize,
    /// The column of the cell, as the header names it.
    pub column: &'static str,
    /// The text of the cell.
    pub text: String,
    /// What the column is known to hold.
    pub expected: &'static str,
}
