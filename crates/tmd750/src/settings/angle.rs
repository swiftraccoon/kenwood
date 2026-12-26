//! Latitudes and longitudes, shown as `N 35°41.9700'`.

/// Ten-thousandths of a minute, the radio's finest step, in one degree.
const DEGREE: u64 = 60 * MINUTE;
const MINUTE: u64 = 10_000;

/// The direction an angle is measured in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Axis {
    Latitude,
    Longitude,
}

impl Axis {
    /// The letters stored as 0 and as 1.
    const fn letters(self) -> [char; 2] {
        match self {
            Self::Latitude => ['N', 'S'],
            Self::Longitude => ['E', 'W'],
        }
    }

    /// The first whole degree the radio cannot store.
    const fn limit(self) -> u64 {
        match self {
            Self::Latitude => 90,
            Self::Longitude => 180,
        }
    }
}

/// An angle in the parts the radio stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Angle {
    pub(super) degrees: u64,
    pub(super) minutes: u64,
    /// Ten-thousandths of a minute.
    pub(super) fraction: u64,
    /// South or west.
    pub(super) reversed: bool,
}

impl Angle {
    /// The angle as text.
    pub(super) fn show(self, axis: Axis) -> String {
        let [positive, negative] = axis.letters();
        format!(
            "{} {}°{:02}.{:04}'",
            if self.reversed { negative } else { positive },
            self.degrees,
            self.minutes,
            self.fraction
        )
    }

    /// Read degrees, degrees and minutes, or degrees, minutes and seconds,
    /// with a direction letter before or after them or a sign.
    pub(super) fn parse(typed: &str, axis: Axis) -> Option<Self> {
        let typed = typed.trim().to_ascii_uppercase();
        let [positive, negative] = axis.letters();
        let lettered =
            [(positive, false), (negative, true)]
                .into_iter()
                .find_map(|(letter, reversed)| {
                    let rest = typed
                        .strip_prefix(letter)
                        .or_else(|| typed.strip_suffix(letter))?;
                    Some((rest, reversed))
                });
        let (angle, reversed) = lettered.unwrap_or_else(|| {
            typed
                .strip_prefix('-')
                .map_or((typed.as_str(), false), |rest| (rest, true))
        });
        let mut parts = angle
            .split(|mark: char| {
                mark.is_whitespace() || matches!(mark, '°' | '\'' | '"' | '′' | '″')
            })
            .filter(|part| !part.is_empty());
        let parts = [parts.next(), parts.next(), parts.next(), parts.next()];
        let total = match parts {
            [Some(degrees), None, ..] => scaled(degrees, DEGREE, 1)?,
            [Some(degrees), Some(minutes), None, _] => {
                whole(degrees)? * DEGREE + below_sixty(minutes, MINUTE, 1)?
            }
            [Some(degrees), Some(minutes), Some(seconds), None] => {
                let minutes = whole(minutes).filter(|minutes| *minutes < 60)?;
                whole(degrees)? * DEGREE + minutes * MINUTE + below_sixty(seconds, MINUTE, 60)?
            }
            _ => return None,
        };
        (total < axis.limit() * DEGREE).then_some(Self {
            degrees: total / DEGREE,
            minutes: total % DEGREE / MINUTE,
            fraction: total % MINUTE,
            reversed,
        })
    }
}

/// Minutes or seconds, [`scaled`]; rounding may reach the next larger unit.
fn below_sixty(number: &str, numerator: u64, denominator: u64) -> Option<u64> {
    let integral = number
        .split_once('.')
        .map_or(number, |(integral, _)| integral);
    let _below = whole(integral).filter(|integral| *integral < 60)?;
    scaled(number, numerator, denominator)
}

/// A whole number of at most three digits.
fn whole(digits: &str) -> Option<u64> {
    let numeric = (1..=3).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
    numeric.then(|| digits.parse().ok()).flatten()
}

/// `number` times `numerator` over `denominator`, to the nearest whole.
fn scaled(number: &str, numerator: u64, denominator: u64) -> Option<u64> {
    let (integral, decimals) = number.split_once('.').unwrap_or((number, "0"));
    if !(1..=9).contains(&decimals.len()) || !decimals.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let power = 10_u64.pow(u32::try_from(decimals.len()).ok()?);
    let digits = whole(integral)? * power + decimals.parse::<u64>().ok()?;
    let divisor = power * denominator;
    Some((digits * numerator + divisor / 2) / divisor)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIBUYA: Angle = Angle {
        degrees: 35,
        minutes: 41,
        fraction: 9700,
        reversed: false,
    };

    #[test]
    fn every_usual_way_to_write_an_angle_is_read() {
        for typed in [
            "N 35°41.9700'",
            "35 41.97",
            "35°41.97'N",
            "n35 41.97",
            "35°41'58.2\"N",
            "35 41 58.2",
            "35.6995",
            "35.6995 N",
            "35.69950°",
        ] {
            assert_eq!(
                Angle::parse(typed, Axis::Latitude),
                Some(SHIBUYA),
                "{typed}"
            );
        }
        let south = Angle {
            reversed: true,
            ..SHIBUYA
        };
        for typed in ["-35.6995", "S 35 41.97", "35°41.97'S"] {
            assert_eq!(Angle::parse(typed, Axis::Latitude), Some(south), "{typed}");
        }
    }

    #[test]
    fn an_angle_is_shown_as_it_can_be_typed() {
        assert_eq!(SHIBUYA.show(Axis::Latitude), "N 35°41.9700'");
        for (degrees, minutes, fraction, reversed) in
            [(0, 0, 0, true), (179, 59, 9999, false), (9, 5, 7, true)]
        {
            let angle = Angle {
                degrees,
                minutes,
                fraction,
                reversed,
            };
            let shown = angle.show(Axis::Longitude);
            assert_eq!(
                Angle::parse(&shown, Axis::Longitude),
                Some(angle),
                "{shown}"
            );
        }
    }

    #[test]
    fn an_angle_past_the_limit_or_malformed_is_refused() {
        for typed in [
            "90",
            "90 00.0000",
            "89.99999999",
            "35 60",
            "35 41 60",
            "35 60 10",
            "35.5 41",
            "35 41.5 10",
            "E 35",
            "N 35 S",
            "N -35",
            "",
            "N",
            "35 41 58 2",
            "35,5",
            "1e1",
            "+-3",
        ] {
            assert_eq!(Angle::parse(typed, Axis::Latitude), None, "{typed:?}");
        }
        assert!(Angle::parse("179.9999", Axis::Longitude).is_some());
        assert_eq!(Angle::parse("180", Axis::Longitude), None);
        // 59.99999 minutes round up to the next degree.
        assert_eq!(
            Angle::parse("35 59.99999", Axis::Latitude).map(|angle| angle.degrees),
            Some(36)
        );
    }
}
