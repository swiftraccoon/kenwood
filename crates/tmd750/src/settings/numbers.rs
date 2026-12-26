//! Settings that hold a number in a range.

use std::fmt;

use super::typed::{Quantity, squeeze};

/// What a setting's number counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unit {
    /// Always this unit, written as the radio writes it: `sec`, `dB`, `m`.
    Fixed(&'static str),
    /// Miles, kilometers or nautical miles, whichever Menu 970 selects.
    Distance,
    /// Miles per hour, kilometers per hour or knots, whichever Menu 970
    /// selects.
    Speed,
}

impl fmt::Display for Unit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fixed(unit) => formatter.write_str(unit),
            Self::Distance => formatter.write_str("mile, km or nm as Menu 970 selects"),
            Self::Speed => formatter.write_str("mi/h, km/h or knots as Menu 970 selects"),
        }
    }
}

/// The units Menu 970 selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SpeedDistance {
    Miles,
    Kilometers,
    NauticalMiles,
}

impl SpeedDistance {
    const ALL: [Self; 3] = [Self::Miles, Self::Kilometers, Self::NauticalMiles];

    /// The units stored as `code`.
    pub(super) const fn from_code(code: i32) -> Option<Self> {
        match code {
            0 => Some(Self::Miles),
            1 => Some(Self::Kilometers),
            2 => Some(Self::NauticalMiles),
            _ => None,
        }
    }

    const fn distance(self) -> &'static str {
        match self {
            Self::Miles => "mile",
            Self::Kilometers => "km",
            Self::NauticalMiles => "nm",
        }
    }

    const fn speed(self) -> &'static str {
        match self {
            Self::Miles => "mi/h",
            Self::Kilometers => "km/h",
            Self::NauticalMiles => "knots",
        }
    }

    /// The units in which `part`, distance or speed, is written `unit`.
    fn with(part: impl Fn(Self) -> &'static str, unit: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|units| part(*units) == unit)
    }
}

/// A range of numbers a setting accepts, in even steps.
///
/// Its `Display` writes the range as a phrase, such as `2 to 1800 sec` or
/// `Off or 10 to 2500 in steps of 10`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Numbers {
    /// The lowest number, in thousandths.
    lowest: i32,
    /// The distance between two numbers, in thousandths.
    step: i32,
    /// The number stored for the lowest.
    first: i32,
    /// The number stored for the highest.
    last: i32,
    unit: Option<Unit>,
    /// Whether positive numbers carry a plus sign.
    signed: bool,
    /// A word stored under a number outside the range.
    word: Option<(i32, &'static str)>,
}

impl Numbers {
    /// The whole numbers `first` to `last`, stored as themselves.
    pub(super) const fn whole(first: i32, last: i32, unit: Option<Unit>) -> Self {
        Self {
            lowest: first * 1000,
            step: 1000,
            first,
            last,
            unit,
            signed: false,
            word: None,
        }
    }

    /// `first..=last` stored for multiples of `step` thousandths.
    pub(super) const fn multiples(first: i32, last: i32, step: i32, unit: Unit) -> Self {
        Self {
            lowest: first * step,
            step,
            first,
            last,
            unit: Some(unit),
            signed: false,
            word: None,
        }
    }

    /// Decibels from -9 to `highest`, stored from zero upward.
    pub(super) const fn decibels(highest: i32) -> Self {
        Self {
            lowest: -9000,
            step: 1000,
            first: 0,
            last: highest + 9,
            unit: Some(Unit::Fixed("dB")),
            signed: true,
            word: None,
        }
    }

    /// The same range with one word, stored as `code`.
    pub(super) const fn with_word(self, code: i32, word: &'static str) -> Self {
        Self {
            word: Some((code, word)),
            ..self
        }
    }

    /// The lowest number.
    #[must_use]
    pub fn lowest(self) -> f64 {
        f64::from(self.lowest) / 1000.0
    }

    /// The highest number.
    #[must_use]
    pub fn highest(self) -> f64 {
        f64::from(self.at(self.last)) / 1000.0
    }

