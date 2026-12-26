//! A list or log of a card: a header that names the columns, and rows.

use crate::columns::{Cell, Cells};
use crate::error::Error;
use crate::field::Unrecognized;
use crate::text::{self, Encoding, LineEnd};

#[cfg(test)]
mod tests;

/// The first line of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// The names of the columns.
    pub(crate) columns: &'static [&'static str],
    /// Whether a tab stands behind the last name too, and behind the last cell
    /// of a row.
    pub(crate) ends_with_tab: bool,
}

impl Header {
    fn line(&self) -> String {
        let end = if self.ends_with_tab { "\t" } else { "" };
        self.columns.join("\t") + end
    }
}

/// A row of a [`Table`].
///
/// The trait is sealed. Its types are
/// [`RepeaterRow`](crate::repeater_list::RepeaterRow),
/// [`HotspotRow`](crate::repeater_list::HotspotRow),
/// [`CallsignRow`](crate::callsign_list::CallsignRow) and
/// [`QsoRow`](crate::qso_log::QsoRow).
pub trait Row: sealed::Layout {}

impl<T: sealed::Layout> Row for T {}

pub(crate) mod sealed {
    use super::Header;
    use crate::columns::Columns;

    /// What a table needs to know about its rows.
    pub trait Layout: Columns {
        /// The kind of file, for a message.
        const FILE: &'static str;
        /// The headers that the radios write.
        const HEADERS: &'static [Header];
        /// How many rows a file can have.
        const CAPACITY: usize;
        /// Whether a file without a byte-order mark can be in Shift-JIS.
        const SHIFT_JIS: bool;

        /// The cells of a line.
        fn split(line: &str) -> Vec<&str> {
            line.split('\t').collect()
        }
    }
}

/// How a file is written, apart from its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Form {
    encoding: Encoding,
    header: Header,
    /// Whether a tab stands behind the last cell of every row.
    rows_end_with_tab: bool,
    line_end: LineEnd,
    /// How many line ends stand behind the last line.
    ends_after: usize,
}

impl Form {
    /// The form that a radio writes: `CR LF` behind every line.
    pub(crate) const fn of_radio(header: Header, encoding: Encoding) -> Self {
        Self {
            encoding,
            header,
            rows_end_with_tab: header.ends_with_tab,
            line_end: LineEnd::CrLf,
            ends_after: 1,
        }
    }
}

/// A list or log of a card with rows of type `R`.
///
/// [`parse`](Self::parse) takes the files of both radios, and those that an
/// editor saved in UTF-8 or with other line ends. The table keeps how its file
/// was written: [`to_bytes`](Self::to_bytes) gives the same bytes again, apart
/// from the rows that were changed. Two tables are equal if their files are.
///
/// The names for its four kinds are
/// [`RepeaterList`](crate::repeater_list::RepeaterList),
/// [`HotspotList`](crate::repeater_list::HotspotList),
/// [`CallsignList`](crate::callsign_list::CallsignList) and
/// [`QsoLog`](crate::qso_log::QsoLog).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table<R> {
    pub(crate) form: Form,
    pub(crate) rows: Vec<R>,
}

impl<R: Row> Table<R> {
    /// Read a file.
    ///
    /// A cell with an unknown value is no error: its row is there, and
    /// [`unrecognized`](Self::unrecognized) names it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Encoding`] for bytes that are no text,
    /// [`Error::Header`] for another first line, [`Error::LineEnd`] for lines
    /// that end in different ways, [`Error::CellCount`] for a line with more or
    /// fewer cells than columns, as an empty line between the rows has,
    /// [`Error::Character`] for a character that a cell cannot hold, and
    /// [`Error::TooManyRows`] for a hotspot or callsign list that no radio can
    /// keep.
    pub fn parse(file: &[u8]) -> Result<Self, Error> {
        let (encoding, content) = text::decode(file, R::SHIFT_JIS)?;
        let text::Split {
            end: line_end,
            lines,
            ends_after,
        } = text::split_lines(&content)?;
        let mut lines = lines.into_iter();
        let first = lines.next().unwrap_or_default();
        let header = *R::HEADERS
            .iter()
            .find(|header| header.line() == first)
            .ok_or_else(|| Error::Header {
                file: R::FILE,
                found: first.to_owned(),
            })?;
        let columns = header.columns;
        check_count::<R>(lines.len(), R::CAPACITY)?;
        let mut rows_end_with_tab = header.ends_with_tab;
        let mut rows = Vec::with_capacity(lines.len());
        for (line, content) in (2..).zip(lines) {
            let mut texts = R::split(content);
            let ends_with_tab = header.ends_with_tab
                && texts.len() == columns.len() + 1
                && texts.last() == Some(&"");
            if ends_with_tab {
                texts.truncate(columns.len());
            }
            if texts.len() != columns.len() {
                return Err(Error::CellCount {
                    line,
                    expected: columns.len(),
                    found: texts.len(),
                });
            }
            if rows.is_empty() {
                rows_end_with_tab = ends_with_tab;
            } else if rows_end_with_tab != ends_with_tab {
                return Err(Error::LineEnd { line });
            }
            rows.push(R::read(&mut Cells::new(line, columns, texts))?);
        }
        let form = Form {
            encoding,
            header,
            rows_end_with_tab,
            line_end,
            ends_after,
        };
        Ok(Self { form, rows })
    }

