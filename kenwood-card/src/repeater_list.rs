//! The repeater list of both radios, and the hotspot list of the TM-D750.
//!
//! A TH-D75 has its lists in `SETTING/RPT_LIST`. A TM-D750 exports the repeater
//! list with Menu 802 and imports it with Menu 812; for the hotspot list these
//! are Menu 804 and 814.
//!
//! A row of either list has the same [`Repeater`]. A row of the repeater list
//! also has the region, country and group to which the repeater belongs, and
//! says which models take it.
//!
//! Kenwood publishes one repeater list for all regions. It can have more rows
//! than the 1,500 that a radio keeps, and so can a [`RepeaterList`].
//! [`RepeaterList::select`] gives the part of it that a TH-D75 imports.

use crate::columns::{Cell, Cells, Columns, columns};
use crate::error::Error;
use crate::field::{CardText, Field};
use crate::table::sealed::Layout;
use crate::table::{Form, Header, Table, check_count};
use crate::text::Encoding;
use crate::value::Callsign;

pub use values::{
    Degrees, EastWest, Frequency, Gateway, Hemisphere, Minutes, NorthSouth, Offset, PlaceNumber,
    PositionAccuracy, RepeaterMode, Shift, Switch, UtcOffset,
};

mod values;

#[cfg(test)]
mod tests;

/// The repeater list of either radio, or Kenwood's list for all regions.
///
/// ```
/// use kenwood_card::repeater_list::{RepeaterList, Shift};
///
/// # let head = "Wn\tWorld Region\tCn\tCountry\tGn\tGroup\tCallsign\tGateway\tLockout\tName\t\
/// #     Sub Name\tFrequency\tShift\tOffset\tMode\tUplink Tone\tDownlink Tone\tPosition\t\
/// #     Lat DD\tLat MM.mm\tN/S\tLon DDD\tLon MM.mm\tE/W\tTime Zone\tTH-D74A\tTH-D74E\t\
/// #     TH-D74\tAux 1\tAux 2\tAux 3";
/// # let row = "4\tNorth America\t1\tUnited States\t7\tConnecticut\tN0CALL B\tN0CALL G\t\
/// #     Off\tHilltop\tNewington\t441.7\t+\t5\tDigital\tOff\tOff\tExact\t41\t30\tN\t72\t15.5\t\
/// #     W\t-05:00\tOn\tOff\tOff\tUSA\tCT\t";
/// # let file = format!("{head}\r\n{row}\r\n").into_bytes();
/// let mut list = RepeaterList::parse(&file)?;
/// for row in list.rows_mut() {
///     let repeater = &mut row.repeater;
///     println!("{} on {} MHz", repeater.callsign, repeater.frequency);
///     if repeater.shift.value() == Some(Shift::Plus) {
///         repeater.sub_name = "shift up".parse()?;
///     }
/// }
/// let changed = list.to_bytes()?;
/// # assert_eq!(RepeaterList::parse(&changed)?.rows()[0].repeater.sub_name, "shift up");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub type RepeaterList = Table<RepeaterRow>;

/// The hotspot list of a TM-D750, with at most 30 rows.
pub type HotspotList = Table<HotspotRow>;

/// A row of the [`RepeaterList`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepeaterRow {
    /// `Wn` and `World Region`.
    pub world_region: Place,
    /// `Cn` and `Country`.
    pub country: Place,
    /// `Gn` and `Group`, the part of the country.
    pub group: Place,
    /// `Callsign` to `Time Zone`.
    pub repeater: Repeater,
    /// `TH-D74A`, `TH-D74E` and `TH-D74`: the models that take the row.
    pub models: Models,
    /// `Aux 1`: the voice code of the country, such as `JPN`.
    pub aux_1: CardText,
    /// `Aux 2`: the voice code of the group, such as `JA1`.
    pub aux_2: CardText,
    /// `Aux 3`.
    pub aux_3: CardText,
}

columns!(RepeaterRow {
    world_region,
    country,
    group,
    repeater,
    models,
    aux_1,
    aux_2,
    aux_3,
});

impl RepeaterRow {
    const HEADER: Header = Header {
        columns: &[
            "Wn",
            "World Region",
            "Cn",
            "Country",
            "Gn",
            "Group",
            "Callsign",
            "Gateway",
            "Lockout",
            "Name",
            "Sub Name",
            "Frequency",
            "Shift",
            "Offset",
            "Mode",
            "Uplink Tone",
            "Downlink Tone",
            "Position",
            "Lat DD",
            "Lat MM.mm",
            "N/S",
            "Lon DDD",
            "Lon MM.mm",
            "E/W",
            "Time Zone",
            "TH-D74A",
            "TH-D74E",
            "TH-D74",
            "Aux 1",
            "Aux 2",
            "Aux 3",
        ],
        ends_with_tab: false,
    };
}

impl Layout for RepeaterRow {
    const FILE: &'static str = "repeater list";
    const HEADERS: &'static [Header] = &[Self::HEADER];
    const CAPACITY: usize = usize::MAX;
    const SHIFT_JIS: bool = true;
}

