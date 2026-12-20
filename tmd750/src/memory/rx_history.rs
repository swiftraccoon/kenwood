//! The D-STAR calls that the radio received (Menu 600), up to 100.
//!
//! A standard backup does not hold them. The file that the radio saves with
//! Menu 800 does.
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::rx_history::RxHistory;
//!
//! fn show(memory: &Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     for (_slot, call) in RxHistory::read(memory)? {
//!         println!("{} {}", call.received(), call.my_callsign());
//!     }
//!     Ok(())
//! }
//! ```
//!
//! # Stored format of a call
//!
//! A hundred slots of 128 bytes from `0x20000` on. The texts are printable
//! ASCII, filled with spaces.
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 8 | unknown |
//! | 8 | 8 | MY: the callsign of the sender |
//! | 16 | 4 | its suffix |
//! | 20 | 8 | UR: whom the call was for |
//! | 28 | 8 | RPT1 |
//! | 36 | 8 | RPT2 |
//! | 44 | 6 | the clock of the radio: year since 2000, month, day, hour, minute, second |
//! | 50 | 20 | message |
//! | 70 | 58 | unknown |
//!
//! An empty slot has NUL in its texts and `0xFF` in all else. With firmware
//! 1.02 the oldest call was in slot 0, every call began with
//! `7F 00 00 00 FF FF FF FF`, and one had more text of the sender in bytes 77
//! to 101.
//!
//! # Stored format of a position
//!
//! A hundred records of 64 bytes from `0x23400` on, one for each slot:
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 4 | `F7 FF FF FF` |
//! | 4 | 4 | latitude: degrees, minutes, ten-thousandths of a minute (two bytes, little-endian) |
//! | 8 | 4 | longitude in the same form |
//! | 12 | 5 | unknown |
//! | 17 | 6 | Maidenhead locator |
//! | 23 | 6 | unknown |
//! | 29 | 20 | text in printable ASCII, filled with spaces |
//! | 49 | 1 | 0 |
//! | 50 | 2 | APRS symbol: table, code |
//! | 52 | 4 | unknown |
//! | 56 | 8 | `0xFF` |
//!
//! A call without a position has `41 42 0F 00`, twelve times `0xFF`, 36 times
//! NUL, `FF 00 00 00` and eight times `0xFF` instead.
//!
//! Which byte says north or south, east or west is not known. So
//! [`RxPosition`] gives latitude and longitude without a sign, and accepts the
//! locator that they have in any of the four quarters of the earth. For an
//! empty slot the table can hold records of another form, which are not read.

use std::fmt;
use std::ops::Range;

use checked_newtype::checked_integer_traits;

use super::position::PositionSymbol;
use super::{Configuration, NotRead};
use crate::error::ValidationError;
use crate::types::{
    ClockComponents, Coordinate, Latitude, LatitudeHemisphere, Longitude, LongitudeHemisphere,
    RealTimeClock, Region,
};

#[cfg(test)]
#[path = "rx_history_tests.rs"]
mod tests;

/// The calls that the radio keeps.
pub const RX_HISTORY_CAPACITY: u8 = 100;
/// The bytes of a stored call.
pub const RX_HISTORY_RECORD_SIZE: usize = 128;
/// The bytes of a stored position.
pub const RX_POSITION_RECORD_SIZE: usize = 64;

/// The calls.
const CALLS: Region = Region::const_new(0x2_0000, 0x2_3200);
/// The position of each call.
const POSITIONS: Region = Region::const_new(0x2_3400, 0x2_4D00);

/// The clock in a stored call.
const TIME: Range<usize> = 44..50;

/// What a stored position begins with.
const POSITION_MARKER: [u8; 4] = [0xF7, 0xFF, 0xFF, 0xFF];
const LATITUDE: Range<usize> = 4..8;
const LONGITUDE: Range<usize> = 8..12;
const LOCATOR: Range<usize> = 17..23;
const POSITION_TEXT: Range<usize> = 29..49;
/// The NUL after the text of a position.
const TEXT_END: usize = 49;
const SYMBOL: Range<usize> = 50..52;
/// The `0xFF` that ends a stored position.
const POSITION_TAIL: Range<usize> = 56..64;
/// Ten-thousandths of a minute in a degree.
const UNITS_PER_DEGREE: u32 = 600_000;

/// What is stored for a call without a position.
const NO_POSITION: [u8; RX_POSITION_RECORD_SIZE] = [
    0x41, 0x42, 0x0F, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0xFF, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
];