    /// The file.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotShiftJis`] if the [encoding](Self::encoding) is
    /// Shift-JIS and a text has a character without a code there. A table in
    /// another encoding is always written.
    pub fn to_bytes(&self) -> Result<Vec<u8>, Error> {
        let Form {
            encoding,
            header,
            rows_end_with_tab,
            line_end,
            ends_after,
        } = self.form;
        let line_end = line_end.as_str();
        let mut text = header.line();
        for row in &self.rows {
            let mut separator = line_end;
            for cell in cells(row) {
                text.push_str(separator);
                text.push_str(&cell.text);
                separator = "\t";
            }
            if rows_end_with_tab {
                text.push('\t');
            }
        }
        text.extend(std::iter::repeat_n(line_end, ends_after));
        text::encode(&text, encoding).ok_or_else(|| self.not_shift_jis())
    }

    /// The error for the first cell that has no form in Shift-JIS.
    fn not_shift_jis(&self) -> Error {
        let (line, column, text) = self
            .cells()
            .find(|(_, _, cell)| text::to_shift_jis(&cell.text).is_none())
            .map(|(line, column, cell)| (line, column, cell.text.into_owned()))
            .unwrap_or_default();
        Error::NotShiftJis { line, column, text }
    }

    /// The rows, in the order of the file.
    #[must_use]
    pub fn rows(&self) -> &[R] {
        &self.rows
    }

    /// The rows, to change them.
    #[must_use]
    pub fn rows_mut(&mut self) -> &mut [R] {
        &mut self.rows
    }

    /// The rows, without the table.
    #[must_use]
    pub fn into_rows(self) -> Vec<R> {
        self.rows
    }

    /// Put `rows` in the place of the present ones. The table keeps how its
    /// file is written.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TooManyRows`] for more rows than a radio keeps in a
    /// hotspot or callsign list, and leaves the table as it was.
    pub fn set_rows(&mut self, rows: Vec<R>) -> Result<(), Error> {
        check_count::<R>(rows.len(), R::CAPACITY)?;
        self.rows = rows;
        Ok(())
    }

    /// How the characters of the file are stored.
    #[must_use]
    pub const fn encoding(&self) -> Encoding {
        self.form.encoding
    }

    /// Choose how the characters of the file are stored.
    pub const fn set_encoding(&mut self, encoding: Encoding) {
        self.form.encoding = encoding;
    }

    /// The cells that hold none of the values that their column is known to
    /// have, or one that cannot stand beside the others of its row. They are
    /// written as they were read.
    pub fn unrecognized(&self) -> impl Iterator<Item = Unrecognized> {
        self.cells().filter_map(|(line, column, cell)| {
            Some(Unrecognized {
                line,
                column,
                expected: cell.expected?,
                text: cell.text.into_owned(),
            })
        })
    }

    /// Refuse a table that has an [unrecognized](Self::unrecognized) cell. A
    /// program that needs every value calls this once, after reading.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unrecognized`] for the first such cell.
    pub fn check(&self) -> Result<(), Error> {
        self.unrecognized()
            .next()
            .map_or(Ok(()), |cell| Err(cell.into()))
    }

    /// Every cell with its line and column.
    fn cells(&self) -> impl Iterator<Item = (usize, &'static str, Cell<'_>)> {
        let columns = self.form.header.columns;
        (2..).zip(&self.rows).flat_map(move |(line, row)| {
            let named = columns.iter().zip(cells(row));
            named.map(move |(column, cell)| (line, *column, cell))
        })
    }
}

/// The cells of a row.
fn cells<R: Row>(row: &R) -> Vec<Cell<'_>> {
    let mut cells = Vec::new();
    row.write(&mut cells);
    cells
}

/// Refuse more than `capacity` rows.
pub(crate) const fn check_count<R: Row>(rows: usize, capacity: usize) -> Result<(), Error> {
    if rows > capacity {
        return Err(Error::TooManyRows {
            file: R::FILE,
            rows,
            capacity,
        });
    }
    Ok(())
}