    /// The difference between neighboring numbers.
    #[must_use]
    pub fn step(self) -> f64 {
        f64::from(self.step) / 1000.0
    }

    /// What the number counts, when it has a unit.
    #[must_use]
    pub const fn unit(self) -> Option<Unit> {
        self.unit
    }

    /// The word accepted besides the numbers, such as `Off`.
    #[must_use]
    pub const fn word(self) -> Option<&'static str> {
        match self.word {
            Some((_, word)) => Some(word),
            None => None,
        }
    }

    /// The lowest and the highest number the radio stores, for tests.
    #[cfg(test)]
    pub(super) const fn stored(self) -> (i32, i32) {
        (self.first, self.last)
    }

    /// The number stored as `code`, in thousandths.
    const fn at(self, code: i32) -> i32 {
        self.lowest + (code - self.first) * self.step
    }

    /// The text for the stored number `code`, with the unit Menu 970 selects
    /// where it decides; `None` when the setting has no such number.
    pub(super) fn show(self, code: i32, selected: Option<SpeedDistance>) -> Option<String> {
        if let Some((stored, word)) = self.word
            && stored == code
        {
            return Some(word.to_owned());
        }
        if !(self.first..=self.last).contains(&code) {
            return None;
        }
        let number = self.digits(self.at(code));
        let unit = match self.unit {
            None => None,
            Some(Unit::Fixed(unit)) => Some(unit),
            Some(Unit::Distance) => selected.map(SpeedDistance::distance),
            Some(Unit::Speed) => selected.map(SpeedDistance::speed),
        };
        Some(unit.map_or_else(|| number.clone(), |unit| format!("{number} {unit}")))
    }

    /// The stored number for what was typed, and the units that Menu 970 has to
    /// select when the text names one of them.
    pub(super) fn code(self, typed: &str) -> Option<(i32, Option<SpeedDistance>)> {
        if let Some((stored, word)) = self.word
            && squeeze(word) == squeeze(typed)
        {
            return Some((stored, None));
        }
        let mut typed = Quantity::parse(typed)?;
        let units = match (self.unit, typed.unit) {
            (_, None) => None,
            (Some(Unit::Fixed("m")), Some("ft")) => {
                typed.thousandths = meters(typed.thousandths)?;
                None
            }
            (Some(Unit::Fixed(unit)), Some(named)) if unit == named => None,
            (Some(Unit::Distance), Some(named)) => {
                Some(SpeedDistance::with(SpeedDistance::distance, named)?)
            }
            (Some(Unit::Speed), Some(named)) => {
                Some(SpeedDistance::with(SpeedDistance::speed, named)?)
            }
            _ => return None,
        };
        let above = typed.thousandths.checked_sub(self.lowest)?;
        if above < 0 || above % self.step != 0 {
            return None;
        }
        let code = self.first + above / self.step;
        (code <= self.last).then_some((code, units))
    }

    /// `thousandths` with as many decimals as the step needs.
    fn digits(self, thousandths: i32) -> String {
        let sign = match thousandths {
            ..=-1 => "-",
            0 => "",
            1.. => {
                if self.signed {
                    "+"
                } else {
                    ""
                }
            }
        };
        let magnitude = thousandths.unsigned_abs();
        let whole = magnitude / 1000;
        let fraction = format!("{:03}", magnitude % 1000);
        let places = match self.step {
            step if step % 1000 == 0 => 0,
            step if step % 100 == 0 => 1,
            step if step % 10 == 0 => 2,
            _ => 3,
        };
        let shown = fraction.get(..places).unwrap_or_default();
        let point = if places == 0 { "" } else { "." };
        format!("{sign}{whole}{point}{shown}")
    }
}

/// Feet as whole meters, both in thousandths.
fn meters(feet: i32) -> Option<i32> {
    // One foot is exactly 0.3048 m; add half a meter to round to the nearest.
    let ten_thousandths = i64::from(feet) * 3048;
    let whole = (ten_thousandths.abs() + 5_000_000) / 10_000_000 * ten_thousandths.signum();
    i32::try_from(whole * 1000).ok()
}

