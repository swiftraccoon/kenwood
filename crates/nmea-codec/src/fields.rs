//! Reading the fields of a sentence.

use std::ops::Neg;
use std::str::FromStr;

use crate::error::{NmeaError, SentenceField, SentenceKind};
use crate::position::{Latitude, Longitude, Position};
use crate::time::{UtcDate, UtcTime};

/// The fields of one sentence after its address.
pub(crate) struct Fields<'a> {
    sentence: SentenceKind,
    texts: Vec<&'a str>,
}

impl<'a> Fields<'a> {
    pub(crate) fn new(
        sentence: SentenceKind,
        texts: impl Iterator<Item = &'a str>,
        minimum: usize,
    ) -> Result<Self, NmeaError> {
        let texts: Vec<&str> = texts.collect();
        if texts.len() < minimum {
            return Err(NmeaError::FieldCount {
                sentence,
                actual: texts.len(),
                minimum,
            });
        }
        Ok(Self { sentence, texts })
    }

    pub(crate) const fn count(&self) -> usize {
        self.texts.len()
    }

    /// The text of a field. One that is missing at the end is empty.
    pub(crate) fn text(&self, index: usize) -> &'a str {
        self.texts.get(index).copied().unwrap_or_default()
    }

    pub(crate) fn error(&self, index: usize, field: SentenceField) -> NmeaError {
        NmeaError::Field {
            sentence: self.sentence,
            field,
            text: self.text(index).to_owned(),
        }
    }

    /// What `read` makes of a field, or `None` when the field is empty.
    pub(crate) fn optional<T>(
        &self,
        index: usize,
        field: SentenceField,
        read: impl FnOnce(&str) -> Option<T>,
    ) -> Result<Option<T>, NmeaError> {
        let text = self.text(index);
        if text.is_empty() {
            return Ok(None);
        }
        read(text).map(Some).ok_or_else(|| self.error(index, field))
    }

    /// What `read` makes of a field that no receiver leaves empty.
    pub(crate) fn required<T>(
        &self,
        index: usize,
        field: SentenceField,
        read: impl FnOnce(&str) -> Option<T>,
    ) -> Result<T, NmeaError> {
        read(self.text(index)).ok_or_else(|| self.error(index, field))
    }

    pub(crate) fn time(&self, index: usize) -> Result<Option<UtcTime>, NmeaError> {
        self.optional(index, SentenceField::Time, UtcTime::from_field)
    }

    pub(crate) fn date(&self, index: usize) -> Result<Option<UtcDate>, NmeaError> {
        self.optional(index, SentenceField::Date, UtcDate::from_field)
    }

    /// The speed over ground and the field behind it, the course.
    pub(crate) fn speed_and_course(
        &self,
        index: usize,
    ) -> Result<(Option<f64>, Option<f64>), NmeaError> {
        let speed = self.optional(index, SentenceField::Speed, unsigned)?;
        let course = self.optional(index + 1, SentenceField::Course, |text| {
            unsigned(text).filter(|degrees| *degrees < 360.0)
        })?;
        Ok((speed, course))
    }

    /// A length and the field behind it, its unit.
    pub(crate) fn meters(
        &self,
        index: usize,
        field: SentenceField,
        unit: SentenceField,
    ) -> Result<Option<f64>, NmeaError> {
        let length = self.optional(index, field, decimal)?;
        match (length, self.text(index + 1)) {
            (_, "M") | (None, "") => Ok(length),
            _ => Err(self.error(index + 1, unit)),
        }
    }

    /// Four fields: a latitude, its hemisphere, a longitude and its hemisphere. All
    /// of them are empty when there is no position.
    pub(crate) fn position(&self, index: usize) -> Result<Option<Position>, NmeaError> {
        if (index..index + 4).all(|index| self.text(index).is_empty()) {
            return Ok(None);
        }
        let latitude =
            angle(self.text(index), 2).ok_or_else(|| self.error(index, SentenceField::Latitude))?;
        let longitude = angle(self.text(index + 2), 3)
            .ok_or_else(|| self.error(index + 2, SentenceField::Longitude))?;
        let latitude = match self.text(index + 1) {
            "N" => latitude,
            "S" => -latitude,
            _ => return Err(self.error(index + 1, SentenceField::LatitudeHemisphere)),
        };
        let longitude = match self.text(index + 3) {
            "E" => longitude,
            "W" => -longitude,
            _ => return Err(self.error(index + 3, SentenceField::LongitudeHemisphere)),
        };
        Ok(Some(Position {
            latitude: Latitude::new(latitude)
                .map_err(|_| self.error(index, SentenceField::Latitude))?,
            longitude: Longitude::new(longitude)
                .map_err(|_| self.error(index + 2, SentenceField::Longitude))?,
        }))
    }
}

/// `width` digits of degrees, then two digits of minutes with or without a
/// fraction, in degrees.
fn angle(text: &str, width: usize) -> Option<f64> {
    let (degrees, minutes) = text.split_at_checked(width)?;
    let degrees: u8 = integer(degrees)?;
    let has_two_digits = minutes.split('.').next()?.len() == 2;
    let minutes = unsigned(minutes).filter(|minutes| has_two_digits && *minutes < 60.0)?;
    Some(f64::from(degrees) + minutes / 60.0)
}

/// Digits alone.
pub(crate) fn integer<T: FromStr>(text: &str) -> Option<T> {
    if text.bytes().all(|byte| byte.is_ascii_digit()) {
        text.parse().ok()
    } else {
        None
    }
}

/// Digits with or without a minus sign in front, −127 to 127.
pub(crate) fn signed(text: &str) -> Option<i8> {
    text.strip_prefix('-')
        .map_or_else(|| integer(text), |text| integer(text).map(i8::neg))
}

/// Digits with or without a minus sign in front and a fraction behind.
pub(crate) fn decimal(text: &str) -> Option<f64> {
    text.strip_prefix('-')
        .map_or_else(|| unsigned(text), |text| unsigned(text).map(f64::neg))
}

/// Digits with or without a fraction.
pub(crate) fn unsigned(text: &str) -> Option<f64> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, "0"));
    let are_digits =
        |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if are_digits(whole) && are_digits(fraction) {
        text.parse().ok()
    } else {
        None
    }
}

/// One character alone.
pub(crate) fn character(text: &str) -> Option<char> {
    let mut characters = text.chars();
    characters.next().filter(|_| characters.next().is_none())
}

/// One hexadecimal digit alone.
pub(crate) fn hexadecimal_digit(text: &str) -> Option<u8> {
    let digit = character(text)?.to_digit(16)?;
    u8::try_from(digit).ok()
}
