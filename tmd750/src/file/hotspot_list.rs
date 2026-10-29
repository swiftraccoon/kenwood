//! The hotspot list file the radio exports to its microSD card (Menu 804,
//! Hotspot List Only) and imports (Menu 814).
//!
//! The file has the [`crate::file::tsv`] text form: the header
//! [`HOTSPOT_LIST_HEADER`], then one [`HotspotRow`] per stored hotspot
//! record in chain order. Its columns are the radio's repeater list file's
//! without the world-region, country, group and model columns. A row holds
//! every [`RepeaterRecord`] field that has a column, spelled as the radio's
//! repeater list export spells it: megahertz and minutes without trailing
//! fractional zeros (`434.32`, `5`, `41.97`), `+` or `-` for the shift,
//! `Approx.` or `Exact` for the position, `N`, `S`, `E` or `W`, and a UTC
//! offset as `+09:00`. Aux 1 and Aux 2 hold the voice codes of the record's
//! country and group. The other columns admit only the value every exported
//! record held: Lockout, Uplink Tone and Downlink Tone `Off`, Mode `Digital`
//! and an empty Aux 3; each such record held the same values in the record
//! bytes that have no column ([`HotspotRow::from_record`] lists them).
//!
//! These spellings were established on firmware 1.02, type `K,2,1`: rows
//! written from the 1,455 records of a stored repeater list equal, in every
//! hotspot column, the rows the radio exported for them. The radio exported
//! an empty hotspot list as exactly the header line; no populated hotspot
//! record has been exported, so a populated row is unverified. A row builds
//! no new record, whose bytes without a column have no established values;
//! [`HotspotRow::apply_to`] stores a row in a stored record.

use crate::error::ValidationError;
use crate::file::tsv::{self, ListColumn, ListFieldError, ListFileError, Row};
use crate::memory::StoredText;
use crate::memory::repeater_list::{
    PositionAccuracy, REPEATER_TEXT_SIZE, RepeaterFrequency, RepeaterList, RepeaterListKind,
    RepeaterNames, RepeaterPosition, RepeaterRecord, RepeaterShift, RepeaterSlot,
    UnnamedPositionAccuracy, UnnamedRepeaterShift, UtcOffset, VoiceCode,
};
use crate::types::{
    Coordinate, Latitude, LatitudeHemisphere, Longitude, LongitudeHemisphere, StoredCallsign,
};

#[cfg(test)]
#[path = "hotspot_list_tests.rs"]
mod tests;

/// The header line of the hotspot list file.
pub const HOTSPOT_LIST_HEADER: &str = "Callsign\tGateway\tLockout\tName\tSub Name\tFrequency\tShift\tOffset\tMode\tUplink Tone\tDownlink Tone\tPosition\tLat DD\tLat MM.mm\tN/S\tLon DDD\tLon MM.mm\tE/W\tTime Zone\tAux 1\tAux 2\tAux 3";

/// The file's columns, in order.
const COLUMNS: [ListColumn; 22] = [
    ListColumn::Callsign,
    ListColumn::Gateway,
    ListColumn::Lockout,
    ListColumn::Name,
    ListColumn::SubName,
    ListColumn::Frequency,
    ListColumn::Shift,
    ListColumn::Offset,
    ListColumn::Mode,
    ListColumn::UplinkTone,
    ListColumn::DownlinkTone,
    ListColumn::Position,
    ListColumn::LatitudeDegrees,
    ListColumn::LatitudeMinutes,
    ListColumn::LatitudeHemisphere,
    ListColumn::LongitudeDegrees,
    ListColumn::LongitudeMinutes,
    ListColumn::LongitudeHemisphere,
    ListColumn::TimeZone,
    ListColumn::Aux1,
    ListColumn::Aux2,
    ListColumn::Aux3,
];

