//! Weather, with a position and without one (APRS 1.2, chapter 12).

use std::fmt;
use std::str::FromStr;

use checked_newtype::{checked_integer_traits, checked_value_traits, forward_formats};
use thiserror::Error;

use crate::error::{AprsError, AprsWireTextField};
use crate::packet::{AprsWeatherTimestamp, CourseSpeed};
use crate::text::{decode_wire_ascii, free_text, without_line_end};
use crate::units::Fahrenheit;

/// A measurement is out of its range.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum WeatherValueError {
    /// A [`WindDirection`] is above 360 degrees.
    #[error("APRS wind direction must be 0..=360 degrees (got {value})")]
    WindDirectionOutOfRange {
        /// The direction in degrees.
        value: u16,
    },
    /// A [`ThreeDigitWeatherValue`] is above 999.
    #[error("APRS three-digit weather value must be 0..=999 (got {value})")]
    ThreeDigitValueOutOfRange {
        /// The measurement.
        value: u16,
    },
    /// A [`Humidity`] is not 1 to 100 percent.
    #[error("APRS humidity must be 1..=100 percent (got {value})")]
    HumidityOutOfRange {
        /// The humidity in percent.
        value: u8,
    },
    /// A [`BarometricPressure`] is above 9,999.9 hPa.
    #[error("APRS barometric pressure must be 0..=99999 tenths of hPa (got {value})")]
    PressureOutOfRange {
        /// The pressure in tenths of a hectopascal.
        value: u32,
    },
    /// A [`Luminosity`] is above 1,999 W/m².
    #[error("APRS luminosity must be 0..=1999 watts per square meter (got {value})")]
    LuminosityOutOfRange {
        /// The luminosity in watts per square meter.
        value: u16,
    },
    /// A [`Snowfall`] is negative, above 999 inches or no number.
    #[error("APRS snowfall must be 0 to 999 inches")]
    SnowfallOutOfRange,
}

/// The direction of the wind, 0 to 360 degrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindDirection(u16);

impl WindDirection {
    /// The smallest direction.
    pub const MIN: u16 = 0;
    /// The greatest direction.
    pub const MAX: u16 = 360;

    /// Make a direction of degrees.
    ///
    /// # Errors
    ///
    /// Returns [`WeatherValueError::WindDirectionOutOfRange`] above 360.
    pub const fn new(value: u16) -> Result<Self, WeatherValueError> {
        if value > Self::MAX {
            return Err(WeatherValueError::WindDirectionOutOfRange { value });
        }
        Ok(Self(value))
    }

    /// Return the direction in degrees.
    #[must_use]
    pub const fn degrees(self) -> u16 {
        self.0
    }
}

/// The speed of the wind in mph, rain in hundredths of an inch, or the count of
/// a rain gauge: 0 to 999.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ThreeDigitWeatherValue(u16);

impl ThreeDigitWeatherValue {
    /// The smallest measurement.
    pub const MIN: u16 = 0;
    /// The greatest measurement.
    pub const MAX: u16 = 999;

    /// Make a measurement.
    ///
    /// # Errors
    ///
    /// Returns [`WeatherValueError::ThreeDigitValueOutOfRange`] above 999.
    pub const fn new(value: u16) -> Result<Self, WeatherValueError> {
        if value > Self::MAX {
            return Err(WeatherValueError::ThreeDigitValueOutOfRange { value });
        }
        Ok(Self(value))
    }

    /// Return the measurement.
    #[must_use]
    pub const fn value(self) -> u16 {
        self.0
    }
}

/// The relative humidity, 1 to 100 percent. APRS cannot say 0 percent: the
/// digits `00` mean 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Humidity(u8);

impl Humidity {
    /// The smallest humidity.
    pub const MIN: u8 = 1;
    /// The greatest humidity.
    pub const MAX: u8 = 100;

    /// Make a humidity of percent.
    ///
    /// # Errors
    ///
    /// Returns [`WeatherValueError::HumidityOutOfRange`] for 0 and above 100.
    pub const fn new(value: u8) -> Result<Self, WeatherValueError> {
        if value < Self::MIN || value > Self::MAX {
            return Err(WeatherValueError::HumidityOutOfRange { value });
        }
        Ok(Self(value))
    }

    /// Return the humidity in percent.
    #[must_use]
    pub const fn percent(self) -> u8 {
        self.0
    }
}

/// The air pressure in tenths of a hectopascal (millibar): 10,132 is 1013.2
/// hPa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BarometricPressure(u32);

impl BarometricPressure {
    /// The smallest pressure.
    pub const MIN: u32 = 0;
    /// The greatest pressure.
    pub const MAX: u32 = 99_999;

    /// Make a pressure of tenths of a hectopascal.
    ///
    /// # Errors
    ///
    /// Returns [`WeatherValueError::PressureOutOfRange`] above 99,999.
    pub const fn new(value: u32) -> Result<Self, WeatherValueError> {
        if value > Self::MAX {
            return Err(WeatherValueError::PressureOutOfRange { value });
        }
        Ok(Self(value))
    }

    /// Return the pressure in tenths of a hectopascal.
    #[must_use]
    pub const fn tenths_hpa(self) -> u32 {
        self.0
    }
}

