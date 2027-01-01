//! What the lists of APRS stations and of APRS messages have in common.
//!
//! Each is a table of a hundred records, and a hundred rows of one byte: the
//! slots of the records that are listed, the newest first, then `0xFF`. The
//! radio puts a new record into a slot that no row names, or into that of the
//! oldest entry when there is none.

use std::fmt;

use super::record::field;

/// The records of a table, and the rows of its order.
pub(super) const SLOTS: usize = 100;
/// A row that names no slot.
const UNUSED: u8 = 0xFF;

/// A row of a stored order that names no entry: its number is above 99, or an
/// earlier row has it.
///
/// The radio writes no such row. When it is turned on, it empties a station
/// list that has a number above 99.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnreadableRow {
    /// The row, counted from 0.
    pub row: usize,
    /// The number of the slot in it.
    pub slot: u8,
}

impl fmt::Display for UnreadableRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { row, slot } = self;
        if usize::from(*slot) < SLOTS {
            write!(formatter, "row {row} names slot {slot} again")
        } else {
            write!(formatter, "row {row} names slot {slot}, which there is not")
        }
    }
}

/// The records that the rows of an order name, each with its slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Listed<R> {
    entries: Vec<(u8, R)>,
    unreadable: Vec<UnreadableRow>,
}

impl<R> Default for Listed<R> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            unreadable: Vec::new(),
        }
    }
}

impl<R> Listed<R> {
    /// The records of `table` that the first rows of `order` name.
    pub(super) fn read<const N: usize>(
        order: &[u8],
        table: &[u8],
        record: impl Fn([u8; N]) -> R,
    ) -> Self {
        let (slots, _none) = table.as_chunks::<N>();
        let mut listed = Self::default();
        for (row, &slot) in order.iter().take(SLOTS).enumerate() {
            if slot == UNUSED {
                continue;
            }
            match (slots.get(usize::from(slot)), listed.in_slot(slot)) {
                (Some(bytes), None) => listed.entries.push((slot, record(*bytes))),
                _ => listed.unreadable.push(UnreadableRow { row, slot }),
            }
        }
        listed
    }

    pub(super) const fn len(&self) -> usize {
        self.entries.len()
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn iter(&self) -> impl DoubleEndedIterator<Item = &R> + ExactSizeIterator + Clone {
        self.entries.iter().map(|(_, entry)| entry)
    }

    pub(super) fn get(&self, index: usize) -> Option<&R> {
        self.entries.get(index).map(|(_, entry)| entry)
    }

    /// The entry in this slot. The table can have the record of an entry that the
    /// list has no more.
    pub(super) fn in_slot(&self, slot: u8) -> Option<&R> {
        let mut entries = self.entries.iter();
        entries.find_map(|(other, entry)| (*other == slot).then_some(entry))
    }

    pub(super) fn unreadable(&self) -> &[UnreadableRow] {
        &self.unreadable
    }

    /// Put `entry` on top, into the slot that the radio takes for a new one, and
    /// return the slot. In a full list it takes the place of the oldest entry, or
    /// there is `None` if `may_go` keeps that one.
    pub(super) fn add(&mut self, entry: R, may_go: impl FnOnce(&R) -> bool) -> Option<u8> {
        let free = (0..).take(SLOTS).find(|slot| self.in_slot(*slot).is_none());
        let slot = match free {
            Some(slot) => slot,
            None => self.entries.pop_if(|(_, oldest)| may_go(oldest))?.0,
        };
        self.entries.insert(0, (slot, entry));
        Some(slot)
    }

    /// Change the entry with this number, counted from 0 for the newest.
    pub(super) fn get_mut(&mut self, index: usize) -> Option<&mut R> {
        self.entries.get_mut(index).map(|(_, entry)| entry)
    }

    pub(super) fn remove(&mut self, index: usize) -> Option<R> {
        (index < self.entries.len()).then(|| self.entries.remove(index).1)
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.unreadable.clear();
    }

    /// Put the slots of the entries into the first rows of `order`.
    pub(super) fn write_order(&self, order: &mut [u8]) {
        let mut slots = self.entries.iter().map(|(slot, _)| *slot);
        for row in order.iter_mut().take(SLOTS) {
            *row = slots.next().unwrap_or(UNUSED);
        }
    }

    /// Put each entry into its slot of `table`, as the bytes that `record` makes
    /// of the slot and the entry.
    pub(super) fn write_records<const N: usize>(
        &self,
        table: &mut [u8],
        record: impl Fn(u8, &R) -> [u8; N],
    ) {
        let (slots, _none) = table.as_chunks_mut::<N>();
        for (slot, entry) in &self.entries {
            if let Some(stored) = slots.get_mut(usize::from(*slot)) {
                *stored = record(*slot, entry);
            }
        }
    }
}

/// The number at `start`, or `None` if it is above `highest`.
pub(super) fn number(record: &[u8], start: usize, highest: u16) -> Option<u16> {
    let number = u16::from_le_bytes(field(record, start));
    (number <= highest).then_some(number)
}

/// The text of a field up to its first NUL, without the spaces at its end.
///
/// APRS asks for UTF-8. A text that is none has one byte for each character. A
/// control character becomes U+FFFD.
pub(super) fn text(field: &[u8]) -> String {
    let end = field.iter().position(|&byte| byte == 0);
    let bytes = field.get(..end.unwrap_or(field.len())).unwrap_or_default();
    let mut text: String = match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        // A full field can end within a character.
        Err(error) if end.is_none() && error.error_len().is_none() => {
            let whole = bytes.get(..error.valid_up_to()).unwrap_or_default();
            String::from_utf8_lossy(whole).into_owned()
        }
        Err(_) => bytes.iter().copied().map(char::from).collect(),
    };
    text.truncate(text.trim_end_matches(' ').len());
    text.replace(char::is_control, "\u{FFFD}")
}

/// The text of a field, or `None` for an empty one, which can begin with
/// `0xFF`, too.
pub(super) fn name(field: &[u8]) -> Option<String> {
    let written = field.first() != Some(&0xFF);
    let name = written.then(|| text(field))?;
    (!name.is_empty()).then_some(name)
}