/// The one Lockout, Uplink Tone and Downlink Tone spelling.
const OFF: &str = "Off";
/// The one Mode spelling.
const DIGITAL: &str = "Digital";
/// The Shift spellings.
const SHIFTS: [(&str, RepeaterShift); 2] =
    [("-", RepeaterShift::Minus), ("+", RepeaterShift::Plus)];
/// The Position spellings.
const ACCURACIES: [(&str, PositionAccuracy); 2] = [
    ("Approx.", PositionAccuracy::Approximate),
    ("Exact", PositionAccuracy::Exact),
];
/// The N/S spellings.
const LATITUDE_HEMISPHERES: [(&str, LatitudeHemisphere); 2] = [
    ("N", LatitudeHemisphere::North),
    ("S", LatitudeHemisphere::South),
];
/// The E/W spellings.
const LONGITUDE_HEMISPHERES: [(&str, LongitudeHemisphere); 2] = [
    ("E", LongitudeHemisphere::East),
    ("W", LongitudeHemisphere::West),
];

/// Record bytes without a column, as `(offset, mask, value)`: the bits
/// under `mask` held `value` in every record of the radio's repeater list
/// export, which spelled Lockout, Mode, both tones and Aux 3 as the row
/// does. Byte 64 is masked apart from its hemisphere bits, byte 75 apart
/// from its model bits 1 to 3 and its empty-slot bit 4.
const EXPORTED_STATE: [(usize, u8, u8); 5] = [
    (64, 0xF3, 0xF3),
    (68, 0xFF, 0xFF),
    (69, 0xFF, 0xFF),
    (74, 0xFF, 0x00),
    (75, 0xE1, 0xE0),
];

/// One row of the hotspot list file: the fields of a stored hotspot record
/// that have a column, and the voice codes of its country and group.
///
/// [`parse_hotspot_list`] and [`Self::from_record`] build rows; every row
/// has a shift of Minus or Plus, a position accuracy of Approximate or
/// Exact, and text without a double quote.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HotspotRow {
    callsign: StoredCallsign,
    gateway: StoredCallsign,
    name: StoredText<REPEATER_TEXT_SIZE>,
    sub_name: StoredText<REPEATER_TEXT_SIZE>,
    frequency: RepeaterFrequency,
    shift: RepeaterShift,
    offset: RepeaterFrequency,
    position: RepeaterPosition,
    utc_offset: UtcOffset,
    country_voice: VoiceCode,
    group_voice: VoiceCode,
}

impl HotspotRow {
    /// The row the radio's hotspot list file holds for `record`.
    ///
    /// Aux 1 and Aux 2 take the voice codes `names` holds for the record's
    /// country and group.
    ///
    /// # Errors
    ///
    /// Returns [`HotspotRowError::UnobservedByte`] when a record byte without
    /// a column holds bits other than every exported record held there:
    /// byte 64 `F3` apart from its hemisphere bits, bytes 68 and 69 `FF`,
    /// byte 74 zero, and byte 75 bit 0 clear with bits 5 to 7 set. Returns
    /// [`HotspotRowError::UnnamedShift`] or
    /// [`HotspotRowError::UnnamedAccuracy`] for a shift or accuracy byte
    /// without a spelling, [`HotspotRowError::NoCountry`] or
    /// [`HotspotRowError::NoGroup`] for a record naming no country or group,
    /// and [`HotspotRowError::Quote`] for text holding a double quote.
    pub fn from_record(
        record: &RepeaterRecord,
        names: &RepeaterNames,
    ) -> Result<Self, HotspotRowError> {
        let (country_voice, group_voice) = exported_voices(record, names)?;
        if let RepeaterShift::Unnamed(value) = record.shift() {
            return Err(HotspotRowError::UnnamedShift { value });
        }
        let position = record.position();
        if let PositionAccuracy::Unnamed(value) = position.accuracy {
            return Err(HotspotRowError::UnnamedAccuracy { value });
        }
        for (column, text) in [
            (ListColumn::Callsign, record.callsign().text()),
            (ListColumn::Gateway, record.gateway().text()),
            (ListColumn::Name, record.name().to_string()),
            (ListColumn::SubName, record.sub_name().to_string()),
        ] {
            if text.contains('"') {
                return Err(HotspotRowError::Quote { column });
            }
        }
        Ok(Self {
            callsign: record.callsign(),
            gateway: record.gateway(),
            name: record.name(),
            sub_name: record.sub_name(),
            frequency: record.frequency(),
            shift: record.shift(),
            offset: record.offset(),
            position,
            utc_offset: record.utc_offset(),
            country_voice,
            group_voice,
        })
    }