/// The luminosity in watts per square meter, 0 to 1,999.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Luminosity(u16);

impl Luminosity {
    /// The smallest luminosity.
    pub const MIN: u16 = 0;
    /// The greatest luminosity.
    pub const MAX: u16 = 1_999;

    /// Make a luminosity of watts per square meter.
    ///
    /// # Errors
    ///
    /// Returns [`WeatherValueError::LuminosityOutOfRange`] above 1,999.
    pub const fn new(value: u16) -> Result<Self, WeatherValueError> {
        if value > Self::MAX {
            return Err(WeatherValueError::LuminosityOutOfRange { value });
        }
        Ok(Self(value))
    }

    /// Return the luminosity in watts per square meter.
    #[must_use]
    pub const fn watts_per_square_meter(self) -> u16 {
        self.0
    }
}

/// The snow of the last 24 hours in inches, 0 to 999.
///
/// A report has three characters for it. A number below 1 has two digits behind
/// its point there, one below 10 has one, and others have none.
///
/// ```
/// use aprs::Snowfall;
///
/// assert_eq!(Snowfall::new(0.254)?.to_string(), ".25");
/// assert_eq!(Snowfall::new(1.5)?.to_string(), "1.5");
/// assert_eq!(Snowfall::new(12.0)?.to_string(), "012");
/// # Ok::<(), aprs::WeatherValueError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Snowfall {
    hundredths: u32,
}

impl Snowfall {
    /// The smallest snowfall.
    pub const MIN: f64 = 0.0;
    /// The greatest snowfall.
    pub const MAX: f64 = 999.0;

    /// Make a snowfall of inches. It is rounded to what a report can say.
    ///
    /// # Errors
    ///
    /// Returns [`WeatherValueError::SnowfallOutOfRange`] for a negative number,
    /// for one above 999 and for NaN.
    pub fn new(inches: f64) -> Result<Self, WeatherValueError> {
        if !(Self::MIN..=Self::MAX).contains(&inches) {
            return Err(WeatherValueError::SnowfallOutOfRange);
        }
        let [hundredths, tenths] = [100.0, 10.0].map(|parts| (inches * parts).round());
        let hundredths = if hundredths < 100.0 {
            hundredths
        } else if tenths < 100.0 {
            tenths * 10.0
        } else {
            inches.round() * 100.0
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a whole number from 0 to 99,900"
        )]
        let hundredths = hundredths as u32;
        Ok(Self { hundredths })
    }

    /// Return the snowfall in inches.
    #[must_use]
    pub fn inches(self) -> f64 {
        f64::from(self.hundredths) / 100.0
    }
}

/// The three characters of the snowfall in a report.
impl fmt::Display for Snowfall {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inches = self.hundredths / 100;
        match self.hundredths % 100 {
            0 => write!(formatter, "{inches:03}"),
            hundredths if inches == 0 => write!(formatter, ".{hundredths:02}"),
            hundredths => write!(formatter, "{inches}.{}", hundredths / 10),
        }
    }
}

checked_value_traits!(Snowfall, f64, inches, WeatherValueError);
checked_integer_traits!(WindDirection, u16, degrees, WeatherValueError);
checked_integer_traits!(ThreeDigitWeatherValue, u16, value, WeatherValueError);
checked_integer_traits!(Humidity, u8, percent, WeatherValueError);
checked_integer_traits!(BarometricPressure, u32, tenths_hpa, WeatherValueError);
checked_integer_traits!(Luminosity, u16, watts_per_square_meter, WeatherValueError);

forward_formats!(WindDirection, degrees: Display);
forward_formats!(ThreeDigitWeatherValue, value: Display);
forward_formats!(Humidity, percent: Display);
forward_formats!(BarometricPressure, tenths_hpa: Display);
forward_formats!(Luminosity, watts_per_square_meter: Display);

