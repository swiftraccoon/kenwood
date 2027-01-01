//! Latitude and longitude, as the radio stores them for repeaters and
//! positions.

use std::fmt;

use nmea_codec::{GridLocator, Position};

use crate::error::{SettingName, ValidationError};

/// The most degrees of a latitude.
const LATITUDE_LIMIT: u8 = 90;
/// The most degrees of a longitude.
const LONGITUDE_LIMIT: u8 = 180;

/// An angle in whole degrees, whole minutes, and ten-thousandths of a minute.
/// It is shown as `41°42.8820'`.
///
/// The memory of the radio has four bytes for it: the degrees, the minutes, and
/// the ten-thousandths of a minute as a little-endian `u16`. The hemisphere is
/// a bit in another byte.
///
/// ```
/// use kenwood_tmd750::types::{Coordinate, Latitude, LatitudeHemisphere};
///
/// let half = Coordinate::new(41, 30, 0)?;
/// assert_eq!(Latitude::new(LatitudeHemisphere::South, half)?.degrees(), -41.5);
/// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Coordinate {
    degrees: u8,
    minutes: u8,
    ten_thousandths: u16,
}

impl Coordinate {
    /// Check the minutes. [`Latitude::new`] and [`Longitude::new`] check the
    /// degrees.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] for more than 59 minutes or
    /// more than 9,999 ten-thousandths.
    pub const fn new(
        degrees: u8,
        minutes: u8,
        ten_thousandths: u16,
    ) -> Result<Self, ValidationError> {
        if minutes > 59 {
            return Err(ValidationError::SettingOutOfRange {
                setting: SettingName::PositionMinutes,
                value: minutes as u64,
                max: 59,
            });
        }
        if ten_thousandths > 9999 {
            return Err(ValidationError::SettingOutOfRange {
                setting: SettingName::PositionMinuteFraction,
                value: ten_thousandths as u64,
                max: 9999,
            });
        }
        Ok(Self {
            degrees,
            minutes,
            ten_thousandths,
        })
    }

    /// The whole degrees.
    #[must_use]
    pub const fn degrees(self) -> u8 {
        self.degrees
    }

    /// The whole minutes, 0 to 59.
    #[must_use]
    pub const fn minutes(self) -> u8 {
        self.minutes
    }

    /// The ten-thousandths of a minute, 0 to 9,999.
    #[must_use]
    pub const fn ten_thousandths(self) -> u16 {
        self.ten_thousandths
    }

    /// The angle in decimal degrees.
    fn magnitude(self) -> f64 {
        let minutes = f64::from(self.minutes) + f64::from(self.ten_thousandths) / 10_000.0;
        f64::from(self.degrees) + minutes / 60.0
    }

    /// The angle nearest to `degrees`, whatever its sign, or `None` above
    /// `limit` degrees and for what is no number.
    fn nearest(degrees: f64, limit: u8) -> Option<Self> {
        let size = degrees.abs();
        if size > f64::from(limit) {
            return None;
        }
        // From the digits, because `as` would make 0 of what is no number.
        let units: u32 = format!("{:.0}", size * 600_000.0).parse().ok()?;
        Some(Self {
            degrees: u8::try_from(units / 600_000).ok()?,
            minutes: u8::try_from(units / 10_000 % 60).ok()?,
            ten_thousandths: u16::try_from(units % 10_000).ok()?,
        })
    }

    /// Whether the angle is more than `limit` degrees.
    const fn exceeds(self, limit: u8) -> bool {
        self.degrees > limit
            || (self.degrees == limit && (self.minutes > 0 || self.ten_thousandths > 0))
    }

    /// Take the four bytes of the memory without a check.
    pub(crate) const fn from_stored(stored: [u8; 4]) -> Self {
        let [degrees, minutes, low, high] = stored;
        Self {
            degrees,
            minutes,
            ten_thousandths: u16::from_le_bytes([low, high]),
        }
    }

