//! The D-STAR RX history held in an image: the calls the radio received in
//! DV or DR mode (Menu 600), up to 100, one 128-byte record per slot from
//! [`RX_HISTORY_ADDRESS`].
//!
//! A record stores the received MY callsign in bytes 8 to 15 and its suffix
//! in bytes 16 to 19, the UR, RPT1 and RPT2 callsigns in bytes 20 to 27, 28
//! to 35 and 36 to 43, the radio's clock at reception in bytes 44 to 49, and
//! the received message in bytes 50 to 69. The text fields are printable
//! ASCII, space padded; the clock is six binary bytes, the year since 2000,
//! then the month, day, hour, minute and second. Bytes 0 to 7 and 70 to 127
//! have no established meaning and records carry them unchanged. An empty
//! slot holds `FF` in bytes 0 to 7, 44 to 49 and 70 to 127 and NUL in the
//! others.
//!
//! The received-position table from [`RX_POSITION_ADDRESS`] holds one 64-byte
//! record per slot, and [`RxHistory`] reads the record of each slot that holds
//! a history record and no other. A call that carried no position stores
//! `41 42 0F 00`, twelve `FF`, 36 NUL, `FF 00 00 00` and eight `FF`. A call
//! that carried one stores `F7 FF FF FF`, the latitude in bytes 4 to 7 and the
//! longitude in bytes 8 to 11 (each a degree byte, a minute byte and a
//! little-endian `u16` of ten-thousandths of a minute), the six-character
//! Maidenhead locator in bytes 17 to 22, a 20-byte text in bytes 29 to 48,
//! space-padded printable ASCII, a NUL byte 49, the APRS symbol table and code
//! in bytes 50 and 51, and `FF` from byte 56. Bytes 12 to 16, 23 to 28 and 52
//! to 55 have no established meaning and records carry them unchanged. The
//! sign of a received latitude and longitude is not established, so
//! [`RxPosition`] holds them unsigned and accepts the locator they have in any
//! of the four hemisphere combinations. [`RX_HISTORY_REGION`] and
//! [`RX_POSITION_REGION`] lie inside both `.d750` layouts and outside the
//! standard backup schedule, so a standard backup never holds the history.
//!
//! On firmware 1.02, type `K,2,1`, the configuration file the radio exported
//! (Menu 800) held 17 records in slots 0 to 16, oldest first, each beginning
//! `7F 00 00 00 FF FF FF FF`, and the empty-slot form in every other slot;
//! one record held ASCII text and a carriage return in bytes 77 to 101. Its
//! position table held the no-position form in 16 of those slots and, in the
//! other, a position whose latitude and longitude reproduce its locator; past
//! slot 16 the table held 68-byte records of another layout.

use std::fmt;
use std::ops::Range;

use crate::error::ValidationError;
use crate::file::RadioConfig;
use crate::memory::position::PositionSymbol;
use crate::memory::{Configuration, MemoryImage};
use crate::types::{
    ClockComponents, Coordinate, Latitude, LatitudeHemisphere, Longitude, LongitudeHemisphere,
    RealTimeClock, Region,
};

#[cfg(test)]
#[path = "rx_history_tests.rs"]
mod tests;

/// Address of slot 0.
pub const RX_HISTORY_ADDRESS: u32 = 0x2_0000;
/// Slots in the history.
pub const RX_HISTORY_CAPACITY: u8 = 100;
/// Bytes per slot.
pub const RX_HISTORY_RECORD_SIZE: usize = 128;
/// The image span of the history's slots, `0x20000..0x23200`.
pub const RX_HISTORY_REGION: Region = Region::const_new(0x2_0000, 0x2_3200);
/// Address of slot 0's received-position record.
pub const RX_POSITION_ADDRESS: u32 = 0x2_3400;
/// Bytes per received-position record.
pub const RX_POSITION_RECORD_SIZE: usize = 64;
/// The image span of the received-position table, one record per history
/// slot, `0x23400..0x24D00`.
pub const RX_POSITION_REGION: Region = Region::const_new(0x2_3400, 0x2_4D00);

