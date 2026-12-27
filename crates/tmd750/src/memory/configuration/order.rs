//! The order in which the pages of a change are written.
//!
//! The flags of a channel say whether it is stored. With these and without its
//! record, the radio lists a channel that has no frequency. So that a write
//! which is interrupted leaves no such channel, the record and the name go out
//! before the flags of a channel that is stored, and after those of an empty
//! one.

use std::ops::Range;

use super::Configuration;
use crate::memory::channels::{flag_region, name_region, record_region};
use crate::radio::programming::PageReplacement;
use crate::types::{Address, BandCode, FLAG_RECORD_SIZE, Region};

#[cfg(test)]
mod tests;

/// The slots of the channels that can be empty. Those of the CALL channels,
/// which always hold one, come after them.
const CHANNELS: Range<u16> = 0..1132;

/// The flags of all channels, also those of the CALL channels.
const FLAGS: Region = Region::const_new(flag_region(0).start(), flag_region(1137).end());

/// When a page is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Turn {
    /// The records and names of stored channels, and all that belongs to no
    /// channel.
    Data,
    /// The flags of the channels.
    Flags,
    /// The records and names of channels that are empty afterwards.
    Emptied,
}

/// Put `pages` into the order in which they are written, by their addresses
/// within each turn. `after` is what the radio holds then.
pub(super) fn sort(pages: &mut [PageReplacement], after: &Configuration) {
    pages.sort_by_cached_key(|page| (turn(page, after), page.page().address()));
}

/// A page with the data of a stored and of an empty channel goes with the
/// stored ones.
fn turn(change: &PageReplacement, after: &Configuration) -> Turn {
    let page = change.page().region();
    if FLAGS.overlaps(page) {
        return Turn::Flags;
    }
    let emptied: Vec<Region> = CHANNELS
        .flat_map(|slot| [(slot, record_region(slot)), (slot, name_region(slot))])
        .filter(|(slot, place)| page.contains_region(*place) && is_empty(after, *slot))
        .map(|(_, place)| place)
        .collect();
    let mut changed = (page.start()..)
        .zip(change.expected().iter().zip(change.replacement()))
        .filter(|(_, (old, new))| old != new)
        .filter_map(|(address, _)| Address::new(address).ok())
        .peekable();
    let is_emptied = |address| emptied.iter().any(|place| place.contains(address));
    if changed.peek().is_some() && changed.all(is_emptied) {
        Turn::Emptied
    } else {
        Turn::Data
    }
}

/// Whether the channel in `slot` is empty in `memory`. One whose flags were not
/// read is not.
fn is_empty(memory: &Configuration, slot: u16) -> bool {
    let flags: Result<[u8; FLAG_RECORD_SIZE], _> = memory.array(flag_region(slot));
    flags.is_ok_and(|[code, ..]| code == BandCode::EMPTY)
}
