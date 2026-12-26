//! A stored repeater or hotspot, and the types of its fields.

use std::fmt;

use checked_newtype::{checked_integer_traits, forward_formats};

use super::{REPEATER_RECORD_SIZE, REPEATER_TEXT_SIZE, RepeaterListError};
use crate::memory::StoredText;
use crate::memory::chain::{self, Linked};
use crate::types::{
    Coordinate, Latitude, LatitudeHemisphere, Longitude, LongitudeHemisphere, StoredCallsign,
};

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;

const NAME: usize = 0;
const SUB_NAME: usize = 16;
const CALLSIGN: usize = 32;
const GATEWAY: usize = 40;
const FREQUENCY: usize = 48;
const OFFSET: usize = 52;
const LATITUDE: usize = 56;
const LONGITUDE: usize = 60;
const HEMISPHERES: usize = 64;
const ACCURACY: usize = 65;
const ZONE: usize = 66;
const SHIFT: usize = 67;
const REGION: usize = 70;
const COUNTRY: usize = 71;
const GROUP: usize = 72;
const STATE: usize = 75;
const LINKS: usize = 76;

const CALLSIGN_SIZE: usize = 8;
const SOUTH: u8 = 0x04;
const WEST: u8 = 0x08;
const EMPTY_SLOT: u8 = 0x10;
const TH_D74A: u8 = 0x08;
const TH_D74E: u8 = 0x04;
const TH_D74: u8 = 0x02;
const NO_INDEX: u8 = 0xFF;
const NO_GROUP: u16 = 0xFFFF;
const MAX_QUARTER_HOURS: u8 = 112;

/// The frequency or offset of a repeater.
///
/// Kenwood's list has repeaters from 29 MHz to 1.3 GHz, and the radio does not
/// receive all of these. So this is no [`Frequency`](crate::types::Frequency).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepeaterFrequency(u32);

checked_integer_traits!(RepeaterFrequency, u32, hertz, RepeaterListError);

impl RepeaterFrequency {
    /// A frequency in hertz.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::FieldOutOfRange`] for `u32::MAX`, which
    /// stands for an empty slot.
    pub const fn new(hertz: u32) -> Result<Self, RepeaterListError> {
        if hertz == u32::MAX {
            Err(RepeaterListError::FieldOutOfRange {
                field: "frequency",
                value: hertz,
                max: u32::MAX - 1,
            })
        } else {
            Ok(Self(hertz))
        }
    }

    /// The frequency that a text gives in megahertz, such as `448.375` or
    /// `1291`.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::InvalidMegahertzText`] for another text,
    /// one with more than six decimals, and one above `u32::MAX` hertz, and the
    /// error of [`Self::new`].
    pub fn from_mhz_str(text: &str) -> Result<Self, RepeaterListError> {
        let hertz = crate::types::frequency::megahertz_text_hz(text).ok_or_else(|| {
            RepeaterListError::InvalidMegahertzText {
                text: text.to_owned(),
            }
        })?;
        Self::new(hertz)
    }

    /// The frequency in hertz.
    #[must_use]
    pub const fn hertz(self) -> u32 {
        self.0
    }
}

impl fmt::Display for RepeaterFrequency {
    /// Writes megahertz with six decimals, such as `434.320000 MHz`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}.{:06} MHz",
            self.0 / 1_000_000,
            self.0 % 1_000_000
        )
    }
}

/// On which side of its own frequency a repeater listens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RepeaterShift {
    /// Below it.
    Minus,
    /// Above it.
    Plus,
    /// A stored value without a known meaning.
    Unnamed(UnnamedRepeaterShift),
}

unnamed_wire_value!(
    /// A stored shift that is neither 1 (minus) nor 2 (plus).
    UnnamedRepeaterShift, [1..=2]
);

impl From<u8> for RepeaterShift {
    fn from(value: u8) -> Self {
        match value {
            1 => Self::Minus,
            2 => Self::Plus,
            other => Self::Unnamed(UnnamedRepeaterShift(other)),
        }
    }
}

impl From<RepeaterShift> for u8 {
    fn from(value: RepeaterShift) -> Self {
        match value {
            RepeaterShift::Minus => 1,
            RepeaterShift::Plus => 2,
            RepeaterShift::Unnamed(raw) => raw.get(),
        }
    }
}

