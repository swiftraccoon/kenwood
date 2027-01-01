//! A stored repeater or hotspot.

use super::fields::{
    CountryIndex, GroupIndex, PositionAccuracy, RegionIndex, RepeaterFrequency, RepeaterMode,
    RepeaterModels, RepeaterOffset, RepeaterPlace, RepeaterPosition, RepeaterShift, UtcOffset,
};
use super::{REPEATER_RECORD_SIZE, REPEATER_TEXT_SIZE, RepeaterListError};
use crate::memory::StoredText;
use crate::memory::chain::{Linked, NO_LINKS};
use crate::types::{
    DstarCallsign, Latitude, LatitudeHemisphere, Longitude, LongitudeHemisphere, StoredCallsign,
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
const MODE: usize = 74;
const STATE: usize = 75;

const SOUTH: u8 = 0x04;
const WEST: u8 = 0x08;
const LOCKED_OUT: u8 = 0x01;
const TH_D74: u8 = 0x02;
const TH_D74E: u8 = 0x04;
const TH_D74A: u8 = 0x08;
const EMPTY: u8 = 0x10;

/// The stored accuracy of a record without a position.
const NO_POSITION: u8 = 0;
const NO_INDEX: u8 = 0xFF;
const NO_GROUP: u16 = 0xFFFF;

/// A slot without a record, as the radio leaves it.
const EMPTY_SLOT: [u8; REPEATER_RECORD_SIZE] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, //
    0xFB, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0xF0, 0xFF, 0xFF, 0xFF, 0xFF,
];

/// A record without a callsign and a frequency, in the form that the radio
/// gives to one from a list file: no texts, position and place, UTC, digital,
/// for all models.
const NEW_RECORD: [u8; REPEATER_RECORD_SIZE] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, //
    0xF3, 0, 56, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0xEE, 0xFF, 0xFF, 0xFF, 0xFF,
];

/// A repeater, or a hotspot.
///
/// ```
/// use kenwood_tmd750::memory::StoredText;
/// use kenwood_tmd750::memory::repeater_list::{RepeaterFrequency, RepeaterRecord};
/// use kenwood_tmd750::types::DstarCallsign;
///
/// let mut hotspot = RepeaterRecord::hotspot(
///     DstarCallsign::with_module("W1AW", 'B')?,
///     RepeaterFrequency::from_mhz_str("433.6125")?,
/// );
/// hotspot.set_gateway(Some(DstarCallsign::with_module("W1AW", 'G')?));
/// hotspot.set_name(StoredText::new("At home")?);
/// assert_eq!(hotspot.position(), None);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// A change keeps every other byte that the slot of the record holds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepeaterRecord {
    /// What the slot holds, with [`NO_LINKS`] at the end. The constructors and the
    /// setters see to it that every `read_` function finds its field in order.
    bytes: [u8; REPEATER_RECORD_SIZE],
}

impl RepeaterRecord {
    /// A hotspot that listens on the frequency on which it transmits.
    ///
    /// It has no name, gateway and position, and is not locked out. A hotspot that
    /// passes calls on needs its gateway; [`Self::set_gateway`] says which one.
    #[must_use]
    pub fn hotspot(callsign: DstarCallsign, frequency: RepeaterFrequency) -> Self {
        let mut record = Self { bytes: NEW_RECORD };
        record.set_callsign(callsign);
        record.put(FREQUENCY, &frequency.as_hz().to_le_bytes());
        record
    }

    /// A repeater that transmits on `frequency`, listens `offset` away from it, and
    /// is listed at `place`.
    ///
    /// It has no name, gateway and position, its time zone is UTC, and it is not
    /// locked out.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::OffsetTooLarge`] for an offset above
    /// [`RepeaterFrequency::max_offset`].
    pub fn repeater(
        callsign: DstarCallsign,
        frequency: RepeaterFrequency,
        shift: RepeaterShift,
        offset: RepeaterOffset,
        place: RepeaterPlace,
    ) -> Result<Self, RepeaterListError> {
        let mut record = Self::hotspot(callsign, frequency);
        record.set_shift(shift);
        record.set_offset(offset)?;
        record.set_place(Some(place));
        Ok(record)
    }

