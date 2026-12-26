//! What the lists of received and of sent D-STAR calls have in common.
//!
//! Each list is a table of slots, and a slot that holds a call begins with
//! `0x7F`. The slots say nothing about the order: the radio puts a new call into
//! the first free slot, or in place of the oldest call when none is free, and
//! shows the calls by their time.

use std::cmp::Reverse;

use crate::types::{ClockComponents, Frequency, RealTimeClock, StoredCallsign};

/// The first byte of a slot that holds a call.
const CALL: u8 = 0x7F;

/// A call as a table stores it.
pub(super) trait StoredCall {
    /// When it was: the year since 2000, month, day, hour, minute and second.
    /// All are `0xFF` when the clock of the radio was not set.
    fn time(&self) -> [u8; 6];
}

/// The calls of a table, each with its slot, in the order in which the radio
/// shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Calls<C>(Vec<(usize, C)>);

impl<C> Default for Calls<C> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<C: StoredCall> Calls<C> {
    /// The calls of the slots, the newest first. As at the radio, a call without
    /// a time comes before all others, and calls of the same second are in the
    /// order of their slots.
    pub(super) fn from_slots(slots: impl IntoIterator<Item = Option<C>>) -> Self {
        let slots = slots.into_iter().enumerate();
        let mut calls: Vec<(usize, C)> = slots
            .filter_map(|(slot, call)| Some((slot, call?)))
            .collect();
        calls.sort_by_key(|(_, call)| Reverse(call.time()));
        Self(calls)
    }
}

impl<C> Calls<C> {
    pub(super) const fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn iter(&self) -> impl DoubleEndedIterator<Item = &C> + ExactSizeIterator + Clone {
        self.0.iter().map(|(_, call)| call)
    }

    pub(super) fn get(&self, index: usize) -> Option<&C> {
        self.0.get(index).map(|(_, call)| call)
    }

    pub(super) fn remove(&mut self, index: usize) -> Option<C> {
        (index < self.0.len()).then(|| self.0.remove(index).1)
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    /// The calls in the order of their slots.
    pub(super) fn in_slots(&self) -> Vec<&C> {
        let mut calls: Vec<&(usize, C)> = self.0.iter().collect();
        calls.sort_by_key(|(slot, _)| *slot);
        calls.into_iter().map(|(_, call)| call).collect()
    }
}

/// Whether a slot with these bytes holds a call.
pub(super) fn holds_a_call(slot: &[u8]) -> bool {
    slot.first() == Some(&CALL)
}

/// Which slots of `N` bytes in a table hold a call.
pub(super) fn held<const N: usize>(table: &[u8]) -> Vec<bool> {
    let (slots, _none) = table.as_chunks::<N>();
    slots.iter().map(|slot| holds_a_call(slot)).collect()
}

/// Put `records` into the first slots of a table. A slot after them that held a
/// call gets `0xFF` in every byte, as when somebody deletes a call at the radio.
/// One that held none stays as it is.
pub(super) fn put<const N: usize>(
    table: &mut [u8],
    records: impl IntoIterator<Item = [u8; N]>,
    held: &[bool],
) {
    let mut records = records.into_iter();
    let (slots, _none) = table.as_chunks_mut();
    for (slot, held) in slots.iter_mut().zip(held) {
        match records.next() {
            Some(record) => *slot = record,
            None if *held => *slot = [0xFF; N],
            None => {}
        }
    }
}

/// The `N` bytes of `record` from `start` on.
pub(super) fn field<const N: usize>(record: &[u8], start: usize) -> [u8; N] {
    record
        .get(start..start + N)
        .and_then(|bytes| bytes.try_into().ok())
        .unwrap_or_else(|| unreachable!("a record has all of its fields"))
}

/// The callsign at `start`, with zeros in place of the spaces that fill it.
pub(super) fn callsign(record: &[u8], start: usize) -> StoredCallsign {
    let mut bytes: [u8; 8] = field(record, start);
    let end = bytes.iter_mut().rev();
    for byte in end.take_while(|byte| matches!(**byte, b' ' | 0)) {
        *byte = 0;
    }
    StoredCallsign::from_bytes(bytes)
}

/// The frequency at `start`, or `None` for a number that is none.
pub(super) fn frequency(record: &[u8], start: usize) -> Option<Frequency> {
    Frequency::new(u32::from_le_bytes(field(record, start))).ok()
}

/// What the clock of the radio showed, or `None` if it was not set.
pub(super) fn clock(time: [u8; 6]) -> Option<RealTimeClock> {
    let [year, month, day, hour, minute, second] = time;
    let components = ClockComponents {
        year: 2000 + u16::from(year),
        month,
        day,
        hour,
        minute,
        second,
    };
    RealTimeClock::new(components).ok()
}

/// The text up to the first carriage return, without the spaces and zeros that
/// fill it. A byte is the character with its number, as in the texts of the
/// radio itself, and a control character becomes U+FFFD.
pub(super) fn text(bytes: &[u8]) -> String {
    let line = bytes.split(|&byte| byte == b'\r').next();
    let text = line.unwrap_or_default();
    let end = text.iter().rposition(|byte| !matches!(byte, b' ' | 0));
    let text = text.iter().take(end.map_or(0, |last| last + 1));
    text.map(|&byte| match char::from(byte) {
        control if control.is_control() => char::REPLACEMENT_CHARACTER,
        character => character,
    })
    .collect()
}
