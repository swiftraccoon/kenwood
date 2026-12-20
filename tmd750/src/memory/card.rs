//! The lists of the memory as files of the microSD card, and back.
//!
//! The radio exports the lists to files and imports them. The crate
//! `kenwood-card` reads and writes these files, and here its rows meet what the
//! radio stores:
//!
//! | List | Export, import | To the card | From the card |
//! |---|---|---|---|
//! | Repeaters | Menus 802, 812 | [`to_repeater_list`], [`to_repeater_row`] | [`apply_repeater_row`] |
//! | Callsigns | Menus 803, 813 | [`CallsignList::to_card`] | [`CallsignList::from_card`] |
//! | Hotspots | Menus 804, 814 | [`to_hotspot_list`], [`to_hotspot_row`] | [`apply_hotspot_row`] |
//!
//! A row of the hotspot or repeater list says nothing about some bytes of a
//! record, so it goes into a record that is there already.
//! [`RepeaterList::from_records`] makes a list of the changed records.
//!
//! On firmware 1.02, type `K,2,1`, the file made from the 1,455 records of a
//! stored repeater list was the one that the radio exported, byte for byte. All
//! of its rows had `Lockout` and both tones `Off`, `Mode` `Digital` and an
//! empty `Aux 3`, and all of the records held the same values in the bytes
//! without a column. What the radio writes for a record with other values there
//! is unknown, so such a record has no row. The radio has exported no hotspot
//! list with records in it, so the form of a hotspot row is unverified.
//!
//! How the radio writes a double quote is unverified as well. A text that has
//! one is refused in both directions.
//!
//! [`to_hotspot_list`]: RepeaterList::to_hotspot_list
//! [`to_hotspot_row`]: RepeaterRecord::to_hotspot_row
//! [`to_repeater_list`]: RepeaterList::to_repeater_list
//! [`to_repeater_row`]: RepeaterRecord::to_repeater_row
//! [`apply_hotspot_row`]: RepeaterRecord::apply_hotspot_row
//! [`apply_repeater_row`]: RepeaterRecord::apply_repeater_row

use kenwood_card::callsign_list::{self as card_callsigns, CallsignRow, ListText};
use kenwood_card::repeater_list as card;
use kenwood_card::{CardText, Field, FieldValue, Unrecognized, ValueError};

use crate::memory::StoredText;
use crate::memory::callsign_list::{CallsignEntry, CallsignList};
use crate::memory::repeater_list::{
    PositionAccuracy, RepeaterFrequency, RepeaterList, RepeaterListKind, RepeaterModels,
    RepeaterNames, RepeaterPosition, RepeaterRecord, RepeaterShift, RepeaterSlot, UtcOffset,
};
use crate::types::{
    Coordinate, Latitude, LatitudeHemisphere, Longitude, LongitudeHemisphere, StoredCallsign,
};

#[cfg(test)]
#[path = "card_tests.rs"]
mod tests;

/// The bytes of a record without a column, as offset, mask and value: under the
/// mask, every record that the radio has exported held this value. The other
/// bits of byte 64 are the sides of the earth, those of byte 75 the models and
/// the mark of an empty slot.
const WITHOUT_COLUMN: [(usize, u8, u8); 5] = [
    (64, 0xF3, 0xF3),
    (68, 0xFF, 0xFF),
    (69, 0xFF, 0xFF),
    (74, 0xFF, 0x00),
    (75, 0xE1, 0xE0),
];
/// The place of the position's accuracy in a record.
const ACCURACY: usize = 65;
/// The place of the shift in a record.
const SHIFT: usize = 67;

/// The only known text of `Lockout` and of both tones.
const OFF: &str = card::Switch::Off.as_str();

const WITHOUT_QUOTES: &str = "text without double quotes";
const IN_16_BYTES: &str = "text that the radio can store in 16 bytes";
const IN_32_BYTES: &str = "text that the radio can store in 32 bytes";

