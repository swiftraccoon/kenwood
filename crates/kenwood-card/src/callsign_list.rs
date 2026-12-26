//! The callsign list: the stations that a radio can call by name.
//!
//! A TH-D75 has its lists in `SETTING/CALLSIGN_LIST`. A TM-D750 exports its
//! list with Menu 803 and imports one with Menu 813.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::columns::{Cell, Cells, Columns, columns};
use crate::error::Error;
use crate::field::{CardTextError, Field, Unrecognized, text_conversions};
use crate::table::sealed::Layout;
use crate::table::{Form, Header, Table, check_count};
use crate::text::{Encoding, to_shift_jis};
use crate::value::Callsign;

#[cfg(test)]
mod tests;

/// The callsign list of either radio, with at most 300 rows.
///
/// ```
/// use kenwood_card::callsign_list::{CallsignList, CallsignRow};
///
/// let file = b"Name\tCallsign\tMemo\r\nHeadquarters\tW1AW\tNewington\r\n";
/// let mut list = CallsignList::parse(file)?;
/// let mut rows = list.rows().to_vec();
/// rows.push(CallsignRow {
///     name: "Club".parse()?,
///     callsign: "N0CALL".parse::<kenwood_card::Callsign>()?.into(),
///     memo: "".parse()?,
/// });
/// list.set_rows(rows)?;
/// assert_eq!(
///     list.to_bytes()?,
///     b"Name\tCallsign\tMemo\r\nHeadquarters\tW1AW\tNewington\r\nClub\tN0CALL\t\r\n",
/// );
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub type CallsignList = Table<CallsignRow>;

/// A row of the [`CallsignList`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CallsignRow {
    /// `Name`.
    pub name: ListText,
    /// `Callsign`: the station.
    pub callsign: Field<Callsign>,
    /// `Memo`.
    pub memo: ListText,
}

columns!(CallsignRow {
    name,
    callsign,
    memo,
});

impl CallsignRow {
    const HEADER: Header = Header {
        columns: &["Name", "Callsign", "Memo"],
        ends_with_tab: false,
    };
}

impl Layout for CallsignRow {
    const FILE: &'static str = "callsign list";
    const HEADERS: &'static [Header] = &[Self::HEADER];
    const CAPACITY: usize = 300;
    const SHIFT_JIS: bool = true;

    fn split(line: &str) -> Vec<&str> {
        let mut cells: Vec<&str> = line.split('\t').collect();
        // Double quotes say nothing in a line with a tab behind each cell alone.
        if cells.len() == Self::HEADER.columns.len() {
            return cells;
        }
        cells.clear();
        let mut rest = line;
        loop {
            // A tab between double quotes belongs to the text.
            let quoted = quoted_end(rest).unwrap_or_default();
            let after = rest.get(quoted..).unwrap_or_default();
            let end = after.find('\t').map(|tab| quoted + tab);
            let Some((cell, next)) = end.and_then(|end| rest.split_at_checked(end)) else {
                cells.push(rest);
                return cells;
            };
            cells.push(cell);
            rest = next.strip_prefix('\t').unwrap_or_default();
        }
    }
}

/// A name or memo of the callsign list: any text without `CR` or `LF`.
///
/// It can hold a NUL, as a [`CardText`](crate::CardText) can.
///
/// Kenwood's program for the TH-D75 writes a text with a tab or a double quote
/// between double quotes, with every double quote in it doubled.
/// [`new`](Self::new) does the same.
///
/// A TM-D750 has no such rule. It writes a double quote as any other character,
/// and it takes one that it reads as a part of the text. [`cell`](Self::cell)
/// is the text for it, and [`from_cell`](Self::from_cell) makes a cell that it
/// takes as it stands.
///
/// ```
/// use kenwood_card::callsign_list::{CallsignList, ListText};
///
/// let file = b"Name\tCallsign\tMemo\r\n\"The \"\"old\"\" club\"\tW1AW\t\r\n";
/// let list = CallsignList::parse(file)?;
/// assert_eq!(list.rows()[0].name, "The \"old\" club");
/// assert_eq!(list.to_bytes()?, file);
///
/// let text = ListText::from_cell("The \"old\" club")?;
/// assert_eq!(text.cell(), "The \"old\" club");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ListText {
    text: String,
    /// Whether it stands between double quotes in the file.
    quoted: bool,
}

impl ListText {
    /// Take `text` as a name or memo.
    ///
    /// # Errors
    ///
    /// Returns [`CardTextError`] for a text with a `CR` or `LF`.
    pub fn new(text: impl Into<String>) -> Result<Self, CardTextError> {
        let text = text.into();
        CardTextError::find(&text, &['\r', '\n'])?;
        let quoted = text.contains(['\t', '"']);
        Ok(Self { text, quoted })
    }

