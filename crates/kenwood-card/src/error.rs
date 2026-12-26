//! Why a card file is not read or not written.

use thiserror::Error;

use crate::field::Unrecognized;
use crate::picture::PictureError;
use crate::recording::RecordingError;
use crate::value::Callsign;

/// Why a card file is not read or not written.
///
/// Lines are counted from 1, so the header of a list or log is line 1.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum Error {
    /// The bytes of a line are no text in an encoding that the file can have.
    #[error("line {line} is not text in {expected}")]
    Encoding {
        /// The first such line.
        line: usize,
        /// The encodings that the file can have.
        expected: &'static str,
    },
    /// A line ends with `LF` after lines that end with `CR LF`, or the other
    /// way round, or it lacks the tab with which the rows before it end.
    #[error("line {line} does not end like the lines before it")]
    LineEnd {
        /// The first such line.
        line: usize,
    },
    /// The first line does not name the columns of this kind of file.
    #[error("the first line is not the header of a {file}: {found:?}")]
    Header {
        /// The kind of file that was expected.
        file: &'static str,
        /// The first line.
        found: String,
    },
    /// A line has more or fewer cells than the header has columns.
    #[error("line {line} has {found} cells, not {expected}")]
    CellCount {
        /// The first such line.
        line: usize,
        /// How many cells a line of this file has.
        expected: usize,
        /// How many cells this line has.
        found: usize,
    },
    /// A cell holds a `CR`, or a tab between double quotes in another column than
    /// a name or memo.
    #[error("line {line}, column {column}: a cell cannot hold {character:?}")]
    Character {
        /// The line of the cell.
        line: usize,
        /// The column of the cell, as the header names it.
        column: &'static str,
        /// The first such character.
        character: char,
    },
    /// A cell holds none of the values that its column is known to have.
    #[error(transparent)]
    Unrecognized(#[from] Unrecognized),
    /// The file is in Shift-JIS, which has no code for a character of this
    /// cell.
    #[error("line {line}, column {column}: {text:?} cannot be written in Shift-JIS")]
    NotShiftJis {
        /// The line of the cell.
        line: usize,
        /// The column of the cell, as the header names it.
        column: &'static str,
        /// The text of the cell.
        text: String,
    },
    /// There are more rows than a radio keeps in this list.
    #[error("{rows} rows are more than the {capacity} of a {file}")]
    TooManyRows {
        /// The kind of file.
        file: &'static str,
        /// How many rows there are.
        rows: usize,
        /// How many rows the radio keeps.
        capacity: usize,
    },
    /// Two rows of a callsign list for the TH-D75 have the same callsign.
    #[error("line {line} has the callsign {callsign} of line {first} again")]
    DuplicateCallsign {
        /// The line of the second row.
        line: usize,
        /// The line of the first row.
        first: usize,
        /// The callsign of both.
        callsign: Callsign,
    },
    /// A picture is not read or not written.
    #[error(transparent)]
    Picture(#[from] PictureError),
    /// A voice recording is not read.
    #[error(transparent)]
    Recording(#[from] RecordingError),
}