/// What a weather station measures. Every measurement can be missing.
///
/// In a packet it is a letter and a number, or dots or spaces in place of a
/// number that is not known:
///
/// | Letter | Characters | Measurement |
/// |---|---|---|
/// | `c` | 3 | direction of the wind in degrees |
/// | `s` | 3 | speed of the wind in mph |
/// | `g` | 3 | gust in mph |
/// | `t` | 3 | temperature in degrees Fahrenheit, `-05` if negative |
/// | `r` | 3 | rain in the last hour, in hundredths of an inch |
/// | `p` | 3 | rain in the last 24 hours |
/// | `P` | 3 | rain since midnight |
/// | `h` | 2 | humidity in percent, `00` for 100 |
/// | `b` | 5 | pressure in tenths of a hectopascal |
/// | `L` | 3 | luminosity in watts per square meter, up to 999 |
/// | `l` | 3 | luminosity from 1,000 on, less 1,000 |
/// | `s` | 3 | [snowfall](Snowfall) in inches |
/// | `#` | 3 | count of the rain gauge, without a unit |
///
/// The first four come first, in this order. The others follow in any order. In
/// a report with a position, `220/004` stands in the place of `c220s004`, also
/// in mph. (Chapter 7 of APRS 1.2 names knots for this form.)
///
/// Reading ends at the first text that is none of these, or that says again
/// what the report said before. The comment begins there. An `s` is the speed
/// of the wind only in front of the temperature, and once.
///
/// ```
/// use aprs::{
///     AprsFrameHeader, AprsWeather, Fahrenheit, SymbolTable, WindDirection, standard_path,
/// };
/// use nmea_codec::Position;
///
/// let mut weather = AprsWeather::new();
/// weather.set_wind_direction(Some(WindDirection::new(220)?));
/// weather.set_temperature(Some(Fahrenheit::new(77)?));
///
/// let header = AprsFrameHeader::new("N0CALL".parse()?, "APZ001".parse()?, standard_path());
/// let position = Position::new(49.058333, -72.029167)?;
/// let packet = header.position_weather(position, SymbolTable::Primary, &weather);
/// assert_eq!(packet.information(), b"!4903.50N/07201.75W_220/...g...t077");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AprsWeather {
    wind_direction: Option<WindDirection>,
    wind_speed: Option<ThreeDigitWeatherValue>,
    wind_gust: Option<ThreeDigitWeatherValue>,
    temperature: Option<Fahrenheit>,
    rain_1h: Option<ThreeDigitWeatherValue>,
    rain_24h: Option<ThreeDigitWeatherValue>,
    rain_since_midnight: Option<ThreeDigitWeatherValue>,
    humidity: Option<Humidity>,
    pressure: Option<BarometricPressure>,
    luminosity: Option<Luminosity>,
    snowfall: Option<Snowfall>,
    rain_counter: Option<ThreeDigitWeatherValue>,
}

impl AprsWeather {
    /// Make a report without measurements.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            wind_direction: None,
            wind_speed: None,
            wind_gust: None,
            temperature: None,
            rain_1h: None,
            rain_24h: None,
            rain_since_midnight: None,
            humidity: None,
            pressure: None,
            luminosity: None,
            snowfall: None,
            rain_counter: None,
        }
    }

    /// Return the direction of the wind.
    #[must_use]
    pub const fn wind_direction(&self) -> Option<WindDirection> {
        self.wind_direction
    }

    /// Set the direction of the wind.
    pub const fn set_wind_direction(&mut self, value: Option<WindDirection>) {
        self.wind_direction = value;
    }

    /// Return the speed of the wind in mph, the mean of a minute.
    #[must_use]
    pub const fn wind_speed(&self) -> Option<ThreeDigitWeatherValue> {
        self.wind_speed
    }

    /// Set the speed of the wind in mph.
    pub const fn set_wind_speed(&mut self, value: Option<ThreeDigitWeatherValue>) {
        self.wind_speed = value;
    }

    /// Return the highest speed of the wind in the last five minutes, in mph.
    #[must_use]
    pub const fn wind_gust(&self) -> Option<ThreeDigitWeatherValue> {
        self.wind_gust
    }

    /// Set the highest speed of the wind in the last five minutes, in mph.
    pub const fn set_wind_gust(&mut self, value: Option<ThreeDigitWeatherValue>) {
        self.wind_gust = value;
    }

    /// Return the temperature.
    #[must_use]
    pub const fn temperature(&self) -> Option<Fahrenheit> {
        self.temperature
    }

    /// Set the temperature.
    pub const fn set_temperature(&mut self, value: Option<Fahrenheit>) {
        self.temperature = value;
    }

    /// Return the rain in the last hour, in hundredths of an inch.
    #[must_use]
    pub const fn rain_1h(&self) -> Option<ThreeDigitWeatherValue> {
        self.rain_1h
    }

    /// Set the rain in the last hour, in hundredths of an inch.
    pub const fn set_rain_1h(&mut self, value: Option<ThreeDigitWeatherValue>) {
        self.rain_1h = value;
    }

    /// Return the rain in the last 24 hours, in hundredths of an inch.
    #[must_use]
    pub const fn rain_24h(&self) -> Option<ThreeDigitWeatherValue> {
        self.rain_24h
    }

    /// Set the rain in the last 24 hours, in hundredths of an inch.
    pub const fn set_rain_24h(&mut self, value: Option<ThreeDigitWeatherValue>) {
        self.rain_24h = value;
    }

    /// Return the rain since midnight, in hundredths of an inch.
    #[must_use]
    pub const fn rain_since_midnight(&self) -> Option<ThreeDigitWeatherValue> {
        self.rain_since_midnight
    }

    /// Set the rain since midnight, in hundredths of an inch.
    pub const fn set_rain_since_midnight(&mut self, value: Option<ThreeDigitWeatherValue>) {
        self.rain_since_midnight = value;
    }

    /// Return the humidity.
    #[must_use]
    pub const fn humidity(&self) -> Option<Humidity> {
        self.humidity
    }

    /// Set the humidity.
    pub const fn set_humidity(&mut self, value: Option<Humidity>) {
        self.humidity = value;
    }

    /// Return the air pressure.
    #[must_use]
    pub const fn pressure(&self) -> Option<BarometricPressure> {
        self.pressure
    }

    /// Set the air pressure.
    pub const fn set_pressure(&mut self, value: Option<BarometricPressure>) {
        self.pressure = value;
    }

    /// Return the luminosity.
    #[must_use]
    pub const fn luminosity(&self) -> Option<Luminosity> {
        self.luminosity
    }

    /// Set the luminosity.
    pub const fn set_luminosity(&mut self, value: Option<Luminosity>) {
        self.luminosity = value;
    }

    /// Return the snow of the last 24 hours.
    #[must_use]
    pub const fn snowfall(&self) -> Option<Snowfall> {
        self.snowfall
    }

    /// Set the snow of the last 24 hours.
    pub const fn set_snowfall(&mut self, value: Option<Snowfall>) {
        self.snowfall = value;
    }

    /// Return the count of the rain gauge. APRS does not say how much rain a
    /// step is.
    #[must_use]
    pub const fn rain_counter(&self) -> Option<ThreeDigitWeatherValue> {
        self.rain_counter
    }

    /// Set the count of the rain gauge.
    pub const fn set_rain_counter(&mut self, value: Option<ThreeDigitWeatherValue>) {
        self.rain_counter = value;
    }
}