impl fmt::Display for RepeaterShift {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Minus => formatter.write_str("-"),
            Self::Plus => formatter.write_str("+"),
            Self::Unnamed(value) => write!(formatter, "unnamed value {value}"),
        }
    }
}

/// How good the position of a repeater is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PositionAccuracy {
    /// `Approx.` in Kenwood's list.
    Approximate,
    /// `Exact` in Kenwood's list.
    Exact,
    /// A stored value without a known meaning.
    Unnamed(UnnamedPositionAccuracy),
}

unnamed_wire_value!(
    /// A stored accuracy that is neither 1 (approximate) nor 2 (exact).
    UnnamedPositionAccuracy, [1..=2]
);

impl From<u8> for PositionAccuracy {
    fn from(value: u8) -> Self {
        match value {
            1 => Self::Approximate,
            2 => Self::Exact,
            other => Self::Unnamed(UnnamedPositionAccuracy(other)),
        }
    }
}

impl From<PositionAccuracy> for u8 {
    fn from(value: PositionAccuracy) -> Self {
        match value {
            PositionAccuracy::Approximate => 1,
            PositionAccuracy::Exact => 2,
            PositionAccuracy::Unnamed(raw) => raw.get(),
        }
    }
}

impl fmt::Display for PositionAccuracy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Approximate => formatter.write_str("approximate"),
            Self::Exact => formatter.write_str("exact"),
            Self::Unnamed(value) => write!(formatter, "unnamed value {value}"),
        }
    }
}

/// Where a repeater is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RepeaterPosition {
    /// How good the position is.
    pub accuracy: PositionAccuracy,
    /// The latitude.
    pub latitude: Latitude,
    /// The longitude.
    pub longitude: Longitude,
}

/// The models that take the repeater, with the names of their columns in the
/// repeater list of a microSD card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RepeaterModels {
    /// The column `TH-D74A`.
    pub th_d74a: bool,
    /// The column `TH-D74E`.
    pub th_d74e: bool,
    /// The column `TH-D74`.
    pub th_d74: bool,
}

/// The time zone of a repeater, in quarters of an hour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UtcOffset(u8);

forward_formats!(UtcOffset, minutes: Binary, Octal, LowerHex, UpperHex);

impl TryFrom<i16> for UtcOffset {
    type Error = RepeaterListError;
    fn try_from(value: i16) -> Result<Self, Self::Error> {
        Self::from_minutes(value)
    }
}

impl From<UtcOffset> for i16 {
    fn from(value: UtcOffset) -> Self {
        value.minutes()
    }
}

impl UtcOffset {
    /// The time zone that is this many minutes east of UTC.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::UtcOffsetOutOfRange`] unless `minutes` is
    /// a multiple of 15 from -840 to 840.
    pub fn from_minutes(minutes: i16) -> Result<Self, RepeaterListError> {
        let refused = || RepeaterListError::UtcOffsetOutOfRange { minutes };
        if minutes % 15 != 0 {
            return Err(refused());
        }
        let quarter_hours =
            u8::try_from((i32::from(minutes) + 840) / 15).map_err(|_negative| refused())?;
        Self::from_stored(quarter_hours).map_err(|_beyond| refused())
    }

    fn from_stored(quarter_hours: u8) -> Result<Self, RepeaterListError> {
        if quarter_hours > MAX_QUARTER_HOURS {
            return Err(RepeaterListError::FieldOutOfRange {
                field: "UTC offset",
                value: u32::from(quarter_hours),
                max: u32::from(MAX_QUARTER_HOURS),
            });
        }
        Ok(Self(quarter_hours))
    }

    /// The minutes east of UTC, -840 to 840.
    #[must_use]
    pub fn minutes(self) -> i16 {
        i16::from(self.0) * 15 - 840
    }
}

impl fmt::Display for UtcOffset {
    /// Writes hours and minutes, such as `+09:00` or `-03:30`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let minutes = self.minutes();
        let sign = if minutes < 0 { '-' } else { '+' };
        let magnitude = minutes.unsigned_abs();
        write!(
            formatter,
            "{sign}{:02}:{:02}",
            magnitude / 60,
            magnitude % 60
        )
    }
}