/// What an empty slot holds.
const EMPTY_SLOT: [u8; RX_HISTORY_RECORD_SIZE] = [
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, //
    0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, //
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
];

/// The place of a call in the history: 0 to 99.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RxHistorySlot(u8);

checked_integer_traits!(RxHistorySlot, u8, index, RxHistoryError);

impl RxHistorySlot {
    /// The slot with this number.
    ///
    /// # Errors
    ///
    /// Returns [`RxHistoryError::SlotOutOfRange`] from
    /// [`RX_HISTORY_CAPACITY`] on.
    pub const fn new(index: u8) -> Result<Self, RxHistoryError> {
        if index < RX_HISTORY_CAPACITY {
            Ok(Self(index))
        } else {
            Err(RxHistoryError::SlotOutOfRange { index })
        }
    }

    /// The slot number.
    #[must_use]
    pub const fn index(self) -> u8 {
        self.0
    }
}

impl fmt::Display for RxHistorySlot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "RX history slot {}", self.0)
    }
}

/// A text of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RxHistoryField {
    /// The callsign of the sender.
    MyCallsign,
    /// The suffix of that callsign.
    MySuffix,
    /// Whom the call was for.
    UrCallsign,
    /// The first repeater.
    Rpt1Callsign,
    /// The second repeater.
    Rpt2Callsign,
    /// The message.
    Message,
}

impl RxHistoryField {
    /// Every text, in the order in which a call stores them.
    pub const ALL: [Self; 6] = [
        Self::MyCallsign,
        Self::MySuffix,
        Self::UrCallsign,
        Self::Rpt1Callsign,
        Self::Rpt2Callsign,
        Self::Message,
    ];

    /// Where the text is in a stored call.
    #[must_use]
    pub const fn range(self) -> Range<usize> {
        match self {
            Self::MyCallsign => 8..16,
            Self::MySuffix => 16..20,
            Self::UrCallsign => 20..28,
            Self::Rpt1Callsign => 28..36,
            Self::Rpt2Callsign => 36..44,
            Self::Message => 50..70,
        }
    }
}

impl fmt::Display for RxHistoryField {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MyCallsign => "MY callsign",
            Self::MySuffix => "MY suffix",
            Self::UrCallsign => "UR callsign",
            Self::Rpt1Callsign => "RPT1 callsign",
            Self::Rpt2Callsign => "RPT2 callsign",
            Self::Message => "message",
        })
    }
}

/// A call that the radio received.
///
/// Each text has its full length, with the spaces that fill it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RxHistoryRecord {
    bytes: [u8; RX_HISTORY_RECORD_SIZE],
    received: RealTimeClock,
}

impl RxHistoryRecord {
    /// The call that a slot stores, or `None` for an empty slot.
    ///
    /// # Errors
    ///
    /// Returns [`RxHistoryError::MalformedText`] for a text that is not
    /// printable ASCII and [`RxHistoryError::InvalidTime`] for a clock that
    /// shows no date from 2000 to 2099.
    pub fn from_bytes(bytes: [u8; RX_HISTORY_RECORD_SIZE]) -> Result<Option<Self>, RxHistoryError> {
        if bytes == EMPTY_SLOT {
            return Ok(None);
        }
        for field in RxHistoryField::ALL {
            let text = bytes.get(field.range()).unwrap_or_default();
            if !text
                .iter()
                .all(|&byte| byte.is_ascii_graphic() || byte == b' ')
            {
                return Err(RxHistoryError::MalformedText {
                    field,
                    bytes: text.to_vec(),
                });
            }
        }
        let time: [u8; 6] = bytes
            .get(TIME)
            .and_then(|time| time.try_into().ok())
            .unwrap_or_else(|| unreachable!("a record holds its reception time"));
        let received = reception_time(time)?;
        Ok(Some(Self { bytes, received }))
    }