/// A received weather report without a position, but with the time of the
/// measurement. The station sends its position in another packet.
///
/// To send one, use a [`WeatherReport`](crate::WeatherReport).
///
/// ```
/// use aprs::AprsPositionlessWeatherReport;
///
/// let report = AprsPositionlessWeatherReport::from_bytes(b"_10090556c220s004g005t077h50")?;
/// assert_eq!(report.timestamp().to_string(), "10090556");
/// assert_eq!(report.weather().humidity().map(|humidity| humidity.percent()), Some(50));
/// # Ok::<(), aprs::AprsError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AprsPositionlessWeatherReport {
    timestamp: AprsWeatherTimestamp,
    weather: AprsWeather,
    comment: String,
}

impl AprsPositionlessWeatherReport {
    /// Read the information of a weather report without a position: `_`, the time
    /// `MMDDHHMM`, the [measurements](AprsWeather) and a comment.
    ///
    /// APRS asks for the first four measurements. A report without them is read
    /// too.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] without the `_` and for a report that
    /// ends within the time, and [`AprsError::InvalidTimestamp`] or
    /// [`AprsError::InvalidTextByte`] for the time.
    pub fn from_bytes(info: &[u8]) -> Result<Self, AprsError> {
        let (timestamp, text) = without_line_end(info)
            .strip_prefix(b"_")
            .and_then(|body| body.split_first_chunk::<8>())
            .ok_or(AprsError::InvalidFormat)?;
        let timestamp = decode_wire_ascii(AprsWireTextField::WeatherTimestamp, timestamp)?;
        let timestamp = timestamp.parse()?;
        let mut weather = AprsWeather::new();
        let comment = weather.read_measurements(text, false);
        Ok(Self {
            timestamp,
            weather,
            comment: free_text(comment),
        })
    }

    /// Return the time of the measurement.
    #[must_use]
    pub const fn timestamp(&self) -> AprsWeatherTimestamp {
        self.timestamp
    }

    /// Return the measurements.
    #[must_use]
    pub const fn weather(&self) -> &AprsWeather {
        &self.weather
    }

    /// Return the comment, often the kind of the station, or an empty text if
    /// there is none.
    #[must_use]
    pub fn comment(&self) -> &str {
        &self.comment
    }
}

/// What the number behind a letter is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Measurement {
    WindDirection,
    WindSpeed,
    WindGust,
    Temperature,
    Rain1h,
    Rain24h,
    RainSinceMidnight,
    Humidity,
    Pressure,
    Luminosity,
    Snowfall,
    RainCounter,
}

impl AprsWeather {
    /// Read the weather in a position report. `wind` is that of a compressed
    /// position, and `comment` the text behind the position.
    ///
    /// Returns `None` if there is no measurement.
    pub(crate) fn from_position_report(wind: Option<CourseSpeed>, comment: &str) -> Option<Self> {
        let mut weather = Self::new();
        if let Some(wind) = wind {
            weather.set_compressed_wind(wind);
        }
        let behind_wind = weather.read_wind(comment.as_bytes());
        let has_wind = wind.is_some() || behind_wind.is_some();
        let text = behind_wind.unwrap_or(comment.as_bytes());
        let rest = weather.read_measurements(text, has_wind);
        (has_wind || rest.len() < text.len()).then_some(weather)
    }

