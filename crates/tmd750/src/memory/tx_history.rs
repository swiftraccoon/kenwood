//! What the radio sent in D-STAR: the last 20 calls ([`TxHistory`]) and the
//! last five reflectors that it was linked to ([`LinkHistory`]).
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::tx_history::TxHistory;
//!
//! fn show(memory: &Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     for call in TxHistory::read(memory)?.iter() {
//!         println!("{} through {}", call.ur_callsign(), call.rpt1_callsign());
//!     }
//!     Ok(())
//! }
//! ```
//!
//! [`TmD750::read_memory`] reads [`TxHistory::regions`] or
//! [`LinkHistory::regions`] from a radio. A standard backup does not hold them.
//! The file that the radio saves with Menu 800 does.
//!
//! # Stored format of a call
//!
//! Twenty slots of 64 bytes from `0x1FB00` on. Numbers are little-endian, and
//! spaces or zeros fill the texts.
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 1 | `0x7F`; anything else is an empty slot |
//! | 1 | 3 | 0 |
//! | 4 | 4 | transmit frequency in hertz; `0xFF` for a call through the DV Gateway |
//! | 8 | 8 | MY: the own callsign |
//! | 16 | 8 | UR: whom the call was for |
//! | 24 | 8 | RPT1 |
//! | 32 | 8 | RPT2 |
//! | 40 | 6 | the clock of the radio: year since 2000, month, day, hour, minute, second; `0xFF` if it was not set |
//! | 46 | 4 | receive frequency; `0xFF` for a call through the DV Gateway |
//! | 50 | 4 | offset in hertz |
//! | 54 | 1 | frequency steps |
//! | 55 | 1 | bits 4 to 7: mode, 1 for DV and 4 for DR; bit 3: reverse; bit 2: split; bits 0 and 1: shift |
//! | 56 | 1 | in DR mode, `0xF5` for a repeater and `0xF0` for a hotspot of the lists |
//! | 57 | 7 | 0 |
//!
//! The radio keeps the last of several calls in a row to one station in one
//! mode. It puts any other call into the first empty slot, or in place of the
//! oldest one when none is empty. When somebody deletes a call at the radio,
//! the slots after it move up, and the last one gets `0xFF` in every byte.
//!
//! # Stored format of the reflectors
//!
//! Five commands of eight bytes from `0x23200` on, the newest first. An empty
//! place has zeros, or `0xFF` where the radio never wrote.
//!
//! [`TmD750::read_memory`]: crate::TmD750::read_memory

use std::fmt;

use super::history::{self, Calls, StoredCall};
use super::repeater_list::RepeaterListKind;
use super::{Configuration, NotRead};
use crate::protocol::mcp::regions::{LINK_HISTORY, TX_HISTORY};
use crate::types::{Frequency, OperatingMode, RealTimeClock, Region, StoredCallsign};

#[cfg(test)]
#[path = "tx_history_tests.rs"]
mod tests;

/// The sent calls that the radio keeps.
pub const TX_HISTORY_CAPACITY: usize = 20;
/// The bytes of a stored call.
pub const TX_HISTORY_RECORD_SIZE: usize = 64;
/// The reflectors that the radio keeps.
pub const LINK_HISTORY_CAPACITY: usize = 5;

/// The commands of [`LinkHistory`], at the start of its page.
const COMMANDS: Region = Region::const_new(LINK_HISTORY.start(), LINK_HISTORY.start() + 40);

/// A D-STAR call that the radio sent.
///
/// Reading a list never fails because of a call: a field with bytes that make
/// no sense is `None`, and [`Self::to_bytes`] has the bytes.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct SentCall {
    record: [u8; TX_HISTORY_RECORD_SIZE],
}

impl SentCall {
    /// The own callsign that the radio sent.
    #[must_use]
    pub fn my_callsign(&self) -> StoredCallsign {
        history::callsign(&self.record, 8)
    }

    /// Whom the call was for: `CQCQCQ`, a callsign, or a command to a repeater.
    #[must_use]
    pub fn ur_callsign(&self) -> StoredCallsign {
        history::callsign(&self.record, 16)
    }

    /// The first repeater, or `DIRECT`.
    #[must_use]
    pub fn rpt1_callsign(&self) -> StoredCallsign {
        history::callsign(&self.record, 24)
    }

    /// The second repeater, or `DIRECT`.
    #[must_use]
    pub fn rpt2_callsign(&self) -> StoredCallsign {
        history::callsign(&self.record, 32)
    }

    /// When the call went out, by the clock of the radio, or `None` if the clock
    /// was not set.
    #[must_use]
    pub fn sent(&self) -> Option<RealTimeClock> {
        history::clock(self.time())
    }

    /// The frequency on which the radio sent, or `None` for a call through the DV
    /// Gateway.
    #[must_use]
    pub fn transmit_frequency(&self) -> Option<Frequency> {
        history::frequency(&self.record, 4)
    }

    /// The frequency on which the radio received then, or `None` for a call
    /// through the DV Gateway.
    #[must_use]
    pub fn receive_frequency(&self) -> Option<Frequency> {
        history::frequency(&self.record, 46)
    }

    /// The mode of the band: [`OperatingMode::Dv`] or [`OperatingMode::Dr`].
    #[must_use]
    pub fn mode(&self) -> OperatingMode {
        let [mode] = history::field(&self.record, 55);
        OperatingMode::from(mode >> 4)
    }

    /// The list that the first repeater came from, for a call in DR mode.
    #[must_use]
    pub fn repeater_list(&self) -> Option<RepeaterListKind> {
        match history::field(&self.record, 56) {
            [0xF5] => Some(RepeaterListKind::Repeater),
            [0xF0] => Some(RepeaterListKind::Hotspot),
            _ => None,
        }
    }

