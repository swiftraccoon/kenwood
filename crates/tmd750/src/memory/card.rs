//! The list files of the microSD card: the repeaters, the hotspots and the
//! callsigns.
//!
//! ```no_run
//! use kenwood_card::repeater_list::RepeaterList;
//! use kenwood_tmd750::memory::Configuration;
//!
//! /// Put the repeaters of a file into the memory, in the place of the present ones.
//! fn import(memory: &mut Configuration, path: &str) -> Result<(), Box<dyn std::error::Error>> {
//!     let file = RepeaterList::parse(&std::fs::read(path)?)?;
//!     let import = memory.import_repeaters(&file)?;
//!     println!("{} repeaters", import.stored);
//!     for row in &import.skipped {
//!         println!("not stored: {row}");
//!     }
//!     Ok(())
//! }
//! ```
//!
//! The crate `kenwood-card` reads and writes the files. The radio exports and
//! imports them in the menu:
//!
//! | List | Export, import | Into a file | Into the memory |
//! |---|---|---|---|
//! | Repeaters | Menus 802, 812 | [`RepeaterList::to_repeater_list`] | [`Configuration::import_repeaters`] |
//! | Callsigns | Menus 803, 813 | [`CallsignList::to_card`] | [`Configuration::import_callsigns`] |
//! | Hotspots | Menus 804, 814 | [`RepeaterList::to_hotspot_list`] | [`Configuration::import_hotspots`] |
//!
//! # From the memory into a file
//!
//! A file has the bytes that the radio writes for the same list. On firmware
//! 1.02, type `K,2,1`, this was so for a list of 1,455 repeaters. Every other
//! kind of row was compared with those of firmware 1.02 and 1.03 running in an
//! emulator. One differs: the radio can write a NUL behind a text that ends
//! with `ā`, and the functions here do not.
//!
//! The radio writes the minutes of a position in hundredths, so a file lacks
//! the last two digits that the memory has.
//!
//! # From a file into the memory
//!
//! An import takes the whole list out and puts the rows of the file in, from
//! the first slot on. It stores a row as the radio does:
//!
//! - A name that is too long is cut.
//! - A frequency or offset is rounded to the nearest step of 5 or 6.25 kHz.
//! - Minutes are cut to hundredths, and a time zone to quarters of an hour.
//! - Both tones and `Aux 3` are left out, and so are all `Aux` cells of a
//!   hotspot.
//! - A row with another wrong cell is skipped.
//!
//! The radio does not do the same in every case:
//!
//! - It refuses a file without a row, also its own of an empty list. The
//!   functions here empty the list then.
//! - It refuses a file in UTF-8 with a byte-order mark, one in UTF-16 with the
//!   high byte first, and lines that end with `LF` alone. The functions take
//!   what `kenwood-card` can read. The functions into a file give the form that
//!   the radio takes.
//! - It empties the histories of [received](super::rx_history) and
//!   [sent](super::tx_history) calls with every import.
//! - For a character that it does not have, such as a Japanese one, it stores
//!   wrong ones. The functions skip the row.
//! - It takes any text for a voice code (`Aux 1` and `Aux 2`), a callsign that
//!   is too long or only spaces, degrees that are no number, and a time zone
//!   beyond 14 hours. The functions skip a row with one of these.
//! - It keeps the spaces at the end of a callsign, and can leave half a
//!   character at the end of a cut name.

use std::collections::HashSet;

use kenwood_card::callsign_list::{self as card_callsigns, CallsignRow, ListText};
use kenwood_card::repeater_list::{self as card, Market};
use kenwood_card::{CardText, Field, FieldValue, Unrecognized, ValueError};

use super::callsign_list::{
    CALLSIGN_MEMO_SIZE, CALLSIGN_NAME_SIZE, CallsignEntry, CallsignList, CallsignListError,
};
use super::repeater_list::fields::nearest_step;
use super::repeater_list::{
    CountryIndex, GroupIndex, PositionAccuracy, REPEATER_TEXT_SIZE, RegionIndex, RepeaterFrequency,
    RepeaterList, RepeaterListError, RepeaterListKind, RepeaterMode, RepeaterModels, RepeaterNames,
    RepeaterOffset, RepeaterPlace, RepeaterPosition, RepeaterRecord, RepeaterShift, UtcOffset,
    VoiceCode,
};
use super::{Configuration, NotRead, StoredText};
use crate::types::{
    self, Coordinate, DstarCallsign, Latitude, LatitudeHemisphere, Longitude, LongitudeHemisphere,
    RadioType,
};