/// A row of the [`HotspotList`].
///
/// Its form is unverified: it follows the rows of the repeater list, because no
/// radio has exported a hotspot list with rows yet.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HotspotRow {
    /// `Callsign` to `Time Zone`.
    pub repeater: Repeater,
    /// `Aux 1`, as in a [`RepeaterRow`].
    pub aux_1: CardText,
    /// `Aux 2`, as in a [`RepeaterRow`].
    pub aux_2: CardText,
    /// `Aux 3`.
    pub aux_3: CardText,
}

columns!(HotspotRow {
    repeater,
    aux_1,
    aux_2,
    aux_3,
});

impl HotspotRow {
    const HEADER: Header = Header {
        columns: &[
            "Callsign",
            "Gateway",
            "Lockout",
            "Name",
            "Sub Name",
            "Frequency",
            "Shift",
            "Offset",
            "Mode",
            "Uplink Tone",
            "Downlink Tone",
            "Position",
            "Lat DD",
            "Lat MM.mm",
            "N/S",
            "Lon DDD",
            "Lon MM.mm",
            "E/W",
            "Time Zone",
            "Aux 1",
            "Aux 2",
            "Aux 3",
        ],
        ends_with_tab: false,
    };
}

impl Layout for HotspotRow {
    const FILE: &'static str = "hotspot list";
    const HEADERS: &'static [Header] = &[Self::HEADER];
    const CAPACITY: usize = 30;
    const SHIFT_JIS: bool = true;
}

/// A world region, country or group: its number and its name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Place {
    /// The number, by which a radio selects the rows of an import. Countries are
    /// numbered on from one region to the next, and groups from one country to the
    /// next.
    pub number: Field<PlaceNumber>,
    /// The name.
    pub name: CardText,
}

columns!(Place { number, name });

/// A repeater or hotspot, in the columns that both lists have.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Repeater {
    /// `Callsign`, with the module letter in the eighth place. Kenwood's rows
    /// for calls without a repeater have `DIRECT`.
    pub callsign: Field<Callsign>,
    /// `Gateway`: the callsign of its gateway, with `G` in the eighth place.
    pub gateway: Field<Gateway>,
    /// `Lockout`: whether it is locked out.
    pub lockout: Field<Switch>,
    /// `Name`.
    pub name: CardText,
    /// `Sub Name`.
    pub sub_name: CardText,
    /// `Frequency`: the one on which it sends.
    pub frequency: Field<Frequency>,
    /// `Shift`: whether it receives above or below that.
    pub shift: Field<Shift>,
    /// `Offset`: by how much.
    pub offset: Field<Offset>,
    /// `Mode`.
    pub mode: Field<RepeaterMode>,
    /// `Uplink Tone`. Every known row has `Off`.
    pub uplink_tone: CardText,
    /// `Downlink Tone`. Every known row has `Off`.
    pub downlink_tone: CardText,
    /// `Position`: how well the position is known.
    pub position: Field<PositionAccuracy>,
    /// `Lat DD`, `Lat MM.mm` and `N/S`.
    pub latitude: Latitude,
    /// `Lon DDD`, `Lon MM.mm` and `E/W`.
    pub longitude: Longitude,
    /// `Time Zone`: the offset of its local time from UTC.
    pub time_zone: Field<UtcOffset>,
}

columns!(Repeater {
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
    latitude,
    longitude,
    time_zone,
});

/// A latitude or longitude in its three columns.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Angle<H> {
    /// The whole degrees.
    pub degrees: Field<Degrees>,
    /// The minutes.
    pub minutes: Field<Minutes>,
    /// The side of the earth.
    pub hemisphere: Field<H>,
}

/// The latitude of a repeater, at most 90 degrees.
pub type Latitude = Angle<NorthSouth>;

/// The longitude of a repeater, at most 180 degrees.
pub type Longitude = Angle<EastWest>;

impl<H: Hemisphere> Angle<H> {
    /// The angle in degrees, which is negative in the south and west. It is
    /// `None` if a cell has an unknown value, or if the angle is larger than 90
    /// or 180 degrees.
    #[must_use]
    pub fn in_degrees(&self) -> Option<f64> {
        let degrees = self.degrees.value();
        let degrees = degrees.filter(|degrees| Self::has_degrees(*degrees))?;
        let minutes = self.minutes.value();
        let minutes = minutes.filter(|minutes| self.has_minutes(*minutes))?;
        let angle = f64::from(degrees.get()) + f64::from(minutes.ten_thousandths()) / 600_000.0;
        let negative = self.hemisphere.value()? == H::NEGATIVE;
        Some(if negative { -angle } else { angle })
    }

    /// Whether there is such an angle with this many whole degrees.
    const fn has_degrees(degrees: Degrees) -> bool {
        degrees.get() <= H::LIMIT
    }