    /// Store the row's fields in `record`, a stored hotspot record, keeping
    /// every byte without a column.
    ///
    /// The record must be one [`Self::from_record`] admits apart from its
    /// shift, accuracy and text, which the row replaces, and its country and
    /// group must hold the row's voice codes. A refused row leaves the record
    /// unchanged. [`RepeaterList::from_records`] stores the edited records.
    ///
    /// # Errors
    ///
    /// Returns [`HotspotRowError::UnobservedByte`],
    /// [`HotspotRowError::NoCountry`] or [`HotspotRowError::NoGroup`] as
    /// [`Self::from_record`] does, and [`HotspotRowError::VoiceCode`] when a
    /// voice code differs from the one the record's country or group holds.
    pub fn apply_to(
        &self,
        record: &mut RepeaterRecord,
        names: &RepeaterNames,
    ) -> Result<(), HotspotRowError> {
        let (country_voice, group_voice) = exported_voices(record, names)?;
        for (column, row, stored) in [
            (ListColumn::Aux1, self.country_voice, country_voice),
            (ListColumn::Aux2, self.group_voice, group_voice),
        ] {
            if row != stored {
                return Err(HotspotRowError::VoiceCode {
                    column,
                    row,
                    stored,
                });
            }
        }
        let stored_form = |_malformed| unreachable!("a row's callsigns are stored forms");
        record
            .set_callsign(self.callsign)
            .unwrap_or_else(stored_form);
        record.set_gateway(self.gateway).unwrap_or_else(stored_form);
        record.set_name(self.name);
        record.set_sub_name(self.sub_name);
        record.set_frequency(self.frequency);
        record.set_shift(self.shift);
        record.set_offset(self.offset);
        record.set_position(self.position);
        record.set_utc_offset(self.utc_offset);
        Ok(())
    }

    /// The repeater callsign with its module letter.
    #[must_use]
    pub const fn callsign(&self) -> StoredCallsign {
        self.callsign
    }

    /// The gateway callsign.
    #[must_use]
    pub const fn gateway(&self) -> StoredCallsign {
        self.gateway
    }

    /// The name.
    #[must_use]
    pub const fn name(&self) -> StoredText<REPEATER_TEXT_SIZE> {
        self.name
    }

    /// The sub-name.
    #[must_use]
    pub const fn sub_name(&self) -> StoredText<REPEATER_TEXT_SIZE> {
        self.sub_name
    }

    /// The output frequency.
    #[must_use]
    pub const fn frequency(&self) -> RepeaterFrequency {
        self.frequency
    }

    /// The offset direction, Minus or Plus.
    #[must_use]
    pub const fn shift(&self) -> RepeaterShift {
        self.shift
    }

    /// The input offset.
    #[must_use]
    pub const fn offset(&self) -> RepeaterFrequency {
        self.offset
    }

    /// The position, its accuracy Approximate or Exact.
    #[must_use]
    pub const fn position(&self) -> RepeaterPosition {
        self.position
    }

    /// The UTC offset.
    #[must_use]
    pub const fn utc_offset(&self) -> UtcOffset {
        self.utc_offset
    }