    /// Read `220/004` at the start of `text`, the direction and speed of the
    /// wind. Returns the text behind it.
    fn read_wind<'text>(&mut self, text: &'text [u8]) -> Option<&'text [u8]> {
        let (direction, text) = number_field(text, 3, WindDirection::new)?;
        let (speed, text) = number_field(text.strip_prefix(b"/")?, 3, ThreeDigitWeatherValue::new)?;
        self.wind_direction = direction;
        self.wind_speed = speed;
        Some(text)
    }

    /// Take the wind that a compressed position has in the place of the course
    /// and speed, in knots like these (APRS 1.2, chapter 9).
    fn set_compressed_wind(&mut self, wind: CourseSpeed) {
        self.wind_direction = WindDirection::new(wind.course().as_degrees()).ok();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a whole number from 0 to 1,172"
        )]
        let speed = wind.speed().as_mph().round() as u16;
        self.wind_speed = ThreeDigitWeatherValue::new(speed).ok();
    }

    /// Read the measurements at the start of `text` up to the first text that is
    /// none, as the documentation of the type says. `has_wind` is whether the
    /// report has the wind in front of `text`. Returns the text that is left.
    fn read_measurements<'text>(&mut self, mut text: &'text [u8], has_wind: bool) -> &'text [u8] {
        let mut given = Vec::new();
        if has_wind {
            given.extend([Measurement::WindDirection, Measurement::WindSpeed]);
        }
        while let Some((&letter, number)) = text.split_first() {
            let measurement = match letter {
                b'c' => Measurement::WindDirection,
                b's' if given.contains(&Measurement::WindSpeed)
                    || given.contains(&Measurement::Temperature) =>
                {
                    Measurement::Snowfall
                }
                b's' => Measurement::WindSpeed,
                b'g' => Measurement::WindGust,
                b't' => Measurement::Temperature,
                b'r' => Measurement::Rain1h,
                b'p' => Measurement::Rain24h,
                b'P' => Measurement::RainSinceMidnight,
                b'h' => Measurement::Humidity,
                b'b' => Measurement::Pressure,
                b'L' | b'l' => Measurement::Luminosity,
                b'#' => Measurement::RainCounter,
                _ => break,
            };
            if given.contains(&measurement) {
                break;
            }
            let Some(rest) = self.read_number(measurement, letter, number) else {
                break;
            };
            given.push(measurement);
            text = rest;
        }
        text
    }

    /// Read the number of a measurement at the start of `text`. Returns the text
    /// behind it, or `None` if there is no such number.
    fn read_number<'text>(
        &mut self,
        measurement: Measurement,
        letter: u8,
        text: &'text [u8],
    ) -> Option<&'text [u8]> {
        let rest;
        match measurement {
            Measurement::WindDirection => {
                (self.wind_direction, rest) = number_field(text, 3, WindDirection::new)?;
            }
            Measurement::WindSpeed => {
                (self.wind_speed, rest) = number_field(text, 3, ThreeDigitWeatherValue::new)?;
            }
            Measurement::WindGust => {
                (self.wind_gust, rest) = number_field(text, 3, ThreeDigitWeatherValue::new)?;
            }
            Measurement::Temperature => {
                (self.temperature, rest) = match text.strip_prefix(b"-") {
                    Some(text) => number_field(text, 2, |degrees: i16| Fahrenheit::new(-degrees))?,
                    None => number_field(text, 3, Fahrenheit::new)?,
                };
            }
            Measurement::Rain1h => {
                (self.rain_1h, rest) = number_field(text, 3, ThreeDigitWeatherValue::new)?;
            }
            Measurement::Rain24h => {
                (self.rain_24h, rest) = number_field(text, 3, ThreeDigitWeatherValue::new)?;
            }
            Measurement::RainSinceMidnight => {
                (self.rain_since_midnight, rest) =
                    number_field(text, 3, ThreeDigitWeatherValue::new)?;
            }
            Measurement::Humidity => {
                // Two digits hold 100 percent as `00`. A station that sends
                // `100` cannot mean 10 percent.
                (self.humidity, rest) = match text.strip_prefix(b"100") {
                    Some(rest) => (Humidity::new(100).ok(), rest),
                    None => number_field(text, 2, |percent| {
                        Humidity::new(if percent == 0 { 100 } else { percent })
                    })?,
                };
            }
            Measurement::Pressure => {
                (self.pressure, rest) = number_field(text, 5, BarometricPressure::new)?;
            }
            Measurement::Luminosity => {
                let base = if letter == b'l' { 1_000 } else { 0 };
                (self.luminosity, rest) =
                    number_field(text, 3, |watts: u16| Luminosity::new(base + watts))?;
            }
            Measurement::Snowfall => (self.snowfall, rest) = snowfall_field(text)?,
            Measurement::RainCounter => {
                (self.rain_counter, rest) = number_field(text, 3, ThreeDigitWeatherValue::new)?;
            }
        }
        Some(rest)
    }
}

/// Read a number of `width` digits at the start of `text`, and make a
/// measurement of it. Returns the measurement and the text behind it, or `None`
/// if something else stands there.
///
/// The measurement is `None` for dots or spaces, and for a number that is out
/// of its range.
fn number_field<N: FromStr, M, E>(
    text: &[u8],
    width: usize,
    measurement: impl FnOnce(N) -> Result<M, E>,
) -> Option<(Option<M>, &[u8])> {
    let (field, rest) = text.split_at_checked(width)?;
    if is_unknown(field) {
        return Some((None, rest));
    }
    if !field.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let number = str::from_utf8(field).ok()?.parse().ok()?;
    Some((measurement(number).ok(), rest))
}

