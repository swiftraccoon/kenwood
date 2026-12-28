//! The value a setting holds, and the values it accepts.

use std::fmt;

use super::choices::Choices;
use super::numbers::Numbers;
use super::text::Text;
use super::typed::Quantity;

/// The value a setting holds, as the radio shows it: `On`, `Level 5`,
/// `10 sec`, `N0CALL-9`.
///
/// It compares with text: `settings.get(Setting::Beep) == "On"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Value {
    text: String,
    /// Whether the setting holds text of the user's own.
    free: bool,
    recognized: bool,
}

impl Value {
    /// Text of the user's own.
    pub(super) const fn text(text: String, recognized: bool) -> Self {
        Self {
            text,
            free: true,
            recognized,
        }
    }

    /// A word or a number the radio offers.
    pub(super) const fn word(text: String, recognized: bool) -> Self {
        Self {
            text,
            free: false,
            recognized,
        }
    }

    /// The value as text; empty for a text setting that holds nothing.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether the value is `On`.
    ///
    /// A switch is `On` for every stored byte but 0. The menu of the radio shows
    /// some switches as Off when the byte is neither 0 nor 1.
    #[must_use]
    pub fn is_on(&self) -> bool {
        !self.free && self.text == "On"
    }

    /// Whether the value is `Off`.
    #[must_use]
    pub fn is_off(&self) -> bool {
        !self.free && self.text == "Off"
    }

    /// The number of a value that is one, with or without a unit: 10 for
    /// `10 sec`, -9 for `-9 dB`. `None` for words such as `Level 5` or `Off`
    /// and for settings that hold text.
    #[must_use]
    pub fn number(&self) -> Option<f64> {
        self.quantity()
            .map(|quantity| f64::from(quantity.thousandths) / 1000.0)
    }

    /// The unit of [`Self::number`], such as `sec`.
    #[must_use]
    pub fn unit(&self) -> Option<&'static str> {
        self.quantity().and_then(|quantity| quantity.unit)
    }

    fn quantity(&self) -> Option<Quantity> {
        (!self.free).then(|| Quantity::parse(&self.text)).flatten()
    }

    /// The value inside a sentence: text of the user's own stands in quotation
    /// marks, which also shows an empty one.
    pub(super) fn quoted(&self) -> String {
        if self.free {
            format!("\"{}\"", self.text)
        } else {
            self.text.clone()
        }
    }

    /// Whether the setting can be given this value.
    ///
    /// False for a stored value this crate has no name for, which reads
    /// `unknown (7)`, and for a stored text that the menu of the radio does not
    /// take. The menu takes some texts that [`Setting::to`](super::Setting::to)
    /// refuses, such as a callsign with a space after it. These are recognized.
    #[must_use]
    pub const fn is_recognized(&self) -> bool {
        self.recognized
    }
}

impl fmt::Display for Value {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(&self.text)
    }
}

impl AsRef<str> for Value {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq<str> for Value {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for Value {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

/// What a setting accepts.
///
/// Its `Display` says it in a sentence, such as `Level 1 to Level 7` or
/// `2 to 1800 sec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Accepts {
    /// `On` or `Off`.
    Switch,
    /// One of these words.
    Choice(Choices),
    /// A number in this range.
    Number(Numbers),
    /// Text that follows this rule.
    Text(Text),
    /// An IPv4 address, such as `192.168.0.1`.
    Ipv4Address,
    /// A subnet mask, such as `255.255.255.0`.
    SubnetMask,
    /// A latitude, such as `N 35°41.97'`, `35°41'58" N` or `-35.6995`.
    Latitude,
    /// A longitude, such as `W 120°30.5'`, `120°30'30" W` or `-120.5083`.
    Longitude,
    /// An APRS icon by its name, such as `Car`, or its two characters, such
    /// as `/>`. [`Icon::ALL`](super::Icon::ALL) lists the names.
    Icon,
    /// A distance from UTC in quarter hours, such as `UTC-05:00` or `+5:30`.
    TimeZone,
}

impl fmt::Display for Accepts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Switch => formatter.write_str("On or Off"),
            Self::Choice(choices) => choices.fmt(formatter),
            Self::Number(numbers) => numbers.fmt(formatter),
            Self::Text(text) => text.fmt(formatter),
            Self::Ipv4Address => formatter.write_str("an address such as 192.168.0.1"),
            Self::SubnetMask => formatter.write_str("a subnet mask such as 255.255.255.0"),
            Self::Latitude => formatter.write_str("a latitude such as N 35°41.97' or -35.6995"),
            Self::Longitude => formatter.write_str("a longitude such as W 120°30.5' or -120.5083"),
            Self::Icon => {
                formatter.write_str("an icon's name such as Car, or its two characters such as />")
            }
            Self::TimeZone => formatter.write_str("UTC-14:00 to UTC+14:00 in steps of 15 minutes"),
        }
    }
}
