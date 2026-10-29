//! The callsign list file the radio exports to its microSD card (Menu 803,
//! Callsign List Only) and imports (Menu 813).
//!
//! The file has the [`crate::file::tsv`] text form: the header
//! [`CALLSIGN_LIST_HEADER`], then one row per entry in display order, its
//! name, callsign and memo as [`CallsignEntry`] stores them. A row carries
//! no slot, so a parsed list is stored compact from slot 0 with
//! [`CallsignList::from_entries`], each entry built by [`CallsignEntry::new`].
//! On firmware 1.02, type `K,2,1`, the radio exported an empty list as
//! exactly the header line.

use crate::file::tsv::{self, ListColumn, ListFileError};
use crate::memory::StoredText;
use crate::memory::callsign_list::{CALLSIGN_LIST_CAPACITY, CallsignEntry, CallsignList};
use crate::types::StoredCallsign;

#[cfg(test)]
#[path = "callsign_list_tests.rs"]
mod tests;

/// The header line of the callsign list file.
pub const CALLSIGN_LIST_HEADER: &str = "Name\tCallsign\tMemo";

/// The file's columns, in order.
const COLUMNS: [ListColumn; 3] = [ListColumn::Name, ListColumn::Callsign, ListColumn::Memo];

/// Read a callsign list file.
///
/// # Errors
///
/// Returns the [`crate::file::tsv`] framing errors,
/// [`ListFileError::TooManyRows`] beyond [`CALLSIGN_LIST_CAPACITY`] rows,
/// and [`ListFileError::Field`] for a name or memo without a stored form
/// ([`crate::file::ListFieldError::Text`]) or a callsign that is not up to
/// eight graphic ASCII bytes or spaces
/// ([`crate::file::ListFieldError::Validation`]).
pub fn parse_callsign_list(file: &[u8]) -> Result<CallsignList, ListFileError> {
    let rows = tsv::decode(file, CALLSIGN_LIST_HEADER, &COLUMNS)?;
    let too_many = || ListFileError::TooManyRows {
        count: rows.len(),
        capacity: CALLSIGN_LIST_CAPACITY,
    };
    if rows.len() > usize::from(CALLSIGN_LIST_CAPACITY) {
        return Err(too_many());
    }
    let mut entries = Vec::with_capacity(rows.len());
    for row in &rows {
        let [name, callsign, memo] = &row.fields;
        let name =
            StoredText::new(name).map_err(|source| row.refused(ListColumn::Name, name, source))?;
        let callsign = StoredCallsign::new(callsign)
            .map_err(|source| row.refused(ListColumn::Callsign, callsign, source))?;
        let memo =
            StoredText::new(memo).map_err(|source| row.refused(ListColumn::Memo, memo, source))?;
        entries.push(
            CallsignEntry::new(name, callsign, memo)
                .unwrap_or_else(|_| unreachable!("a new callsign is padded text")),
        );
    }
    CallsignList::from_entries(entries).map_err(|_too_many| too_many())
}

/// The callsign list file holding `list`.
///
/// # Errors
///
/// Returns [`ListFileError::Field`] with
/// [`crate::file::ListFieldError::Quote`] for an entry whose name, callsign
/// or memo holds a double quote; its `line` is the line the entry's row
/// would occupy.
pub fn write_callsign_list(list: &CallsignList) -> Result<Vec<u8>, ListFileError> {
    let rows: Vec<[String; 3]> = list
        .iter()
        .map(|(_, entry)| {
            [
                entry.name().to_string(),
                entry.callsign().text(),
                entry.memo().to_string(),
            ]
        })
        .collect();
    tsv::encode(CALLSIGN_LIST_HEADER, &COLUMNS, &rows)
}