impl fmt::Display for Numbers {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(word) = self.word() {
            write!(formatter, "{word} or ")?;
        }
        let lowest = self.digits(self.lowest);
        let highest = self.digits(self.at(self.last));
        write!(formatter, "{lowest} to {highest}")?;
        if let Some(unit) = self.unit {
            write!(formatter, " {unit}")?;
        }
        if self.step != 1000 {
            write!(formatter, " in steps of {}", self.digits(self.step))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KILOMETERS: Option<SpeedDistance> = Some(SpeedDistance::Kilometers);

    #[test]
    fn whole_numbers_carry_their_unit() {
        let interval = Numbers::whole(2, 1800, Some(Unit::Fixed("sec")));
        assert_eq!(interval.show(10, None).as_deref(), Some("10 sec"));
        assert_eq!(interval.show(1, None), None);
        assert_eq!(interval.code("10"), Some((10, None)));
        assert_eq!(interval.code("1800 seconds"), Some((1800, None)));
        assert_eq!(interval.code("1"), None);
        assert_eq!(interval.code("1801"), None);
        assert_eq!(interval.code("10 min"), None, "the wrong unit is refused");
        assert_eq!(interval.code("10.5"), None);
        assert_eq!(interval.to_string(), "2 to 1800 sec");
    }

    #[test]
    fn distances_follow_menu_970() {
        let limit = Numbers::multiples(1, 250, 10_000, Unit::Distance).with_word(0, "Off");
        assert_eq!(limit.show(0, KILOMETERS).as_deref(), Some("Off"));
        assert_eq!(limit.show(3, KILOMETERS).as_deref(), Some("30 km"));
        assert_eq!(limit.show(3, None).as_deref(), Some("30"));
        assert_eq!(limit.code("off"), Some((0, None)));
        assert_eq!(limit.code("30"), Some((3, None)));
        assert_eq!(
            limit.code("30 miles"),
            Some((3, Some(SpeedDistance::Miles)))
        );
        assert_eq!(limit.code("30 km"), Some((3, KILOMETERS)));
        assert_eq!(limit.code("35"), None);
        assert_eq!(limit.code("30 km/h"), None);
        assert_eq!(
            limit.to_string(),
            "Off or 10 to 2500 mile, km or nm as Menu 970 selects in steps of 10"
        );
        let log = Numbers::multiples(1, 999, 10, Unit::Distance);
        assert_eq!(log.show(1, KILOMETERS).as_deref(), Some("0.01 km"));
        assert_eq!(log.show(999, KILOMETERS).as_deref(), Some("9.99 km"));
        assert_eq!(log.code("0.5"), Some((50, None)));
    }

    #[test]
    fn decibels_carry_their_sign() {
        let level = Numbers::decibels(3);
        assert_eq!(level.show(0, None).as_deref(), Some("-9 dB"));
        assert_eq!(level.show(9, None).as_deref(), Some("0 dB"));
        assert_eq!(level.show(12, None).as_deref(), Some("+3 dB"));
        assert_eq!(level.show(13, None), None);
        assert_eq!(level.code("+3"), Some((12, None)));
        assert_eq!(level.code("3 dB"), Some((12, None)));
        assert_eq!(level.code("-9dB"), Some((0, None)));
        assert_eq!(level.code("4"), None);
        assert_eq!(level.to_string(), "-9 to +3 dB");
    }

    #[test]
    fn an_altitude_may_be_typed_in_feet() {
        let altitude = Numbers::whole(-500, 15_000, Some(Unit::Fixed("m")));
        assert_eq!(altitude.code("100 ft"), Some((30, None)));
        assert_eq!(altitude.code("-100 ft"), Some((-30, None)));
        assert_eq!(altitude.code("-500"), Some((-500, None)));
        assert_eq!(altitude.show(-500, None).as_deref(), Some("-500 m"));
        assert_eq!(altitude.code("50000 ft"), None);
    }
}
