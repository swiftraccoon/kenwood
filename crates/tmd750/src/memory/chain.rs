//! The lists that keep an order of their own: the repeaters, the hotspots and
//! the callsigns.
//!
//! An entry ends with two numbers: the slot of the entry before it and the slot
//! of the one after it. Two more numbers behind the slots name the first and
//! the last entry. The numbers are little-endian, and `0xFFFF` stands for no
//! slot.
//!
//! The radio starts at the stored first slot and goes from each entry to the
//! one after it. It passes over empty slots on its way. It looks neither at the
//! slots before nor at the stored last one.

use std::iter::FusedIterator;

#[cfg(test)]
#[path = "chain_tests.rs"]
mod tests;

/// The stored number that names no slot.
const NO_SLOT: u16 = 0xFFFF;

/// What the last four bytes of an entry hold outside the memory of a radio,
/// where the [`Chain`] knows the order.
pub(super) const NO_LINKS: [u8; 4] = [0xFF; 4];

/// An entry of such a list, which takes `N` bytes. Its last four bytes are the
/// slots of the entries before and after it.
pub(super) trait Linked<const N: usize>: Sized {
    /// Why the bytes of a slot are no entry.
    type Error;

    /// What an empty slot holds.
    const EMPTY_SLOT: [u8; N];

    /// Whether the radio takes a slot with these bytes for empty.
    fn is_empty_slot(stored: &[u8; N]) -> bool;

    /// The entry in a slot that is not empty.
    fn from_slot(stored: [u8; N]) -> Result<Self, Self::Error>;

    /// What its slot holds, with [`NO_LINKS`] at the end.
    fn to_slot(&self) -> [u8; N];
}

/// What a slot holds that is not empty.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Content<E, const N: usize> {
    Entry(E),
    /// Bytes that are no entry. They are kept, with [`NO_LINKS`] at the end.
    Unreadable([u8; N]),
}

impl<E: Linked<N>, const N: usize> Content<E, N> {
    fn read(mut stored: [u8; N]) -> Self {
        if let Some(links) = stored.last_chunk_mut() {
            *links = NO_LINKS;
        }
        E::from_slot(stored).map_or(Self::Unreadable(stored), Self::Entry)
    }

    /// The bytes for a slot between `before` and `after`.
    fn linked(&self, before: Option<u16>, after: Option<u16>) -> [u8; N] {
        let mut bytes = match self {
            Self::Entry(entry) => entry.to_slot(),
            Self::Unreadable(stored) => *stored,
        };
        if let Some(links) = bytes.last_chunk_mut() {
            *links = pair_bytes(before, after);
        }
        bytes
    }
}

/// What is wrong with a stored order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OrderFault {
    /// It leads to a slot that there is not, or to one for a second time. The radio
    /// then takes the list for empty.
    Broken {
        /// The number of that slot.
        slot: u16,
    },
    /// It does not lead to this entry, so the radio does not show it.
    Missed {
        /// The slot of the entry.
        slot: u16,
    },
}

/// The entries of a list in their order, each in a slot that it keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Chain<E, const N: usize> {
    /// The slots in use. Those to which the stored order did not lead come last.
    slots: Vec<(u16, Content<E, N>)>,
    faults: Vec<OrderFault>,
}

impl<E: Linked<N>, const N: usize> Chain<E, N> {
    /// No entries.
    pub(super) const fn new() -> Self {
        Self {
            slots: Vec::new(),
            faults: Vec::new(),
        }
    }

    /// These entries in this order, in the slots from 0 on.
    pub(super) fn from_entries(entries: impl IntoIterator<Item = E>) -> Self {
        let entries = entries.into_iter().map(Content::Entry);
        Self {
            slots: (0..).zip(entries).collect(),
            faults: Vec::new(),
        }
    }