    /// The record that a slot holds, or `None` for an empty slot.
    ///
    /// The last four bytes, the slots before and after it, belong to the list. They
    /// are no part of the record.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::MalformedCallsign`],
    /// [`RepeaterListError::Frequency`], [`RepeaterListError::Offset`],
    /// [`RepeaterListError::OffsetTooLarge`], [`RepeaterListError::UnknownValue`],
    /// [`RepeaterListError::Position`] and [`RepeaterListError::IndexOutOfRange`]
    /// for a field that is none of the values of its type.
    pub fn from_bytes(
        bytes: [u8; REPEATER_RECORD_SIZE],
    ) -> Result<Option<Self>, RepeaterListError> {
        if Self::is_empty_slot(&bytes) {
            Ok(None)
        } else {
            Self::from_slot(bytes).map(Some)
        }
    }

    /// What the slot of the record holds, with `0xFFFF` for the slots before and
    /// after it.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; REPEATER_RECORD_SIZE] {
        self.bytes
    }

    /// The name.
    ///
    /// A list file for the card can leave half a character at the end of a name.
    /// That is left out here, and stored until the name is changed.
    #[must_use]
    pub fn name(&self) -> StoredText<REPEATER_TEXT_SIZE> {
        StoredText::start_of(self.field(NAME))
    }

    /// The sub name, of which the same holds.
    #[must_use]
    pub fn sub_name(&self) -> StoredText<REPEATER_TEXT_SIZE> {
        StoredText::start_of(self.field(SUB_NAME))
    }

    /// The callsign of the repeater with its module, such as `W1AW   B`. A radio
    /// shows it as RPT1.
    #[must_use]
    pub fn callsign(&self) -> DstarCallsign {
        checked(self.read_callsign())
    }

    /// The callsign of the gateway, such as `W1AW   G`, or `None` for one without.
    /// A radio shows it as RPT2.
    #[must_use]
    pub fn gateway(&self) -> Option<DstarCallsign> {
        checked(self.read_gateway())
    }

    /// The frequency on which the repeater transmits.
    #[must_use]
    pub fn frequency(&self) -> RepeaterFrequency {
        checked(self.read_frequency())
    }

    /// How far away from it the repeater listens, unless [`Self::shift`] is
    /// [`RepeaterShift::Off`].
    #[must_use]
    pub fn offset(&self) -> RepeaterOffset {
        checked(self.read_offset())
    }

    /// On which side of it the repeater listens.
    #[must_use]
    pub fn shift(&self) -> RepeaterShift {
        checked(self.read_shift())
    }

    /// The mode.
    #[must_use]
    pub fn mode(&self) -> RepeaterMode {
        checked(self.read_mode())
    }

    /// Where the repeater is, if that is known.
    #[must_use]
    pub fn position(&self) -> Option<RepeaterPosition> {
        checked(self.read_position())
    }

    /// The time zone.
    #[must_use]
    pub fn utc_offset(&self) -> UtcOffset {
        checked(self.read_utc_offset())
    }

    /// Where the radio lists the repeater. The radio does not use the place of a
    /// hotspot: `None` in one from a list file, and the first region, country and
    /// group in one that was made at the radio.
    #[must_use]
    pub fn place(&self) -> Option<RepeaterPlace> {
        checked(self.read_place())
    }

    /// Whether the DR scan passes over the repeater.
    #[must_use]
    #[doc(alias = "Repeater Lockout")]
    pub fn is_locked_out(&self) -> bool {
        self.byte(STATE) & LOCKED_OUT != 0
    }

    /// The radios that take the repeater from a list file.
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
    pub fn set_callsign(&mut self, callsign: DstarCallsign) {
        self.put(CALLSIGN, &callsign.to_bytes());
    }

    /// Change the callsign of the gateway.
    ///
    /// It is the callsign of the repeater with the module `G`. A hotspot can also
    /// have [`DstarCallsign::DIRECT`] for both.
    pub fn set_gateway(&mut self, gateway: Option<DstarCallsign>) {
        self.put(
            GATEWAY,
            &gateway.map_or([0; DstarCallsign::MAX_LEN], DstarCallsign::to_bytes),
        );
    }

    /// Change the frequency on which the repeater transmits.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::OffsetTooLarge`] when the offset is above
    /// [`RepeaterFrequency::max_offset`], and leaves the record as it was. To
    /// change both, set the offset to [`RepeaterOffset::ZERO`] first.
    pub fn set_frequency(&mut self, frequency: RepeaterFrequency) -> Result<(), RepeaterListError> {
        check_offset(frequency, self.offset())?;
        self.put(FREQUENCY, &frequency.as_hz().to_le_bytes());
        Ok(())
    }

    /// Change how far away from its frequency the repeater listens.
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::OffsetTooLarge`] for an offset above
    /// [`RepeaterFrequency::max_offset`], and leaves the record as it was.
    pub fn set_offset(&mut self, offset: RepeaterOffset) -> Result<(), RepeaterListError> {
        check_offset(self.frequency(), offset)?;
        self.put(OFFSET, &offset.as_hz().to_le_bytes());
        Ok(())
    }

    /// Change on which side of its frequency the repeater listens.
    pub fn set_shift(&mut self, shift: RepeaterShift) {
        self.put(SHIFT, &[shift.to_stored()]);
    }

    /// Change the mode. The DR mode of the radio passes over a repeater that is not
    /// [`RepeaterMode::Digital`].
    pub fn set_mode(&mut self, mode: RepeaterMode) {
        self.put(MODE, &[mode.to_stored()]);
    }

    /// Change where the repeater is.
    pub fn set_position(&mut self, position: Option<RepeaterPosition>) {
        let mut hemispheres = self.byte(HEMISPHERES) & !(SOUTH | WEST);
        let mut accuracy = NO_POSITION;
        let (mut latitude, mut longitude) = ([0xFF; 4], [0xFF; 4]);
        if let Some(position) = position {
            accuracy = position.accuracy.to_stored();
            latitude = position.latitude.coordinate().to_stored();
            longitude = position.longitude.coordinate().to_stored();
            if position.latitude.hemisphere() == LatitudeHemisphere::South {
                hemispheres |= SOUTH;
            }
            if position.longitude.hemisphere() == LongitudeHemisphere::West {
                hemispheres |= WEST;
            }
        }
        self.put(LATITUDE, &latitude);
        self.put(LONGITUDE, &longitude);
        self.put(HEMISPHERES, &[hemispheres, accuracy]);
    }

    /// Change the time zone.
    pub fn set_utc_offset(&mut self, offset: UtcOffset) {
        self.put(ZONE, &[offset.to_stored()]);
    }

    /// Change where the radio lists the repeater. A hotspot needs no place. With a
    /// repeater without one, the radio cannot write its list file (Menu 802).
    pub fn set_place(&mut self, place: Option<RepeaterPlace>) {
        let region = place.map_or(NO_INDEX, |place| place.region.get());
        let country = place.map_or(NO_INDEX, |place| place.country.get());
        let group = place.map_or(NO_GROUP, |place| place.group.get());
        self.put(REGION, &[region, country]);
        self.put(GROUP, &group.to_le_bytes());
    }

    /// Change whether the DR scan passes over the repeater.
    pub fn set_locked_out(&mut self, locked_out: bool) {
        self.set_state(LOCKED_OUT, locked_out);
    }

    /// Change the radios that take the repeater from a list file.
    pub fn set_models(&mut self, models: RepeaterModels) {
        self.set_state(TH_D74A, models.th_d74a);
        self.set_state(TH_D74E, models.th_d74e);
        self.set_state(TH_D74, models.th_d74);
    }

    /// The callsigns of repeater and gateway as they are stored, for a list file.
    pub(in crate::memory) fn stored_callsigns(&self) -> [StoredCallsign; 2] {
        [CALLSIGN, GATEWAY].map(|offset| StoredCallsign::from_bytes(self.field(offset)))
    }

    fn read_callsign(&self) -> Result<DstarCallsign, RepeaterListError> {
        self.callsign_at(CALLSIGN, "callsign")
    }

    fn read_gateway(&self) -> Result<Option<DstarCallsign>, RepeaterListError> {
        let stored: [u8; DstarCallsign::MAX_LEN] = self.field(GATEWAY);
        if stored.iter().all(|&byte| byte == 0 || byte == b' ') {
            return Ok(None);
        }
        self.callsign_at(GATEWAY, "gateway").map(Some)
    }

    fn callsign_at(
        &self,
        offset: usize,
        field: &'static str,
    ) -> Result<DstarCallsign, RepeaterListError> {
        let bytes = self.field(offset);
        DstarCallsign::try_from(StoredCallsign::from_bytes(bytes))
            .map_err(|_refused| RepeaterListError::MalformedCallsign { field, bytes })
    }

    fn read_frequency(&self) -> Result<RepeaterFrequency, RepeaterListError> {
        RepeaterFrequency::new(u32::from_le_bytes(self.field(FREQUENCY)))
    }

    fn read_offset(&self) -> Result<RepeaterOffset, RepeaterListError> {
        RepeaterOffset::new(u32::from_le_bytes(self.field(OFFSET)))
    }

    fn read_shift(&self) -> Result<RepeaterShift, RepeaterListError> {
        RepeaterShift::from_stored(self.byte(SHIFT))
    }

    fn read_mode(&self) -> Result<RepeaterMode, RepeaterListError> {
        RepeaterMode::from_stored(self.byte(MODE))
    }

    fn read_position(&self) -> Result<Option<RepeaterPosition>, RepeaterListError> {
        let accuracy = self.byte(ACCURACY);
        if accuracy == NO_POSITION {
            return Ok(None);
        }
        let hemispheres = self.byte(HEMISPHERES);
        Ok(Some(RepeaterPosition {
            accuracy: PositionAccuracy::from_stored(accuracy)?,
            latitude: Latitude::try_from_stored(hemispheres & SOUTH != 0, self.field(LATITUDE))?,
            longitude: Longitude::try_from_stored(hemispheres & WEST != 0, self.field(LONGITUDE))?,
        }))
    }

    fn read_utc_offset(&self) -> Result<UtcOffset, RepeaterListError> {
        UtcOffset::from_stored(self.byte(ZONE))
    }

    fn read_place(&self) -> Result<Option<RepeaterPlace>, RepeaterListError> {
        let (region, country) = (self.byte(REGION), self.byte(COUNTRY));
        let group = u16::from_le_bytes(self.field(GROUP));
        if region == NO_INDEX || country == NO_INDEX || group == NO_GROUP {
            return Ok(None);
        }
        Ok(Some(RepeaterPlace {
            region: RegionIndex::new(region)?,
            country: CountryIndex::new(country)?,
            group: GroupIndex::new(group)?,
        }))
    }

    fn set_state(&mut self, bit: u8, on: bool) {
        let others = self.byte(STATE) & !bit;
        self.put(STATE, &[if on { others | bit } else { others }]);
    }

    fn byte(&self, offset: usize) -> u8 {
        self.bytes.get(offset).copied().unwrap_or_default()
    }

    fn field<const N: usize>(&self, offset: usize) -> [u8; N] {
        let field = self.bytes.get(offset..).and_then(<[u8]>::first_chunk);
        field.copied().unwrap_or([0; N])
    }

    fn put(&mut self, offset: usize, value: &[u8]) {
        for (stored, new) in self.bytes.iter_mut().skip(offset).zip(value) {
            *stored = *new;
        }
    }
}

impl Linked<REPEATER_RECORD_SIZE> for RepeaterRecord {
    type Error = RepeaterListError;

    const EMPTY_SLOT: [u8; REPEATER_RECORD_SIZE] = EMPTY_SLOT;

    fn is_empty_slot(stored: &[u8; REPEATER_RECORD_SIZE]) -> bool {
        stored.get(STATE).is_some_and(|state| state & EMPTY != 0)
    }

    fn from_slot(mut stored: [u8; REPEATER_RECORD_SIZE]) -> Result<Self, Self::Error> {
        if let Some(links) = stored.last_chunk_mut() {
            *links = NO_LINKS;
        }
        let record = Self { bytes: stored };
        let _callsign = record.read_callsign()?;
        let _gateway = record.read_gateway()?;
        check_offset(record.read_frequency()?, record.read_offset()?)?;
        let _shift = record.read_shift()?;
        let _mode = record.read_mode()?;
        let _position = record.read_position()?;
        let _utc_offset = record.read_utc_offset()?;
        let _place = record.read_place()?;
        Ok(record)
    }

    fn to_slot(&self) -> [u8; REPEATER_RECORD_SIZE] {
        self.bytes
    }
}

/// Refuse an offset that a repeater on this frequency cannot have.
fn check_offset(
    frequency: RepeaterFrequency,
    offset: RepeaterOffset,
) -> Result<(), RepeaterListError> {
    if offset <= frequency.max_offset() {
        Ok(())
    } else {
        Err(RepeaterListError::OffsetTooLarge { offset, frequency })
    }
}

/// The value of a field that [`RepeaterRecord::from_bytes`] or a setter has
/// checked.
fn checked<T>(field: Result<T, RepeaterListError>) -> T {
    field.unwrap_or_else(|_| unreachable!("a record holds nothing that was not checked"))
}