/// [`RX_HISTORY_RECORD_SIZE`] as an address offset.
const RECORD_SIZE_U32: u32 = 128;
/// Bytes of every slot of the history.
const TABLE_SIZE: usize = 12_800;
/// Bytes of every slot of the received-position table.
const POSITION_TABLE_SIZE: usize = 6_400;
/// Bytes of a record's reception time.
const TIME: Range<usize> = 44..50;

/// Bytes 0 to 3 of a received-position record that holds a position.
const POSITION_MARKER: [u8; 4] = [0xF7, 0xFF, 0xFF, 0xFF];
/// A received position's latitude bytes.
const LATITUDE: Range<usize> = 4..8;
/// A received position's longitude bytes.
const LONGITUDE: Range<usize> = 8..12;
/// A received position's locator bytes.
const LOCATOR: Range<usize> = 17..23;
/// A received position's text bytes.
const POSITION_TEXT: Range<usize> = 29..49;
/// The NUL byte after a received position's text.
const TEXT_END: usize = 49;
/// A received position's symbol table and code bytes.
const SYMBOL: Range<usize> = 50..52;
/// The `FF` bytes that end a received position.
const POSITION_TAIL: Range<usize> = 56..64;
/// Ten-thousandths of a minute in one degree.
const UNITS_PER_DEGREE: u32 = 600_000;

/// The received-position record of a call that carried no position.
const NO_POSITION: [u8; RX_POSITION_RECORD_SIZE] = [
    0x41, 0x42, 0x0F, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0xFF, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
];

/// An empty slot as stored.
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

/// A slot of the RX history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RxHistorySlot(u8);

checked_integer_traits!(RxHistorySlot, u8, index, RxHistoryError);

impl RxHistorySlot {
    /// Validate a slot number.
    ///
    /// # Errors
    ///
    /// Returns [`RxHistoryError::SlotOutOfRange`] at or past
    /// [`RX_HISTORY_CAPACITY`].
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

    /// The image address of the slot.
    #[must_use]
    pub fn address(self) -> u32 {
        RX_HISTORY_ADDRESS + u32::from(self.0) * RECORD_SIZE_U32
    }
}

impl fmt::Display for RxHistorySlot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "RX history slot {}", self.0)
    }
}

/// A text field of an RX history record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RxHistoryField {
    /// The received MY callsign, bytes 8 to 15.
    MyCallsign,
    /// The received MY callsign suffix, bytes 16 to 19.
    MySuffix,
    /// The received UR callsign, bytes 20 to 27.
    UrCallsign,
    /// The received RPT1 callsign, bytes 28 to 35.
    Rpt1Callsign,
    /// The received RPT2 callsign, bytes 36 to 43.
    Rpt2Callsign,
    /// The received message, bytes 50 to 69.
    Message,
}

impl RxHistoryField {
    /// Every text field, in record order.
    pub const ALL: [Self; 6] = [
        Self::MyCallsign,
        Self::MySuffix,
        Self::UrCallsign,
        Self::Rpt1Callsign,
        Self::Rpt2Callsign,
        Self::Message,
    ];

    /// The field's bytes within a record.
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

/// One stored record of the RX history, held as its 128 bytes.
///
/// [`Self::from_bytes`] validates every field, so the accessors cannot fail.
/// Text accessors return the stored characters, padding included.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RxHistoryRecord {
    bytes: [u8; RX_HISTORY_RECORD_SIZE],
    received: RealTimeClock,
}

impl RxHistoryRecord {
    /// Decode one stored slot; `None` for the empty-slot form.
    ///
    /// # Errors
    ///
    /// Returns [`RxHistoryError::MalformedText`] for a text field holding a
    /// byte outside printable ASCII (`0x20` to `0x7E`) and
    /// [`RxHistoryError::InvalidTime`] for clock bytes that are not a
    /// calendar time from 2000 through 2099.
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

