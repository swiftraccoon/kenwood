//! The APRS stations that the radio received: its station list, up to 100.
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::aprs_stations::AprsStations;
//!
//! fn show(memory: &Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     for station in AprsStations::read(memory)?.iter() {
//!         print!("{} ({})", station.name(), station.kind());
//!         if let Some(place) = station.place() {
//!             print!(" at {place}");
//!         }
//!         println!(": {}", station.text());
//!     }
//!     Ok(())
//! }
//! ```
//!
//! [`TmD750::read_memory`] reads [`AprsStations::regions`] from a radio. A
//! standard backup does not hold them. The file that the radio saves with Menu
//! 800 does.
//!
//! The radio has one entry for a station, and one for each object and item, by
//! their names. A new packet takes the entry to the top. It replaces the type,
//! the digipeaters, the comment on the position and the time. The other fields
//! stay until a packet brings new ones, so a course can be older than the time
//! says. A position without an altitude takes the altitude away.
//!
//! # Stored format
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x15000` | 100 | the slots of the stations in the order of the list; `0xFF` for none |
//! | `0x15100` | 100 × 256 | 100 slots |
//!
//! A slot. Numbers are little-endian, and NUL fills the texts:
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 9 | callsign with SSID, or the name of an object or item |
//! | 9 | 6 | the clock of the radio at the last packet: year since 2000, month, day, hour, minute, second; zeros if it was not set |
//! | 15 | 1 | comment on the position, 0 to 14; `0xFF` for none |
//! | 16 | 4 | altitude in meters, signed; 1,000,001 for none |
//! | 20 | 2 | course in degrees; `0xFFFF` for none |
//! | 22 | 2 | speed in knots; `0xFFFF` for none |
//! | 24 | 2 | unknown |
//! | 26 | 2 | rain of the last hour in 1/100 inch; above 999 for none |
//! | 28 | 2 | temperature in °F, signed; 1001 for none |
//! | 30 | 2 | direction of the wind in degrees; `0xFFFF` for none |
//! | 32 | 2 | speed of the wind in miles per hour; `0xFFFF` for none |
//! | 34 | 2 | air pressure in 1/10 hPa; 60,001 for none |
//! | 36 | 1 | humidity in percent; above 100 for none |
//! | 37 | 1 | type, a [`StationKind`] |
//! | 38 | 2 | the groups of the display filter, one bit each: 0 weather, 1 digipeater, 2 mobile, 3 object or item, 5 one-way, 6 others, 7 with a frequency |
//! | 40 | 2 | APRS symbol: table, code |
//! | 42 | 4 | the digits after `PHG`; `0xFF` for none |
//! | 46 | 1 | how many digits of its position the station left out; `0xFF` where there is no such number |
//! | 47 | 1 | bit 2: south; bit 3: west; the others as in a [stored position](super::position) |
//! | 48 | 4 | latitude: degrees, minutes, ten-thousandths of a minute (two bytes); `0xFF` for none |
//! | 52 | 4 | longitude in the same form |
//! | 56 | 42 | comment or status text |
//! | 98 | 9 | the first digipeater |
//! | 161 | 9 | the last digipeater |
//! | 170 | 9 | the station that sent the object or item |
//! | 179 | 1 | `0xFF` |
//!
//! All other bytes are zero. The record of a station that was taken out of the
//! list stays in its slot.
//!
//! [`TmD750::read_memory`]: crate::TmD750::read_memory

use std::fmt;

pub use super::aprs_list::UnreadableRow;
use super::aprs_list::{Listed, name, number, text};
use super::mic_e::MicEFamily;
use super::position::PositionSymbol;
use super::record::{clock, field};
use super::{Configuration, NotRead};
use crate::protocol::mcp::regions::APRS_STATIONS;
use crate::types::{Latitude, Longitude, Place, RealTimeClock, Region};

#[cfg(test)]
#[path = "aprs_stations_tests.rs"]
mod tests;

/// The stations that the radio keeps.
pub const APRS_STATION_CAPACITY: usize = 100;
/// The bytes of a stored station.
pub const APRS_STATION_RECORD_SIZE: usize = 256;

const ORDER: Region = APRS_STATIONS[0];
const RECORDS: Region = APRS_STATIONS[1];
/// The greatest course or direction in degrees.
const FULL_CIRCLE: u16 = 360;

/// What a station is, as the station list of the radio names it.
///
/// It is shown in the words of the radio, such as `Fixed`, `WX`, `TH-D75` or
/// `GOOD/GGA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias = "Display Filter")]
#[non_exhaustive]
pub enum StationKind {
    /// It sent its identification.
    Id,
    /// It sent a status text.
    Status,
    /// It sent a position without a course.
    Fixed,
    /// It sent a position with a course and a speed.
    Moving,
    /// It sent a weather report.
    Weather,
    /// An object.
    Object,
    /// An object that its sender has taken back. The radio lists it only if it
    /// had the object before.
    KilledObject,
    /// An item.
    Item,
    /// An item that its sender has taken back. The radio lists it only if it had
    /// the item before.
    KilledItem,
    /// It sent a position in the compressed format.
    Compressed,
    /// It sent a grid locator.
    GridSquare,
    /// It sent telemetry.
    Telemetry,
    /// It sent corrections for GPS receivers.
    Dgps,
    /// A station of the system NAVITRA.
    Navitra,
    /// It sent a sentence of its GPS receiver.
    Gps {
        /// The sentence.
        sentence: GpsSentence,
        /// Whether the receiver had a position then.
        fix: bool,
    },
    /// It sent a position in the Mic-E format, and the radio does not know its
    /// model.
    MicE(MicEDevice),
    /// A transceiver that the radio knows, such as `TH-D75`.
    Transceiver(&'static str),
    /// A transceiver that one of the user's [Mic-E codes](super::mic_e) names. The
    /// radio shows the model of that entry.
    OwnCode {
        /// The table.
        family: MicEFamily,
        /// The entry in it, counted from 0.
        position: usize,
    },
    /// A number that this crate has no name for.
    Unnamed(u8),
}

/// The sentences of a GPS receiver from which the radio takes a position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GpsSentence {
    /// `$GPGLL`.
    Gll,
    /// `$GPGGA`.
    Gga,
    /// `$GPRMC`.
    Rmc,
}