impl CallsignList {
    /// The list as a file for the microSD card, which the radio imports with Menu
    /// 813. It has the form of the file that the radio exports with Menu 803.
    ///
    /// ```
    /// use kenwood_tmd750::memory::Configuration;
    /// use kenwood_tmd750::memory::callsign_list::CallsignList;
    ///
    /// fn callsign_file(memory: &Configuration) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    ///     Ok(CallsignList::read(memory)?.to_card()?.to_bytes()?)
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`kenwood_card::Error::Unrecognized`] for the first text with a
    /// double quote, with the line that its entry would have.
    pub fn to_card(&self) -> Result<card_callsigns::CallsignList, kenwood_card::Error> {
        let rows = (2..).zip(self).map(|(line, (_slot, entry))| {
            let row = callsign_row(entry);
            row.map_err(|refused| refused.in_line(line))
        });
        card_callsigns::CallsignList::new(rows.collect::<Result<_, _>>()?)
    }

    /// The list that a file of the microSD card holds, with its rows in the slots
    /// from 0 on.
    ///
    /// # Errors
    ///
    /// Returns [`kenwood_card::Error::Unrecognized`] for the first cell that the
    /// radio cannot store: a name or memo that is no [`StoredText`] of 16 or 32
    /// bytes, a callsign of more than eight characters or with a character that is
    /// not in ASCII, or a cell with a double quote.
    pub fn from_card(list: &card_callsigns::CallsignList) -> Result<Self, kenwood_card::Error> {
        let entries = (2..).zip(list.rows()).map(|(line, row)| {
            let entry = callsign_entry(row);
            entry.map_err(|refused| refused.in_line(line))
        });
        let entries = entries.collect::<Result<_, _>>()?;
        Ok(Self::from_entries(entries)
            .unwrap_or_else(|_| unreachable!("a file has no more rows than the list has slots")))
    }
}

impl TryFrom<&CallsignList> for card_callsigns::CallsignList {
    type Error = kenwood_card::Error;

    fn try_from(list: &CallsignList) -> Result<Self, Self::Error> {
        list.to_card()
    }
}

impl TryFrom<&card_callsigns::CallsignList> for CallsignList {
    type Error = kenwood_card::Error;

    fn try_from(list: &card_callsigns::CallsignList) -> Result<Self, Self::Error> {
        Self::from_card(list)
    }
}

fn callsign_row(entry: &CallsignEntry) -> Result<CallsignRow, Refused> {
    Ok(CallsignRow {
        name: cell_text("Name", &entry.name().to_string())?,
        callsign: Field::new(cell_text("Callsign", &entry.callsign().text())?),
        memo: cell_text("Memo", &entry.memo().to_string())?,
    })
}

fn callsign_entry(row: &CallsignRow) -> Result<CallsignEntry, Refused> {
    let entry = CallsignEntry::new(
        stored_text("Name", unquoted("Name", &row.name)?, IN_16_BYTES)?,
        stored_callsign("Callsign", row.callsign.text())?,
        stored_text("Memo", unquoted("Memo", &row.memo)?, IN_32_BYTES)?,
    );
    Ok(entry.unwrap_or_else(|_| unreachable!("a new callsign has the form of a stored one")))
}

/// A text that stands in the file without double quotes around it.
fn unquoted<'a>(column: &'static str, text: &'a ListText) -> Result<&'a str, Refused> {
    if text.is_quoted() {
        return Err(Refused::new(column, text.as_str(), WITHOUT_QUOTES));
    }
    Ok(text.as_str())
}