#[cfg(test)]
#[path = "card_tests.rs"]
mod tests;

/// The ten-thousandths in a hundredth of a minute, the last digit that the
/// radio has in a file.
const HUNDREDTH: u32 = 100;

/// What the import of a list file has done.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[must_use = "a skipped row is not in the memory"]
#[non_exhaustive]
pub struct ListImport {
    /// How many rows are in the memory now.
    pub stored: usize,
    /// How many rows are for the radios of another part of the world. The radio
    /// leaves them out too. Only a list of repeaters has some.
    pub for_other_radios: usize,
    /// The rows that the radio cannot store, each with the first cell that is
    /// wrong.
    pub skipped: Vec<Unrecognized>,
}

impl Configuration {
    /// Put the repeaters of a list file in the place of the repeater list, as the
    /// radio does with Menu 812.
    ///
    /// The names and voice codes of the world regions, countries and groups are
    /// those of the file then: the first stored row with the number of a place
    /// gives them. Rows for other radios than those of the
    /// [part of the world](Market) for which this radio was made are left out. That
    /// is the Americas for a [`RadioType`] that begins with `K`, Europe for `E`,
    /// and the rest for every other one. The radio asks for one of the three. A
    /// `K,2,1` proposes the Americas.
    ///
    /// ```no_run
    /// use kenwood_card::repeater_list::RepeaterList;
    /// use kenwood_tmd750::memory::Configuration;
    ///
    /// fn import(memory: &mut Configuration, path: &str) -> Result<(), Box<dyn std::error::Error>> {
    ///     let import = memory.import_repeaters(&RepeaterList::parse(&std::fs::read(path)?)?)?;
    ///     println!("{} repeaters stored, {} skipped", import.stored, import.skipped.len());
    ///     Ok(())
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Leaves the memory as it was. Returns [`RepeaterImportError::NotRead`] when
    /// the [repeater list](RepeaterList::regions) or the
    /// [names](RepeaterNames::regions) were not read from the radio, and
    /// [`RepeaterImportError::TooManyRows`] for more repeaters than the list has
    /// room for. [`select`](kenwood_card::Table::select) picks some of the rows of
    /// a file.
    pub fn import_repeaters(
        &mut self,
        file: &card::RepeaterList,
    ) -> Result<ListImport, RepeaterImportError> {
        self.require(&RepeaterNames::regions())?;
        let market = list_market(&self.identity().radio_type);
        let mut import = ListImport::default();
        let mut places = ListedPlaces::default();
        let mut records = Vec::new();
        for (line, row) in (2..).zip(file.rows()) {
            if !row.models.include(market) {
                import.for_other_radios += 1;
                continue;
            }
            match listed_repeater(row) {
                Ok((record, place)) => {
                    places.add(place);
                    records.push(record);
                }
                Err(refused) => import.skipped.push(refused.in_line(line)),
            }
        }
        import.stored = records.len();
        let list =
            RepeaterList::from_records(RepeaterListKind::Repeater, records).map_err(|_full| {
                RepeaterImportError::TooManyRows {
                    rows: import.stored,
                }
            })?;
        list.store(self)?;
        places.names.store(self)?;
        Ok(import)
    }

    /// Put the hotspots of a list file in the place of the hotspot list, as the
    /// radio does with Menu 814.
    ///
    /// ```no_run
    /// use kenwood_card::repeater_list::HotspotList;
    /// use kenwood_tmd750::memory::Configuration;
    ///
    /// fn import(memory: &mut Configuration, path: &str) -> Result<(), Box<dyn std::error::Error>> {
    ///     let import = memory.import_hotspots(&HotspotList::parse(&std::fs::read(path)?)?)?;
    ///     println!("{} hotspots stored, {} skipped", import.stored, import.skipped.len());
    ///     Ok(())
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when the [hotspot list](RepeaterList::regions) was not
    /// read from the radio, and leaves the memory as it was.
    pub fn import_hotspots(&mut self, file: &card::HotspotList) -> Result<ListImport, NotRead> {
        let (records, import) = import_rows(file.rows(), RepeaterRecord::from_hotspot_row);
        RepeaterList::from_records(RepeaterListKind::Hotspot, records)
            .unwrap_or_else(|_| unreachable!("a file has no more rows than the list has slots"))
            .store(self)?;
        Ok(import)
    }

