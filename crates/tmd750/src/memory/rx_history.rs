//! The D-STAR calls that the radio received (Menu 600), up to 100.
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::rx_history::RxHistory;
//!
//! fn show(memory: &Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     for call in RxHistory::read(memory)?.iter() {
//!         println!("{} to {}: {}", call.my_callsign(), call.ur_callsign(), call.message());
//!         if let Some(position) = call.position() {
//!             let (latitude, longitude) = (position.latitude, position.longitude);
//!             println!("at {:.4}, {:.4}", latitude.degrees(), longitude.degrees());
//!         }
//!     }
//!     Ok(())
//! }
//! ```
//!
//! [`TmD750::read_memory`] reads [`RxHistory::regions`] from a radio. A
//! standard backup does not hold them. The file that the radio saves with Menu
//! 800 does.
//!
//! # Stored format of a call
//!
//! A hundred slots of 128 bytes from `0x20000` on. Numbers are little-endian,
//! and spaces fill the texts.
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 1 | `0x7F`; anything else is an empty slot |
//! | 1 | 3 | 0 |
//! | 4 | 4 | receive frequency in hertz; `0xFF` for a call through the DV Gateway |
//! | 8 | 8 | MY: the callsign of the sender |
//! | 16 | 4 | its suffix |
//! | 20 | 8 | UR: whom the call was for |
//! | 28 | 8 | RPT1 |
//! | 36 | 8 | RPT2 |
//! | 44 | 6 | the clock of the radio: year since 2000, month, day, hour, minute, second; `0xFF` if it was not set |
//! | 50 | 20 | message |
//! | 70 | 7 | flags whose meaning is unknown |
//! | 77 | 42 | comment that came with a position; a carriage return ends a shorter one, and 0 fills it |
//! | 119 | 9 | 0 |
//!
//! The radio keeps the last of several calls in a row from one station. It puts
//! any other call into the first empty slot, or in place of the oldest one when
//! none is empty. When somebody deletes a call at the radio, the slots after it
//! move up, and the last one gets `0xFF` in every byte.
//!
//! # Stored format of a position
//!
//! A hundred records of 64 bytes from `0x23400` on, one for each slot:
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 4 | altitude in meters, signed; 1,000,001 for none |
//! | 4 | 4 | latitude: degrees, minutes, ten-thousandths of a minute (two bytes); `0xFF` for none |
//! | 8 | 4 | longitude in the same form |
//! | 12 | 2 | course in degrees; `0xFFFF` for none |
//! | 14 | 2 | speed in knots; `0xFFFF` for none |
//! | 16 | 1 | bit 4: west; bit 5: south |
//! | 17 | 6 | Maidenhead locator |
//! | 23 | 3 | the date when it was sent: year since 2000, month, day; 0 for none |
//! | 26 | 3 | the time in UTC: hour, minute, second; 0 for none |
//! | 29 | 21 | the first 20 bytes of the comment, and a 0 |
//! | 50 | 2 | APRS symbol: table, code; 0 for none |
//! | 52 | 1 | 3 or 7 for a position in the D-PRS form, `0xFF` for any other |
//! | 53 | 1 | 0 |
//! | 54 | 2 | flags whose meaning is unknown |
//! | 56 | 8 | `0xFF` |
//!
//! The record of an empty slot can have another form, and is not read.
//!
//! [`TmD750::read_memory`]: crate::TmD750::read_memory

use std::fmt;

use super::history::{self, Calls, StoredCall};
use super::position::PositionSymbol;
use super::{Configuration, NotRead};
use crate::protocol::mcp::regions::RX_HISTORY;
use crate::types::{Frequency, Latitude, Longitude, RealTimeClock, Region, StoredCallsign};

#[cfg(test)]
#[path = "rx_history_tests.rs"]
mod tests;

/// The calls that the radio keeps.
pub const RX_HISTORY_CAPACITY: usize = 100;
/// The bytes of a stored call.
pub const RX_HISTORY_RECORD_SIZE: usize = 128;
/// The bytes of a stored position.
pub const RX_POSITION_RECORD_SIZE: usize = 64;

/// The altitude of a position that has none.
const NO_ALTITUDE: i32 = 1_000_001;
/// The course or speed of a position that has none.
const NO_NUMBER: u16 = 0xFFFF;
/// The bits of byte 16 of a stored position.
const WEST: u8 = 0x10;
const SOUTH: u8 = 0x20;

/// A D-STAR call that the radio received.
///
/// Reading a list never fails because of a call: a field with bytes that make
/// no sense is `None` or empty, and [`Self::to_bytes`] has the bytes.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ReceivedCall {
    record: [u8; RX_HISTORY_RECORD_SIZE],
    position: [u8; RX_POSITION_RECORD_SIZE],
}

impl ReceivedCall {
    /// The callsign of the sender.
    #[must_use]
    pub fn my_callsign(&self) -> StoredCallsign {
        history::callsign(&self.record, 8)
    }