/// What the packets of a Mic-E device say when they do not say the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias = "MicEncoder")]
pub enum MicEDevice {
    /// Nothing.
    Unknown,
    /// It takes messages.
    Messaging,
    /// Yaesu made it.
    Yaesu,
    /// Kenwood made it.
    Kenwood,
}

impl StationKind {
    /// The type with the number that a slot stores.
    const fn from_stored(stored: u8) -> Self {
        const fn gps(sentence: GpsSentence, fix: bool) -> StationKind {
            StationKind::Gps { sentence, fix }
        }
        const fn own(family: MicEFamily, position: u8) -> StationKind {
            StationKind::OwnCode {
                family,
                position: position as usize,
            }
        }
        match stored {
            0x01 => Self::Id,
            0x02 => Self::Status,
            0x03 | 0x04 => Self::Fixed,
            0x05 => Self::Object,
            0x06 => Self::Weather,
            0x07 => Self::Moving,
            0x08 => Self::MicE(MicEDevice::Unknown),
            0x09 => Self::Transceiver("TH-D7"),
            0x0A => Self::Transceiver("TH-D72"),
            0x0B => Self::Transceiver("TH-D74"),
            0x0C => Self::Transceiver("TM-D700"),
            0x0D => Self::Transceiver("TM-D710"),
            0x0E => gps(GpsSentence::Gll, true),
            0x0F => gps(GpsSentence::Gll, false),
            0x10 => gps(GpsSentence::Gga, true),
            0x11 => gps(GpsSentence::Gga, false),
            0x12 => gps(GpsSentence::Rmc, true),
            0x13 => gps(GpsSentence::Rmc, false),
            0x14 => Self::Compressed,
            0x15 => Self::GridSquare,
            0x16 => Self::Item,
            0x17 => Self::Dgps,
            0x18 => Self::Navitra,
            0x19 => Self::KilledObject,
            0x1A => Self::KilledItem,
            0x1B => Self::MicE(MicEDevice::Messaging),
            0x1C => Self::MicE(MicEDevice::Yaesu),
            0x1D => Self::Transceiver("VX-8"),
            0x1E => Self::Transceiver("VX-8G"),
            0x1F => Self::Transceiver("FTM-350"),
            0x20 => Self::Transceiver("FT1D"),
            0x21 => Self::Transceiver("FTM-400D"),
            0x22 => Self::Transceiver("FT2D"),
            0x23 => Self::Transceiver("FTM-100D"),
            0x24 => Self::MicE(MicEDevice::Kenwood),
            0x25 => Self::Transceiver("FT3D"),
            0x26 => Self::Telemetry,
            0x27 => Self::Transceiver("FTM-300D"),
            0x28 => Self::Transceiver("FTM-200D"),
            0x29 => Self::Transceiver("FT5D"),
            0x2A => Self::Transceiver("TH-D75"),
            0x2B => Self::Transceiver("FTM-500D"),
            0x2C => Self::Transceiver("FTM-510D"),
            0x2D => Self::Transceiver("FTX-1"),
            0x2E => Self::Transceiver("FTM-310D"),
            0x2F => Self::Transceiver("TM-D750"),
            0x80..=0x84 => own(MicEFamily::KenwoodHandheld, stored - 0x80),
            0x85..=0x89 => own(MicEFamily::KenwoodMobile, stored - 0x85),
            0x8A..=0x8E => own(MicEFamily::Yaesu, stored - 0x8A),
            _ => Self::Unnamed(stored),
        }
    }
}