    /// The stored bytes, including bytes 0 to 7 and 70 to 127.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; RX_HISTORY_RECORD_SIZE] {
        self.bytes
    }

    /// The stored characters of `field`.
    #[must_use]
    pub fn text(&self, field: RxHistoryField) -> &str {
        self.bytes
            .get(field.range())
            .and_then(|text| std::str::from_utf8(text).ok())
            .unwrap_or_default()
    }

    /// The MY callsign: eight characters, space padded.
    #[must_use]
    pub fn my_callsign(&self) -> &str {
        self.text(RxHistoryField::MyCallsign)
    }

    /// The MY callsign suffix: four characters, space padded.
    #[must_use]
    pub fn my_suffix(&self) -> &str {
        self.text(RxHistoryField::MySuffix)
    }

    /// The UR callsign: eight characters, space padded.
    #[must_use]
    pub fn ur_callsign(&self) -> &str {
        self.text(RxHistoryField::UrCallsign)
    }

    /// The RPT1 callsign: eight characters, space padded.
    #[must_use]
    pub fn rpt1_callsign(&self) -> &str {
        self.text(RxHistoryField::Rpt1Callsign)
    }

    /// The RPT2 callsign: eight characters, space padded.
    #[must_use]
    pub fn rpt2_callsign(&self) -> &str {
        self.text(RxHistoryField::Rpt2Callsign)
    }

    /// The message: twenty characters, space padded.
    #[must_use]
    pub fn message(&self) -> &str {
        self.text(RxHistoryField::Message)
    }

    /// The radio's clock when the call was received; the record stores no
    /// time zone.
    #[must_use]
    pub const fn received(&self) -> RealTimeClock {
        self.received
    }
}

/// The position a received call carried: its slot's record in the
/// received-position table, held as its 64 bytes.
///
/// [`Self::from_bytes`] validates every field it decodes, so the accessors
/// cannot fail. The latitude and longitude are unsigned, and the locator is
/// the one they have in one of the four hemisphere combinations.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RxPosition {
    bytes: [u8; RX_POSITION_RECORD_SIZE],
    latitude: Coordinate,
    longitude: Coordinate,
    symbol: PositionSymbol,
}

impl RxPosition {
    /// Decode one stored record; `None` for the form of a call that carried
    /// no position.
    ///
    /// # Errors
    ///
    /// Returns [`RxHistoryError::UnknownPositionForm`] for bytes in neither
    /// form, [`RxHistoryError::PositionCoordinate`] for a latitude beyond 90
    /// degrees, a longitude beyond 180 degrees or minutes beyond 59,
    /// [`RxHistoryError::LocatorMismatch`] for a locator that the latitude and
    /// longitude have in no hemisphere, [`RxHistoryError::MalformedPositionText`]
    /// for text outside printable ASCII, and
    /// [`RxHistoryError::MalformedSymbol`] for a symbol that is not two graphic
    /// ASCII bytes.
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

    /// The stored bytes, including bytes 12 to 16, 23 to 28 and 52 to 55.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; RX_POSITION_RECORD_SIZE] {
        self.bytes
    }

    /// The latitude, bytes 4 to 7, unsigned.
    #[must_use]
    pub const fn latitude(&self) -> Coordinate {
        self.latitude
    }

    /// The longitude, bytes 8 to 11, unsigned.
    #[must_use]
    pub const fn longitude(&self) -> Coordinate {
        self.longitude
    }

    /// The six-character Maidenhead locator, bytes 17 to 22.
    #[must_use]
    pub fn locator(&self) -> &str {
        self.ascii(LOCATOR)
    }

    /// The text: twenty characters, space padded, bytes 29 to 48.
    #[must_use]
    pub fn text(&self) -> &str {
        self.ascii(POSITION_TEXT)
    }

    /// The APRS symbol, bytes 50 and 51.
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