impl RepeaterList {
    /// The hotspot list as a file for the microSD card, which the radio imports
    /// with Menu 814.
    ///
    /// The rows are in the order of the list. `names` has the voice codes of their
    /// countries and groups. No such file has been compared with one of the radio:
    /// see the [module](crate::memory::card).
    ///
    /// ```
    /// use kenwood_tmd750::memory::Configuration;
    /// use kenwood_tmd750::memory::repeater_list::{
    ///     RepeaterList, RepeaterListKind, RepeaterNames,
    /// };
    ///
    /// fn hotspot_file(memory: &Configuration) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    ///     let hotspots = RepeaterList::read(memory, RepeaterListKind::Hotspot)?;
    ///     let names = RepeaterNames::read(memory)?;
    ///     Ok(hotspots.to_hotspot_list(&names)?.to_bytes()?)
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`CardRowError::OtherList`] for the repeater list, and
    /// [`CardRowError::Record`] for the first record without a
    /// [row](RepeaterRecord::to_hotspot_row).
    pub fn to_hotspot_list(
        &self,
        names: &RepeaterNames,
    ) -> Result<card::HotspotList, CardRowError> {
        let rows = self.rows(RepeaterListKind::Hotspot, |record| {
            record.to_hotspot_row(names)
        })?;
        Ok(card::HotspotList::new(rows)
            .unwrap_or_else(|_| unreachable!("a file has as many rows as the list has slots")))
    }

    /// The repeater list as a file for the microSD card, which the radio imports
    /// with Menu 812.
    ///
    /// It is the file that the radio exports with Menu 802, with the rows in the
    /// order of the list. `names` has the names and voice codes of their places.
    ///
    /// ```
    /// use kenwood_tmd750::memory::Configuration;
    /// use kenwood_tmd750::memory::repeater_list::{
    ///     RepeaterList, RepeaterListKind, RepeaterNames,
    /// };
    ///
    /// fn repeater_file(memory: &Configuration) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    ///     let repeaters = RepeaterList::read(memory, RepeaterListKind::Repeater)?;
    ///     let names = RepeaterNames::read(memory)?;
    ///     Ok(repeaters.to_repeater_list(&names)?.to_bytes()?)
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`CardRowError::OtherList`] for the hotspot list, and
    /// [`CardRowError::Record`] for the first record without a
    /// [row](RepeaterRecord::to_repeater_row).
    pub fn to_repeater_list(
        &self,
        names: &RepeaterNames,
    ) -> Result<card::RepeaterList, CardRowError> {
        let rows = self.rows(RepeaterListKind::Repeater, |record| {
            record.to_repeater_row(names)
        })?;
        Ok(card::RepeaterList::new(rows))
    }

    /// The row of every record, unless this is another list than `kind`.
    fn rows<R>(
        &self,
        kind: RepeaterListKind,
        row: impl Fn(&RepeaterRecord) -> Result<R, CardRowError>,
    ) -> Result<Vec<R>, CardRowError> {
        if self.kind() != kind {
            return Err(CardRowError::OtherList { kind: self.kind() });
        }
        let rows = self.iter().map(|(slot, record)| {
            row(record).map_err(|source| CardRowError::Record {
                slot,
                source: Box::new(source),
            })
        });
        rows.collect()
    }
}

impl RepeaterRecord {
    /// The row of this record in the hotspot list of a card.
    ///
    /// `Aux 1` and `Aux 2` are the voice codes that `names` has for the country and
    /// the group of the record.
    ///
    /// # Errors
    ///
    /// Returns [`CardRowError::UnobservedByte`] for a record unlike those that the
    /// radio has exported: with other values in the bytes without a column, or with
    /// an unnamed shift or accuracy of the position. Returns
    /// [`CardRowError::NoPlace`] for a record without a country or group, and
    /// [`CardRowError::Cell`] for a text with a double quote.
    pub fn to_hotspot_row(&self, names: &RepeaterNames) -> Result<card::HotspotRow, CardRowError> {
        self.check_without_column()?;
        let [country, group] = self.voice_codes(names)?;
        Ok(card::HotspotRow {
            repeater: self.to_card_repeater()?,
            aux_1: cell_text("Aux 1", &country)?,
            aux_2: cell_text("Aux 2", &group)?,
            aux_3: CardText::default(),
        })
    }

    /// The row of this record in the repeater list of a card.
    ///
    /// The world region, country and group have the names that `names` has for
    /// them. Their numbers `Wn`, `Cn` and `Gn` are their places in the radio's
    /// tables, counted from 1: one more than [`Self::region`], [`Self::country`]
    /// and [`Self::group`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::to_hotspot_row`], and
    /// [`CardRowError::NoPlace`] for a record without a world region.
    pub fn to_repeater_row(
        &self,
        names: &RepeaterNames,
    ) -> Result<card::RepeaterRow, CardRowError> {
        let card::HotspotRow {
            repeater,
            aux_1,
            aux_2,
            aux_3,
        } = self.to_hotspot_row(names)?;
        let [world_region, country, group] = self.places(names)?;
        let place = |column, (number, name): (u16, String)| -> Result<card::Place, Refused> {
            Ok(card::Place {
                number: known(card::PlaceNumber::new(number)),
                name: cell_text(column, &name)?,
            })
        };
        let switch = |on| {
            Field::from(if on {
                card::Switch::On
            } else {
                card::Switch::Off
            })
        };
        let models = self.models();
        Ok(card::RepeaterRow {
            world_region: place("World Region", world_region)?,
            country: place("Country", country)?,
            group: place("Group", group)?,
            repeater,
            models: card::Models {
                th_d74a: switch(models.th_d74a),
                th_d74e: switch(models.th_d74e),
                th_d74: switch(models.th_d74),
            },
            aux_1,
            aux_2,
            aux_3,
        })
    }