    /// Aux 1: the voice code of the record's country.
    #[must_use]
    pub const fn country_voice(&self) -> VoiceCode {
        self.country_voice
    }

    /// Aux 2: the voice code of the record's group.
    #[must_use]
    pub const fn group_voice(&self) -> VoiceCode {
        self.group_voice
    }

    /// The row's fields in column order.
    fn fields(&self) -> [String; 22] {
        let latitude = self.position.latitude;
        let longitude = self.position.longitude;
        [
            self.callsign.text(),
            self.gateway.text(),
            OFF.to_owned(),
            self.name.to_string(),
            self.sub_name.to_string(),
            megahertz(self.frequency),
            spelling(&SHIFTS, self.shift).to_owned(),
            megahertz(self.offset),
            DIGITAL.to_owned(),
            OFF.to_owned(),
            OFF.to_owned(),
            spelling(&ACCURACIES, self.position.accuracy).to_owned(),
            latitude.coordinate().degrees().to_string(),
            minutes(latitude.coordinate()),
            spelling(&LATITUDE_HEMISPHERES, latitude.hemisphere()).to_owned(),
            longitude.coordinate().degrees().to_string(),
            minutes(longitude.coordinate()),
            spelling(&LONGITUDE_HEMISPHERES, longitude.hemisphere()).to_owned(),
            self.utc_offset.to_string(),
            self.country_voice.to_string(),
            self.group_voice.to_string(),
            String::new(),
        ]
    }
}

/// The rows of a hotspot list, in chain order.
///
/// # Errors
///
/// Returns [`HotspotRowError::NotHotspotList`] for the repeater list, and
/// [`HotspotRowError::Record`] naming the first record
/// [`HotspotRow::from_record`] refuses.
pub fn hotspot_rows(
    list: &RepeaterList,
    names: &RepeaterNames,
) -> Result<Vec<HotspotRow>, HotspotRowError> {
    if list.kind() != RepeaterListKind::Hotspot {
        return Err(HotspotRowError::NotHotspotList { kind: list.kind() });
    }
    list.iter()
        .map(|(slot, record)| {
            HotspotRow::from_record(record, names).map_err(|source| HotspotRowError::Record {
                slot,
                source: Box::new(source),
            })
        })
        .collect()
}

/// Read a hotspot list file.
///
/// # Errors
///
/// Returns the [`crate::file::tsv`] framing errors,
/// [`ListFileError::TooManyRows`] beyond the hotspot list's 30 records, and
/// [`ListFileError::Field`] for a field its column refuses:
/// [`ListFieldError::Spelling`] for text other than the spellings the module
/// documents, [`ListFieldError::Text`] for a name without a stored form,
/// [`ListFieldError::Validation`] for a callsign without one or a coordinate
/// outside its range, and [`ListFieldError::Repeater`] for a frequency,
/// offset, UTC offset or voice code outside its domain.
pub fn parse_hotspot_list(file: &[u8]) -> Result<Vec<HotspotRow>, ListFileError> {
    let rows = tsv::decode(file, HOTSPOT_LIST_HEADER, &COLUMNS)?;
    let capacity = RepeaterListKind::Hotspot.capacity();
    if rows.len() > usize::from(capacity) {
        return Err(ListFileError::TooManyRows {
            count: rows.len(),
            capacity,
        });
    }
    rows.iter().map(parse_row).collect()
}

/// The hotspot list file holding `rows`.
///
/// # Errors
///
/// Returns [`ListFileError::TooManyRows`] beyond the hotspot list's 30
/// records.
pub fn write_hotspot_list(rows: &[HotspotRow]) -> Result<Vec<u8>, ListFileError> {
    let capacity = RepeaterListKind::Hotspot.capacity();
    if rows.len() > usize::from(capacity) {
        return Err(ListFileError::TooManyRows {
            count: rows.len(),
            capacity,
        });
    }
    let fields: Vec<[String; 22]> = rows.iter().map(HotspotRow::fields).collect();
    tsv::encode(HOTSPOT_LIST_HEADER, &COLUMNS, &fields)
}