    /// What the sender put after the callsign, up to four characters, such as the
    /// name of the radio.
    #[must_use]
    pub fn my_suffix(&self) -> String {
        history::text(&history::field::<4>(&self.record, 16))
    }

    /// Whom the call was for: `CQCQCQ`, a callsign, or a command to a repeater.
    #[must_use]
    pub fn ur_callsign(&self) -> StoredCallsign {
        history::callsign(&self.record, 20)
    }

    /// The first repeater, or `DIRECT`.
    #[must_use]
    pub fn rpt1_callsign(&self) -> StoredCallsign {
        history::callsign(&self.record, 28)
    }

    /// The second repeater, or `DIRECT`.
    #[must_use]
    pub fn rpt2_callsign(&self) -> StoredCallsign {
        history::callsign(&self.record, 36)
    }

    /// The message, up to 20 characters, without the spaces that fill it.
    ///
    /// Each byte of [`Self::message_bytes`] is the character with its number, as
    /// in the texts that the radio stores itself. A control character is U+FFFD.
    #[must_use]
    pub fn message(&self) -> String {
        history::text(&self.message_bytes())
    }

    /// The message as it came in. Another radio can send any bytes.
    #[must_use]
    pub fn message_bytes(&self) -> [u8; 20] {
        history::field(&self.record, 50)
    }

    /// The comment that came with a position, up to 42 characters.
    ///
    /// The radio leaves out its first character, unless an altitude
    /// (`/A=001789`) is in front of it: `Test` is stored as `est`. Firmware 1.02
    /// and 1.03 did this in an emulator.
    #[must_use]
    pub fn comment(&self) -> String {
        history::text(&history::field::<42>(&self.record, 77))
    }

    /// When the call came in, by the clock of the radio, or `None` if the clock
    /// was not set.
    #[must_use]
    pub fn received(&self) -> Option<RealTimeClock> {
        history::clock(self.time())
    }

    /// The frequency on which the call came in, or `None` for a call through the
    /// DV Gateway.
    #[must_use]
    pub fn frequency(&self) -> Option<Frequency> {
        history::frequency(&self.record, 4)
    }

    /// The position that came with the call, if one did.
    #[must_use]
    #[doc(alias = "GPS Data Display")]
    pub fn position(&self) -> Option<RxPosition> {
        RxPosition::from_record(&self.position)
    }

    /// The bytes of the call and of its position, as the radio stores them.
    #[must_use]
    pub const fn to_bytes(&self) -> ([u8; RX_HISTORY_RECORD_SIZE], [u8; RX_POSITION_RECORD_SIZE]) {
        (self.record, self.position)
    }
}

impl StoredCall for ReceivedCall {
    fn time(&self) -> [u8; 6] {
        history::field(&self.record, 44)
    }
}

impl fmt::Debug for ReceivedCall {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReceivedCall")
            .field("my_callsign", &self.my_callsign().text())
            .field("my_suffix", &self.my_suffix())
            .field("ur_callsign", &self.ur_callsign().text())
            .field("rpt1_callsign", &self.rpt1_callsign().text())
            .field("rpt2_callsign", &self.rpt2_callsign().text())
            .field("message", &self.message())
            .field("comment", &self.comment())
            .field("received", &self.received())
            .field("frequency", &self.frequency())
            .field("position", &self.position())
            .finish_non_exhaustive()
    }
}

/// The position that came with a call.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct RxPosition {
    /// The latitude.
    pub latitude: Latitude,
    /// The longitude.
    pub longitude: Longitude,
    /// The altitude in meters.
    pub altitude_meters: Option<i32>,
    /// The course in degrees, as the station sent it.
    pub course_degrees: Option<u16>,
    /// The speed in knots.
    pub speed_knots: Option<u16>,
    /// When the station sent the position. It is `None` as well for midnight
    /// without a date, which the radio stores like no time.
    pub sent: Option<RxPositionTime>,
    /// The APRS symbol. A position in NMEA form has none.
    pub symbol: Option<PositionSymbol>,
    /// The Maidenhead locator, six characters, which the radio works out.
    pub locator: String,
}

impl RxPosition {
    /// The position in a record, or `None` if its latitude or longitude is no
    /// place.
    fn from_record(record: &[u8; RX_POSITION_RECORD_SIZE]) -> Option<Self> {
        let number = |start| Some(u16::from_le_bytes(history::field(record, start)));
        let altitude = i32::from_le_bytes(history::field(record, 0));
        let [hemispheres] = history::field(record, 16);
        let [table, code] = history::field(record, 50);
        Some(Self {
            latitude: Latitude::try_from_stored(
                hemispheres & SOUTH != 0,
                history::field(record, 4),
            )
            .ok()?,
            longitude: Longitude::try_from_stored(
                hemispheres & WEST != 0,
                history::field(record, 8),
            )
            .ok()?,
            altitude_meters: Some(altitude).filter(|&altitude| altitude != NO_ALTITUDE),
            course_degrees: number(12).filter(|&course| course != NO_NUMBER),
            speed_knots: number(14).filter(|&speed| speed != NO_NUMBER),
            sent: RxPositionTime::from_stored(history::field(record, 23)),
            symbol: PositionSymbol::new(table, code).ok(),
            locator: history::text(&history::field::<6>(record, 17)),
        })
    }
}