    /// Whether these minutes can stand beside the degrees: the largest angle
    /// has none.
    fn has_minutes(&self, minutes: Minutes) -> bool {
        let largest = self.degrees.value().map(Degrees::get) == Some(H::LIMIT);
        !largest || minutes.ten_thousandths() == 0
    }
}

impl<H: Hemisphere> Columns for Angle<H> {
    fn read(cells: &mut Cells<'_>) -> Result<Self, Error> {
        Ok(Self {
            degrees: Field::read(cells)?,
            minutes: Field::read(cells)?,
            hemisphere: Field::read(cells)?,
        })
    }

    fn write<'a>(&'a self, cells: &mut Vec<Cell<'a>>) {
        cells.push(self.degrees.cell(Self::has_degrees));
        cells.push(self.minutes.cell(|minutes| self.has_minutes(minutes)));
        self.hemisphere.write(cells);
    }
}

/// The models that take a row. Kenwood's list serves the TH-D74 and the TH-D75;
/// its columns have the names of the TH-D74.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Models {
    /// `TH-D74A`.
    pub th_d74a: Field<Switch>,
    /// `TH-D74E`.
    pub th_d74e: Field<Switch>,
    /// `TH-D74`.
    pub th_d74: Field<Switch>,
}

columns!(Models {
    th_d74a,
    th_d74e,
    th_d74,
});

/// A model of the TH-D75, which selects the rows of an import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportModel {
    /// The TH-D75A of the Americas: column `TH-D74A`.
    ThD75A,
    /// The TH-D75E of Europe: column `TH-D74E`.
    ThD75E,
    /// The TH-D75 of other regions: column `TH-D74`.
    ThD75,
}

impl Models {
    /// Whether `model` takes the row.
    #[must_use]
    pub fn include(&self, model: ImportModel) -> bool {
        let column = match model {
            ImportModel::ThD75A => &self.th_d74a,
            ImportModel::ThD75E => &self.th_d74e,
            ImportModel::ThD75 => &self.th_d74,
        };
        column.value() == Some(Switch::On)
    }
}

/// The part of the world that selects the rows of an import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportArea {
    /// The whole world.
    World,
    /// One world region.
    Region {
        /// Its number.
        world_region: PlaceNumber,
    },
    /// One country.
    Country {
        /// The number of its world region.
        world_region: PlaceNumber,
        /// Its number.
        country: PlaceNumber,
    },
    /// One group of a country.
    Group {
        /// The number of its world region.
        world_region: PlaceNumber,
        /// The number of its country.
        country: PlaceNumber,
        /// Its number.
        group: PlaceNumber,
    },
}

impl RepeaterRow {
    /// Whether the repeater stands in `area`.
    fn is_in(&self, area: ImportArea) -> bool {
        let (region, country, group) = match area {
            ImportArea::World => (None, None, None),
            ImportArea::Region { world_region } => (Some(world_region), None, None),
            ImportArea::Country {
                world_region,
                country,
            } => (Some(world_region), Some(country), None),
            ImportArea::Group {
                world_region,
                country,
                group,
            } => (Some(world_region), Some(country), Some(group)),
        };
        [
            (region, &self.world_region),
            (country, &self.country),
            (group, &self.group),
        ]
        .into_iter()
        .all(|(wanted, place)| wanted.is_none() || place.number.value() == wanted)
    }
}

impl RepeaterList {
    /// How many repeaters a radio keeps.
    pub const RADIO_CAPACITY: usize = 1_500;

    /// A list with these rows, in the form that a TM-D750 writes: UTF-16, with
    /// `CR LF` behind every line.
    #[must_use]
    pub const fn new(rows: Vec<RepeaterRow>) -> Self {
        Self {
            form: Form::of_radio(RepeaterRow::HEADER, Encoding::Utf16Le),
            rows,
        }
    }

    /// The part of this list that a TH-D75 imports for `model` and `area`, in
    /// the same form.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TooManyRows`] if it is more than the radio
    /// [keeps](Self::RADIO_CAPACITY).
    pub fn select(&self, model: ImportModel, area: ImportArea) -> Result<Self, Error> {
        let imported = |row: &&RepeaterRow| row.models.include(model) && row.is_in(area);
        let rows: Vec<RepeaterRow> = self.rows.iter().filter(imported).cloned().collect();
        check_count::<RepeaterRow>(rows.len(), Self::RADIO_CAPACITY)?;
        Ok(Self {
            form: self.form,
            rows,
        })
    }
}

impl HotspotList {
    /// A list with these rows, in the form that a TM-D750 writes: UTF-16, with
    /// `CR LF` behind every line.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TooManyRows`] for more than 30 rows.
    pub fn new(rows: Vec<HotspotRow>) -> Result<Self, Error> {
        check_count::<HotspotRow>(rows.len(), HotspotRow::CAPACITY)?;
        Ok(Self {
            form: Form::of_radio(HotspotRow::HEADER, Encoding::Utf16Le),
            rows,
        })
    }
}
