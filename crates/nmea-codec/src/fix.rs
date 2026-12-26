//! What the sentences of one moment say together.

use std::fmt;

use crate::gga::Gga;
use crate::kind::FixKind;
use crate::position::Position;
use crate::rmc::Rmc;
use crate::sentence::Sentence;
use crate::time::{UtcDate, UtcTime};

/// Where a receiver is and how it moves.
///
/// The `Display` is one line, such as
/// `48.117300, 11.516667, 545.4 m, 8 satellites`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fix {
    position: Position,
    time: UtcTime,
    date: Option<UtcDate>,
    kind: Option<FixKind>,
    altitude_meters: Option<f64>,
    speed_knots: Option<f64>,
    course_degrees: Option<f64>,
    satellites: Option<u8>,
    hdop: Option<f64>,
}

/// No number of a fix is NaN, so each fix equals itself.
impl Eq for Fix {}

impl Fix {
    /// The position.
    #[must_use]
    pub const fn position(&self) -> Position {
        self.position
    }

    /// The time of day of the fix.
    #[must_use]
    pub const fn time(&self) -> UtcTime {
        self.time
    }

    /// The date of the fix, from RMC.
    #[must_use]
    pub const fn date(&self) -> Option<UtcDate> {
        self.date
    }

    /// How the receiver found the position.
    #[must_use]
    pub const fn kind(&self) -> Option<FixKind> {
        self.kind
    }

    /// The altitude above mean sea level, from GGA.
    #[must_use]
    pub const fn altitude_meters(&self) -> Option<f64> {
        self.altitude_meters
    }

    /// The speed over ground, from RMC.
    #[must_use]
    pub const fn speed_knots(&self) -> Option<f64> {
        self.speed_knots
    }

    /// The course over ground, clockwise from true north, from RMC. A receiver that
    /// stands still may have none.
    #[must_use]
    pub const fn course_degrees(&self) -> Option<f64> {
        self.course_degrees
    }

    /// How many satellites the receiver uses, from GGA.
    #[must_use]
    pub const fn satellites(&self) -> Option<u8> {
        self.satellites
    }

    /// The horizontal dilution of precision, from GGA.
    #[must_use]
    pub const fn hdop(&self) -> Option<f64> {
        self.hdop
    }
}

impl fmt::Display for Fix {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.position.fmt(formatter)?;
        if let Some(altitude) = self.altitude_meters {
            write!(formatter, ", {altitude} m")?;
        }
        if let Some(satellites) = self.satellites {
            write!(formatter, ", {satellites} satellites")?;
        }
        Ok(())
    }
}

/// Puts the GGA and RMC sentences of a receiver together to a [`Fix`].
///
/// A receiver sends both for each moment. A sentence with another time begins a
/// new moment, and what the reader had from the one before is gone.
///
/// ```
/// use nmea_codec::{FixReader, Sentence};
///
/// let mut reader = FixReader::new();
/// for line in [
///     "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47",
///     "$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A",
/// ] {
///     reader.push(&Sentence::parse(line)?);
/// }
/// let fix = reader.fix().ok_or("the receiver has no fix")?;
/// assert_eq!(fix.to_string(), "48.117300, 11.516667, 545.4 m, 8 satellites");
/// assert_eq!(fix.speed_knots(), Some(22.4));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FixReader {
    gga: Option<Gga>,
    rmc: Option<Rmc>,
}

impl FixReader {
    /// A reader without a sentence.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            gga: None,
            rmc: None,
        }
    }

    /// Take the next sentence of the receiver. All but GGA and RMC change nothing.
    pub fn push(&mut self, sentence: &Sentence) {
        match sentence {
            Sentence::Gga(gga) => {
                let _old = self.rmc.take_if(|rmc| rmc.time() != gga.time());
                self.gga = Some(gga.clone());
            }
            Sentence::Rmc(rmc) => {
                let _old = self.gga.take_if(|gga| gga.time() != rmc.time());
                self.rmc = Some(rmc.clone());
            }
            _ => {}
        }
    }

    /// Forget all sentences, after a line that could not be read for example.
    pub fn clear(&mut self) {
        *self = Self::new();
    }

    /// The time of the present moment, or `None` when there is no sentence or the
    /// receiver does not know it.
    #[must_use]
    pub fn time(&self) -> Option<UtcTime> {
        self.gga
            .as_ref()
            .map_or_else(|| self.rmc.as_ref().and_then(Rmc::time), Gga::time)
    }

    /// Whether there is no sentence.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.gga.is_none() && self.rmc.is_none()
    }

    /// Whether both sentences of the present moment are there.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.gga.is_some() && self.rmc.is_some()
    }

    /// What the sentences of the present moment say, also when only one is there.
    ///
    /// Returns `None` when one of them has no fix ([`Gga::has_fix`],
    /// [`Rmc::has_fix`]) or when they name two positions.
    #[must_use]
    pub fn fix(&self) -> Option<Fix> {
        let (gga, rmc) = (self.gga.as_ref(), self.rmc.as_ref());
        if gga.is_some_and(|gga| !gga.has_fix()) || rmc.is_some_and(|rmc| !rmc.has_fix()) {
            return None;
        }
        let position = match (gga.and_then(Gga::position), rmc.and_then(Rmc::position)) {
            (Some(one), Some(other)) if one != other => return None,
            (one, other) => one.or(other)?,
        };
        Some(Fix {
            position,
            time: self.time()?,
            date: rmc.and_then(Rmc::date),
            kind: gga.map(Gga::kind).or_else(|| rmc.and_then(Rmc::kind)),
            altitude_meters: gga.and_then(Gga::altitude_meters),
            speed_knots: rmc.and_then(Rmc::speed_knots),
            course_degrees: rmc.and_then(Rmc::course_degrees),
            satellites: gga.and_then(Gga::satellites),
            hdop: gga.and_then(Gga::hdop),
        })
    }
}