/// A stored record without a row in the radio's hotspot list file, or a row
/// a stored record cannot take.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HotspotRowError {
    /// Rows requested for a list other than the hotspot list.
    #[error("the {kind} list has no hotspot list file")]
    NotHotspotList {
        /// The list.
        kind: RepeaterListKind,
    },
    /// A record byte without a column holding bits no record of the radio's
    /// repeater list export held there.
    #[error(
        "record byte {offset} holds {value:#04X}, outside the state every exported record held"
    )]
    UnobservedByte {
        /// The byte's offset in the record.
        offset: usize,
        /// The stored byte.
        value: u8,
    },
    /// A shift byte other than Minus or Plus, which the radio's export never
    /// spelled.
    #[error("the shift byte {value} has no established spelling")]
    UnnamedShift {
        /// The stored byte.
        value: UnnamedRepeaterShift,
    },
    /// A position-accuracy byte other than Approximate or Exact, which the
    /// radio's export never spelled.
    #[error("the position accuracy byte {value} has no established spelling")]
    UnnamedAccuracy {
        /// The stored byte.
        value: UnnamedPositionAccuracy,
    },
    /// A record naming no country, whose Aux 1 spelling is not established.
    #[error("the record names no country, whose Aux 1 spelling is not established")]
    NoCountry,
    /// A record naming no group, whose Aux 2 spelling is not established.
    #[error("the record names no group, whose Aux 2 spelling is not established")]
    NoGroup,
    /// Text holding a double quote, which has no established form in the
    /// radio's list files.
    #[error("the {column} holds a double quote, which has no established form in list files")]
    Quote {
        /// The text's column.
        column: ListColumn,
    },
    /// A row's voice code other than the one the record's country or group
    /// holds.
    #[error(
        "the row's {column} {row_code:?} differs from {stored_code:?}, the code the record's table holds",
        row_code = row.as_str(),
        stored_code = stored.as_str()
    )]
    VoiceCode {
        /// [`ListColumn::Aux1`] or [`ListColumn::Aux2`].
        column: ListColumn,
        /// The row's code.
        row: VoiceCode,
        /// The code of the record's country or group.
        stored: VoiceCode,
    },
    /// A record of the list without a row.
    #[error("{slot}: {source}")]
    Record {
        /// The record's slot.
        slot: RepeaterSlot,
        /// Why the record has no row.
        source: Box<Self>,
    },
}

/// Check that `record`'s bytes without a column are in the exported state
/// and name a country and group, and return their voice codes.
fn exported_voices(
    record: &RepeaterRecord,
    names: &RepeaterNames,
) -> Result<(VoiceCode, VoiceCode), HotspotRowError> {
    let bytes = record.to_bytes();
    for (offset, mask, expected) in EXPORTED_STATE {
        let value = bytes.get(offset).copied().unwrap_or_default();
        if value & mask != expected {
            return Err(HotspotRowError::UnobservedByte { offset, value });
        }
    }
    let country = record.country().ok_or(HotspotRowError::NoCountry)?;
    let group = record.group().ok_or(HotspotRowError::NoGroup)?;
    Ok((*names.country_voice(country), *names.group_voice(group)))
}