impl fmt::Display for StationKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Id => "ID",
            Self::Status => "Status",
            Self::Fixed => "Fixed",
            Self::Moving => "Moving",
            Self::Weather => "WX",
            Self::Object => "Object",
            Self::KilledObject => "Killed Object",
            Self::Item => "Item",
            Self::KilledItem => "Killed Item",
            Self::Compressed => "Compress",
            Self::GridSquare => "GRID-SQ",
            Self::Telemetry => "Telemetry",
            Self::Dgps => "DGPS",
            Self::Navitra => "NAVITRA",
            Self::Gps { sentence, fix } => match (sentence, fix) {
                (GpsSentence::Gll, true) => "GOOD/GLL",
                (GpsSentence::Gll, false) => "LAST/GLL",
                (GpsSentence::Gga, true) => "GOOD/GGA",
                (GpsSentence::Gga, false) => "LAST/GGA",
                (GpsSentence::Rmc, true) => "GOOD/RMC",
                (GpsSentence::Rmc, false) => "LAST/RMC",
            },
            Self::MicE(MicEDevice::Unknown) => "MicE",
            Self::MicE(MicEDevice::Messaging) => "MicE-MSG",
            Self::MicE(MicEDevice::Yaesu) => "MicE-Y",
            Self::MicE(MicEDevice::Kenwood) => "MicE-K",
            Self::Transceiver(model) => model,
            Self::OwnCode { family, position } => {
                return write!(formatter, "{family} code {position}");
            }
            Self::Unnamed(number) => return write!(formatter, "type {number:#04X}"),
        })
    }
}

/// What a station says of itself with a position in the Mic-E format. It is
/// shown like a value of
/// [`Setting::AprsPositionComment`](crate::Setting::AprsPositionComment).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PositionComment {
    /// `Off Duty`.
    OffDuty,
    /// `Enroute`.
    Enroute,
    /// `In Service`.
    InService,
    /// `Returning`.
    Returning,
    /// `Committed`.
    Committed,
    /// `Special`.
    Special,
    /// `PRIORITY`.
    Priority,
    /// `CUSTOM0` to `CUSTOM6`, with their number.
    Custom(u8),
    /// `EMERGENCY!`: the station calls for help.
    Emergency,
}

impl PositionComment {
    const fn from_stored(stored: u8) -> Option<Self> {
        Some(match stored {
            0 => Self::OffDuty,
            1 => Self::Enroute,
            2 => Self::InService,
            3 => Self::Returning,
            4 => Self::Committed,
            5 => Self::Special,
            6 => Self::Priority,
            7..=13 => Self::Custom(stored - 7),
            14 => Self::Emergency,
            _ => return None,
        })
    }
}

impl fmt::Display for PositionComment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::OffDuty => "Off Duty",
            Self::Enroute => "Enroute",
            Self::InService => "In Service",
            Self::Returning => "Returning",
            Self::Committed => "Committed",
            Self::Special => "Special",
            Self::Priority => "PRIORITY",
            Self::Custom(number) => return write!(formatter, "CUSTOM{number}"),
            Self::Emergency => "EMERGENCY!",
        })
    }
}

