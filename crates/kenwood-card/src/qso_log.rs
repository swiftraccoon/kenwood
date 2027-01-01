//! The QSO log: what a radio sent and received.
//!
//! The logs are in the folder `QSO_LOG`. Menu 180 of a TH-D75 and Menu 170 of a
//! TM-D750 turn them on. A TM-D750 logs no APRS packets, and its own position
//! only when it has one.

use std::fmt;
use std::str::FromStr;

use crate::columns::columns;
use crate::field::sealed::Value;
use crate::field::{CardText, Field, ValueError};
use crate::table::sealed::Layout;
use crate::table::{Form, Header, Table};
use crate::text::Encoding;
use crate::value::{Radio, error, spellings, whole};

#[cfg(test)]
mod tests;

/// A QSO log of either radio.
///
/// The TH-D75 names its files `YYYYMMDD_HHMMSS.csv` and the TM-D750
/// `YYYYMMDD_HHMMSS.tsv`. Both are UTF-8 with a tab between two cells, and
/// their columns are the same, but for two names; the lines of a TM-D750 also
/// end with a tab.
///
/// ```
/// use kenwood_card::qso_log::{Direction, QsoLog};
///
/// # let head = "TX/RX\tDate\tFrequency\tMode\tMy Latitude\tMy Longitude\tMy Altitude\t\
/// #     RF Power\tS Meter\tCaller\tMemo\tCalled\tRPT1\tRPT2\tMessage\tRepeater Control\t\
/// #     BK\tEMR\tFast Data\tLatitude\tLongitude\tAltitude\tCourse\tSpeed\t";
/// # let row = "RX\t2026/03/28 14:30\t145.670.000\tDV\t\t\t\tMID\t\tN0CALL\t\tW1AW\t\t\tHello\t\
/// #     \t\t\t0\t\t\t\t\t\t";
/// # let file = format!("{head}\r\n{row}\r\n").into_bytes();
/// let log = QsoLog::parse(&file)?;
/// for row in log.rows() {
///     if row.direction.value() == Some(Direction::Received) {
///         println!("{} heard {} on {}", row.date, row.caller, row.frequency);
///     }
/// }
/// # assert_eq!(log.rows()[0].message, "Hello");
/// # assert_eq!(log.to_bytes()?, file);
/// # Ok::<(), kenwood_card::Error>(())
/// ```
pub type QsoLog = Table<QsoRow>;

/// A row of the [`QsoLog`].
///
/// The values are those that the user manuals of both radios list. The
/// spellings of the TM-D750 are unverified. Columns whose form is not known are
/// plain text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QsoRow {
    /// `TX/RX`.
    pub direction: Field<Direction>,
    /// `Date`.
    pub date: Field<QsoTime>,
    /// `Frequency`.
    pub frequency: Field<QsoFrequency>,
    /// `Mode`.
    pub mode: Field<QsoMode>,
    /// `My Latitude`: that of this radio.
    pub my_latitude: CardText,
    /// `My Longitude`: that of this radio.
    pub my_longitude: CardText,
    /// `My Altitude`: that of this radio.
    pub my_altitude: CardText,
    /// `RF Power`.
    pub rf_power: Field<RfPower>,
    /// `S Meter`.
    pub s_meter: CardText,
    /// `Caller`.
    pub caller: CardText,
    /// `Memo`.
    pub memo: CardText,
    /// `Called`.
    pub called: CardText,
    /// `Rx RPT1` of the TH-D75, `RPT1` of the TM-D750.
    pub rpt1: CardText,
    /// `Rx RPT2` of the TH-D75, `RPT2` of the TM-D750.
    pub rpt2: CardText,
    /// `Message`.
    pub message: CardText,
    /// `Repeater Control`.
    pub repeater_control: CardText,
    /// `BK`.
    pub bk: CardText,
    /// `EMR`.
    pub emr: CardText,
    /// `Fast Data`.
    pub fast_data: Field<FastData>,
    /// `Latitude`: that of the other station.
    pub latitude: CardText,
    /// `Longitude`: that of the other station.
    pub longitude: CardText,
    /// `Altitude`: that of the other station.
    pub altitude: CardText,
    /// `Course`: that of the other station.
    pub course: CardText,
    /// `Speed`: that of the other station.
    pub speed: CardText,
}