/// Read a snowfall as [`number_field`] reads other numbers. One of the three
/// characters can be a point.
fn snowfall_field(text: &[u8]) -> Option<(Option<Snowfall>, &[u8])> {
    let (field, rest) = text.split_at_checked(3)?;
    if is_unknown(field) {
        return Some((None, rest));
    }
    if !field
        .iter()
        .all(|byte| byte.is_ascii_digit() || *byte == b'.')
    {
        return None;
    }
    let inches = str::from_utf8(field).ok()?.parse().ok()?;
    Some((Snowfall::new(inches).ok(), rest))
}

/// Whether a field says that the measurement is not known: all dots or all
/// spaces.
fn is_unknown(field: &[u8]) -> bool {
    field.iter().all(|&byte| byte == b'.') || field.iter().all(|&byte| byte == b' ')
}

#[cfg(test)]
mod tests {
    use ax25_codec::DigipeaterPath;

    use super::*;
    use crate::reports::{AprsFrameHeader, WeatherReport};
    use crate::text::WeatherComment;
    use crate::units::{Course, Speed};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    #[test]
    fn weather_values_have_the_ranges_of_their_fields() -> TestResult {
        assert_eq!(WindDirection::new(360)?.degrees(), 360);
        assert!(matches!(
            WindDirection::new(361),
            Err(WeatherValueError::WindDirectionOutOfRange { value: 361 })
        ));

        assert_eq!(ThreeDigitWeatherValue::new(999)?.value(), 999);
        assert!(matches!(
            ThreeDigitWeatherValue::new(1_000),
            Err(WeatherValueError::ThreeDigitValueOutOfRange { value: 1_000 })
        ));

        assert_eq!(Humidity::new(1)?.percent(), 1);
        assert_eq!(Humidity::new(100)?.percent(), 100);
        assert!(Humidity::new(0).is_err());
        assert!(Humidity::new(101).is_err());

        assert_eq!(BarometricPressure::new(99_999)?.tenths_hpa(), 99_999);
        assert!(BarometricPressure::new(100_000).is_err());
        assert_eq!(Luminosity::new(1_999)?.watts_per_square_meter(), 1_999);
        assert!(Luminosity::new(2_000).is_err());

        assert_eq!(WindDirection::try_from(180)?.to_string(), "180");
        assert_eq!(u16::from(ThreeDigitWeatherValue::new(42)?), 42);
        assert_eq!(
            format!("{:#08X}", WindDirection::try_from(360)?),
            format!("{:#08X}", 360_u16)
        );
        assert_eq!(
            format!("{:#012b}", ThreeDigitWeatherValue::try_from(999)?),
            format!("{:#012b}", 999_u16)
        );
        assert_eq!(
            format!("{:#06o}", Humidity::try_from(100)?),
            format!("{:#06o}", 100_u8)
        );
        assert_eq!(
            format!("{:#010x}", BarometricPressure::try_from(99_999)?),
            format!("{:#010x}", 99_999_u32)
        );
        assert_eq!(
            format!("{:+08}", Luminosity::try_from(1_999)?),
            format!("{:+08}", 1_999_u16)
        );
        Ok(())
    }