macro_rules! table_index {
    ($name:ident, $raw:ty, $count:literal, $field:literal, $table:literal) => {
        #[doc = concat!("The number of a ", $table, ", counted from 0; there are ", $count, ".")]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name($raw);

        checked_integer_traits!($name, $raw, get, RepeaterListError);

        impl $name {
            /// How many there are.
            pub const COUNT: $raw = $count;

            /// The one with this number, counted from 0.
            ///
            /// # Errors
            ///
            /// Returns [`RepeaterListError::FieldOutOfRange`] from
            /// [`Self::COUNT`] on.
            pub const fn new(index: $raw) -> Result<Self, RepeaterListError> {
                if index < Self::COUNT {
                    Ok(Self(index))
                } else {
                    Err(RepeaterListError::FieldOutOfRange {
                        field: $field,
                        value: index as u32,
                        max: Self::COUNT as u32 - 1,
                    })
                }
            }

            /// The number.
            #[must_use]
            pub const fn get(self) -> $raw {
                self.0
            }
        }
    };
}

table_index!(RegionIndex, u8, 6, "region index", "world region");
table_index!(CountryIndex, u8, 150, "country index", "country");
table_index!(GroupIndex, u16, 300, "group index", "group");

/// A repeater or a hotspot. A change keeps every byte that has no known
/// meaning.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepeaterRecord {
    bytes: [u8; REPEATER_RECORD_SIZE],
}

impl RepeaterRecord {
    /// The record that a slot stores, or `None` for an empty slot.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::Text`] and
    /// [`RepeaterListError::MalformedCallsign`] for a name or callsign without
    /// its stored form, [`RepeaterListError::Position`] for a position that is
    /// no place on the earth, and [`RepeaterListError::FieldOutOfRange`] for a
    /// frequency or offset of `u32::MAX` hertz, and for a time zone, region,
    /// country or group that does not exist.
    pub fn from_bytes(
        bytes: [u8; REPEATER_RECORD_SIZE],
    ) -> Result<Option<Self>, RepeaterListError> {
        let record = Self { bytes };
        if is_empty_slot(&bytes) {
            return Ok(None);
        }
        for offset in [NAME, SUB_NAME] {
            let _text = StoredText::from_bytes(record.text_field(offset))?;
        }
        for offset in [CALLSIGN, GATEWAY] {
            check_callsign(record.callsign_field(offset))?;
        }
        for offset in [FREQUENCY, OFFSET] {
            let _frequency = RepeaterFrequency::new(record.word(offset))?;
        }
        let position = record.position();
        for stored in [
            position.latitude.coordinate(),
            position.longitude.coordinate(),
        ] {
            let _coordinate =
                Coordinate::new(stored.degrees(), stored.minutes(), stored.ten_thousandths())?;
        }
        let _latitude = Latitude::new(
            position.latitude.hemisphere(),
            position.latitude.coordinate(),
        )?;
        let _longitude = Longitude::new(
            position.longitude.hemisphere(),
            position.longitude.coordinate(),
        )?;
        let _offset = UtcOffset::from_stored(record.byte(ZONE))?;
        let _region = index(record.byte(REGION), NO_INDEX, RegionIndex::new)?;
        let _country = index(record.byte(COUNTRY), NO_INDEX, CountryIndex::new)?;
        let _group = index(record.half_word(GROUP), NO_GROUP, GroupIndex::new)?;
        Ok(Some(record))
    }