    /// The bytes that the slot stores, the unknown ones too.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; RX_HISTORY_RECORD_SIZE] {
        self.bytes
    }

    /// One of the texts.
    #[must_use]
    pub fn text(&self, field: RxHistoryField) -> &str {
        self.bytes
            .get(field.range())
            .and_then(|text| std::str::from_utf8(text).ok())
            .unwrap_or_default()
    }

    /// The callsign of the sender, eight characters.
    #[must_use]
    pub fn my_callsign(&self) -> &str {
        self.text(RxHistoryField::MyCallsign)
    }

    /// The suffix of that callsign, four characters.
    #[must_use]
    pub fn my_suffix(&self) -> &str {
        self.text(RxHistoryField::MySuffix)
    }

    /// Whom the call was for, eight characters.
    #[must_use]
    pub fn ur_callsign(&self) -> &str {
        self.text(RxHistoryField::UrCallsign)
    }

    /// The first repeater, eight characters.
    #[must_use]
    pub fn rpt1_callsign(&self) -> &str {
        self.text(RxHistoryField::Rpt1Callsign)
    }

    /// The second repeater, eight characters.
    #[must_use]
    pub fn rpt2_callsign(&self) -> &str {
        self.text(RxHistoryField::Rpt2Callsign)
    }

    /// The message, twenty characters.
    #[must_use]
    pub fn message(&self) -> &str {
        self.text(RxHistoryField::Message)
    }

    /// What the clock of the radio showed when the call came in. The time zone
    /// is not stored.
    #[must_use]
    pub const fn received(&self) -> RealTimeClock {
        self.received
    }
}

/// The position that came with a call.
///
/// Latitude and longitude have no sign, because the
/// [stored format](self#stored-format-of-a-position) of the signs is not known.
/// [`Self::locator`] says in which quarter of the earth the place is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RxPosition {
    bytes: [u8; RX_POSITION_RECORD_SIZE],
    latitude: Coordinate,
    longitude: Coordinate,
    symbol: PositionSymbol,
}

impl RxPosition {
    /// The position that a record stores, or `None` for a call without one.
    ///
    /// # Errors
    ///
    /// Returns [`RxHistoryError::UnknownPositionForm`] for a record that is
    /// neither a position nor that of a call without one,
    /// [`RxHistoryError::PositionCoordinate`] for a latitude above 90 degrees,
    /// a longitude above 180 degrees or minutes above 59,
    /// [`RxHistoryError::LocatorMismatch`] for the locator of another place,
    /// [`RxHistoryError::MalformedPositionText`] for a text that is not
    /// printable ASCII, and [`RxHistoryError::MalformedSymbol`] for a symbol
    /// that is not two graphic ASCII characters.
    pub fn from_bytes(
        bytes: [u8; RX_POSITION_RECORD_SIZE],
    ) -> Result<Option<Self>, RxHistoryError> {
        if bytes == NO_POSITION {
            return Ok(None);
        }
        let field = |range: Range<usize>| bytes.get(range).unwrap_or_default();
        if field(0..4) != POSITION_MARKER
            || bytes.get(TEXT_END) != Some(&0)
            || field(POSITION_TAIL).iter().any(|&byte| byte != 0xFF)
        {
            return Err(RxHistoryError::UnknownPositionForm {
                bytes: bytes.to_vec(),
            });
        }
        let coordinate = |range: Range<usize>| {
            let stored: [u8; 4] = field(range)
                .try_into()
                .unwrap_or_else(|_| unreachable!("a coordinate is four bytes"));
            let angle = Coordinate::from_stored(stored);
            Coordinate::new(angle.degrees(), angle.minutes(), angle.ten_thousandths())
                .map_err(|source| RxHistoryError::PositionCoordinate { source })
        };
        let latitude = coordinate(LATITUDE)?;
        let longitude = coordinate(LONGITUDE)?;
        let _within_90_degrees = Latitude::new(LatitudeHemisphere::North, latitude)
            .map_err(|source| RxHistoryError::PositionCoordinate { source })?;
        let _within_180_degrees = Longitude::new(LongitudeHemisphere::East, longitude)
            .map_err(|source| RxHistoryError::PositionCoordinate { source })?;
        let locator: [u8; 6] = field(LOCATOR)
            .try_into()
            .unwrap_or_else(|_| unreachable!("a locator is six bytes"));
        let reproduced = [(false, false), (false, true), (true, false), (true, true)]
            .into_iter()
            .any(|(south, west)| maidenhead(latitude, longitude, south, west) == Some(locator));
        if !reproduced {
            return Err(RxHistoryError::LocatorMismatch { locator });
        }
        let text = field(POSITION_TEXT);
        if !text
            .iter()
            .all(|&byte| byte.is_ascii_graphic() || byte == b' ')
        {
            return Err(RxHistoryError::MalformedPositionText {
                bytes: text.to_vec(),
            });
        }
        let [table, code]: [u8; 2] = field(SYMBOL)
            .try_into()
            .unwrap_or_else(|_| unreachable!("a symbol is two bytes"));
        let symbol = PositionSymbol::new(table, code).map_err(|_invalid| {
            RxHistoryError::MalformedSymbol {
                bytes: [table, code],
            }
        })?;
        Ok(Some(Self {
            bytes,
            latitude,
            longitude,
            symbol,
        }))
    }