    /// Store a row of the hotspot list of a card in this record.
    ///
    /// All bytes without a column stay as they are, the links to the records before
    /// and after it included. The row has to be for the country and group of the
    /// record: `Aux 1` and `Aux 2` are the voice codes that `names` has for them.
    ///
    /// # Errors
    ///
    /// Leaves the record as it was and returns [`CardRowError::OtherPlace`] for
    /// another voice code, [`CardRowError::Cell`] for the first cell that the
    /// record cannot hold, such as a `Lockout` that is not `Off`, and
    /// [`CardRowError::UnobservedByte`] or [`CardRowError::NoPlace`] for a record
    /// that has no [row](Self::to_hotspot_row) for its bytes without a column or
    /// its place.
    pub fn apply_hotspot_row(
        &mut self,
        row: &card::HotspotRow,
        names: &RepeaterNames,
    ) -> Result<(), CardRowError> {
        let aux = [&row.aux_1, &row.aux_2, &row.aux_3];
        *self = self.with_row(&row.repeater, aux, names)?;
        Ok(())
    }

    /// Store a row of the repeater list of a card in this record.
    ///
    /// This is [`Self::apply_hotspot_row`] with the columns that the hotspot list
    /// lacks. The row has to be for the world region, country and group of the
    /// record, by their numbers and by their names and voice codes in `names`.
    /// [`Self::set_region`], [`Self::set_country`] and [`Self::set_group`] move a
    /// record to another place.
    ///
    /// # Errors
    ///
    /// Leaves the record as it was and returns the errors of
    /// [`Self::apply_hotspot_row`], [`CardRowError::OtherPlace`] for another number
    /// or name, and [`CardRowError::NoPlace`] for a record without a world region.
    pub fn apply_repeater_row(
        &mut self,
        row: &card::RepeaterRow,
        names: &RepeaterNames,
    ) -> Result<(), CardRowError> {
        let aux = [&row.aux_1, &row.aux_2, &row.aux_3];
        let mut changed = self.with_row(&row.repeater, aux, names)?;
        let [world_region, country, group] = self.places(names)?;
        for ([number_column, name_column], cells, (number, name)) in [
            (["Wn", "World Region"], &row.world_region, world_region),
            (["Cn", "Country"], &row.country, country),
            (["Gn", "Group"], &row.group, group),
        ] {
            let found = value(number_column, &cells.number)?;
            same_place(number_column, &found.to_string(), &number.to_string())?;
            same_place(name_column, cells.name.as_str(), &name)?;
        }
        let on = |column, cell| Ok::<_, Refused>(value(column, cell)? == card::Switch::On);
        changed.set_models(RepeaterModels {
            th_d74a: on("TH-D74A", &row.models.th_d74a)?,
            th_d74e: on("TH-D74E", &row.models.th_d74e)?,
            th_d74: on("TH-D74", &row.models.th_d74)?,
        });
        *self = changed;
        Ok(())
    }

    /// Refuse a record that holds something else in its bytes without a column
    /// than those that the radio has exported.
    fn check_without_column(&self) -> Result<(), CardRowError> {
        let stored = self.to_bytes();
        for (offset, mask, expected) in WITHOUT_COLUMN {
            let value = stored.get(offset).copied().unwrap_or_default();
            if value & mask != expected {
                return Err(CardRowError::UnobservedByte { offset, value });
            }
        }
        Ok(())
    }

    /// The voice codes of the country and group.
    fn voice_codes(&self, names: &RepeaterNames) -> Result<[String; 2], CardRowError> {
        let country = present(self.country(), "country")?;
        let group = present(self.group(), "group")?;
        Ok([names.country_voice(country), names.group_voice(group)].map(ToString::to_string))
    }

