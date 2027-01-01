//! Latitude and longitude.

use std::fmt;

use crate::grid::GridLocator;

/// A latitude in decimal degrees, south negative.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Latitude(f64);

impl Latitude {
    /// The latitude of `degrees`, −90 to 90.
    ///
    /// # Errors
    ///
    /// Returns [`CoordinateError::Latitude`] for any other value.
    pub const fn new(degrees: f64) -> Result<Self, CoordinateError> {
        if degrees >= -90.0 && degrees <= 90.0 {
            Ok(Self(degrees))
        } else {
            Err(CoordinateError::Latitude(degrees))
        }
    }

    /// The decimal degrees, −90 to 90.
    #[must_use]
    pub const fn degrees(self) -> f64 {
        self.0
    }
}

/// No latitude is NaN, so each equals itself.
impl Eq for Latitude {}

/// A longitude in decimal degrees, west negative.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Longitude(f64);

impl Longitude {
    /// The longitude of `degrees`, −180 to 180.
    ///
    /// # Errors
    ///
    /// Returns [`CoordinateError::Longitude`] for any other value.
    pub const fn new(degrees: f64) -> Result<Self, CoordinateError> {
        if degrees >= -180.0 && degrees <= 180.0 {
            Ok(Self(degrees))
        } else {
            Err(CoordinateError::Longitude(degrees))
        }
    }

    /// The decimal degrees, −180 to 180.
    #[must_use]
    pub const fn degrees(self) -> f64 {
        self.0
    }
}

/// No longitude is NaN, so each equals itself.
impl Eq for Longitude {}

/// A number of degrees that is no latitude or longitude.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum CoordinateError {
    /// It is not a number from −90 to 90.
    #[error("the latitude {0} is not between -90 and 90 degrees")]
    Latitude(f64),
    /// It is not a number from −180 to 180.
    #[error("the longitude {0} is not between -180 and 180 degrees")]
    Longitude(f64),
}

/// The mean radius of the earth in kilometers.
const EARTH_RADIUS_KM: f64 = 6_371.008_8;

/// A place on the earth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// Its latitude.
    pub latitude: Latitude,
    /// Its longitude.
    pub longitude: Longitude,
}

impl Position {
    /// The position at two decimal degrees, south and west negative.
    ///
    /// ```
    /// use nmea_codec::Position;
    ///
    /// let position = Position::new(48.1173, 11.516_667)?;
    /// assert_eq!(position.to_string(), "48.117300, 11.516667");
    /// # Ok::<(), nmea_codec::CoordinateError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Latitude::new`] and [`Longitude::new`].
    pub const fn new(latitude: f64, longitude: f64) -> Result<Self, CoordinateError> {
        match (Latitude::new(latitude), Longitude::new(longitude)) {
            (Ok(latitude), Ok(longitude)) => Ok(Self {
                latitude,
                longitude,
            }),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    /// The distance to `other` in kilometers, over the surface of the earth.
    ///
    /// The earth counts as a sphere with a radius of 6,371.0088 km, which makes
    /// the distance wrong by at most 0.6 percent.
    ///
    /// ```
    /// use nmea_codec::Position;
    ///
    /// let north_pole = Position::new(90.0, 0.0)?;
    /// let equator = Position::new(0.0, 45.0)?;
    /// assert_eq!(north_pole.distance_km(equator).round(), 10_008.0);
    /// # Ok::<(), nmea_codec::CoordinateError>(())
    /// ```
    #[must_use]
    pub fn distance_km(self, other: Self) -> f64 {
        let (east, north, up) = self.direction_of(other);
        EARTH_RADIUS_KM * east.hypot(north).atan2(up)
    }

    /// The direction in which to leave for `other`, in degrees clockwise from
    /// true north: at least 0 and less than 360.
    ///
    /// Returns `None` when both are the same place or lie on opposite sides of
    /// the earth, where every direction is as good.
    ///
    /// ```
    /// use nmea_codec::Position;
    ///
    /// let here = Position::new(0.0, 179.0)?;
    /// assert_eq!(here.bearing_degrees(Position::new(0.0, -179.0)?), Some(90.0));
    /// assert_eq!(here.bearing_degrees(here), None);
    /// # Ok::<(), nmea_codec::CoordinateError>(())
    /// ```
    #[must_use]
    pub fn bearing_degrees(self, other: Self) -> Option<f64> {
        // About six micrometers on the ground.
        const NO_DIRECTION: f64 = 1e-12;
        let (east, north, _) = self.direction_of(other);
        (east.hypot(north) > NO_DIRECTION).then(|| {
            let degrees = east.atan2(north).to_degrees().rem_euclid(360.0);
            // A direction just west of north is rounded to a full turn.
            if degrees < 360.0 { degrees } else { 0.0 }
        })
    }

    /// The grid square that the position is in, by the Maidenhead locator system.
    ///
    /// ```
    /// use nmea_codec::Position;
    ///
    /// let munich = Position::new(48.146_66, 11.608_33)?;
    /// assert_eq!(munich.grid_locator().as_str(), "JN58TD");
    /// assert_eq!(munich.grid_locator().square(), "JN58");
    /// # Ok::<(), nmea_codec::CoordinateError>(())
    /// ```
    #[must_use]
    pub fn grid_locator(self) -> GridLocator {
        GridLocator::of(self)
    }

    /// Where `other` is on a sphere with the radius 1, seen from its center
    /// with `self` straight up: how far to the east, to the north and up.
    fn direction_of(self, other: Self) -> (f64, f64, f64) {
        let here = self.latitude.degrees().to_radians();
        let there = other.latitude.degrees().to_radians();
        let turn = (other.longitude.degrees() - self.longitude.degrees()).to_radians();
        let outward = there.cos() * turn.cos();
        (
            there.cos() * turn.sin(),
            here.cos().mul_add(there.sin(), -(here.sin() * outward)),
            here.sin().mul_add(there.sin(), here.cos() * outward),
        )
    }
}

/// Writes decimal degrees as map programs take them: `48.117300, 11.516667`.
/// The last digit is about ten centimeters.
impl fmt::Display for Position {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:.6}, {:.6}",
            self.latitude.degrees(),
            self.longitude.degrees()
        )
    }
}