    /// Check the four bytes of the memory as [`Self::new`] does.
    const fn try_from_stored(stored: [u8; 4]) -> Result<Self, ValidationError> {
        let angle = Self::from_stored(stored);
        Self::new(angle.degrees, angle.minutes, angle.ten_thousandths)
    }

    /// The four bytes for the memory.
    pub(crate) const fn to_stored(self) -> [u8; 4] {
        let [low, high] = self.ten_thousandths.to_le_bytes();
        [self.degrees, self.minutes, low, high]
    }
}

impl fmt::Display for Coordinate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}°{:02}.{:04}'",
            self.degrees, self.minutes, self.ten_thousandths
        )
    }
}

/// North or south of the equator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LatitudeHemisphere {
    /// North.
    North,
    /// South.
    South,
}

/// East or west of Greenwich.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LongitudeHemisphere {
    /// East.
    East,
    /// West.
    West,
}

/// A latitude, up to 90 degrees north or south. It is shown as `N 41°42.8820'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Latitude {
    hemisphere: LatitudeHemisphere,
    coordinate: Coordinate,
}

impl Latitude {
    /// Check the degrees.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] beyond 90 degrees.
    pub const fn new(
        hemisphere: LatitudeHemisphere,
        coordinate: Coordinate,
    ) -> Result<Self, ValidationError> {
        if coordinate.exceeds(LATITUDE_LIMIT) {
            return Err(ValidationError::SettingOutOfRange {
                setting: SettingName::LatitudeDegrees,
                value: coordinate.degrees as u64,
                max: LATITUDE_LIMIT as u64,
            });
        }
        Ok(Self {
            hemisphere,
            coordinate,
        })
    }

    /// The latitude nearest to `degrees`, which are negative in the south. The
    /// radio keeps ten-thousandths of a minute, about 20 cm.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::DegreesOutOfRange`] beyond 90 degrees.
    pub fn from_degrees(degrees: f64) -> Result<Self, ValidationError> {
        let coordinate = Coordinate::nearest(degrees, LATITUDE_LIMIT).ok_or_else(|| {
            ValidationError::DegreesOutOfRange {
                angle: SettingName::LatitudeDegrees,
                degrees: degrees.to_string(),
                max: LATITUDE_LIMIT,
            }
        })?;
        Ok(Self {
            hemisphere: if degrees < 0.0 {
                LatitudeHemisphere::South
            } else {
                LatitudeHemisphere::North
            },
            coordinate,
        })
    }

    /// Take a latitude of the memory without a check.
    pub(crate) const fn from_stored(south: bool, stored: [u8; 4]) -> Self {
        Self {
            hemisphere: if south {
                LatitudeHemisphere::South
            } else {
                LatitudeHemisphere::North
            },
            coordinate: Coordinate::from_stored(stored),
        }
    }

    /// Check a latitude of the memory. The bytes of an empty one, `0xFF`, are
    /// none.
    pub(crate) fn try_from_stored(south: bool, stored: [u8; 4]) -> Result<Self, ValidationError> {
        let hemisphere = Self::from_stored(south, stored).hemisphere;
        Self::new(hemisphere, Coordinate::try_from_stored(stored)?)
    }

    /// North or south.
    #[must_use]
    pub const fn hemisphere(self) -> LatitudeHemisphere {
        self.hemisphere
    }

    /// The angle from the equator.
    #[must_use]
    pub const fn coordinate(self) -> Coordinate {
        self.coordinate
    }

    /// Decimal degrees, negative in the south.
    #[must_use]
    pub fn degrees(self) -> f64 {
        match self.hemisphere {
            LatitudeHemisphere::North => self.coordinate.magnitude(),
            LatitudeHemisphere::South => -self.coordinate.magnitude(),
        }
    }
}

impl fmt::Display for Latitude {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let letter = match self.hemisphere {
            LatitudeHemisphere::North => 'N',
            LatitudeHemisphere::South => 'S',
        };
        write!(formatter, "{letter} {}", self.coordinate)
    }
}

/// A longitude, up to 180 degrees east or west. It is shown as
/// `W 72°43.6320'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Longitude {
    hemisphere: LongitudeHemisphere,
    coordinate: Coordinate,
}

