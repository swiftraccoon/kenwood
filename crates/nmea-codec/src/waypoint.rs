//! Waypoints: the stations and objects whose position a radio received.

use std::fmt;

use crate::error::{NmeaError, SentenceField, SentenceKind};
use crate::fields::{Fields, decimal};
use crate::position::Position;
use crate::raw::checked_body;
use crate::time::{UtcDate, UtcTime};

const MAGELLAN: &str = "PMGNWPL";
const KENWOOD: &str = "PKWDWPL";

const METERS_PER_FOOT: f64 = 0.3048;

/// A station, an object or an item whose position a radio received by APRS.
///
/// A TH-D75 or TM-D750 that is set to send waypoints (Menu 590) sends one for
/// each packet with a position. Menu 540 chooses the sentence, and with it what
/// a waypoint tells:
///
/// | Menu 540 | Sentence | Holds |
/// |---|---|---|
/// | NMEA | `$GPWPL` | the name and the position |
/// | MAGELLAN | `$PMGNWPL` | the altitude too |
/// | KENWOOD | `$PKWDWPL` | the altitude, speed, course, symbol, time and date |
///
/// The comment of a packet is in none of them.
///
/// ```
/// use nmea_codec::Sentence;
///
/// let line = "$GPWPL,4807.04,N,01131.00,E,CALL-7*5E";
/// let Sentence::Waypoint(waypoint) = Sentence::parse(line)? else {
///     return Err("another sentence".into());
/// };
/// assert_eq!(waypoint.name(), "CALL-7");
/// assert_eq!(waypoint.position().to_string(), "48.117333, 11.516667");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Waypoint {
    text: String,
    name: String,
    position: Position,
    altitude_meters: Option<f64>,
    speed_knots: Option<f64>,
    course_degrees: Option<f64>,
    symbol: Option<(char, char)>,
    time: Option<UtcTime>,
    date: Option<UtcDate>,
}

/// No number of a sentence is NaN, so each sentence equals itself.
impl Eq for Waypoint {}

