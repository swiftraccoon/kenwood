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
        let mut cells = Vec::with_capacity(Self::HEADER.columns.len());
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

/// A name or memo of the callsign list: any text without `CR`, `LF` or NUL.
///
/// Kenwood's program for the TH-D75 writes a text with a tab or a double quote
/// between double quotes, with every double quote in it doubled. This crate
/// does the same. How a radio itself writes such a text is unverified.
///
/// ```
/// use kenwood_card::callsign_list::CallsignList;
///
/// let file = b"Name\tCallsign\tMemo\r\n\"The \"\"old\"\" club\"\tW1AW\t\r\n";
/// let list = CallsignList::parse(file)?;
/// assert_eq!(list.rows()[0].name, "The \"old\" club");
/// assert_eq!(list.to_bytes()?, file);
/// # Ok::<(), kenwood_card::Error>(())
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
    /// Returns [`CardTextError`] for a text with a `CR`, `LF` or NUL.
    pub fn new(text: impl Into<String>) -> Result<Self, CardTextError> {
        let text = text.into();
        CardTextError::find(&text, &['\r', '\n', '\0'])?;
        let quoted = text.contains(['\t', '"']);
        Ok(Self { text, quoted })
    }

    /// The text, without the double quotes around it.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.text.as_str()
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
        let quoted = quoted_end(cell) == Some(cell.len());
        let text = if quoted {
            let inner = cell.get(1..cell.len() - 1).unwrap_or_default();
            inner.replace("\"\"", "\"")
        } else {
            cell.to_owned()
        };
        CardTextError::find(&text, &['\r', '\n', '\0']).map_err(|error| Error::Character {
            line: cells.line(),
            column,
            character: error.character,
        })?;
        Ok(Self { text, quoted })
    }

    fn write<'a>(&'a self, cells: &mut Vec<Cell<'a>>) {
        let text = if self.quoted {
            Cow::Owned(format!("\"{}\"", self.text.replace('"', "\"\"")))
        } else {
            Cow::Borrowed(self.as_str())
        };
        let loose_quote = !self.quoted && self.text.contains('"');
        cells.push(Cell {
            text,
            expected: loose_quote.then_some("a text with a double quote to be in double quotes"),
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
    /// be in its list only once.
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
            for (column, text, length, expected) in [
                ("Name", &row.name, 16, "at most 16 bytes of Shift-JIS"),
                ("Memo", &row.memo, 32, "at most 32 bytes of Shift-JIS"),
            ] {
                let bytes = to_shift_jis(text.as_str());
                if bytes.is_none_or(|bytes| bytes.len() > length) {
                    return Err(Error::Unrecognized(Unrecognized {
                        line,
                        column,
                        text: text.to_string(),
                        expected,
                    }));
                }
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