    /// Put the callsigns of a list file in the place of the callsign list, as the
    /// radio does with Menu 813.
    ///
    /// A callsign that has two rows is in the list twice then.
    ///
    /// ```no_run
    /// use kenwood_card::callsign_list::CallsignList;
    /// use kenwood_tmd750::memory::Configuration;
    ///
    /// fn import(memory: &mut Configuration, path: &str) -> Result<(), Box<dyn std::error::Error>> {
    ///     let import = memory.import_callsigns(&CallsignList::parse(&std::fs::read(path)?)?)?;
    ///     println!("{} callsigns stored, {} skipped", import.stored, import.skipped.len());
    ///     Ok(())
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when the [callsign list](CallsignList::regions) was not
    /// read from the radio, and leaves the memory as it was.
    pub fn import_callsigns(
        &mut self,
        file: &card_callsigns::CallsignList,
    ) -> Result<ListImport, NotRead> {
        let (entries, import) = import_rows(file.rows(), CallsignEntry::from_card_row);
        CallsignList::from_rows(entries).store(self)?;
        Ok(import)
    }
}

/// The records of the rows that the radio can store.
fn import_rows<R, T>(
    rows: &[R],
    record: impl Fn(&R) -> Result<T, CellError>,
) -> (Vec<T>, ListImport) {
    let mut import = ListImport::default();
    let mut records = Vec::with_capacity(rows.len());
    for (line, row) in (2..).zip(rows) {
        match record(row) {
            Ok(record) => records.push(record),
            Err(refused) => import.skipped.push(refused.in_line(line)),
        }
    }
    import.stored = records.len();
    (records, import)
}

/// The part of the world whose rows of a list of repeaters a radio of this type
/// takes.
fn list_market(radio_type: &RadioType) -> Market {
    match radio_type.market() {
        Some(types::Market::K) => Market::Americas,
        Some(types::Market::E) => Market::Europe,
        Some(types::Market::J) | None => Market::Other,
    }
}

impl CallsignList {
    /// The list as a file for the microSD card, which the radio imports with
    /// Menu 813. It is the file that the radio exports with Menu 803.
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
    /// Returns [`CallsignListError::Entry`] for the first entry that cannot be
    /// read. To write the others, [remove](Self::remove) it.
    pub fn to_card(&self) -> Result<card_callsigns::CallsignList, CallsignListError> {
        let mut unreadable = self.unreadable();
        let entry = unreadable.find(|error| matches!(error, CallsignListError::Entry { .. }));
        if let Some(error) = entry {
            return Err(error);
        }
        let rows = self.iter().map(|(_slot, entry)| entry.to_card_row());
        Ok(card_callsigns::CallsignList::new(rows.collect())
            .unwrap_or_else(|_| unreachable!("a file has as many rows as the list has slots")))
    }
}

impl CallsignEntry {
    /// The row of this entry in a list file.
    #[must_use]
    pub fn to_card_row(&self) -> CallsignRow {
        // The radio writes a double quote as any other character.
        let text = |text: String| {
            ListText::from_cell(text).unwrap_or_else(|_| unreachable!("a stored text has no tab"))
        };
        CallsignRow {
            name: text(self.name().to_string()),
            callsign: Field::new(cell_text(&self.stored_callsign().text())),
            memo: text(self.memo().to_string()),
        }
    }

    /// The entry of a row of a list file. A name or memo that is too long is cut.
    ///
    /// # Errors
    ///
    /// Returns [`CellError`] for a text with a character that the radio does not
    /// have, and for a callsign that is no [`DstarCallsign`].
    pub fn from_card_row(row: &CallsignRow) -> Result<Self, CellError> {
        Ok(Self::new(
            stored_text::<CALLSIGN_NAME_SIZE>("Name", &row.name.cell())?,
            stored_callsign("Callsign", row.callsign.text())?,
            stored_text::<CALLSIGN_MEMO_SIZE>("Memo", &row.memo.cell())?,
        ))
    }
}