    /// The numbers and names of the world region, country and group in a file.
    fn places(&self, names: &RepeaterNames) -> Result<[(u16, String); 3], CardRowError> {
        let region = present(self.region(), "world region")?;
        let country = present(self.country(), "country")?;
        let group = present(self.group(), "group")?;
        let places = [
            (u16::from(region.get()), names.region(region)),
            (u16::from(country.get()), names.country(country)),
            (group.get(), names.group(group)),
        ];
        Ok(places.map(|(index, name)| (index + 1, name.to_string())))
    }

    /// The columns that both lists have, without the voice codes.
    fn to_card_repeater(&self) -> Result<card::Repeater, CardRowError> {
        let unnamed = |offset, value| Err(CardRowError::UnobservedByte { offset, value });
        let shift = match self.shift() {
            RepeaterShift::Minus => card::Shift::Minus,
            RepeaterShift::Plus => card::Shift::Plus,
            RepeaterShift::Unnamed(value) => return unnamed(SHIFT, value.get()),
        };
        let position = self.position();
        let accuracy = match position.accuracy {
            PositionAccuracy::Approximate => card::PositionAccuracy::Approximate,
            PositionAccuracy::Exact => card::PositionAccuracy::Exact,
            PositionAccuracy::Unnamed(value) => return unnamed(ACCURACY, value.get()),
        };
        let north_south = match position.latitude.hemisphere() {
            LatitudeHemisphere::North => card::NorthSouth::North,
            LatitudeHemisphere::South => card::NorthSouth::South,
        };
        let east_west = match position.longitude.hemisphere() {
            LongitudeHemisphere::East => card::EastWest::East,
            LongitudeHemisphere::West => card::EastWest::West,
        };
        // Both columns are in megahertz. A record can have a frequency of 0, which
        // is no `Frequency`.
        let megahertz = |stored: RepeaterFrequency| card::Offset::from_hertz(stored.hertz());
        let frequency = megahertz(self.frequency()).to_string();
        Ok(card::Repeater {
            callsign: Field::new(cell_text("Callsign", &self.callsign().text())?),
            gateway: Field::new(cell_text("Gateway", &self.gateway().text())?),
            lockout: card::Switch::Off.into(),
            name: cell_text("Name", &self.name().to_string())?,
            sub_name: cell_text("Sub Name", &self.sub_name().to_string())?,
            frequency: Field::new(cell_text("Frequency", &frequency)?),
            shift: shift.into(),
            offset: megahertz(self.offset()).into(),
            mode: card::RepeaterMode::Digital.into(),
            uplink_tone: cell_text("Uplink Tone", OFF)?,
            downlink_tone: cell_text("Downlink Tone", OFF)?,
            position: accuracy.into(),
            latitude: angle(position.latitude.coordinate(), north_south),
            longitude: angle(position.longitude.coordinate(), east_west),
            time_zone: known(card::UtcOffset::from_minutes(self.utc_offset().minutes())),
        })
    }

    /// This record with the cells of a row in the place of its own.
    fn with_row(
        &self,
        row: &card::Repeater,
        aux: [&CardText; 3],
        names: &RepeaterNames,
    ) -> Result<Self, CardRowError> {
        self.check_without_column()?;
        let [country, group] = self.voice_codes(names)?;
        let [aux_1, aux_2, aux_3] = aux;
        same_place("Aux 1", aux_1.as_str(), &country)?;
        same_place("Aux 2", aux_2.as_str(), &group)?;
        for (column, text, only, expected) in [
            ("Lockout", row.lockout.text(), OFF, "`Off`"),
            ("Uplink Tone", row.uplink_tone.as_str(), OFF, "`Off`"),
            ("Downlink Tone", row.downlink_tone.as_str(), OFF, "`Off`"),
            ("Aux 3", aux_3.as_str(), "", "nothing"),
        ] {
            if text != only {
                return Err(Refused::new(column, text, expected).into());
            }
        }
        let card::RepeaterMode::Digital = value("Mode", &row.mode)?;
        let shift = match row.shift.value() {
            Some(card::Shift::Minus) => RepeaterShift::Minus,
            Some(card::Shift::Plus) => RepeaterShift::Plus,
            Some(card::Shift::Off) | None => {
                return Err(Refused::new("Shift", row.shift.text(), "`+` or `-`").into());
            }
        };
        let zone = row.time_zone.value().map(card::UtcOffset::minutes);
        let zone = zone.and_then(|minutes| UtcOffset::from_minutes(minutes).ok());
        let zone = zone.ok_or_else(|| {
            let quarters = "an offset from UTC in quarters of an hour, such as `+09:00`";
            Refused::new("Time Zone", row.time_zone.text(), quarters)
        })?;
        let stored_form = |_| unreachable!("a new callsign has the form of a stored one");
        let mut record = self.clone();
        record.set_name(stored_text("Name", row.name.as_str(), IN_16_BYTES)?);
        record.set_sub_name(stored_text("Sub Name", row.sub_name.as_str(), IN_16_BYTES)?);
        record
            .set_callsign(stored_callsign("Callsign", row.callsign.text())?)
            .unwrap_or_else(stored_form);
        record
            .set_gateway(stored_callsign("Gateway", row.gateway.text())?)
            .unwrap_or_else(stored_form);
        record.set_frequency(stored_megahertz("Frequency", row.frequency.text())?);
        record.set_offset(stored_megahertz("Offset", row.offset.text())?);
        record.set_shift(shift);
        record.set_position(stored_position(row)?);
        record.set_utc_offset(zone);
        Ok(record)
    }
}