/// The records of the RX history in slot order, with the positions they
/// carried.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RxHistory {
    records: Vec<(RxHistorySlot, RxHistoryRecord)>,
    positions: Vec<(RxHistorySlot, RxPosition)>,
}

impl RxHistory {
    /// Decode every history slot of `image`, and the received-position
    /// record of each slot that holds a history record.
    ///
    /// The image is taken as is: establish that it holds both tables, as a
    /// `.d750` file of either layout does and a standard backup does not.
    ///
    /// # Errors
    ///
    /// Returns [`RxHistoryError::Record`] naming the first slot whose bytes
    /// [`RxHistoryRecord::from_bytes`] refuses or whose received-position
    /// record [`RxPosition::from_bytes`] refuses.
    pub fn read(image: &MemoryImage) -> Result<Self, RxHistoryError> {
        Self::decode(image.as_bytes())
    }

    /// Decode the history a `.d750` file holds; both layouts hold it.
    ///
    /// # Errors
    ///
    /// As [`Self::read`].
    pub fn from_d750(file: &RadioConfig) -> Result<Self, RxHistoryError> {
        Self::decode(file.image_bytes())
    }

    /// Decode the history a capture holds.
    ///
    /// # Errors
    ///
    /// Returns [`RxHistoryError::Uncovered`] naming [`RX_HISTORY_REGION`] or
    /// [`RX_POSITION_REGION`] when the capture lacks a byte of it, as every
    /// standard backup does, and the [`Self::read`] errors.
    pub fn from_configuration(configuration: &Configuration) -> Result<Self, RxHistoryError> {
        let covered = |region: Region| {
            configuration
                .bytes(region)
                .map_err(|_uncovered| RxHistoryError::Uncovered {
                    start: region.start(),
                    end: region.end(),
                })
        };
        let history = covered(RX_HISTORY_REGION)?;
        let positions = covered(RX_POSITION_REGION)?;
        Self::decode_tables(
            history
                .first_chunk::<TABLE_SIZE>()
                .unwrap_or_else(|| unreachable!("a covered region holds its bytes")),
            positions
                .first_chunk::<POSITION_TABLE_SIZE>()
                .unwrap_or_else(|| unreachable!("a covered region holds its bytes")),
        )
    }