/// The weather that a station reports, in the units of APRS. A value that it
/// does not report is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct StationWeather {
    /// Where the wind comes from, in degrees.
    pub wind_direction_degrees: Option<u16>,
    /// The speed of the wind in miles per hour.
    pub wind_speed_mph: Option<u16>,
    /// The temperature in degrees Fahrenheit.
    pub temperature_fahrenheit: Option<i16>,
    /// The rain of the last hour in hundredths of an inch.
    pub rain_hundredths_inch: Option<u16>,
    /// The relative humidity in percent.
    pub humidity_percent: Option<u8>,
    /// The air pressure in tenths of a hectopascal.
    pub pressure_tenths_hpa: Option<u16>,
}

/// The power and the antenna that a station reports (`PHG`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StationAntenna {
    /// The power of the transmitter in watts.
    pub power_watts: u8,
    /// The height of the antenna above the average terrain in feet.
    pub height_feet: u16,
    /// The gain of the antenna in dB.
    pub gain_db: u8,
    /// Where the antenna points, in degrees, or `None` for all directions.
    pub direction_degrees: Option<u16>,
}

impl StationAntenna {
    /// The values of the four digits after `PHG`.
    fn from_digits(digits: [u8; 4]) -> Option<Self> {
        let [power, height, gain, direction] = digits.map(|digit| digit.wrapping_sub(b'0'));
        if power > 9 || height > 9 || gain > 9 || direction > 8 {
            return None;
        }
        Some(Self {
            power_watts: power * power,
            height_feet: 10 << height,
            gain_db: gain,
            direction_degrees: (direction > 0).then(|| 45 * u16::from(direction)),
        })
    }
}

/// A station, an object or an item that the radio received.
///
/// Reading a list never fails because of a station: a field with bytes that
/// make no sense is `None`, and [`Self::to_bytes`] has the bytes.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct AprsStation {
    record: [u8; APRS_STATION_RECORD_SIZE],
}

impl AprsStation {
    /// The station that a slot with these bytes holds.
    #[must_use]
    pub const fn from_bytes(record: [u8; APRS_STATION_RECORD_SIZE]) -> Self {
        Self { record }
    }

    /// The bytes of the station, as the radio stores them.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; APRS_STATION_RECORD_SIZE] {
        self.record
    }

    /// Its callsign with SSID, or the name of the object or item.
    #[must_use]
    pub fn name(&self) -> String {
        text(&self.field::<9>(0))
    }

    /// The station that sent the object or item, or `None` for a station.
    #[must_use]
    pub fn sender(&self) -> Option<String> {
        name(&self.field::<9>(170))
    }

    /// What it is.
    #[must_use]
    pub const fn kind(&self) -> StationKind {
        StationKind::from_stored(self.record[37])
    }

    /// When the last packet came, by the clock of the radio, or `None` if the
    /// clock was not set.
    #[must_use]
    pub fn heard(&self) -> Option<RealTimeClock> {
        clock(self.field(9)).ok()
    }

    /// Where it is.
    #[must_use]
    pub fn place(&self) -> Option<Place> {
        let [flags] = self.field(47);
        Some(Place {
            latitude: Latitude::try_from_stored(flags & 0x04 != 0, self.field(48)).ok()?,
            longitude: Longitude::try_from_stored(flags & 0x08 != 0, self.field(52)).ok()?,
        })
    }

    /// How many digits at the end of its latitude and of its longitude the station
    /// left out, 0 to 4. They are zeros in [`Self::place`].
    #[must_use]
    pub fn position_ambiguity(&self) -> u8 {
        let [digits] = self.field(46);
        if digits <= 4 { digits } else { 0 }
    }

    /// Its altitude in meters.
    #[must_use]
    pub fn altitude_meters(&self) -> Option<i32> {
        const NONE: i32 = 1_000_001;
        let altitude = i32::from_le_bytes(self.field(16));
        (altitude < NONE).then_some(altitude)
    }

    /// Where it moves to, in degrees.
    #[must_use]
    pub fn course_degrees(&self) -> Option<u16> {
        number(&self.record, 20, FULL_CIRCLE)
    }

    /// How fast it moves, in knots.
    #[must_use]
    pub fn speed_knots(&self) -> Option<u16> {
        number(&self.record, 22, u16::MAX - 1)
    }

    /// Its APRS symbol.
    #[must_use]
    pub fn symbol(&self) -> Option<PositionSymbol> {
        let [table, code] = self.field(40);
        PositionSymbol::new(table, code).ok()
    }

    /// What it says of itself, for a position in the Mic-E format.
    #[must_use]
    pub fn position_comment(&self) -> Option<PositionComment> {
        let [comment] = self.field(15);
        PositionComment::from_stored(comment)
    }

    /// The weather, or `None` if no packet had a value.
    #[must_use]
    pub fn weather(&self) -> Option<StationWeather> {
        let [humidity] = self.field(36);
        let temperature = i16::from_le_bytes(self.field(28));
        let weather = StationWeather {
            wind_direction_degrees: number(&self.record, 30, FULL_CIRCLE),
            wind_speed_mph: number(&self.record, 32, u16::MAX - 1),
            temperature_fahrenheit: (temperature <= 999).then_some(temperature),
            rain_hundredths_inch: number(&self.record, 26, 999),
            humidity_percent: (humidity <= 100).then_some(humidity),
            pressure_tenths_hpa: number(&self.record, 34, 60_000),
        };
        (weather != StationWeather::default()).then_some(weather)
    }

    /// Its power and antenna, if it reports them.
    #[must_use]
    pub fn antenna(&self) -> Option<StationAntenna> {
        StationAntenna::from_digits(self.field(42))
    }

    /// The comment of the position, or the status text. The radio keeps the first
    /// 42 bytes.
    #[must_use]
    pub fn text(&self) -> String {
        text(&self.field::<42>(56))
    }

    /// The first digipeater in the path of the last packet, or `None` if there is
    /// none or it has only a general name, such as `WIDE1-1`.
    ///
    /// The packet need not have come through it.
    #[must_use]
    pub fn first_digipeater(&self) -> Option<String> {
        name(&self.field::<9>(98))
    }

    /// The last digipeater that the last packet came through, or `None` if that is
    /// the first one, or if it has only a general name.
    ///
    /// When several names at the end of a path were not used, the radio can store
    /// one of them here.
    #[must_use]
    pub fn last_digipeater(&self) -> Option<String> {
        name(&self.field::<9>(161))
    }

    fn field<const N: usize>(&self, start: usize) -> [u8; N] {
        field(&self.record, start)
    }
}