impl Longitude {
    /// Check the degrees.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] beyond 180 degrees.
    pub const fn new(
        hemisphere: LongitudeHemisphere,
        coordinate: Coordinate,
    ) -> Result<Self, ValidationError> {
        if coordinate.exceeds(LONGITUDE_LIMIT) {
            return Err(ValidationError::SettingOutOfRange {
                setting: SettingName::LongitudeDegrees,
                value: coordinate.degrees as u64,
                max: LONGITUDE_LIMIT as u64,
            });
        }
        Ok(Self {
            hemisphere,
            coordinate,
        })
    }

    /// The longitude nearest to `degrees`, which are negative in the west. The
    /// radio keeps ten-thousandths of a minute.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::DegreesOutOfRange`] beyond 180 degrees.
    pub fn from_degrees(degrees: f64) -> Result<Self, ValidationError> {
        let coordinate = Coordinate::nearest(degrees, LONGITUDE_LIMIT).ok_or_else(|| {
            ValidationError::DegreesOutOfRange {
                angle: SettingName::LongitudeDegrees,
                degrees: degrees.to_string(),
                max: LONGITUDE_LIMIT,
            }
        })?;
        Ok(Self {
            hemisphere: if degrees < 0.0 {
                LongitudeHemisphere::West
            } else {
                LongitudeHemisphere::East
            },
            coordinate,
        })
    }

    /// Take a longitude of the memory without a check.
    pub(crate) const fn from_stored(west: bool, stored: [u8; 4]) -> Self {
        Self {
            hemisphere: if west {
                LongitudeHemisphere::West
            } else {
                LongitudeHemisphere::East
            },
            coordinate: Coordinate::from_stored(stored),
        }
    }

    /// Check a longitude of the memory. The bytes of an empty one, `0xFF`, are
    /// none.
    pub(crate) fn try_from_stored(west: bool, stored: [u8; 4]) -> Result<Self, ValidationError> {
        let hemisphere = Self::from_stored(west, stored).hemisphere;
        Self::new(hemisphere, Coordinate::try_from_stored(stored)?)
    }

    /// East or west.
    #[must_use]
    pub const fn hemisphere(self) -> LongitudeHemisphere {
        self.hemisphere
    }

    /// The angle from Greenwich.
    #[must_use]
    pub const fn coordinate(self) -> Coordinate {
        self.coordinate
    }

    /// Decimal degrees, negative in the west.
    #[must_use]
    pub fn degrees(self) -> f64 {
        match self.hemisphere {
            LongitudeHemisphere::East => self.coordinate.magnitude(),
            LongitudeHemisphere::West => -self.coordinate.magnitude(),
        }
    }
}

impl fmt::Display for Longitude {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let letter = match self.hemisphere {
            LongitudeHemisphere::East => 'E',
            LongitudeHemisphere::West => 'W',
        };
        write!(formatter, "{letter} {}", self.coordinate)
    }
}

/// A place on the earth.
///
/// ```
/// use kenwood_tmd750::types::Place;
///
/// let place = Place::from_degrees(41.7147, -72.7272)?;
/// assert_eq!(place.to_string(), "N 41°42.8820' W 72°43.6320'");
/// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Place {
    /// The latitude.
    pub latitude: Latitude,
    /// The longitude.
    pub longitude: Longitude,
}

impl Place {
    /// The place nearest to a latitude and a longitude in decimal degrees, which
    /// are negative in the south and in the west.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::DegreesOutOfRange`] beyond 90 degrees of
    /// latitude or 180 degrees of longitude.
    pub fn from_degrees(latitude: f64, longitude: f64) -> Result<Self, ValidationError> {
        Ok(Self {
            latitude: Latitude::from_degrees(latitude)?,
            longitude: Longitude::from_degrees(longitude)?,
        })
    }