/// The row a line of the file spells.
fn parse_row(row: &Row<22>) -> Result<HotspotRow, ListFileError> {
    let [
        callsign,
        gateway,
        lockout,
        name,
        sub_name,
        frequency,
        shift,
        offset,
        mode,
        uplink_tone,
        downlink_tone,
        position,
        latitude_degrees,
        latitude_minutes,
        latitude_hemisphere,
        longitude_degrees,
        longitude_minutes,
        longitude_hemisphere,
        time_zone,
        aux_1,
        aux_2,
        aux_3,
    ] = &row.fields;
    for (column, text, admitted) in [
        (ListColumn::Lockout, lockout, OFF),
        (ListColumn::Mode, mode, DIGITAL),
        (ListColumn::UplinkTone, uplink_tone, OFF),
        (ListColumn::DownlinkTone, downlink_tone, OFF),
        (ListColumn::Aux3, aux_3, ""),
    ] {
        spelled(row, column, text, &[(admitted, ())])?;
    }
    let shift = spelled(row, ListColumn::Shift, shift, &SHIFTS)?;
    let accuracy = spelled(row, ListColumn::Position, position, &ACCURACIES)?;
    let latitude_hemisphere = spelled(
        row,
        ListColumn::LatitudeHemisphere,
        latitude_hemisphere,
        &LATITUDE_HEMISPHERES,
    )?;
    let longitude_hemisphere = spelled(
        row,
        ListColumn::LongitudeHemisphere,
        longitude_hemisphere,
        &LONGITUDE_HEMISPHERES,
    )?;
    let latitude = Angle::parse(
        row,
        (ListColumn::LatitudeDegrees, latitude_degrees),
        (ListColumn::LatitudeMinutes, latitude_minutes),
    )?;
    let longitude = Angle::parse(
        row,
        (ListColumn::LongitudeDegrees, longitude_degrees),
        (ListColumn::LongitudeMinutes, longitude_minutes),
    )?;
    let utc_minutes = time_zone_minutes(time_zone)
        .ok_or_else(|| row.refused(ListColumn::TimeZone, time_zone, ListFieldError::Spelling))?;
    Ok(HotspotRow {
        callsign: StoredCallsign::new(callsign)
            .map_err(|source| row.refused(ListColumn::Callsign, callsign, source))?,
        gateway: StoredCallsign::new(gateway)
            .map_err(|source| row.refused(ListColumn::Gateway, gateway, source))?,
        name: StoredText::new(name)
            .map_err(|source| row.refused(ListColumn::Name, name, source))?,
        sub_name: StoredText::new(sub_name)
            .map_err(|source| row.refused(ListColumn::SubName, sub_name, source))?,
        frequency: RepeaterFrequency::from_mhz_str(frequency)
            .map_err(|source| row.refused(ListColumn::Frequency, frequency, source))?,
        shift,
        offset: RepeaterFrequency::from_mhz_str(offset)
            .map_err(|source| row.refused(ListColumn::Offset, offset, source))?,
        position: RepeaterPosition {
            accuracy,
            latitude: Latitude::new(latitude_hemisphere, latitude.coordinate)
                .map_err(|source| latitude.out_of_range(row, source))?,
            longitude: Longitude::new(longitude_hemisphere, longitude.coordinate)
                .map_err(|source| longitude.out_of_range(row, source))?,
        },
        utc_offset: UtcOffset::from_minutes(utc_minutes)
            .map_err(|source| row.refused(ListColumn::TimeZone, time_zone, source))?,
        country_voice: VoiceCode::new(aux_1)
            .map_err(|source| row.refused(ListColumn::Aux1, aux_1, source))?,
        group_voice: VoiceCode::new(aux_2)
            .map_err(|source| row.refused(ListColumn::Aux2, aux_2, source))?,
    })
}

/// A parsed latitude or longitude before its hemisphere bound, with the
/// degree field that bound refers to.
struct Angle<'a> {
    coordinate: Coordinate,
    degrees: (ListColumn, &'a str),
}