    /// The bytes that the record stores, the unknown ones too.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; RX_POSITION_RECORD_SIZE] {
        self.bytes
    }

    /// The latitude, without north or south.
    #[must_use]
    pub const fn latitude(&self) -> Coordinate {
        self.latitude
    }

    /// The longitude, without east or west.
    #[must_use]
    pub const fn longitude(&self) -> Coordinate {
        self.longitude
    }

    /// The Maidenhead locator, six characters.
    #[must_use]
    pub fn locator(&self) -> &str {
        self.ascii(LOCATOR)
    }

    /// The text, twenty characters with the spaces that fill it.
    #[must_use]
    pub fn text(&self) -> &str {
        self.ascii(POSITION_TEXT)
    }

    /// The APRS symbol.
    #[must_use]
    pub const fn symbol(&self) -> PositionSymbol {
        self.symbol
    }

    fn ascii(&self, range: Range<usize>) -> &str {
        self.bytes
            .get(range)
            .and_then(|text| std::str::from_utf8(text).ok())
            .unwrap_or_default()
    }
}

/// The received D-STAR calls, in the order of their slots, with their
/// positions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RxHistory {
    records: Vec<(RxHistorySlot, RxHistoryRecord)>,
    positions: Vec<(RxHistorySlot, RxPosition)>,
}

impl RxHistory {
    /// Where the calls and their positions are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        vec![CALLS, POSITIONS]
    }

    /// Read the calls and their positions.
    ///
    /// # Errors
    ///
    /// Returns [`RxHistoryError::NotRead`] when the calls or the positions were
    /// not read, and [`RxHistoryError::Record`] with the first slot that
    /// [`RxHistoryRecord::from_bytes`] or [`RxPosition::from_bytes`] refuses.
    pub fn read(memory: &Configuration) -> Result<Self, RxHistoryError> {
        let (calls, _none) = memory.bytes(CALLS)?.as_chunks();
        let (positions, _none) = memory.bytes(POSITIONS)?.as_chunks();
        let mut history = Self::default();
        for ((index, call), position) in (0..RX_HISTORY_CAPACITY).zip(calls).zip(positions) {
            let slot = RxHistorySlot(index);
            let refused = |source| RxHistoryError::Record {
                slot,
                source: Box::new(source),
            };
            let Some(call) = RxHistoryRecord::from_bytes(*call).map_err(refused)? else {
                continue;
            };
            if let Some(position) = RxPosition::from_bytes(*position).map_err(refused)? {
                history.positions.push((slot, position));
            }
            history.records.push((slot, call));
        }
        Ok(history)
    }

    /// How many calls there are.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// The calls, each with its slot.
    #[must_use]
    pub fn iter(&self) -> RxHistoryIter<'_> {
        RxHistoryIter(self.records.iter())
    }

    /// The call in `slot`, or `None` for an empty slot.
    #[must_use]
    pub fn get(&self, slot: RxHistorySlot) -> Option<&RxHistoryRecord> {
        self.records
            .iter()
            .find(|(stored, _)| *stored == slot)
            .map(|(_, record)| record)
    }

    /// The position that came with the call in `slot`, if one did.
    #[must_use]
    pub fn position(&self, slot: RxHistorySlot) -> Option<&RxPosition> {
        self.positions
            .iter()
            .find(|(stored, _)| *stored == slot)
            .map(|(_, position)| position)
    }
}

impl IntoIterator for RxHistory {
    type Item = (RxHistorySlot, RxHistoryRecord);
    type IntoIter = std::vec::IntoIter<Self::Item>;
    fn into_iter(self) -> Self::IntoIter {
        self.records.into_iter()
    }
}

impl<'a> IntoIterator for &'a RxHistory {
    type Item = (RxHistorySlot, &'a RxHistoryRecord);
    type IntoIter = RxHistoryIter<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The calls of an [`RxHistory`], each with its slot.
#[derive(Debug, Clone)]
pub struct RxHistoryIter<'a>(std::slice::Iter<'a, (RxHistorySlot, RxHistoryRecord)>);

impl<'a> Iterator for RxHistoryIter<'a> {
    type Item = (RxHistorySlot, &'a RxHistoryRecord);
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(slot, record)| (*slot, record))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl DoubleEndedIterator for RxHistoryIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0.next_back().map(|(slot, record)| (*slot, record))
    }
}

impl ExactSizeIterator for RxHistoryIter<'_> {}
impl std::iter::FusedIterator for RxHistoryIter<'_> {}