columns!(QsoRow {
    direction,
    date,
    frequency,
    mode,
    my_latitude,
    my_longitude,
    my_altitude,
    rf_power,
    s_meter,
    caller,
    memo,
    called,
    rpt1,
    rpt2,
    message,
    repeater_control,
    bk,
    emr,
    fast_data,
    latitude,
    longitude,
    altitude,
    course,
    speed,
});

/// The names of the columns, with those of the two repeaters.
macro_rules! column_names {
    ($rpt1:literal, $rpt2:literal) => {
        &[
            "TX/RX",
            "Date",
            "Frequency",
            "Mode",
            "My Latitude",
            "My Longitude",
            "My Altitude",
            "RF Power",
            "S Meter",
            "Caller",
            "Memo",
            "Called",
            $rpt1,
            $rpt2,
            "Message",
            "Repeater Control",
            "BK",
            "EMR",
            "Fast Data",
            "Latitude",
            "Longitude",
            "Altitude",
            "Course",
            "Speed",
        ]
    };
}

impl QsoRow {
    const TH_D75_HEADER: Header = Header {
        columns: column_names!("Rx RPT1", "Rx RPT2"),
        ends_with_tab: false,
    };
    const TM_D750_HEADER: Header = Header {
        columns: column_names!("RPT1", "RPT2"),
        ends_with_tab: true,
    };
}

impl Layout for QsoRow {
    const FILE: &'static str = "QSO log";
    const HEADERS: &'static [Header] = &[Self::TH_D75_HEADER, Self::TM_D750_HEADER];
    const CAPACITY: usize = usize::MAX;
    const SHIFT_JIS: bool = false;
}

impl QsoLog {
    /// A log with these rows, in the form that `radio` writes.
    #[must_use]
    pub const fn new(radio: Radio, rows: Vec<QsoRow>) -> Self {
        let header = match radio {
            Radio::ThD75 => QsoRow::TH_D75_HEADER,
            Radio::TmD750 => QsoRow::TM_D750_HEADER,
        };
        Self {
            form: Form::of_radio(header, Encoding::Utf8),
            rows,
        }
    }
}

spellings! {
    /// Who sent: the column `TX/RX`.
    pub enum Direction: "`TX` or `RX`" {
        /// `TX`: this radio.
        Sent = "TX",
        /// `RX`: another station.
        Received = "RX",
    }
}

spellings! {
    /// The column `Mode`.
    ///
    /// Narrow FM is `FM-N` in the user manual of the TH-D75 and `NFM` in that of
    /// the TM-D750. Which of them a TM-D750 writes is unverified, so both are
    /// read, and a new cell gets `FM-N`.
    pub enum QsoMode: "`DV`, `FM`, `FM-N` or `NFM`" {
        /// `DV`: D-STAR voice.
        Dv = "DV",
        /// `FM`.
        Fm = "FM",
        /// `FM-N` or `NFM`: narrow FM.
        FmNarrow = "FM-N" | "NFM",
    }
}

spellings! {
    /// The transmit power: the column `RF Power`.
    pub enum RfPower: "`S-LOW`, `LOW1`, `LOW2`, `MID` or `HIGH`" {
        /// `S-LOW`, the lowest.
        SuperLow = "S-LOW",
        /// `LOW1`.
        Low1 = "LOW1",
        /// `LOW2`.
        Low2 = "LOW2",
        /// `MID`.
        Medium = "MID",
        /// `HIGH`.
        High = "HIGH",
    }
}

spellings! {
    /// Whether D-STAR data came in place of voice too: the column `Fast Data`.
    pub enum FastData: "`0` or `1`" {
        /// `0`.
        Off = "0",
        /// `1`.
        On = "1",
    }
}

/// The frequency of a QSO: the column `Frequency`.
///
/// The file has it in hertz, with a point behind the megahertz and behind the
/// kilohertz, each in three digits.
///
/// ```
/// use kenwood_card::qso_log::QsoFrequency;
///
/// let frequency: QsoFrequency = "145.670.000".parse()?;
/// assert_eq!(frequency.hertz(), 145_670_000);
/// # Ok::<(), kenwood_card::ValueError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct QsoFrequency(u32);