/// Refuse a record without this place.
fn present<T>(index: Option<T>, place: &'static str) -> Result<T, CardRowError> {
    index.ok_or(CardRowError::NoPlace { place })
}

/// Refuse a row for another place than that of the record.
fn same_place(column: &'static str, row: &str, record: &str) -> Result<(), CardRowError> {
    if row == record {
        return Ok(());
    }
    Err(CardRowError::OtherPlace {
        column,
        row: row.to_owned(),
        record: record.to_owned(),
    })
}

fn angle<H: card::Hemisphere>(stored: Coordinate, hemisphere: H) -> card::Angle<H> {
    let minutes = u32::from(stored.minutes()) * 10_000 + u32::from(stored.ten_thousandths());
    card::Angle {
        degrees: known(card::Degrees::new(stored.degrees())),
        minutes: known(card::Minutes::from_ten_thousandths(minutes)),
        hemisphere: hemisphere.into(),
    }
}

fn stored_position(row: &card::Repeater) -> Result<RepeaterPosition, Refused> {
    let accuracy = match row.position.value() {
        Some(card::PositionAccuracy::Approximate) => PositionAccuracy::Approximate,
        Some(card::PositionAccuracy::Exact) => PositionAccuracy::Exact,
        Some(card::PositionAccuracy::Invalid) | None => {
            let known = "`Approx.` or `Exact`";
            return Err(Refused::new("Position", row.position.text(), known));
        }
    };
    let north_south = match value("N/S", &row.latitude.hemisphere)? {
        card::NorthSouth::North => LatitudeHemisphere::North,
        card::NorthSouth::South => LatitudeHemisphere::South,
    };
    let east_west = match value("E/W", &row.longitude.hemisphere)? {
        card::EastWest::East => LongitudeHemisphere::East,
        card::EastWest::West => LongitudeHemisphere::West,
    };
    let latitude = coordinate(["Lat DD", "Lat MM.mm"], &row.latitude)?;
    let longitude = coordinate(["Lon DDD", "Lon MM.mm"], &row.longitude)?;
    Ok(RepeaterPosition {
        accuracy,
        latitude: Latitude::new(north_south, latitude).map_err(|_angle| {
            let most = "at most 90 degrees, with the minutes";
            Refused::new("Lat DD", row.latitude.degrees.text(), most)
        })?,
        longitude: Longitude::new(east_west, longitude).map_err(|_angle| {
            let most = "at most 180 degrees, with the minutes";
            Refused::new("Lon DDD", row.longitude.degrees.text(), most)
        })?,
    })
}