impl Waypoint {
    /// The sentence as it came, from `$` to its checksum.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.text.as_str()
    }

    /// The callsign of the station, or the name of the object or item.
    ///
    /// The radio sends only the end of it, as many characters as Menu 541 says: at
    /// first six, which makes `CALL-7` of `N0CALL-7`.
    #[must_use]
    pub const fn name(&self) -> &str {
        self.name.as_str()
    }

    /// The position. Digits that the station hides are read as zeros.
    #[must_use]
    pub const fn position(&self) -> Position {
        self.position
    }

    /// The altitude above mean sea level.
    #[must_use]
    pub const fn altitude_meters(&self) -> Option<f64> {
        self.altitude_meters
    }

    /// The speed over ground.
    ///
    /// When a packet has none, a TM-D750 with firmware 1.02 can repeat the speed
    /// and the course of an earlier packet from the same sender.
    #[must_use]
    pub const fn speed_knots(&self) -> Option<f64> {
        self.speed_knots
    }

    /// The course over ground, clockwise from true north, with the reservation of
    /// [`Self::speed_knots`].
    #[must_use]
    pub const fn course_degrees(&self) -> Option<f64> {
        self.course_degrees
    }

    /// The APRS symbol: its table or overlay, and its code.
    #[must_use]
    pub const fn symbol(&self) -> Option<(char, char)> {
        self.symbol
    }

    /// The time of day by the radio's clock when it received the position.
    #[must_use]
    pub const fn time(&self) -> Option<UtcTime> {
        self.time
    }

    /// The date by the radio's clock when it received the position.
    #[must_use]
    pub const fn date(&self) -> Option<UtcDate> {
        self.date
    }

    /// Whether `line` begins as one of the three sentences.
    pub(crate) fn is_one(line: &str) -> bool {
        let address = line
            .strip_prefix('$')
            .and_then(|body| body.split([',', '*']).next())
            .unwrap_or_default();
        matches!(address, MAGELLAN | KENWOOD)
            || (address.len() == 5 && !address.starts_with('P') && address.ends_with("WPL"))
    }

    /// Read a line for which [`Self::is_one`] is true.
    ///
    /// The radio writes a name and a symbol as they are, and a comma or an asterisk
    /// in them looks like a separator. So the checksum is what follows the last
    /// asterisk, although it covers the text up to the first one only, and the
    /// fields are counted from both ends.
    pub(crate) fn parse(line: &str) -> Result<Self, NmeaError> {
        let body = checked_body(line, |body| body.rsplit_once('*'))?;
        let (address, data) = body.split_once(',').unwrap_or((body, ""));
        let (count, position_at) = if address == KENWOOD { (9, 2) } else { (4, 0) };
        // The comma behind the last field that has a place of its own.
        let end = data.match_indices(',').nth(count - 1);
        let (front, rest) = end.map_or((data, ""), |(comma, _)| {
            (
                data.get(..comma).unwrap_or_default(),
                data.get(comma + 1..).unwrap_or_default(),
            )
        });
        let front = front.replace(' ', "0");
        let fields = Fields::new(SentenceKind::Waypoint, front.split(','), count)?;
        let position = fields
            .position(position_at)?
            .ok_or_else(|| fields.error(position_at, SentenceField::Latitude))?;
        let invalid = |field| NmeaError::Field {
            sentence: SentenceKind::Waypoint,
            field,
            text: rest.to_owned(),
        };
        let mut waypoint = Self {
            text: line.to_owned(),
            name: rest.trim_end().to_owned(),
            position,
            altitude_meters: None,
            speed_knots: None,
            course_degrees: None,
            symbol: None,
            time: None,
            date: None,
        };
        if address == MAGELLAN {
            let (altitude, rest) =
                split_altitude(rest).ok_or_else(|| invalid(SentenceField::Altitude))?;
            // Firmware 1.02 of the TM-D750 leaves out the unit together with the altitude.
            let (unit, rest) = match rest.split_at_checked(2) {
                Some((unit @ ("M," | "F,"), rest)) => (unit, rest),
                _ => ("", rest),
            };
            waypoint.altitude_meters = match (altitude, unit) {
                (Some(_), "") => return Err(invalid(SentenceField::AltitudeUnit)),
                (Some(feet), "F,") => Some(feet * METERS_PER_FOOT),
                (altitude, _) => altitude,
            };
            let name = rest
                .strip_suffix(",,,")
                .or_else(|| rest.split(',').next())
                .unwrap_or_default();
            name.trim_end().clone_into(&mut waypoint.name);
        } else if address == KENWOOD {
            waypoint.time = fields.time(0)?;
            (waypoint.speed_knots, waypoint.course_degrees) = fields.speed_and_course(6)?;
            waypoint.date = fields.date(8)?;
            let (altitude, rest) =
                split_altitude(rest).ok_or_else(|| invalid(SentenceField::Altitude))?;
            waypoint.altitude_meters = altitude;
            let (name, symbol) =
                split_symbol(rest).ok_or_else(|| invalid(SentenceField::Symbol))?;
            name.trim_end().clone_into(&mut waypoint.name);
            waypoint.symbol = Some(symbol);
        }
        Ok(waypoint)
    }
}

/// Writes [`Waypoint::as_str`].
impl fmt::Display for Waypoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

/// The altitude at the start of `rest`, if there is one, and what follows its
/// comma.
///
/// A radio writes six digits. For a negative altitude, firmware 1.02 of the
/// TM-D750 takes each digit from the character `0` instead of adding it: −30 is
/// `0000-0`, and −400 is `000,00`.
fn split_altitude(rest: &str) -> Option<(Option<f64>, &str)> {
    if let Some(rest) = rest.strip_prefix(',') {
        return Some((None, rest));
    }
    if rest.starts_with('0')
        && let Some((digits, rest)) = rest.split_at_checked(6)
        && let Some(rest) = rest.strip_prefix(',')
        && let Some(altitude) = digits.bytes().try_fold(0, |altitude, byte| {
            let digit = i32::from(byte) - i32::from(b'0');
            (-9..=9).contains(&digit).then_some(altitude * 10 + digit)
        })
    {
        return Some((Some(altitude.into()), rest));
    }
    let (text, rest) = rest.split_once(',')?;
    Some((Some(decimal(text)?), rest))
}

/// The name in front of the symbol, and the table and the code of the symbol,
/// which are the last two characters of `rest`.
fn split_symbol(rest: &str) -> Option<(&str, (char, char))> {
    let (name, symbol) = rest.split_at_checked(rest.len().checked_sub(3)?)?;
    let mut symbol = symbol.strip_prefix(',')?.chars();
    Some((name, (symbol.next()?, symbol.next()?)))
}