    /// The bytes of the call, as the radio stores them.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; TX_HISTORY_RECORD_SIZE] {
        self.record
    }
}

impl StoredCall for SentCall {
    fn time(&self) -> [u8; 6] {
        history::field(&self.record, 40)
    }
}

impl fmt::Debug for SentCall {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SentCall")
            .field("my_callsign", &self.my_callsign().text())
            .field("ur_callsign", &self.ur_callsign().text())
            .field("rpt1_callsign", &self.rpt1_callsign().text())
            .field("rpt2_callsign", &self.rpt2_callsign().text())
            .field("sent", &self.sent())
            .field("transmit_frequency", &self.transmit_frequency())
            .field("receive_frequency", &self.receive_frequency())
            .field("mode", &self.mode())
            .field("repeater_list", &self.repeater_list())
            .finish_non_exhaustive()
    }
}

/// The D-STAR calls that the radio sent. The default is an empty list.
///
/// The calls are in the order in which the radio lists them: the newest first,
/// but those before all others that went out while the clock was not set. The
/// radio lists only those that fit its present mode.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[doc(alias = "TX History")]
pub struct TxHistory {
    calls: Calls<SentCall>,
}

impl TxHistory {
    /// Where the calls are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        vec![TX_HISTORY]
    }

    /// Read the calls.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when `memory` does not hold them.
    pub fn read(memory: &Configuration) -> Result<Self, NotRead> {
        let (slots, _none) = memory.bytes(TX_HISTORY)?.as_chunks();
        let slots = slots
            .iter()
            .map(|record| history::holds_a_call(record).then_some(SentCall { record: *record }));
        Ok(Self {
            calls: Calls::from_slots(slots),
        })
    }

    /// How many calls there are.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.calls.len()
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.calls.is_empty()
    }

    /// The last call, by the clock of the radio.
    ///
    /// A call that went out while the clock was not set has no
    /// [time](SentCall::sent). Nothing tells when it was, so this is never such a
    /// call, although the radio lists it first. Returns `None` if no call has a
    /// time.
    #[must_use]
    #[doc(alias = "last")]
    #[doc(alias = "latest")]
    pub fn newest(&self) -> Option<&SentCall> {
        self.calls.newest()
    }

    /// The calls in the order in which the radio lists them. [`Self::newest`] is
    /// the last call, which need not be the first one here.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &SentCall> + ExactSizeIterator + Clone {
        self.calls.iter()
    }

    /// The call with this number, counted from 0 in the order of [`Self::iter`].
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&SentCall> {
        self.calls.get(index)
    }

    /// Take out the call with this number, counted from 0 in the order of
    /// [`Self::iter`]. Returns `None` past the last call.
    pub fn remove(&mut self, index: usize) -> Option<SentCall> {
        self.calls.remove(index)
    }

    /// Take out all calls.
    pub fn clear(&mut self) {
        self.calls.clear();
    }

    /// Store the calls in place of those that `memory` holds.
    ///
    /// The calls after one that was taken out move up in their slots, as at the
    /// radio. A list that was not changed alters no byte.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when `memory` does not hold the calls.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), NotRead> {
        if Self::read(memory)? == *self {
            return Ok(());
        }
        let table = memory.bytes_mut(TX_HISTORY)?;
        let held = history::held::<TX_HISTORY_RECORD_SIZE>(table);
        let calls = self.calls.in_slots();
        history::put(table, calls.iter().map(|call| call.record), &held);
        Ok(())
    }
}

/// The last reflectors that the radio was linked to in DR mode, the newest
/// first. The radio offers them when somebody chooses `Link to Reflector`.
///
/// Each is the command that the radio sent as UR: `REF001CL` for module `C` of
/// the reflector `REF001`. The default is an empty list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LinkHistory {
    commands: Vec<StoredCallsign>,
}

impl LinkHistory {
    /// Where the commands are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        vec![LINK_HISTORY]
    }

    /// Read the commands, up to the first empty place, as the radio does.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when `memory` does not hold them.
    pub fn read(memory: &Configuration) -> Result<Self, NotRead> {
        let (places, _none) = memory.bytes(COMMANDS)?.as_chunks::<8>();
        let commands = places
            .iter()
            .take_while(|place| !matches!(place, [0 | 0xFF, ..]))
            .map(|place| StoredCallsign::from_bytes(*place));
        Ok(Self {
            commands: commands.collect(),
        })
    }

    /// How many commands there are.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.commands.len()
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// The commands, the newest first.
    pub fn iter(
        &self,
    ) -> impl DoubleEndedIterator<Item = StoredCallsign> + ExactSizeIterator + Clone {
        self.commands.iter().copied()
    }

    /// Take out the command with this number, counted from 0. Returns `None` past
    /// the last one.
    pub fn remove(&mut self, index: usize) -> Option<StoredCallsign> {
        (index < self.commands.len()).then(|| self.commands.remove(index))
    }

    /// Take out all commands.
    pub fn clear(&mut self) {
        self.commands.clear();
    }

    /// Store the commands in place of those that `memory` holds. A list that was
    /// not changed alters no byte.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when `memory` does not hold them.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), NotRead> {
        if Self::read(memory)? == *self {
            return Ok(());
        }
        let mut commands = self.commands.iter();
        let (places, _none) = memory.bytes_mut(COMMANDS)?.as_chunks_mut();
        for place in places {
            *place = commands
                .next()
                .map_or([0; 8], |command| *command.as_bytes());
        }
        Ok(())
    }
}
