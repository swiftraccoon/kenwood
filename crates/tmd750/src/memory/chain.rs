//! The order that the repeater, hotspot and D-STAR callsign lists keep: each
//! entry stores the slots of the entries before and after it, and two more
//! numbers name the slots of the first and the last entry.

/// The stored number that names no slot.
const NO_LINK: u16 = 0xFFFF;

/// An entry with its links: the slots of the entries before and after it.
///
/// They are there only while an entry is read or stored. A list keeps its
/// entries in their order, without links.
pub(crate) trait Linked {
    /// The links.
    fn links(&self) -> [Option<u16>; 2];
    /// Change the links.
    fn set_links(&mut self, links: [Option<u16>; 2]);
}

/// Why the links do not lead through every entry of a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChainFault {
    /// They lead to an empty slot, to no slot of the list, to an entry a second
    /// time, or to one whose link back names another slot.
    Broken {
        /// The slot that they lead to.
        index: u16,
    },
    /// They end at another entry than the stored last one.
    EndsMismatch {
        /// The slot where they end.
        chain: Option<u16>,
        /// The stored slot.
        stored: Option<u16>,
    },
    /// They miss an entry.
    Unchained {
        /// Its slot.
        index: u16,
    },
}

/// Take the entries out of their slots in the order of their links, from the
/// stored first one to the stored last one, and take the links off them.
pub(crate) fn follow<R: Linked>(
    mut slots: Vec<Option<R>>,
    [first, last]: [Option<u16>; 2],
) -> Result<Vec<(u16, R)>, ChainFault> {
    let mut entries = Vec::new();
    let mut previous = None;
    let mut cursor = first;
    while let Some(index) = cursor {
        let mut entry = slots
            .get_mut(usize::from(index))
            .and_then(Option::take)
            .ok_or(ChainFault::Broken { index })?;
        let [back, next] = entry.links();
        if back != previous {
            return Err(ChainFault::Broken { index });
        }
        previous = Some(index);
        cursor = next;
        entry.set_links([None, None]);
        entries.push((index, entry));
    }
    if previous != last {
        return Err(ChainFault::EndsMismatch {
            chain: previous,
            stored: last,
        });
    }
    if let Some(index) = slots.iter().position(Option::is_some) {
        return Err(ChainFault::Unchained {
            index: u16::try_from(index).unwrap_or(u16::MAX),
        });
    }
    Ok(entries)
}

/// The links of each entry of a list whose entries lie in the slots `order`.
pub(crate) fn links(order: &[u16]) -> impl Iterator<Item = [Option<u16>; 2]> {
    let slot = |position: usize| order.get(position).copied();
    (0..order.len()).map(move |position| {
        let before = position.checked_sub(1).and_then(slot);
        [before, slot(position + 1)]
    })
}

/// The slots of the first and the last of the entries in the slots `order`.
pub(crate) fn ends(order: &[u16]) -> [Option<u16>; 2] {
    [order.first(), order.last()].map(Option::<&u16>::copied)
}

/// Two slots from their stored form: the links of an entry or the ends of a
/// list.
pub(crate) fn pair_from(stored: [u8; 4]) -> [Option<u16>; 2] {
    let [first_low, first_high, second_low, second_high] = stored;
    [[first_low, first_high], [second_low, second_high]]
        .map(|slot| Some(u16::from_le_bytes(slot)).filter(|&slot| slot != NO_LINK))
}

/// The stored form of two slots.
pub(crate) fn pair_bytes(slots: [Option<u16>; 2]) -> [u8; 4] {
    let [first, second] = slots.map(|slot| slot.unwrap_or(NO_LINK).to_le_bytes());
    let [first_low, first_high] = first;
    let [second_low, second_high] = second;
    [first_low, first_high, second_low, second_high]
}