    /// The grid square that the place is in, by the Maidenhead locator system,
    /// which the radio calls `Maidenhead Grid` in Menu 974.
    ///
    /// ```
    /// use kenwood_tmd750::types::Place;
    ///
    /// let place = Place::from_degrees(41.7147, -72.7272)?;
    /// assert_eq!(place.grid_locator().as_str(), "FN31PR");
    /// assert_eq!(place.grid_locator().square(), "FN31");
    /// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
    /// ```
    #[must_use]
    pub fn grid_locator(self) -> GridLocator {
        Position::from(self).grid_locator()
    }
}

impl fmt::Display for Place {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}", self.latitude, self.longitude)
    }
}

/// The same place in decimal degrees. [`Position::distance_km`] and
/// [`Position::bearing_degrees`] lead from one place to another:
///
/// ```
/// use kenwood_tmd750::types::Place;
/// use nmea_codec::Position;
///
/// let here = Position::from(Place::from_degrees(41.7147, -72.7272)?);
/// let there = Position::from(Place::from_degrees(41.7147, -72.0)?);
/// assert_eq!(here.distance_km(there).round(), 60.0);
/// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
/// ```
impl From<Place> for Position {
    fn from(place: Place) -> Self {
        let (latitude, longitude) = (place.latitude.degrees(), place.longitude.degrees());
        match Self::new(latitude, longitude) {
            Ok(position) => position,
            Err(error) => unreachable!("both angles are within their limits: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn decimal_degrees_become_the_nearest_angle_of_the_radio() -> TestResult {
        let shown = |latitude, longitude| {
            Place::from_degrees(latitude, longitude).map(|place| place.to_string())
        };
        assert_eq!(shown(41.7147, -72.7272)?, "N 41°42.8820' W 72°43.6320'");
        assert_eq!(
            shown(-35.6995, 139.770_667)?,
            "S 35°41.9700' E 139°46.2400'"
        );
        assert_eq!(shown(0.0, -0.0)?, "N 0°00.0000' E 0°00.0000'");
        assert_eq!(shown(-90.0, 180.0)?, "S 90°00.0000' E 180°00.0000'");
        // 59.99999 minutes are nearer to the next degree.
        assert_eq!(
            shown(9.999_999_9, 0.1 / 600.0)?,
            "N 10°00.0000' E 0°00.0100'"
        );
        let place = Place::from_degrees(-12.345_678, 98.765_432)?;
        assert!((place.latitude.degrees() + 12.345_678).abs() < 1e-6);
        assert!((place.longitude.degrees() - 98.765_432).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn every_place_is_a_position() -> TestResult {
        for (latitude, longitude) in [(90.0, -180.0), (-90.0, 180.0), (0.0, 0.0), (-12.5, 98.25)] {
            let place = Place::from_degrees(latitude, longitude)?;
            assert_eq!(
                Position::from(place),
                Position::new(latitude, longitude)?,
                "{place}"
            );
        }
        // The last places before the limits.
        let edge = Place {
            latitude: Latitude::new(LatitudeHemisphere::South, Coordinate::new(89, 59, 9999)?)?,
            longitude: Longitude::new(LongitudeHemisphere::West, Coordinate::new(179, 59, 9999)?)?,
        };
        assert_eq!(Position::from(edge).to_string(), "-89.999998, -179.999998");
        Ok(())
    }

    #[test]
    fn a_stored_place_on_a_border_is_in_the_grid_square_north_or_east_of_it() -> TestResult {
        let place = |latitude, longitude| -> Result<Place, ValidationError> {
            let (north, east) = (LatitudeHemisphere::North, LongitudeHemisphere::East);
            Ok(Place {
                latitude: Latitude::new(north, latitude)?,
                longitude: Longitude::new(east, longitude)?,
            })
        };
        let letters = ('A'..='X').zip(0..24_u16);
        for (letter, part) in letters {
            // A subsquare is 2.5 minutes high and 5 minutes wide.
            let (north, east) = (25_000 * u32::from(part), 50_000 * u32::from(part));
            let angle = |units: u32| -> Result<Coordinate, Box<dyn std::error::Error>> {
                Ok(Coordinate::new(
                    50 + u8::try_from(units / 600_000)?,
                    u8::try_from(units / 10_000 % 60)?,
                    u16::try_from(units % 10_000)?,
                )?)
            };
            let border = place(angle(north)?, angle(east)?)?;
            let locator = border.grid_locator().to_string();
            assert_eq!(locator, format!("LO50{letter}{letter}"), "{border}");
            let last = place(angle(north + 24_999)?, angle(east + 49_999)?)?;
            assert_eq!(last.grid_locator().as_str(), locator, "{last}");
        }
        Ok(())
    }

    #[test]
    fn the_poles_and_the_180th_meridian_have_a_grid_square() -> TestResult {
        for (latitude, longitude, locator) in [
            (90.0, 0.0, "JR09AX"),
            (-90.0, 0.0, "JA00AA"),
            (0.0, 180.0, "AJ00AA"),
            (0.0, -180.0, "AJ00AA"),
            (0.0, -179.999_998, "AJ00AA"),
            (0.0, 179.999_998, "RJ90XA"),
        ] {
            let place = Place::from_degrees(latitude, longitude)?;
            assert_eq!(place.grid_locator().as_str(), locator, "{place}");
        }
        Ok(())
    }

    #[test]
    fn degrees_beyond_the_limit_are_refused() {
        for degrees in [90.000_000_001, -90.001, f64::NAN, f64::INFINITY, 1e30] {
            let latitude = Latitude::from_degrees(degrees);
            assert!(
                matches!(latitude, Err(ValidationError::DegreesOutOfRange { .. })),
                "{latitude:?}"
            );
        }
        let longitude = Longitude::from_degrees(-180.5);
        assert_eq!(
            longitude.map_err(|error| error.to_string()),
            Err("longitude degrees -180.5 is not from -180 to 180".to_owned())
        );
    }

    #[test]
    fn angles_bound_their_minutes_and_degrees() -> TestResult {
        assert!(Coordinate::new(0, 60, 0).is_err());
        assert!(Coordinate::new(0, 59, 10_000).is_err());
        assert!(Latitude::new(LatitudeHemisphere::North, Coordinate::new(90, 0, 1)?).is_err());
        assert!(Latitude::new(LatitudeHemisphere::North, Coordinate::new(90, 0, 0)?).is_ok());
        assert!(Longitude::new(LongitudeHemisphere::East, Coordinate::new(180, 0, 1)?).is_err());
        assert!(Longitude::new(LongitudeHemisphere::East, Coordinate::new(180, 0, 0)?).is_ok());
        Ok(())
    }

    #[test]
    fn stored_angles_round_trip_with_signed_degrees() -> TestResult {
        let stored = [35, 41, 0xE4, 0x25];
        let latitude = Latitude::from_stored(true, stored);
        assert_eq!(latitude.coordinate(), Coordinate::new(35, 41, 9700)?);
        assert_eq!(latitude.coordinate().to_stored(), stored);
        assert!((latitude.degrees() + 35.6995).abs() < 1e-9);
        let longitude = Longitude::from_stored(false, [139, 46, 0x60, 0x09]);
        assert_eq!(longitude.hemisphere(), LongitudeHemisphere::East);
        assert!((longitude.degrees() - 139.770_667).abs() < 1e-6);
        assert_eq!(Latitude::try_from_stored(true, stored)?, latitude);
        assert_eq!(
            Longitude::try_from_stored(false, [139, 46, 0x60, 0x09])?,
            longitude
        );
        Ok(())
    }

    #[test]
    fn stored_bytes_that_are_no_angle_are_refused() {
        for stored in [[0xFF; 4], [91, 0, 0, 0], [0, 60, 0, 0], [0, 0, 0x10, 0x27]] {
            let latitude = Latitude::try_from_stored(false, stored);
            assert!(latitude.is_err(), "{stored:?}: {latitude:?}");
        }
        for stored in [[0xFF; 4], [181, 0, 0, 0], [180, 0, 1, 0]] {
            let longitude = Longitude::try_from_stored(true, stored);
            assert!(longitude.is_err(), "{stored:?}: {longitude:?}");
        }
    }
}