impl fmt::Debug for AprsStation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AprsStation")
            .field("name", &self.name())
            .field("kind", &self.kind())
            .field("heard", &self.heard())
            .field("place", &self.place())
            .field("text", &self.text())
            .finish_non_exhaustive()
    }
}

/// The stations that the radio received. The default is an empty list.
///
/// They are in the order of the radio's list: the newest first, unless somebody
/// sorted the list at the radio by callsign or by distance.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AprsStations {
    listed: Listed<AprsStation>,
}

impl AprsStations {
    /// Where the stations are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        APRS_STATIONS.to_vec()
    }

    /// Read the stations.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when `memory` does not hold them.
    pub fn read(memory: &Configuration) -> Result<Self, NotRead> {
        let (order, records) = (memory.bytes(ORDER)?, memory.bytes(RECORDS)?);
        Ok(Self {
            listed: Listed::read(order, records, AprsStation::from_bytes),
        })
    }

    /// How many stations there are.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.listed.len()
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.listed.is_empty()
    }

    /// The stations in the order of the list.
    pub fn iter(
        &self,
    ) -> impl DoubleEndedIterator<Item = &AprsStation> + ExactSizeIterator + Clone {
        self.listed.iter()
    }

    /// The station with this number, counted from 0 in the order of
    /// [`Self::iter`].
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&AprsStation> {
        self.listed.get(index)
    }

    /// The rows of the stored order that name no station.
    #[must_use]
    pub fn unreadable(&self) -> &[UnreadableRow] {
        self.listed.unreadable()
    }

    /// Take out the station with this number, counted from 0 in the order of
    /// [`Self::iter`]. Returns `None` past the last station.
    pub fn remove(&mut self, index: usize) -> Option<AprsStation> {
        self.listed.remove(index)
    }

    /// Take out all stations.
    pub fn clear(&mut self) {
        self.listed.clear();
    }

    /// Store the stations in place of those that `memory` holds.
    ///
    /// The record of a station that was taken out stays in the memory until the
    /// radio needs its slot, as when somebody clears a station at the radio. A
    /// list that was not changed alters no byte. In a changed one, an
    /// [unreadable row](Self::unreadable) is dropped.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] when `memory` does not hold the stations; it then stays
    /// as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), NotRead> {
        if Self::read(memory)? == *self {
            return Ok(());
        }
        self.listed.write_order(memory.bytes_mut(ORDER)?);
        self.listed
            .write_records(memory.bytes_mut(RECORDS)?, |_, station| station.record);
        Ok(())
    }
}