    #[test]
    fn a_snowfall_is_rounded_to_three_characters() -> TestResult {
        for (inches, rounded, text) in [
            (0.0, 0.0, "000"),
            (0.004, 0.0, "000"),
            (0.254, 0.25, ".25"),
            (0.5, 0.5, ".50"),
            (0.994, 0.99, ".99"),
            (0.996, 1.0, "001"),
            (1.0, 1.0, "001"),
            (1.26, 1.3, "1.3"),
            (9.94, 9.9, "9.9"),
            (9.96, 10.0, "010"),
            (12.4, 12.0, "012"),
            (999.0, 999.0, "999"),
        ] {
            let snowfall = Snowfall::new(inches)?;
            assert!(
                (snowfall.inches() - rounded).abs() < 1e-9,
                "{inches}: {snowfall:?}"
            );
            assert_eq!(snowfall.to_string(), text, "{inches}");
        }
        for inches in [-0.1, 999.1, f64::INFINITY, f64::NAN] {
            assert_eq!(
                Snowfall::new(inches),
                Err(WeatherValueError::SnowfallOutOfRange),
                "{inches}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_new_weather_has_no_measurement() {
        let weather = AprsWeather::default();
        assert_eq!(weather, AprsWeather::new());
        assert_eq!(weather.wind_direction(), None);
        assert_eq!(weather.wind_speed(), None);
        assert_eq!(weather.wind_gust(), None);
        assert_eq!(weather.temperature(), None);
        assert_eq!(weather.rain_1h(), None);
        assert_eq!(weather.rain_24h(), None);
        assert_eq!(weather.rain_since_midnight(), None);
        assert_eq!(weather.humidity(), None);
        assert_eq!(weather.pressure(), None);
        assert_eq!(weather.luminosity(), None);
        assert_eq!(weather.snowfall(), None);
        assert_eq!(weather.rain_counter(), None);
    }

    /// The measurements as a report to send has them, in the order of the table.
    fn in_order(weather: &AprsWeather) -> TestResult<String> {
        let header = AprsFrameHeader::new(
            "N0CALL".parse()?,
            "APZ001".parse()?,
            DigipeaterPath::empty(),
        );
        let packet = header.weather(&WeatherReport {
            timestamp: "01011234".parse()?,
            weather: weather.clone(),
            comment: WeatherComment::default(),
        });
        let report = str::from_utf8(packet.information())?;
        Ok(report
            .strip_prefix("_01011234")
            .ok_or("no weather report")?
            .to_owned())
    }

    fn assert_measurements(text: &str, expected: &str, comment: &str) -> TestResult {
        let report =
            AprsPositionlessWeatherReport::from_bytes(format!("_01011234{text}").as_bytes())?;
        assert_eq!(in_order(report.weather())?, expected, "weather of {text}");
        assert_eq!(report.comment(), comment, "comment of {text}");
        Ok(())
    }

    #[test]
    fn a_report_has_a_time_measurements_and_a_comment() -> TestResult {
        let report = AprsPositionlessWeatherReport::from_bytes(
            b"_01011234c180s005g010t075r001p011P020h55b10135L875s1.5#042Dvs",
        )?;
        assert_eq!(report.timestamp().to_string(), "01011234");
        assert_eq!(report.comment(), "Dvs");
        let weather = report.weather();
        let three_digits = |value| ThreeDigitWeatherValue::new(value).map(Some);
        assert_eq!(weather.wind_direction(), Some(WindDirection::new(180)?));
        assert_eq!(weather.wind_speed(), three_digits(5)?);
        assert_eq!(weather.wind_gust(), three_digits(10)?);
        assert_eq!(weather.temperature(), Some(Fahrenheit::new(75)?));
        assert_eq!(weather.rain_1h(), three_digits(1)?);
        assert_eq!(weather.rain_24h(), three_digits(11)?);
        assert_eq!(weather.rain_since_midnight(), three_digits(20)?);
        assert_eq!(weather.humidity(), Some(Humidity::new(55)?));
        assert_eq!(weather.pressure(), Some(BarometricPressure::new(10_135)?));
        assert_eq!(weather.luminosity(), Some(Luminosity::new(875)?));
        assert_eq!(weather.snowfall(), Some(Snowfall::new(1.5)?));
        assert_eq!(weather.rain_counter(), three_digits(42)?);
        Ok(())
    }

    #[test]
    fn measurements_behind_the_temperature_have_any_order() -> TestResult {
        let expected = "c180s005g010t075r001p011P020h55b10135L875s.25#042";
        for text in [
            expected,
            "c180s005g010t075#042s.25L875b10135h55P020p011r001",
            "c180s005g010t075h55b10135r001s.25p011L875P020#042",
            // The gust in another place than APRS asks for.
            "c180s005t075s.25g010b10135h55P020p011r001#042L875",
        ] {
            assert_measurements(text, expected, "")?;
            assert_measurements(&format!("{text}Davis"), expected, "Davis")?;
        }
        Ok(())
    }

    #[test]
    fn a_measurement_that_is_not_known_has_dots_or_spaces() -> TestResult {
        for text in [
            "c...s...g...t...",
            "c   s   g   t   ",
            "c...s   g...t...r...p   P...h..b.....L...s   #...",
        ] {
            assert_measurements(text, "c...s...g...t...", "")?;
        }
        // There is no such direction.
        assert_measurements("c999s004g005t077", "c...s004g005t077", "")
    }

    #[test]
    fn s_is_the_speed_of_the_wind_and_behind_the_temperature_snow() -> TestResult {
        for (text, expected) in [
            ("c220s004g005t028s012", "c220s004g005t028s012"),
            ("c...s...g...t028s...", "c...s...g...t028"),
            ("s004g005t028", "c...s004g005t028"),
            ("t028s012", "c...s...g...t028s012"),
            ("c220s004s1.5", "c220s004g...t...s1.5"),
            ("t028s0.5", "c...s...g...t028s.50"),
            ("t028s10.", "c...s...g...t028s010"),
        ] {
            assert_measurements(text, expected, "")?;
        }
        Ok(())
    }

    #[test]
    fn a_temperature_has_three_digits_or_a_minus_and_two() -> TestResult {
        for (field, degrees) in [
            ("104", 104),
            ("007", 7),
            ("-07", -7),
            ("-99", -99),
            ("-00", 0),
        ] {
            let info = format!("_01011234c...s...g...t{field}");
            let report = AprsPositionlessWeatherReport::from_bytes(info.as_bytes())?;
            let temperature = report.weather().temperature().map(Fahrenheit::get);
            assert_eq!(temperature, Some(degrees), "{field}");
        }
        Ok(())
    }

    #[test]
    fn a_humidity_of_100_percent_has_two_zeros_or_three_digits() -> TestResult {
        for (text, percent) in [("h00", 100), ("h100", 100), ("h10", 10), ("h01", 1)] {
            let info = format!("_01011234c...s...g...t...{text}b10132");
            let report = AprsPositionlessWeatherReport::from_bytes(info.as_bytes())?;
            let weather = report.weather();
            assert_eq!(
                weather.humidity().map(Humidity::percent),
                Some(percent),
                "{text}"
            );
            assert_eq!(
                weather.pressure().map(BarometricPressure::tenths_hpa),
                Some(10_132),
                "the measurement behind {text}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_luminosity_from_1000_watts_has_another_letter() -> TestResult {
        for (text, watts) in [("L000", 0), ("L999", 999), ("l000", 1_000), ("l999", 1_999)] {
            let info = format!("_01011234c...s...g...t...{text}");
            let report = AprsPositionlessWeatherReport::from_bytes(info.as_bytes())?;
            let luminosity = report.weather().luminosity();
            assert_eq!(
                luminosity.map(Luminosity::watts_per_square_meter),
                Some(watts),
                "{text}"
            );
        }
        Ok(())
    }

    #[test]
    fn the_comment_begins_at_the_first_text_that_is_no_measurement() -> TestResult {
        for comment in [
            // The letter of no measurement.
            "Garden",
            " 2 m above ground",
            "x123h50",
            // Not a number, or not as many digits as it has.
            "r12",
            "r1x2h50",
            "p+12",
            "P-12",
            "h5",
            "h-1",
            "b1013",
            "b10x35h50",
            "L12",
            "l8x5",
            "#1",
            "#-01",
            "s1..",
            "s1e1",
            "s-.5",
            "rain",
            // Said before.
            "c090",
            "g005h50",
            "g...",
            "t073",
        ] {
            let text = format!("c180s005g010t072{comment}");
            assert_measurements(&text, "c180s005g010t072", comment)?;
        }
        for (text, expected, comment) in [
            ("", "c...s...g...t...", ""),
            ("c", "c...s...g...t...", "c"),
            ("c-12s005", "c...s...g...t...", "c-12s005"),
            ("c. .s005", "c...s...g...t...", "c. .s005"),
            ("c180s005g010t+72h50", "c180s005g010t...", "t+72h50"),
            ("c180s005g010t--1", "c180s005g010t...", "t--1"),
            ("c180s005g010t7", "c180s005g010t...", "t7"),
            ("c...s...g...t...L500l200", "c...s...g...t...L500", "l200"),
            ("c...s...g...t...s012s013", "c...s...g...t...s012", "s013"),
            ("c...s...g...t...h50h51", "c...s...g...t...h50", "h51"),
        ] {
            assert_measurements(text, expected, comment)?;
        }
        Ok(())
    }

    #[test]
    fn a_position_report_has_the_wind_first() -> TestResult {
        for (comment, expected) in [
            (
                "220/004g005t077r000p000P000h50b09900wRSW",
                "c220s004g005t077r000p000P000h50b09900",
            ),
            ("220/004b09900g005", "c220s004g005t...b09900"),
            // The wind is known, so this is snow.
            ("220/004s1.5t028", "c220s004g...t028s1.5"),
            (".../...g005t077", "c...s...g005t077"),
            ("   /   ", "c...s...g...t..."),
            ("999/004t077", "c...s004g...t077"),
            // Some stations send no wind, or as in a report without a position.
            ("g005t077b09900", "c...s...g005t077b09900"),
            ("c220s004g005t077", "c220s004g005t077"),
        ] {
            let weather = AprsWeather::from_position_report(None, comment).ok_or("no weather")?;
            assert_eq!(in_order(&weather)?, expected, "{comment}");
        }
        for comment in [
            "",
            "Weather station",
            "abc/defg005",
            "220/0x4g005",
            "220/00",
        ] {
            assert_eq!(
                AprsWeather::from_position_report(None, comment),
                None,
                "{comment}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_compressed_position_has_the_wind_in_knots() -> TestResult {
        let wind = |knots| -> TestResult<_> {
            Ok(Some(CourseSpeed::new(
                Course::new(88)?,
                Speed::from_knots(knots)?,
            )))
        };
        for (knots, comment, expected) in [
            (36.2, "g005t077", "c088s042g005t077"),
            (0.0, "", "c088s000g...t..."),
            // The text says it in miles per hour.
            (36.2, "220/004g005", "c220s004g005t..."),
            // More than 999 miles per hour.
            (1_017.0, "t077", "c088s...g...t077"),
        ] {
            let weather =
                AprsWeather::from_position_report(wind(knots)?, comment).ok_or("no weather")?;
            assert_eq!(in_order(&weather)?, expected, "{knots} knots, {comment}");
        }
        Ok(())
    }

    #[test]
    fn positionless_weather_rejects_missing_or_invalid_timestamp() {
        for info in [
            b"_".as_slice(),
            b"_0101123".as_slice(),
            b"_00011234t072".as_slice(),
            b"_02301234t072".as_slice(),
            b"_01012400t072".as_slice(),
            b"_01011260t072".as_slice(),
            b"_01AA1234t072".as_slice(),
        ] {
            assert!(
                AprsPositionlessWeatherReport::from_bytes(info).is_err(),
                "invalid weather timestamp accepted: {info:?}"
            );
        }
    }

    #[test]
    fn a_byte_that_is_not_ascii_is_reported_with_its_field_and_place() {
        assert_eq!(
            AprsPositionlessWeatherReport::from_bytes(b"_0101\xFF234c...s...g...t..."),
            Err(AprsError::InvalidTextByte {
                field: AprsWireTextField::WeatherTimestamp,
                index: 4,
                byte: 0xFF
            }),
        );
    }
}