impl<'a> Angle<'a> {
    /// Parse whole degrees (one to three digits) and minutes (one or two
    /// digits, then up to four fractional digits).
    fn parse(
        row: &Row<22>,
        degrees: (ListColumn, &'a str),
        minutes: (ListColumn, &str),
    ) -> Result<Self, ListFileError> {
        let (degree_column, degree_text) = degrees;
        let (minute_column, minute_text) = minutes;
        let whole = digits(degree_text, 3)
            .ok_or_else(|| row.refused(degree_column, degree_text, ListFieldError::Spelling))?;
        let (minute, ten_thousandths) = minutes_value(minute_text)
            .ok_or_else(|| row.refused(minute_column, minute_text, ListFieldError::Spelling))?;
        let coordinate = Coordinate::new(whole, minute, ten_thousandths)
            .map_err(|source| row.refused(minute_column, minute_text, source))?;
        Ok(Self {
            coordinate,
            degrees,
        })
    }

    /// The refusal of a degree field beyond its hemisphere's bound.
    fn out_of_range(&self, row: &Row<22>, source: ValidationError) -> ListFileError {
        let (column, text) = self.degrees;
        row.refused(column, text, source)
    }
}

/// The value `text` spells among `spellings`.
fn spelled<T: Copy>(
    row: &Row<22>,
    column: ListColumn,
    text: &str,
    spellings: &[(&str, T)],
) -> Result<T, ListFileError> {
    spellings
        .iter()
        .find(|(spelling, _)| *spelling == text)
        .map(|(_, value)| *value)
        .ok_or_else(|| row.refused(column, text, ListFieldError::Spelling))
}

/// The spelling of `value` among `spellings`, which a row's value always
/// has.
fn spelling<T: Copy + PartialEq>(spellings: &[(&'static str, T)], value: T) -> &'static str {
    spellings
        .iter()
        .find(|(_, spelled)| *spelled == value)
        .map_or_else(
            || unreachable!("a row holds only values with a spelling"),
            |(spelling, _)| *spelling,
        )
}

/// Megahertz without trailing fractional zeros: `434.32`, `5`, `0.6`.
fn megahertz(frequency: RepeaterFrequency) -> String {
    let hertz = frequency.hertz();
    decimal(hertz / 1_000_000, hertz % 1_000_000, 6)
}

/// Minutes without trailing fractional zeros: `41.97`, `12`.
fn minutes(coordinate: Coordinate) -> String {
    decimal(
        u32::from(coordinate.minutes()),
        u32::from(coordinate.ten_thousandths()),
        4,
    )
}

/// `whole` and a `places`-digit `fraction`, without trailing fractional
/// zeros or an empty fraction.
fn decimal(whole: u32, fraction: u32, places: usize) -> String {
    let padded = format!("{fraction:0places$}");
    let fraction = padded.trim_end_matches('0');
    if fraction.is_empty() {
        whole.to_string()
    } else {
        format!("{whole}.{fraction}")
    }
}

/// One to `most` decimal digits.
fn digits<T: std::str::FromStr>(text: &str, most: usize) -> Option<T> {
    if (1..=most).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit()) {
        text.parse().ok()
    } else {
        None
    }
}

/// Whole minutes (one or two digits) and up to four fractional digits, as
/// minutes and ten-thousandths of a minute.
fn minutes_value(text: &str) -> Option<(u8, u16)> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let minute = digits(whole, 2)?;
    if !text.contains('.') {
        return Some((minute, 0));
    }
    let scaled: u16 = digits(fraction, 4)?;
    let places = u32::try_from(fraction.len()).ok()?;
    Some((minute, scaled * 10_u16.pow(4 - places)))
}

/// `+HH:MM` or `-HH:MM` as minutes east of UTC.
fn time_zone_minutes(text: &str) -> Option<i16> {
    let (sign, clock) = if let Some(clock) = text.strip_prefix('+') {
        (1, clock)
    } else {
        (-1, text.strip_prefix('-')?)
    };
    let (hours, minutes) = clock.split_once(':')?;
    let hours: i16 = digits(hours, 2).filter(|_| hours.len() == 2)?;
    let minutes: i16 =
        digits(minutes, 2).filter(|&value: &i16| minutes.len() == 2 && value < 60)?;
    Some(sign * (hours * 60 + minutes))
}