/// Why the received calls cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RxHistoryError {
    /// The calls or their positions were not read from the radio.
    #[error("the received calls were not read: {0}")]
    NotRead(#[from] NotRead),
    /// The history has [`RX_HISTORY_CAPACITY`] slots.
    #[error("RX history slot {index} is outside the history's 100 slots")]
    SlotOutOfRange {
        /// The slot that was asked for.
        index: u8,
    },
    /// A text is not printable ASCII.
    #[error("the {field} bytes {bytes:02X?} are not printable ASCII")]
    MalformedText {
        /// Which text.
        field: RxHistoryField,
        /// Its bytes.
        bytes: Vec<u8>,
    },
    /// The clock shows no date from 2000 to 2099.
    #[error("the reception time bytes {bytes:02X?} are not a calendar time: {source}")]
    InvalidTime {
        /// The six bytes, the year first.
        bytes: [u8; 6],
        /// What is wrong with it.
        source: ValidationError,
    },
    /// A record is neither a position nor that of a call without one.
    #[error(
        "the received-position bytes {bytes:02X?} are in neither the no-position nor the position form"
    )]
    UnknownPositionForm {
        /// The bytes of the record.
        bytes: Vec<u8>,
    },
    /// The latitude is above 90 degrees, the longitude above 180 degrees, or
    /// their minutes are above 59.
    #[error("the received position: {source}")]
    PositionCoordinate {
        /// Which of them.
        source: ValidationError,
    },
    /// The latitude and longitude have another locator, in all four quarters
    /// of the earth.
    #[error(
        "the locator {locator:02X?} is not the one the received latitude and longitude have in any hemisphere"
    )]
    LocatorMismatch {
        /// The stored locator.
        locator: [u8; 6],
    },
    /// The text of a position is not printable ASCII.
    #[error("the received-position text {bytes:02X?} is not printable ASCII")]
    MalformedPositionText {
        /// The bytes of the text.
        bytes: Vec<u8>,
    },
    /// An APRS symbol is not two graphic ASCII characters.
    #[error("the received symbol {bytes:02X?} is not two graphic ASCII bytes")]
    MalformedSymbol {
        /// Its table and code.
        bytes: [u8; 2],
    },
    /// A stored call or its position cannot be read.
    #[error("{slot}: {source}")]
    Record {
        /// The slot of the call.
        slot: RxHistorySlot,
        /// What is wrong with it.
        source: Box<Self>,
    },
}

/// The Maidenhead locator of a place, `None` at the north pole and at 180
/// degrees east, which the grid does not reach.
fn maidenhead(
    latitude: Coordinate,
    longitude: Coordinate,
    south: bool,
    west: bool,
) -> Option<[u8; 6]> {
    let units = |angle: Coordinate| {
        (u32::from(angle.degrees()) * 60 + u32::from(angle.minutes())) * 10_000
            + u32::from(angle.ten_thousandths())
    };
    let offset = |zero: u32, angle: Coordinate, negative: bool| {
        if negative {
            zero.checked_sub(units(angle))
        } else {
            zero.checked_add(units(angle))
        }
    };
    let east = offset(180 * UNITS_PER_DEGREE, longitude, west)?;
    let north = offset(90 * UNITS_PER_DEGREE, latitude, south)?;
    if east >= 360 * UNITS_PER_DEGREE || north >= 180 * UNITS_PER_DEGREE {
        return None;
    }
    let letter = |index: u32| u8::try_from(index).ok().map(|index| b'A' + index);
    let digit = |index: u32| u8::try_from(index).ok().map(|index| b'0' + index);
    Some([
        letter(east / (20 * UNITS_PER_DEGREE))?,
        letter(north / (10 * UNITS_PER_DEGREE))?,
        digit(east % (20 * UNITS_PER_DEGREE) / (2 * UNITS_PER_DEGREE))?,
        digit(north % (10 * UNITS_PER_DEGREE) / UNITS_PER_DEGREE)?,
        letter(east % (2 * UNITS_PER_DEGREE) * 12 / UNITS_PER_DEGREE)?,
        letter(north % UNITS_PER_DEGREE * 24 / UNITS_PER_DEGREE)?,
    ])
}

/// What a stored clock shows.
fn reception_time(bytes: [u8; 6]) -> Result<RealTimeClock, RxHistoryError> {
    let [year, month, day, hour, minute, second] = bytes;
    RealTimeClock::new(ClockComponents {
        year: 2000 + u16::from(year),
        month,
        day,
        hour,
        minute,
        second,
    })
    .map_err(|source| RxHistoryError::InvalidTime { bytes, source })
}
