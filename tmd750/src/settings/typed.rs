//! Text as people type it: case, spacing and the spelling of a unit do not
//! matter.

/// `text` in lower case, without spacing or punctuation that carries no
/// meaning: `1-Digit` and `1 digit` become the same text, `-9 dB` keeps its
/// sign and `0.5 min` its decimal point.
pub(super) fn squeeze(text: &str) -> String {
    let mut squeezed = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        let before_digit = characters.peek().is_some_and(char::is_ascii_digit);
        let dropped = character.is_whitespace()
            || matches!(character, '(' | ')' | '°' | '_' | '\'' | '"')
            || (matches!(character, '-' | '.') && !before_digit);
        if !dropped {
            squeezed.extend(character.to_lowercase());
        }
    }
    squeezed
}

/// A number, in thousandths, and the unit typed after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Quantity {
    pub(super) thousandths: i32,
    pub(super) unit: Option<&'static str>,
}

impl Quantity {
    /// Read `5`, `5 min`, `0.5km` or `+3 dB`; `None` for anything else.
    pub(super) fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let end = text
            .find(|character: char| {
                !(character.is_ascii_digit() || matches!(character, '.' | '+' | '-'))
            })
            .unwrap_or(text.len());
        let (number, unit) = text.split_at(end);
        let unit = match unit.trim() {
            "" => None,
            name => Some(unit_named(name)?),
        };
        Some(Self {
            thousandths: thousandths(number)?,
            unit,
        })
    }
}

/// A decimal number in thousandths; `None` when it is not one, or is finer.
pub(super) fn thousandths(text: &str) -> Option<i32> {
    let (negative, digits) = text.strip_prefix('-').map_or_else(
        || (false, text.strip_prefix('+').unwrap_or(text)),
        |digits| (true, digits),
    );
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|digit| digit.is_ascii_digit());
    if !numeric(whole) || !numeric(fraction) {
        return None;
    }
    let (kept, finer) = fraction.split_at_checked(3).unwrap_or((fraction, ""));
    if finer.bytes().any(|digit| digit != b'0') {
        return None;
    }
    let fraction = format!("{kept:0<3}").parse::<i32>().ok()?;
    let magnitude = whole
        .parse::<i32>()
        .ok()?
        .checked_mul(1000)?
        .checked_add(fraction)?;
    Some(if negative { -magnitude } else { magnitude })
}

/// The radio's spelling of a unit.
fn unit_named(name: &str) -> Option<&'static str> {
    let name: String = name
        .chars()
        .filter(|character| !character.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    Some(match name.as_str() {
        "ms" | "msec" | "millisecond" | "milliseconds" => "ms",
        "s" | "sec" | "secs" | "second" | "seconds" => "sec",
        "min" | "mins" | "minute" | "minutes" => "min",
        "hz" => "Hz",
        "khz" => "kHz",
        "bps" | "baud" => "bps",
        "db" => "dB",
        "°" | "deg" | "degree" | "degrees" => "deg",
        "m" | "meter" | "meters" | "metre" | "metres" => "m",
        "ft" | "foot" | "feet" => "ft",
        "km" | "kilometer" | "kilometers" | "kilometre" | "kilometres" => "km",
        "mi" | "mile" | "miles" => "mile",
        "nm" | "nmi" | "nauticalmile" | "nauticalmiles" => "nm",
        "km/h" | "kmh" | "kph" => "km/h",
        "mi/h" | "mph" => "mi/h",
        "kt" | "kts" | "knot" | "knots" => "knots",
        "hop" | "hops" => "hops",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spelling_that_carries_no_meaning_is_ignored() {
        for (left, right) in [
            ("Level 5", "level5"),
            ("On (AF)", "on af"),
            ("1-Digit", "1 digit"),
            ("Temp.", "temp"),
            ("dd°mm.mm'", "dd mm.mm"),
            ("GRP.UP", "grp up"),
        ] {
            assert_eq!(squeeze(left), squeeze(right), "{left} and {right}");
        }
        assert_ne!(squeeze("-9 dB"), squeeze("9 dB"));
        assert_ne!(squeeze("0.5 min"), squeeze("5 min"));
        assert_ne!(squeeze("1/4"), squeeze("14"));
    }

    #[test]
    fn a_quantity_is_a_number_and_an_optional_known_unit() {
        let quantity = |thousandths, unit| Some(Quantity { thousandths, unit });
        assert_eq!(Quantity::parse("5"), quantity(5000, None));
        assert_eq!(Quantity::parse(" 5 minutes "), quantity(5000, Some("min")));
        assert_eq!(Quantity::parse("0.01km"), quantity(10, Some("km")));
        assert_eq!(Quantity::parse("+3 dB"), quantity(3000, Some("dB")));
        assert_eq!(Quantity::parse("-500 m"), quantity(-500_000, Some("m")));
        assert_eq!(Quantity::parse("2.500"), quantity(2500, None));
        assert_eq!(Quantity::parse("2.5000"), quantity(2500, None));
        for refused in [
            "",
            "min",
            "5 parsecs",
            "1.2.3",
            "--5",
            "5.",
            ".5",
            "1e3",
            "1,000",
            "0.0001",
            "0x5",
            "99999999999",
        ] {
            assert_eq!(Quantity::parse(refused), None, "{refused:?}");
        }
    }
}