/// The degrees and minutes in the cells with these two columns.
fn coordinate<H>(
    [degrees, minutes]: [&'static str; 2],
    angle: &card::Angle<H>,
) -> Result<Coordinate, Refused> {
    let whole = value(degrees, &angle.degrees)?.get();
    let parts = value(minutes, &angle.minutes)?.ten_thousandths();
    let place = u8::try_from(parts / 10_000)
        .ok()
        .zip(u16::try_from(parts % 10_000).ok());
    let coordinate = place.and_then(|(minutes, parts)| Coordinate::new(whole, minutes, parts).ok());
    Ok(coordinate.unwrap_or_else(|| unreachable!("the minutes of a cell are below 60")))
}

/// Why a stored record has no row in a file of the card, or does not take one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CardRowError {
    /// The repeater list was to be written as a hotspot list, or the hotspot list
    /// as a repeater list.
    #[error("the {kind} list belongs into another file")]
    OtherList {
        /// The list.
        kind: RepeaterListKind,
    },
    /// A byte of the record holds a value that no record exported by the radio had,
    /// so its row is unknown.
    #[error(
        "record byte {offset} holds {value:#04X}, unlike every record that the radio has exported"
    )]
    UnobservedByte {
        /// The place of the byte in the record.
        offset: usize,
        /// The byte.
        value: u8,
    },
    /// The record has no world region, country or group. How the radio writes that
    /// is unverified.
    #[error("the record has no {place}")]
    NoPlace {
        /// Which of the three it lacks.
        place: &'static str,
    },
    /// The row is for another world region, country or group than the record.
    #[error("column {column}: the row has {row:?}, but the record {record:?}")]
    OtherPlace {
        /// The column.
        column: &'static str,
        /// The text of the row.
        row: String,
        /// The text for the place of the record.
        record: String,
    },
    /// A cell holds what the record cannot, or the record a text that has no known
    /// form in a file.
    #[error("column {column}: expected {expected}, got {text:?}")]
    Cell {
        /// The column.
        column: &'static str,
        /// The text.
        text: String,
        /// What it has to be.
        expected: &'static str,
    },
    /// A record of the list has no row.
    #[error("{slot}: {source}")]
    Record {
        /// The slot of the record.
        slot: RepeaterSlot,
        /// Why.
        source: Box<Self>,
    },
}

/// A cell that the memory cannot hold, or a text of the memory that has no
/// known form in a file.
#[derive(Debug)]
struct Refused {
    column: &'static str,
    text: String,
    expected: &'static str,
}

impl Refused {
    fn new(column: &'static str, text: &str, expected: &'static str) -> Self {
        Self {
            column,
            text: text.to_owned(),
            expected,
        }
    }

    /// The error for a cell in this line of a file.
    fn in_line(self, line: usize) -> kenwood_card::Error {
        Unrecognized {
            line,
            column: self.column,
            text: self.text,
            expected: self.expected,
        }
        .into()
    }
}

impl From<Refused> for CardRowError {
    fn from(refused: Refused) -> Self {
        Self::Cell {
            column: refused.column,
            text: refused.text,
            expected: refused.expected,
        }
    }
}

fn without_quotes<'a>(column: &'static str, text: &'a str) -> Result<&'a str, Refused> {
    if text.contains('"') {
        return Err(Refused::new(column, text, WITHOUT_QUOTES));
    }
    Ok(text)
}

/// The text of a cell.
fn cell_text<'a, T: TryFrom<&'a str>>(column: &'static str, text: &'a str) -> Result<T, Refused> {
    T::try_from(without_quotes(column, text)?)
        .map_err(|_character| Refused::new(column, text, "text without control characters"))
}

fn stored_text<const N: usize>(
    column: &'static str,
    text: &str,
    expected: &'static str,
) -> Result<StoredText<N>, Refused> {
    StoredText::new(without_quotes(column, text)?)
        .map_err(|_text| Refused::new(column, text, expected))
}

fn stored_callsign(column: &'static str, text: &str) -> Result<StoredCallsign, Refused> {
    StoredCallsign::new(without_quotes(column, text)?)
        .map_err(|_text| Refused::new(column, text, "a callsign of at most 8 characters"))
}

fn stored_megahertz(column: &'static str, text: &str) -> Result<RepeaterFrequency, Refused> {
    RepeaterFrequency::from_mhz_str(text)
        .map_err(|_text| Refused::new(column, text, "megahertz, such as `434.32`"))
}

/// The value of a cell.
fn value<T: FieldValue>(column: &'static str, cell: &Field<T>) -> Result<T, Refused> {
    let value = cell.text().parse();
    value.map_err(|error: ValueError| Refused::new(column, cell.text(), error.expected))
}

/// The cell for a value of a record, which holds no other values than the
/// column.
fn known<T: FieldValue>(value: Result<T, ValueError>) -> Field<T> {
    value.map_or_else(
        |error| unreachable!("a record holds {}", error.expected),
        Field::from,
    )
}