    /// The bytes that its slot stores, the unknown ones too. In a record of a
    /// [`RepeaterList`](super::RepeaterList) the slots before and after it are
    /// `0xFFFF`, because the list knows the order.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; REPEATER_RECORD_SIZE] {
        self.bytes
    }

    /// The name.
    #[must_use]
    pub fn name(&self) -> StoredText<REPEATER_TEXT_SIZE> {
        StoredText::validated(self.text_field(NAME))
    }

    /// The sub name.
    #[must_use]
    pub fn sub_name(&self) -> StoredText<REPEATER_TEXT_SIZE> {
        StoredText::validated(self.text_field(SUB_NAME))
    }

    /// The callsign of the repeater with its module, such as `W1AW   B`.
    #[must_use]
    pub fn callsign(&self) -> StoredCallsign {
        StoredCallsign::from_bytes(self.callsign_field(CALLSIGN))
    }

    /// The callsign of the gateway, which can be empty.
    #[must_use]
    pub fn gateway(&self) -> StoredCallsign {
        StoredCallsign::from_bytes(self.callsign_field(GATEWAY))
    }

    /// The frequency on which the repeater transmits.
    #[must_use]
    pub fn frequency(&self) -> RepeaterFrequency {
        RepeaterFrequency(self.word(FREQUENCY))
    }

    /// How far away from it the repeater listens.
    #[must_use]
    pub fn offset(&self) -> RepeaterFrequency {
        RepeaterFrequency(self.word(OFFSET))
    }

    /// On which side of it the repeater listens.
    #[must_use]
    pub fn shift(&self) -> RepeaterShift {
        RepeaterShift::from(self.byte(SHIFT))
    }

    /// Where the repeater is.
    #[must_use]
    pub fn position(&self) -> RepeaterPosition {
        let hemispheres = self.byte(HEMISPHERES);
        RepeaterPosition {
            accuracy: PositionAccuracy::from(self.byte(ACCURACY)),
            latitude: Latitude::from_stored(hemispheres & SOUTH != 0, self.field(LATITUDE)),
            longitude: Longitude::from_stored(hemispheres & WEST != 0, self.field(LONGITUDE)),
        }
    }

    /// The time zone.
    #[must_use]
    pub fn utc_offset(&self) -> UtcOffset {
        UtcOffset(self.byte(ZONE))
    }

    /// The world region, if it has one.
    #[must_use]
    pub fn region(&self) -> Option<RegionIndex> {
        Some(self.byte(REGION))
            .filter(|&raw| raw != NO_INDEX)
            .map(RegionIndex)
    }

    /// The country, if it has one.
    #[must_use]
    pub fn country(&self) -> Option<CountryIndex> {
        Some(self.byte(COUNTRY))
            .filter(|&raw| raw != NO_INDEX)
            .map(CountryIndex)
    }

    /// The group, if it has one.
    #[must_use]
    pub fn group(&self) -> Option<GroupIndex> {
        Some(self.half_word(GROUP))
            .filter(|&raw| raw != NO_GROUP)
            .map(GroupIndex)
    }

    /// The models that take the repeater.
    #[must_use]
    pub fn models(&self) -> RepeaterModels {
        let state = self.byte(STATE);
        RepeaterModels {
            th_d74a: state & TH_D74A != 0,
            th_d74e: state & TH_D74E != 0,
            th_d74: state & TH_D74 != 0,
        }
    }

    /// Change the name.
    pub fn set_name(&mut self, name: StoredText<REPEATER_TEXT_SIZE>) {
        self.put(NAME, name.as_bytes());
    }

    /// Change the sub name.
    pub fn set_sub_name(&mut self, sub_name: StoredText<REPEATER_TEXT_SIZE>) {
        self.put(SUB_NAME, sub_name.as_bytes());
    }

    /// Change the callsign of the repeater.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::MalformedCallsign`] for a callsign that is
    /// not graphic ASCII and spaces, filled with NUL. The record then stays as
    /// it was.
    pub fn set_callsign(&mut self, callsign: StoredCallsign) -> Result<(), RepeaterListError> {
        check_callsign(*callsign.as_bytes())?;
        self.put(CALLSIGN, callsign.as_bytes());
        Ok(())
    }

    /// Change the callsign of the gateway.
    ///
    /// # Errors
    ///
    /// As [`Self::set_callsign`].
    pub fn set_gateway(&mut self, gateway: StoredCallsign) -> Result<(), RepeaterListError> {
        check_callsign(*gateway.as_bytes())?;
        self.put(GATEWAY, gateway.as_bytes());
        Ok(())
    }

    /// Change the frequency on which the repeater transmits.
    pub fn set_frequency(&mut self, frequency: RepeaterFrequency) {
        self.put(FREQUENCY, &frequency.0.to_le_bytes());
    }

    /// Change how far away from it the repeater listens.
    pub fn set_offset(&mut self, offset: RepeaterFrequency) {
        self.put(OFFSET, &offset.0.to_le_bytes());
    }

    /// Change on which side of it the repeater listens.
    pub fn set_shift(&mut self, shift: RepeaterShift) {
        self.put(SHIFT, &[u8::from(shift)]);
    }

    /// Change where the repeater is.
    pub fn set_position(&mut self, position: RepeaterPosition) {
        let mut hemispheres = self.byte(HEMISPHERES) & !(SOUTH | WEST);
        if position.latitude.hemisphere() == LatitudeHemisphere::South {
            hemispheres |= SOUTH;
        }
        if position.longitude.hemisphere() == LongitudeHemisphere::West {
            hemispheres |= WEST;
        }
        self.put(LATITUDE, &position.latitude.coordinate().to_stored());
        self.put(LONGITUDE, &position.longitude.coordinate().to_stored());
        self.put(HEMISPHERES, &[hemispheres, u8::from(position.accuracy)]);
    }

    /// Change the time zone.
    pub fn set_utc_offset(&mut self, offset: UtcOffset) {
        self.put(ZONE, &[offset.0]);
    }

    /// Change the world region.
    pub fn set_region(&mut self, region: Option<RegionIndex>) {
        self.put(REGION, &[region.map_or(NO_INDEX, RegionIndex::get)]);
    }

    /// Change the country.
    pub fn set_country(&mut self, country: Option<CountryIndex>) {
        self.put(COUNTRY, &[country.map_or(NO_INDEX, CountryIndex::get)]);
    }

    /// Change the group.
    pub fn set_group(&mut self, group: Option<GroupIndex>) {
        self.put(
            GROUP,
            &group.map_or(NO_GROUP, GroupIndex::get).to_le_bytes(),
        );
    }

    /// Change the models that take the repeater.
    pub fn set_models(&mut self, models: RepeaterModels) {
        let mut state = self.byte(STATE) & !(TH_D74A | TH_D74E | TH_D74);
        for (on, bit) in [
            (models.th_d74a, TH_D74A),
            (models.th_d74e, TH_D74E),
            (models.th_d74, TH_D74),
        ] {
            if on {
                state |= bit;
            }
        }
        self.put(STATE, &[state]);
    }

    fn byte(&self, offset: usize) -> u8 {
        self.bytes.get(offset).copied().unwrap_or_default()
    }

    fn half_word(&self, offset: usize) -> u16 {
        u16::from_le_bytes(self.field(offset))
    }

    fn word(&self, offset: usize) -> u32 {
        u32::from_le_bytes(self.field(offset))
    }

    fn text_field(&self, offset: usize) -> [u8; REPEATER_TEXT_SIZE] {
        self.field(offset)
    }

    fn callsign_field(&self, offset: usize) -> [u8; CALLSIGN_SIZE] {
        self.field(offset)
    }

    fn field<const N: usize>(&self, offset: usize) -> [u8; N] {
        let mut field = [0; N];
        for (destination, source) in field.iter_mut().zip(self.bytes.iter().skip(offset)) {
            *destination = *source;
        }
        field
    }

    fn put(&mut self, offset: usize, value: &[u8]) {
        for (destination, source) in self.bytes.iter_mut().skip(offset).zip(value) {
            *destination = *source;
        }
    }
}