impl QsoFrequency {
    /// Take a frequency in hertz.
    ///
    /// # Errors
    ///
    /// Returns [`ValueError`] from 1 GHz on, for which the column has no room.
    pub const fn from_hertz(hertz: u32) -> Result<Self, ValueError> {
        if hertz >= 1_000_000_000 {
            return Err(error::<Self>());
        }
        Ok(Self(hertz))
    }

    /// The frequency in hertz.
    #[must_use]
    pub const fn hertz(self) -> u32 {
        self.0
    }

    /// Read three groups of three digits.
    fn read(text: &str) -> Option<Self> {
        let group = |digits: &str| whole::<u32>(digits).filter(|_number| digits.len() == 3);
        let (megahertz, rest) = text.split_once('.')?;
        let (kilohertz, hertz) = rest.split_once('.')?;
        let kilohertz = group(megahertz)? * 1_000 + group(kilohertz)?;
        Some(Self(kilohertz * 1_000 + group(hertz)?))
    }
}

impl FromStr for QsoFrequency {
    type Err = ValueError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::read(text).ok_or_else(error::<Self>)
    }
}

impl fmt::Display for QsoFrequency {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kilohertz, hertz) = (self.0 / 1_000, self.0 % 1_000);
        let (megahertz, kilohertz) = (kilohertz / 1_000, kilohertz % 1_000);
        write!(formatter, "{megahertz:03}.{kilohertz:03}.{hertz:03}")
    }
}

impl Value for QsoFrequency {
    const EXPECTED: &'static str = "a frequency such as `145.670.000`";
}

/// The minute in which a QSO began, by the clock of the radio: the column
/// `Date`.
///
/// ```
/// use kenwood_card::qso_log::QsoTime;
///
/// let time: QsoTime = "2026/03/28 14:30".parse()?;
/// assert_eq!((time.year(), time.month(), time.day()), (2026, 3, 28));
/// assert_eq!((time.hour(), time.minute()), (14, 30));
/// # Ok::<(), kenwood_card::ValueError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct QsoTime {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
}

impl QsoTime {
    /// The year.
    #[must_use]
    pub const fn year(self) -> u16 {
        self.year
    }

    /// The month, from 1 to 12.
    #[must_use]
    pub const fn month(self) -> u8 {
        self.month
    }

    /// The day of the month, from 1.
    #[must_use]
    pub const fn day(self) -> u8 {
        self.day
    }

    /// The hour, from 0 to 23.
    #[must_use]
    pub const fn hour(self) -> u8 {
        self.hour
    }

    /// The minute, from 0 to 59.
    #[must_use]
    pub const fn minute(self) -> u8 {
        self.minute
    }

    /// Read `YYYY/MM/DD HH:MM`.
    fn read(text: &str) -> Option<Self> {
        let number = |digits: &str, length| {
            let number = whole::<u16>(digits)?;
            (digits.len() == length).then_some(number)
        };
        let short = |digits| u8::try_from(number(digits, 2)?).ok();
        let (date, time) = text.split_once(' ')?;
        let (year, date) = date.split_once('/')?;
        let (month, day) = date.split_once('/')?;
        let (hour, minute) = time.split_once(':')?;
        let time = Self {
            year: number(year, 4)?,
            month: short(month)?,
            day: short(day)?,
            hour: short(hour)?,
            minute: short(minute)?,
        };
        let exists = time.year > 0
            && (1..=days_in_month(time.year, time.month)).contains(&time.day)
            && time.hour < 24
            && time.minute < 60;
        exists.then_some(time)
    }
}

/// The number of days in a month, or 0 if there is no such month.
const fn days_in_month(year: u16, month: u8) -> u8 {
    let is_leap_year =
        year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year => 29,
        2 => 28,
        _ => 0,
    }
}

impl FromStr for QsoTime {
    type Err = ValueError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::read(text).ok_or_else(error::<Self>)
    }
}

impl fmt::Display for QsoTime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            year,
            month,
            day,
            hour,
            minute,
        } = self;
        write!(
            formatter,
            "{year:04}/{month:02}/{day:02} {hour:02}:{minute:02}"
        )
    }
}

impl Value for QsoTime {
    const EXPECTED: &'static str = "a time such as `2026/03/28 14:30`";
}