/// When a station sent its position: a time of day in UTC, and the date if the
/// station sent one.
///
/// A position in NMEA form can have a date, one in D-PRS form has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RxPositionTime {
    /// Years since 2000, month, day.
    date: Option<[u8; 3]>,
    hour: u8,
    minute: u8,
    second: u8,
}

impl RxPositionTime {
    /// The time in the six bytes of a record, if there is one.
    fn from_stored(stored: [u8; 6]) -> Option<Self> {
        let [year, month, day, hour, minute, second] = stored;
        let is_date = year <= 99 && (1..=12).contains(&month) && (1..=31).contains(&day);
        let is_time = hour <= 23 && minute <= 59 && second <= 59;
        let has_one = is_date || [hour, minute, second] != [0; 3];
        (is_time && has_one).then_some(Self {
            date: is_date.then_some([year, month, day]),
            hour,
            minute,
            second,
        })
    }

    /// The year, the month and the day, if the station sent them.
    #[must_use]
    pub fn date(self) -> Option<(u16, u8, u8)> {
        let [year, month, day] = self.date?;
        Some((2000 + u16::from(year), month, day))
    }

    /// The hour, 0 to 23.
    #[must_use]
    pub const fn hour(self) -> u8 {
        self.hour
    }

    /// The minute, 0 to 59.
    #[must_use]
    pub const fn minute(self) -> u8 {
        self.minute
    }

    /// The second, 0 to 59.
    #[must_use]
    pub const fn second(self) -> u8 {
        self.second
    }
}

impl fmt::Display for RxPositionTime {
    /// For example `2026-06-01 12:00:00 UTC`, or `12:00:00 UTC` without a date.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some((year, month, day)) = self.date() {
            write!(formatter, "{year}-{month:02}-{day:02} ")?;
        }
        let Self {
            hour,
            minute,
            second,
            ..
        } = self;
        write!(formatter, "{hour:02}:{minute:02}:{second:02} UTC")
    }
}

/// The D-STAR calls that the radio received. The default is an empty list.
///
/// The calls are in the order in which the radio lists them: the newest first,
/// but those before all others that came in while the clock was not set.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[doc(alias = "RX History")]
pub struct RxHistory {
    calls: Calls<ReceivedCall>,
}

impl RxHistory {
    /// Where the calls and their positions are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        RX_HISTORY.to_vec()
    }

    /// Read the calls and their positions.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when `memory` does not hold them.
    pub fn read(memory: &Configuration) -> Result<Self, NotRead> {
        let [calls, positions] = RX_HISTORY;
        let (calls, _none) = memory.bytes(calls)?.as_chunks();
        let (positions, _none) = memory.bytes(positions)?.as_chunks();
        let slots = calls.iter().zip(positions).map(|(record, position)| {
            history::holds_a_call(record).then_some(ReceivedCall {
                record: *record,
                position: *position,
            })
        });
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
    /// A call that came in while the clock was not set has no
    /// [time](ReceivedCall::received). Nothing tells when it was, so this is never
    /// such a call, although the radio lists it first. Returns `None` if no call
    /// has a time.
    #[must_use]
    #[doc(alias = "last")]
    #[doc(alias = "latest")]
    pub fn newest(&self) -> Option<&ReceivedCall> {
        self.calls.newest()
    }

    /// The calls in the order in which the radio lists them. [`Self::newest`] is
    /// the last call, which need not be the first one here.
    pub fn iter(
        &self,
    ) -> impl DoubleEndedIterator<Item = &ReceivedCall> + ExactSizeIterator + Clone {
        self.calls.iter()
    }

    /// The call with this number, counted from 0 in the order of [`Self::iter`].
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&ReceivedCall> {
        self.calls.get(index)
    }

    /// Take out the call with this number, counted from 0 in the order of
    /// [`Self::iter`]. Returns `None` past the last call.
    pub fn remove(&mut self, index: usize) -> Option<ReceivedCall> {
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
    /// Returns [`NotRead`] when `memory` does not hold the calls or their
    /// positions. It then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), NotRead> {
        if Self::read(memory)? == *self {
            return Ok(());
        }
        let [records, positions] = RX_HISTORY;
        let held = history::held::<RX_HISTORY_RECORD_SIZE>(memory.bytes(records)?);
        let calls = self.calls.in_slots();
        let stored = calls.iter().map(|call| call.record);
        history::put(memory.bytes_mut(records)?, stored, &held);
        let stored = calls.iter().map(|call| call.position);
        history::put(memory.bytes_mut(positions)?, stored, &held);
        Ok(())
    }
}