impl Linked for RepeaterRecord {
    fn links(&self) -> [Option<u16>; 2] {
        chain::pair_from(self.field(LINKS))
    }

    fn set_links(&mut self, links: [Option<u16>; 2]) {
        self.put(LINKS, &chain::pair_bytes(links));
    }
}

/// Whether a slot is marked as empty.
pub(super) fn is_empty_slot(stored: &[u8; REPEATER_RECORD_SIZE]) -> bool {
    stored
        .get(STATE)
        .is_some_and(|state| state & EMPTY_SLOT != 0)
}

/// Refuse what is not graphic ASCII and spaces, filled with NUL.
fn check_callsign(field: [u8; CALLSIGN_SIZE]) -> Result<(), RepeaterListError> {
    if StoredCallsign::from_bytes(field).is_padded_text() {
        Ok(())
    } else {
        Err(RepeaterListError::MalformedCallsign { bytes: field })
    }
}

/// The region, country or group with a stored number, unless it is the one that
/// stands for none.
fn index<R: PartialEq + Copy, T>(
    raw: R,
    none: R,
    new: impl FnOnce(R) -> Result<T, RepeaterListError>,
) -> Result<Option<T>, RepeaterListError> {
    if raw == none {
        Ok(None)
    } else {
        new(raw).map(Some)
    }
}