    /// Take what stands in a cell of a file.
    ///
    /// # Errors
    ///
    /// Returns [`CardTextError`] for a `CR` or `LF`, and for a tab that is not
    /// between double quotes.
    pub fn from_cell(cell: impl Into<String>) -> Result<Self, CardTextError> {
        let cell = cell.into();
        CardTextError::find(&cell, &['\r', '\n'])?;
        if quoted_end(&cell) == Some(cell.len()) {
            let inner = cell.get(1..cell.len() - 1).unwrap_or_default();
            return Ok(Self {
                text: inner.replace("\"\"", "\""),
                quoted: true,
            });
        }
        CardTextError::find(&cell, &['\t'])?;
        Ok(Self {
            text: cell,
            quoted: false,
        })
    }

    /// The text, without the double quotes around it.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.text.as_str()
    }

    /// What stands in the cell of the file, with the double quotes around the
    /// text if it has them.
    #[must_use]
    pub fn cell(&self) -> Cow<'_, str> {
        if self.quoted {
            Cow::Owned(format!("\"{}\"", self.text.replace('"', "\"\"")))
        } else {
            Cow::Borrowed(self.as_str())
        }
    }

    /// Whether the text stands between double quotes in the file.
    #[must_use]
    pub const fn is_quoted(&self) -> bool {
        self.quoted
    }
}

text_conversions!(ListText);

impl From<ListText> for String {
    fn from(text: ListText) -> Self {
        text.text
    }
}

impl Columns for ListText {
    fn read(cells: &mut Cells<'_>) -> Result<Self, Error> {
        let (column, cell) = cells.next_cell();
        Self::from_cell(cell).map_err(|error| Error::Character {
            line: cells.line(),
            column,
            character: error.character,
        })
    }

    fn write<'a>(&'a self, cells: &mut Vec<Cell<'a>>) {
        cells.push(Cell {
            text: self.cell(),
            expected: None,
        });
    }
}

/// The place behind the second of the double quotes around the cell with which
/// `text` begins. `None` if there are no such quotes, or if something else than
/// a tab follows them.
fn quoted_end(text: &str) -> Option<usize> {
    let inner = text.strip_prefix('"')?;
    let mut doubled = false;
    for (offset, character) in inner.char_indices() {
        match (character, doubled) {
            ('"', _) => doubled = !doubled,
            ('\t', true) => return Some(offset + 1),
            (_, true) => return None,
            _ => {}
        }
    }
    doubled.then_some(text.len())
}

impl CallsignList {
    /// A list with these rows, in the form that a TM-D750 writes: UTF-16, with
    /// `CR LF` behind every line.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TooManyRows`] for more than 300 rows.
    pub fn new(rows: Vec<CallsignRow>) -> Result<Self, Error> {
        check_count::<CallsignRow>(rows.len(), CallsignRow::CAPACITY)?;
        Ok(Self {
            form: Form::of_radio(CallsignRow::HEADER, Encoding::Utf16Le),
            rows,
        })
    }

    /// Refuse a list that a TH-D75 cannot keep as it is. The radio stores a
    /// name in 16 bytes and a memo in 32 bytes of Shift-JIS, and a callsign can
    /// be in its list only once. A text with a double quote has to stand
    /// between double quotes, as Kenwood's program for the radio writes it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unrecognized`] for the first cell without a callsign or
    /// with a text that has no such form, and [`Error::DuplicateCallsign`] for
    /// the first callsign that another row has already.
    pub fn check_for_th_d75(&self) -> Result<(), Error> {
        self.check()?;
        let mut lines = HashMap::new();
        for (line, row) in (2..).zip(&self.rows) {
            for (column, text, length, too_long) in [
                ("Name", &row.name, 16, "at most 16 bytes of Shift-JIS"),
                ("Memo", &row.memo, 32, "at most 32 bytes of Shift-JIS"),
            ] {
                let bytes = to_shift_jis(text.as_str());
                let expected = if bytes.is_none_or(|bytes| bytes.len() > length) {
                    too_long
                } else if text.as_str().contains('\0') {
                    "a text without NUL"
                } else if text.as_str().contains('"') && !text.is_quoted() {
                    "a text with a double quote to be in double quotes"
                } else {
                    continue;
                };
                return Err(Error::Unrecognized(Unrecognized {
                    line,
                    column,
                    text: text.to_string(),
                    expected,
                }));
            }
            if let Some(callsign) = row.callsign.value()
                && let Some(first) = lines.insert(callsign, line)
            {
                return Err(Error::DuplicateCallsign {
                    line,
                    first,
                    callsign,
                });
            }
        }
        Ok(())
    }
}