    /// Read the slots of a list whose first and last slot are stored as `ends`.
    pub(super) fn read<'a>(stored: impl IntoIterator<Item = &'a [u8; N]>, ends: [u8; 4]) -> Self {
        let mut stored: Vec<_> = stored.into_iter().map(Some).collect();
        let mut chain = Self::new();
        let [first_low, first_high, ..] = ends;
        let mut next = u16::from_le_bytes([first_low, first_high]);
        while next != NO_SLOT {
            let slot = next;
            let Some(bytes) = stored.get_mut(usize::from(slot)).and_then(Option::take) else {
                chain.faults.push(OrderFault::Broken { slot });
                break;
            };
            next = slot_after(bytes);
            if !E::is_empty_slot(bytes) {
                chain.slots.push((slot, Content::read(*bytes)));
            }
        }
        let is_whole = chain.faults.is_empty();
        for (slot, bytes) in (0..).zip(stored) {
            if let Some(bytes) = bytes
                && !E::is_empty_slot(bytes)
            {
                chain.slots.push((slot, Content::read(*bytes)));
                if is_whole {
                    chain.faults.push(OrderFault::Missed { slot });
                }
            }
        }
        chain
    }

    /// Write every entry into its slot, and the empty form into the slots that are
    /// not in use any more. A slot that was empty stays as it is.
    ///
    /// Returns the stored form of the first and the last slot.
    pub(super) fn write<'a>(&self, stored: impl IntoIterator<Item = &'a mut [u8; N]>) -> [u8; 4] {
        let slot = |position: usize| self.slots.get(position).map(|(slot, _)| *slot);
        let mut stored: Vec<_> = stored.into_iter().map(Some).collect();
        for (position, (index, content)) in self.slots.iter().enumerate() {
            let before = position.checked_sub(1).and_then(slot);
            if let Some(bytes) = stored.get_mut(usize::from(*index)).and_then(Option::take) {
                *bytes = content.linked(before, slot(position + 1));
            }
        }
        for bytes in stored.into_iter().flatten() {
            if !E::is_empty_slot(bytes) {
                *bytes = E::EMPTY_SLOT;
            }
        }
        pair_bytes(slot(0), self.slots.last().map(|(slot, _)| *slot))
    }

    /// The entries, each with its slot.
    pub(super) fn iter(&self) -> Entries<'_, E, N> {
        Entries(self.slots.iter())
    }

    /// The entries, to change them.
    pub(super) fn iter_mut(&mut self) -> impl DoubleEndedIterator<Item = (u16, &mut E)> {
        self.slots
            .iter_mut()
            .filter_map(|(slot, content)| match content {
                Content::Entry(entry) => Some((*slot, entry)),
                Content::Unreadable(_) => None,
            })
    }

    /// The entries, each with its slot.
    pub(super) fn into_entries(self) -> impl DoubleEndedIterator<Item = (u16, E)> {
        self.slots
            .into_iter()
            .filter_map(|(slot, content)| match content {
                Content::Entry(entry) => Some((slot, entry)),
                Content::Unreadable(_) => None,
            })
    }

    /// The slots whose bytes are no entry, with the reason.
    pub(super) fn unreadable(&self) -> impl Iterator<Item = (u16, E::Error)> {
        self.slots
            .iter()
            .filter_map(|(slot, content)| match content {
                Content::Entry(_) => None,
                Content::Unreadable(stored) => {
                    E::from_slot(*stored).err().map(|error| (*slot, error))
                }
            })
    }

    /// What was wrong with the order that was read, until it is changed.
    pub(super) fn faults(&self) -> &[OrderFault] {
        &self.faults
    }

    /// Take the present order for the one to write.
    pub(super) fn mend_order(&mut self) {
        self.faults.clear();
    }

    /// Whether `slot` is in use.
    pub(super) fn uses(&self, slot: u16) -> bool {
        self.position(slot).is_some()
    }

    /// The first of `capacity` slots that is not in use.
    pub(super) fn first_free(&self, capacity: u16) -> Option<u16> {
        let mut free = vec![true; usize::from(capacity)];
        for (slot, _) in &self.slots {
            if let Some(free) = free.get_mut(usize::from(*slot)) {
                *free = false;
            }
        }
        (0..capacity)
            .zip(free)
            .find_map(|(slot, free)| free.then_some(slot))
    }

    /// Put an entry into `slot`, which is not in use, in front of the entry in the
    /// slot `before`, or at the end.
    pub(super) fn insert(&mut self, slot: u16, entry: E, before: Option<u16>) {
        let position = before.and_then(|before| self.position(before));
        let position = position.unwrap_or(self.slots.len());
        self.slots.insert(position, (slot, Content::Entry(entry)));
        self.mend_order();
    }

    /// Take the entry out of `slot`. Bytes that are no entry are gone too.
    pub(super) fn remove(&mut self, slot: u16) -> Option<E> {
        let position = self.position(slot)?;
        self.mend_order();
        match self.slots.remove(position).1 {
            Content::Entry(entry) => Some(entry),
            Content::Unreadable(_) => None,
        }
    }

    /// Move what is in `slot` in front of the entry in the slot `before`, or to the
    /// end. It keeps its slot.
    pub(super) fn relocate(&mut self, slot: u16, before: Option<u16>) {
        if before == Some(slot) {
            return;
        }
        if let Some(position) = self.position(slot) {
            let moved = self.slots.remove(position);
            let position = before.and_then(|before| self.position(before));
            self.slots
                .insert(position.unwrap_or(self.slots.len()), moved);
            self.mend_order();
        }
    }

    fn position(&self, slot: u16) -> Option<usize> {
        self.slots.iter().position(|(stored, _)| *stored == slot)
    }
}

/// The entries of a [`Chain`] in its order, each with its slot.
#[derive(Debug, Clone)]
pub(super) struct Entries<'a, E, const N: usize>(std::slice::Iter<'a, (u16, Content<E, N>)>);

impl<'a, E, const N: usize> Iterator for Entries<'a, E, N> {
    type Item = (u16, &'a E);
    fn next(&mut self) -> Option<Self::Item> {
        self.0.find_map(entry)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.0.len()))
    }
}

impl<E, const N: usize> DoubleEndedIterator for Entries<'_, E, N> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0.by_ref().rev().find_map(entry)
    }
}

impl<E, const N: usize> FusedIterator for Entries<'_, E, N> {}

const fn entry<E, const N: usize>((slot, content): &(u16, Content<E, N>)) -> Option<(u16, &E)> {
    match content {
        Content::Entry(entry) => Some((*slot, entry)),
        Content::Unreadable(_) => None,
    }
}

/// The number in the last two bytes of an entry: the slot after it.
fn slot_after<const N: usize>(stored: &[u8; N]) -> u16 {
    stored
        .last_chunk()
        .map_or(NO_SLOT, |number| u16::from_le_bytes(*number))
}

/// The stored form of two slots.
fn pair_bytes(first: Option<u16>, second: Option<u16>) -> [u8; 4] {
    let [first_low, first_high] = first.unwrap_or(NO_SLOT).to_le_bytes();
    let [second_low, second_high] = second.unwrap_or(NO_SLOT).to_le_bytes();
    [first_low, first_high, second_low, second_high]
}