    /// The number of records.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether every slot is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// The records in slot order with their slots.
    #[must_use]
    pub fn iter(&self) -> RxHistoryIter<'_> {
        RxHistoryIter(self.records.iter())
    }

    /// The record in `slot`; `None` for an empty slot.
    #[must_use]
    pub fn get(&self, slot: RxHistorySlot) -> Option<&RxHistoryRecord> {
        self.records
            .iter()
            .find(|(stored, _)| *stored == slot)
            .map(|(_, record)| record)
    }

    /// The position the call in `slot` carried; `None` for an empty slot or
    /// a call that carried none.
    #[must_use]
    pub fn position(&self, slot: RxHistorySlot) -> Option<&RxPosition> {
        self.positions
            .iter()
            .find(|(stored, _)| *stored == slot)
            .map(|(_, position)| position)
    }

    /// Decode the tables of an image or a file's image bytes, which hold
    /// both.
    fn decode(image: &[u8]) -> Result<Self, RxHistoryError> {
        let table = |address: u32| image.get(address as usize..).unwrap_or_default();
        Self::decode_tables(
            table(RX_HISTORY_ADDRESS)
                .first_chunk::<TABLE_SIZE>()
                .unwrap_or_else(|| unreachable!("an image and both file layouts hold the history")),
            table(RX_POSITION_ADDRESS)
                .first_chunk::<POSITION_TABLE_SIZE>()
                .unwrap_or_else(|| {
                    unreachable!("an image and both file layouts hold the positions")
                }),
        )
    }

    fn decode_tables(
        history: &[u8; TABLE_SIZE],
        positions: &[u8; POSITION_TABLE_SIZE],
    ) -> Result<Self, RxHistoryError> {
        let mut records = Vec::new();
        let mut carried = Vec::new();
        let (slots, _remainder) = history.as_chunks::<RX_HISTORY_RECORD_SIZE>();
        let (position_slots, _remainder) = positions.as_chunks::<RX_POSITION_RECORD_SIZE>();
        for ((index, bytes), position) in (0..RX_HISTORY_CAPACITY).zip(slots).zip(position_slots) {
            let slot = RxHistorySlot(index);
            let refused = |source| RxHistoryError::Record {
                slot,
                source: Box::new(source),
            };
            let Some(record) = RxHistoryRecord::from_bytes(*bytes).map_err(refused)? else {
                continue;
            };
            if let Some(position) = RxPosition::from_bytes(*position).map_err(refused)? {
                carried.push((slot, position));
            }
            records.push((slot, record));
        }
        Ok(Self {
            records,
            positions: carried,
        })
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

/// Borrowed RX history records and their slots in slot order.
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

/// An RX history slot, record or capture the decoder refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RxHistoryError {
    /// A slot number at or past [`RX_HISTORY_CAPACITY`].
    #[error("RX history slot {index} is outside the history's 100 slots")]
    SlotOutOfRange {
        /// The rejected slot number.
        index: u8,
    },
    /// A text field holding a byte outside printable ASCII.
    #[error("the {field} bytes {bytes:02X?} are not printable ASCII")]
    MalformedText {
        /// The field.
        field: RxHistoryField,
        /// The stored bytes.
        bytes: Vec<u8>,
    },
    /// Clock bytes that are not a calendar time from 2000 through 2099.
    #[error("the reception time bytes {bytes:02X?} are not a calendar time: {source}")]
    InvalidTime {
        /// The stored bytes, the year since 2000 first.
        bytes: [u8; 6],
        /// The clock field outside its range.
        source: ValidationError,
    },
    /// A received-position record in neither form: the no-position form, or
    /// `F7 FF FF FF` with a NUL byte 49 and `FF` from byte 56.
    #[error(
        "the received-position bytes {bytes:02X?} are in neither the no-position nor the position form"
    )]
    UnknownPositionForm {
        /// The stored bytes.
        bytes: Vec<u8>,
    },
    /// A received latitude beyond 90 degrees, longitude beyond 180 degrees or
    /// minutes beyond 59.
    #[error("the received position: {source}")]
    PositionCoordinate {
        /// The field outside its range.
        source: ValidationError,
    },
    /// A locator that the received latitude and longitude have in no
    /// hemisphere.
    #[error(
        "the locator {locator:02X?} is not the one the received latitude and longitude have in any hemisphere"
    )]
    LocatorMismatch {
        /// The stored locator bytes.
        locator: [u8; 6],
    },
    /// Received-position text holding a byte outside printable ASCII.
    #[error("the received-position text {bytes:02X?} is not printable ASCII")]
    MalformedPositionText {
        /// The stored bytes.
        bytes: Vec<u8>,
    },
    /// A received APRS symbol that is not two graphic ASCII bytes.
    #[error("the received symbol {bytes:02X?} is not two graphic ASCII bytes")]
    MalformedSymbol {
        /// The stored table and code bytes.
        bytes: [u8; 2],
    },
    /// A record whose fields fail their domains.
    #[error("{slot}: {source}")]
    Record {
        /// The record's slot.
        slot: RxHistorySlot,
        /// The field failure.
        source: Box<Self>,
    },
    /// A capture that lacks a byte of [`RX_HISTORY_REGION`] or
    /// [`RX_POSITION_REGION`].
    #[error("RX history bytes {start}..{end} were not all read")]
    Uncovered {
        /// First byte of the region.
        start: u32,
        /// One past its last byte.
        end: u32,
    },
}

/// The six-character Maidenhead locator, in upper case, of `latitude` and
/// `longitude` placed south or north and west or east of zero; `None` at the
/// north pole or 180 degrees east, beyond the grid.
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

/// The calendar time six stored bytes hold, the year since 2000 first.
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