impl RepeaterList {
    /// The hotspot list as a file for the microSD card, which the radio imports
    /// with Menu 814. It is the file that the radio exports with Menu 804.
    ///
    /// ```
    /// use kenwood_tmd750::memory::Configuration;
    /// use kenwood_tmd750::memory::repeater_list::{RepeaterList, RepeaterListKind};
    ///
    /// fn hotspot_file(memory: &Configuration) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    ///     let hotspots = RepeaterList::read(memory, RepeaterListKind::Hotspot)?;
    ///     Ok(hotspots.to_hotspot_list()?.to_bytes()?)
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::OtherList`] for the repeater list, and
    /// [`RepeaterListError::Record`] for the first hotspot that cannot be read. To
    /// write the others, [remove](Self::remove) it.
    pub fn to_hotspot_list(&self) -> Result<card::HotspotList, RepeaterListError> {
        let rows = self.rows(RepeaterListKind::Hotspot, |record| {
            Ok(record.to_hotspot_row())
        })?;
        Ok(card::HotspotList::new(rows)
            .unwrap_or_else(|_| unreachable!("a file has as many rows as the list has slots")))
    }

    /// The repeater list as a file for the microSD card, which the radio imports
    /// with Menu 812. It is the file that the radio exports with Menu 802.
    ///
    /// `names` has the names and voice codes of the places of the repeaters.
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
    /// Returns [`RepeaterListError::OtherList`] for the hotspot list, and
    /// [`RepeaterListError::Record`] for the first repeater that cannot be read or
    /// has no [place](RepeaterRecord::place). The radio itself writes no file then.
    pub fn to_repeater_list(
        &self,
        names: &RepeaterNames,
    ) -> Result<card::RepeaterList, RepeaterListError> {
        let rows = self.rows(RepeaterListKind::Repeater, |record| {
            record.to_repeater_row(names)
        })?;
        Ok(card::RepeaterList::new(rows))
    }

    /// The row of every record, unless this is another list than `kind`.
    fn rows<R>(
        &self,
        kind: RepeaterListKind,
        row: impl Fn(&RepeaterRecord) -> Result<R, RepeaterListError>,
    ) -> Result<Vec<R>, RepeaterListError> {
        if self.kind() != kind {
            return Err(RepeaterListError::OtherList { kind: self.kind() });
        }
        let mut unreadable = self.unreadable();
        let record = unreadable.find(|error| matches!(error, RepeaterListError::Record { .. }));
        if let Some(error) = record {
            return Err(error);
        }
        let rows = self.iter().map(|(slot, record)| {
            row(record).map_err(|source| RepeaterListError::Record {
                slot,
                source: Box::new(source),
            })
        });
        rows.collect()
    }
}

impl RepeaterRecord {
    /// The row of this record in a hotspot list.
    #[must_use]
    pub fn to_hotspot_row(&self) -> card::HotspotRow {
        card::HotspotRow {
            repeater: self.to_card_repeater(),
            aux_1: CardText::default(),
            aux_2: CardText::default(),
            aux_3: CardText::default(),
        }
    }

    /// The row of this record in a repeater list.
    ///
    /// `names` has the names of its world region, country and group, and the voice
    /// codes for `Aux 1` and `Aux 2`. The numbers `Wn`, `Cn` and `Gn` are one more
    /// than those of [`Self::place`].
    ///
    /// # Errors
    ///
    /// Returns [`RepeaterListError::NoPlace`] for a record without a place.
    pub fn to_repeater_row(
        &self,
        names: &RepeaterNames,
    ) -> Result<card::RepeaterRow, RepeaterListError> {
        let place = self.place().ok_or(RepeaterListError::NoPlace)?;
        let RepeaterPlace {
            region,
            country,
            group,
        } = place;
        let cells = |index: u16, name: StoredText<REPEATER_TEXT_SIZE>| card::Place {
            number: known(card::PlaceNumber::new(index + 1)),
            name: cell_text(&name.to_string()),
        };
        let models = self.models();
        Ok(card::RepeaterRow {
            world_region: cells(region.get().into(), names.region(region)),
            country: cells(country.get().into(), names.country(country)),
            group: cells(group.get(), names.group(group)),
            repeater: self.to_card_repeater(),
            models: card::Models {
                th_d74a: switch(models.th_d74a),
                th_d74e: switch(models.th_d74e),
                th_d74: switch(models.th_d74),
            },
            aux_1: cell_text(names.country_voice(country).as_str()),
            aux_2: cell_text(names.group_voice(group).as_str()),
            aux_3: CardText::default(),
        })
    }

    /// The hotspot of a row of a hotspot list.
    ///
    /// Names, frequency, offset, position and time zone are cut and rounded as the
    /// [module](crate::memory::card) says.
    ///
    /// # Errors
    ///
    /// Returns [`CellError`] for the first cell that the radio cannot store.
    pub fn from_hotspot_row(row: &card::HotspotRow) -> Result<Self, CellError> {
        Self::from_card_repeater(&row.repeater)
    }

    /// The repeater of a row of a repeater list.
    ///
    /// Names, frequency, offset, position and time zone are cut and rounded as the
    /// [module](crate::memory::card) says. The place has the numbers of the row,
    /// and the [`RepeaterNames`] of a radio say what it calls that place.
    ///
    /// # Errors
    ///
    /// Returns [`CellError`] for the first cell that the radio cannot store.
    pub fn from_repeater_row(row: &card::RepeaterRow) -> Result<Self, CellError> {
        let (regions, countries, groups) = (
            "a number from 1 to 6",
            "a number from 1 to 150",
            "a number from 1 to 300",
        );
        let place = RepeaterPlace {
            region: place_number("Wn", &row.world_region, regions, RegionIndex::new)?,
            country: place_number("Cn", &row.country, countries, CountryIndex::new)?,
            group: place_number("Gn", &row.group, groups, GroupIndex::new)?,
        };
        let mut record = Self::from_card_repeater(&row.repeater)?;
        record.set_place(Some(place));
        record.set_models(RepeaterModels {
            th_d74a: is_on("TH-D74A", &row.models.th_d74a)?,
            th_d74e: is_on("TH-D74E", &row.models.th_d74e)?,
            th_d74: is_on("TH-D74", &row.models.th_d74)?,
        });
        Ok(record)
    }

    /// The record of the columns that both lists have, without a place.
    fn from_card_repeater(row: &card::Repeater) -> Result<Self, CellError> {
        let frequency = frequency(&row.frequency)?;
        let mut record =
            Self::hotspot(stored_callsign("Callsign", row.callsign.text())?, frequency);
        record.set_gateway(stored_gateway(row.gateway.text())?);
        record.set_locked_out(is_on("Lockout", &row.lockout)?);
        record.set_name(stored_text("Name", row.name.as_str())?);
        record.set_sub_name(stored_text("Sub Name", row.sub_name.as_str())?);
        record.set_shift(match value("Shift", &row.shift)? {
            card::Shift::Off => RepeaterShift::Off,
            card::Shift::Minus => RepeaterShift::Minus,
            card::Shift::Plus => RepeaterShift::Plus,
        });
        record
            .set_offset(offset(&row.offset, frequency)?)
            .unwrap_or_else(|_| unreachable!("the offset was checked"));
        record.set_mode(match value("Mode", &row.mode)? {
            card::RepeaterMode::Digital => RepeaterMode::Digital,
            card::RepeaterMode::Fm => RepeaterMode::Fm,
            card::RepeaterMode::FmNarrow => RepeaterMode::FmNarrow,
        });
        record.set_position(stored_position(&row.position)?);
        record.set_utc_offset(time_zone(&row.time_zone)?);
        Ok(record)
    }

    /// The columns that both lists have.
    fn to_card_repeater(&self) -> card::Repeater {
        let [callsign, gateway] = self.stored_callsigns();
        let shift = match self.shift() {
            RepeaterShift::Off => card::Shift::Off,
            RepeaterShift::Minus => card::Shift::Minus,
            RepeaterShift::Plus => card::Shift::Plus,
        };
        let mode = match self.mode() {
            RepeaterMode::Digital => card::RepeaterMode::Digital,
            RepeaterMode::Fm => card::RepeaterMode::Fm,
            RepeaterMode::FmNarrow => card::RepeaterMode::FmNarrow,
        };
        // The radio has no tones for a repeater.
        let no_tone = cell_text(card::Switch::Off.as_str());
        card::Repeater {
            callsign: Field::new(cell_text(&callsign.text())),
            gateway: Field::new(cell_text(&gateway.text())),
            lockout: switch(self.is_locked_out()),
            name: cell_text(&self.name().to_string()),
            sub_name: cell_text(&self.sub_name().to_string()),
            frequency: known(card::Frequency::from_hertz(self.frequency().as_hz())),
            shift: shift.into(),
            offset: card::Offset::from_hertz(self.offset().as_hz()).into(),
            mode: mode.into(),
            uplink_tone: no_tone.clone(),
            downlink_tone: no_tone,
            position: self
                .position()
                .map_or_else(card::Position::none, card_position),
            time_zone: known(card::UtcOffset::from_minutes(self.utc_offset().minutes())),
        }
    }
}

/// What a row of the repeater list says of its place.
#[derive(Clone, Copy)]
struct ListedPlace {
    place: RepeaterPlace,
    names: [StoredText<REPEATER_TEXT_SIZE>; 3],
    voices: [VoiceCode; 2],
}

/// The names and voice codes that a list gives to its places.
#[derive(Default)]
struct ListedPlaces {
    names: RepeaterNames,
    regions: HashSet<RegionIndex>,
    countries: HashSet<CountryIndex>,
    groups: HashSet<GroupIndex>,
}

impl ListedPlaces {
    /// Take the names and codes of a row for the places that no row had before.
    fn add(&mut self, listed: ListedPlace) {
        let RepeaterPlace {
            region,
            country,
            group,
        } = listed.place;
        let [region_name, country_name, group_name] = listed.names;
        let [country_voice, group_voice] = listed.voices;
        if self.regions.insert(region) {
            self.names.set_region(region, region_name);
        }
        if self.countries.insert(country) {
            self.names.set_country(country, country_name);
            self.names.set_country_voice(country, country_voice);
        }
        if self.groups.insert(group) {
            self.names.set_group(group, group_name);
            self.names.set_group_voice(group, group_voice);
        }
    }
}

/// The repeater of a row, and what the row says of its place.
fn listed_repeater(row: &card::RepeaterRow) -> Result<(RepeaterRecord, ListedPlace), CellError> {
    let record = RepeaterRecord::from_repeater_row(row)?;
    let voice = |column, text: &CardText| {
        VoiceCode::new(text.as_str()).map_err(|_code| {
            CellError::new(
                column,
                text.as_str(),
                "at most 4 of `A` to `Z` and `0` to `9`",
            )
        })
    };
    let place = record.place();
    let listed = ListedPlace {
        place: place.unwrap_or_else(|| unreachable!("a repeater of a row has a place")),
        names: [
            stored_text("World Region", row.world_region.name.as_str())?,
            stored_text("Country", row.country.name.as_str())?,
            stored_text("Group", row.group.name.as_str())?,
        ],
        voices: [voice("Aux 1", &row.aux_1)?, voice("Aux 2", &row.aux_2)?],
    };
    Ok((record, listed))
}

/// Why a list of repeaters was not imported.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RepeaterImportError {
    /// The repeater list or the names of the places were not read from the radio.
    #[error(transparent)]
    NotRead(#[from] NotRead),
    /// The file has more repeaters for this radio than the list has room for.
    #[error(
        "the file has {rows} repeaters for this radio, and the list has room for {capacity}",
        capacity = RepeaterListKind::Repeater.capacity()
    )]
    TooManyRows {
        /// How many it has.
        rows: usize,
    },
}

/// A cell of a list file that the radio cannot store.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("column {column}: expected {expected}, got {text:?}")]
pub struct CellError {
    /// The column of the cell, as the first line of the file names it.
    pub column: &'static str,
    /// The text of the cell.
    pub text: String,
    /// What the radio can store there.
    pub expected: &'static str,
}

impl CellError {
    fn new(column: &'static str, text: &str, expected: &'static str) -> Self {
        Self {
            column,
            text: text.to_owned(),
            expected,
        }
    }

    /// The error for a cell in this line of a file.
    fn in_line(self, line: usize) -> Unrecognized {
        Unrecognized {
            line,
            column: self.column,
            text: self.text,
            expected: self.expected,
        }
    }
}

/// A text of the memory in a cell.
fn cell_text(text: &str) -> CardText {
    CardText::new(text).unwrap_or_else(|_| unreachable!("the memory holds no text with a tab"))
}

/// The cell for a value of a record, which holds no other values than the
/// column.
fn known<T: FieldValue>(value: Result<T, ValueError>) -> Field<T> {
    value.map_or_else(
        |error| unreachable!("a record holds {}", error.expected),
        Field::from,
    )
}

fn switch(on: bool) -> Field<card::Switch> {
    Field::from(if on {
        card::Switch::On
    } else {
        card::Switch::Off
    })
}

fn card_position(position: RepeaterPosition) -> card::Position {
    let accuracy = match position.accuracy {
        PositionAccuracy::Approximate => card::PositionAccuracy::Approximate,
        PositionAccuracy::Exact => card::PositionAccuracy::Exact,
    };
    let north_south = match position.latitude.hemisphere() {
        LatitudeHemisphere::North => card::NorthSouth::North,
        LatitudeHemisphere::South => card::NorthSouth::South,
    };
    let east_west = match position.longitude.hemisphere() {
        LongitudeHemisphere::East => card::EastWest::East,
        LongitudeHemisphere::West => card::EastWest::West,
    };
    card::Position {
        accuracy: accuracy.into(),
        latitude: angle(position.latitude.coordinate(), north_south),
        longitude: angle(position.longitude.coordinate(), east_west),
    }
}

fn angle<H: card::Hemisphere>(stored: Coordinate, hemisphere: H) -> card::Angle<H> {
    let minutes = u32::from(stored.minutes()) * 10_000 + u32::from(stored.ten_thousandths());
    card::Angle {
        degrees: known(card::Degrees::new(stored.degrees())),
        minutes: known(card::Minutes::from_ten_thousandths(
            minutes - minutes % HUNDREDTH,
        )),
        hemisphere: hemisphere.into(),
    }
}

/// The value of a cell.
fn value<T: FieldValue>(column: &'static str, cell: &Field<T>) -> Result<T, CellError> {
    let value = cell.text().parse();
    value.map_err(|error: ValueError| CellError::new(column, cell.text(), error.expected))
}

fn is_on(column: &'static str, cell: &Field<card::Switch>) -> Result<bool, CellError> {
    Ok(value(column, cell)? == card::Switch::On)
}

/// As much of a text as the radio has room for.
fn stored_text<const N: usize>(
    column: &'static str,
    text: &str,
) -> Result<StoredText<N>, CellError> {
    let latin = "characters up to U+01FF, without U+0100 and control characters";
    StoredText::cut(text).ok_or_else(|| CellError::new(column, text, latin))
}

fn stored_callsign(column: &'static str, text: &str) -> Result<DstarCallsign, CellError> {
    let callsign = "1 to 8 of `A` to `Z`, `0` to `9`, `/` and space";
    DstarCallsign::new(text).map_err(|_text| CellError::new(column, text, callsign))
}

fn stored_gateway(text: &str) -> Result<Option<DstarCallsign>, CellError> {
    if text.trim_end_matches(' ').is_empty() {
        return Ok(None);
    }
    stored_callsign("Gateway", text).map(Some)
}

/// The frequency of a cell, on the nearest step.
fn frequency(cell: &Field<card::Frequency>) -> Result<RepeaterFrequency, CellError> {
    let hertz = value("Frequency", cell)?.hertz();
    let range = RepeaterFrequency::MIN_HZ..=RepeaterFrequency::MAX_HZ;
    let frequency = range.contains(&hertz).then(|| nearest_step(hertz));
    frequency
        .and_then(|hertz| RepeaterFrequency::new(hertz).ok())
        .ok_or_else(|| {
            let expected = "a frequency from 0.03 to 1399.995 MHz";
            CellError::new("Frequency", cell.text(), expected)
        })
}

/// The offset of a cell, on the nearest step.
fn offset(
    cell: &Field<card::Offset>,
    frequency: RepeaterFrequency,
) -> Result<RepeaterOffset, CellError> {
    let hertz = value("Offset", cell)?.hertz();
    let is_possible = hertz <= frequency.max_offset().as_hz();
    let offset = is_possible.then(|| nearest_step(hertz));
    offset
        .and_then(|hertz| RepeaterOffset::new(hertz).ok())
        .ok_or_else(|| {
            let expected = "an offset up to 59.995 MHz, or 99.995 MHz from 500 MHz on";
            CellError::new("Offset", cell.text(), expected)
        })
}

/// The position of a row, which has none if its accuracy is `Invalid`.
fn stored_position(cells: &card::Position) -> Result<Option<RepeaterPosition>, CellError> {
    let accuracy = match value("Position", &cells.accuracy)? {
        card::PositionAccuracy::Invalid => return Ok(None),
        card::PositionAccuracy::Approximate => PositionAccuracy::Approximate,
        card::PositionAccuracy::Exact => PositionAccuracy::Exact,
    };
    let latitude = coordinate(["Lat DD", "Lat MM.mm"], &cells.latitude)?;
    let north_south = match value("N/S", &cells.latitude.hemisphere)? {
        card::NorthSouth::North => LatitudeHemisphere::North,
        card::NorthSouth::South => LatitudeHemisphere::South,
    };
    let longitude = coordinate(["Lon DDD", "Lon MM.mm"], &cells.longitude)?;
    let east_west = match value("E/W", &cells.longitude.hemisphere)? {
        card::EastWest::East => LongitudeHemisphere::East,
        card::EastWest::West => LongitudeHemisphere::West,
    };
    Ok(Some(RepeaterPosition {
        accuracy,
        latitude: Latitude::new(north_south, latitude).map_err(|_angle| {
            let most = "at most 90 degrees, with the minutes";
            CellError::new("Lat DD", cells.latitude.degrees.text(), most)
        })?,
        longitude: Longitude::new(east_west, longitude).map_err(|_angle| {
            let most = "at most 180 degrees, with the minutes";
            CellError::new("Lon DDD", cells.longitude.degrees.text(), most)
        })?,
    }))
}

/// The degrees and minutes in the cells with these two columns.
fn coordinate<H>(
    [degrees, minutes]: [&'static str; 2],
    angle: &card::Angle<H>,
) -> Result<Coordinate, CellError> {
    let whole = value(degrees, &angle.degrees)?.get();
    let parts = value(minutes, &angle.minutes)?.ten_thousandths();
    let parts = parts - parts % HUNDREDTH;
    let place = u8::try_from(parts / 10_000)
        .ok()
        .zip(u16::try_from(parts % 10_000).ok());
    let coordinate = place.and_then(|(minutes, parts)| Coordinate::new(whole, minutes, parts).ok());
    Ok(coordinate.unwrap_or_else(|| unreachable!("the minutes of a cell are below 60")))
}

/// The time zone of a cell, cut to quarters of an hour.
fn time_zone(cell: &Field<card::UtcOffset>) -> Result<UtcOffset, CellError> {
    let minutes = value("Time Zone", cell)?.minutes();
    Ok(UtcOffset::from_minutes(minutes / 15 * 15)
        .unwrap_or_else(|_| unreachable!("the time zone of a cell is at most 14 hours")))
}

/// The number of a place, which a file counts from 1 and the memory from 0.
fn place_number<N: TryFrom<u16>, T>(
    column: &'static str,
    cells: &card::Place,
    expected: &'static str,
    index: impl Fn(N) -> Result<T, RepeaterListError>,
) -> Result<T, CellError> {
    let number = cells.number.value().map(|number| number.get() - 1);
    let number = number.and_then(|number| N::try_from(number).ok());
    number
        .and_then(|number| index(number).ok())
        .ok_or_else(|| CellError::new(column, cells.number.text(), expected))
}
