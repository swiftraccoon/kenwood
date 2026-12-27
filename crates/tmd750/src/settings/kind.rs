//! How each sort of setting is stored, shown and typed.

use std::net::Ipv4Addr;

use kenwood_schema::{CodecSpec, DecodedFieldValue};

use super::angle::{Angle, Axis};
use super::choices::Choices;
use super::icons::Code;
use super::numbers::{Numbers, SpeedDistance};
use super::text::Text;
use super::typed::squeeze;
use super::value::{Accepts, Value};
use crate::memory::FieldDescriptor;

/// Where the radio stores one part of a setting.
pub(super) type Field = &'static FieldDescriptor;

/// A sort of setting, with the fields that store it.
#[derive(Debug, Clone, Copy)]
pub(super) enum Kind {
    /// Off or on.
    Switch(Field),
    /// One word of a list, stored as a number.
    Choice(Field, Choices),
    /// A number in a range.
    Number(Field, Numbers),
    /// Text.
    Text(Field, Text),
    /// An IPv4 address, stored with its last byte first.
    Address(Field, AddressRule),
    /// Degrees, minutes, ten-thousandths of a minute and the direction.
    Angle(Axis, [Field; 4]),
    /// The table and the symbol character of an APRS icon.
    Icon([Field; 2]),
    /// Quarter hours from UTC, starting at 14 hours behind.
    TimeZone(Field),
}

/// The IPv4 addresses a setting accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AddressRule {
    /// 1.0.0.0 to 223.255.255.255.
    Host,
    /// The same, or 0.0.0.0 for none.
    HostOrNone,
    /// A subnet mask up to 255.255.255.252.
    Mask,
}

impl AddressRule {
    fn accepts(self, address: Ipv4Addr) -> bool {
        match self {
            Self::Host => (1..=223).contains(&address.octets()[0]),
            Self::HostOrNone => address.is_unspecified() || Self::Host.accepts(address),
            Self::Mask => {
                let host_bits = !address.to_bits();
                host_bits & host_bits.wrapping_add(1) == 0 && host_bits >= 3
            }
        }
    }
}

/// The stored zero point of a time zone, in quarter hours.
const UTC: i32 = 56;

/// What was typed for a setting, ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Parsed {
    /// One value for each of [`Kind::fields`].
    pub(super) stored: Vec<DecodedFieldValue>,
    /// The units that Menu 970 has to select, when the text names one.
    pub(super) units: Option<SpeedDistance>,
}

impl Kind {
    /// The fields that store the setting.
    pub(super) const fn fields(&self) -> &[Field] {
        match self {
            Self::Switch(field)
            | Self::Choice(field, _)
            | Self::Number(field, _)
            | Self::Text(field, _)
            | Self::Address(field, _)
            | Self::TimeZone(field) => std::slice::from_ref(field),
            Self::Angle(_, fields) => fields,
            Self::Icon(fields) => fields,
        }
    }

    /// What may be typed for the setting.
    pub(super) const fn accepts(&self) -> Accepts {
        match self {
            Self::Switch(_) => Accepts::Switch,
            Self::Choice(_, choices) => Accepts::Choice(*choices),
            Self::Number(_, numbers) => Accepts::Number(*numbers),
            Self::Text(_, text) => Accepts::Text(*text),
            Self::Address(_, AddressRule::Mask) => Accepts::SubnetMask,
            Self::Address(..) => Accepts::Ipv4Address,
            Self::Angle(Axis::Latitude, _) => Accepts::Latitude,
            Self::Angle(Axis::Longitude, _) => Accepts::Longitude,
            Self::Icon(_) => Accepts::Icon,
            Self::TimeZone(_) => Accepts::TimeZone,
        }
    }

    /// The value held in `stored`, one entry for each of [`Self::fields`].
    pub(super) fn show(&self, stored: &[DecodedFieldValue], units: Option<SpeedDistance>) -> Value {
        if let (Self::Text(_, rule), [DecodedFieldValue::Text(text)]) = (self, stored) {
            return Value::text(text.clone(), rule.holds(text));
        }
        let word = self.write(stored, units).unwrap_or_else(|| unknown(stored));
        let recognized = self
            .parse(&word)
            .is_some_and(|parsed| parsed.stored == stored);
        Value::word(word, recognized)
    }

    /// The words for stored values. `None` for values that have none, and for a
    /// text.
    fn write(&self, stored: &[DecodedFieldValue], units: Option<SpeedDistance>) -> Option<String> {
        match (self, stored) {
            (Self::Switch(_), [value]) => match code(value)? {
                0 => Some("Off".to_owned()),
                1 => Some("On".to_owned()),
                _ => None,
            },
            (Self::Choice(_, choices), [value]) => choices.word(code(value)?).map(str::to_owned),
            (Self::Number(_, numbers), [value]) => numbers.show(code(value)?, units),
            (Self::Address(..), [DecodedFieldValue::Bytes(bytes)]) => {
                let [last, third, second, first] = bytes.as_slice() else {
                    return None;
                };
                Some(Ipv4Addr::new(*first, *second, *third, *last).to_string())
            }
            (Self::Angle(axis, _), [degrees, minutes, fraction, direction]) => Some(
                Angle {
                    degrees: whole(degrees)?,
                    minutes: whole(minutes)?,
                    fraction: whole(fraction)?,
                    reversed: code(direction)? != 0,
                }
                .show(*axis),
            ),
            (Self::Icon(_), [table, symbol]) => Code {
                table: u8::try_from(whole(table)?).ok()?,
                symbol: u8::try_from(whole(symbol)?).ok()?,
            }
            .show(),
            (Self::TimeZone(_), [value]) => {
                let quarters = code(value)? - UTC;
                (-UTC..=UTC).contains(&quarters).then(|| {
                    let sign = if quarters < 0 { '-' } else { '+' };
                    let minutes = quarters.unsigned_abs() * 15;
                    format!("UTC{sign}{:02}:{:02}", minutes / 60, minutes % 60)
                })
            }
            _ => None,
        }
    }

    /// The values to store for what was typed; `None` when the setting does
    /// not accept it.
    pub(super) fn parse(&self, typed: &str) -> Option<Parsed> {
        let mut units = None;
        let stored = match self {
            Self::Switch(field) => vec![number(field, i32::from(on_or_off(typed)?))],
            Self::Choice(field, choices) => vec![number(field, choices.code(typed)?)],
            Self::Number(field, numbers) => {
                let (code, typed_in) = numbers.code(typed)?;
                units = typed_in;
                vec![number(field, code)]
            }
            Self::Text(_, text) => vec![DecodedFieldValue::Text(text.normalize(typed)?)],
            Self::Address(_, rule) => {
                let address: Ipv4Addr = typed.trim().parse().ok()?;
                let mut bytes = address.octets().to_vec();
                bytes.reverse();
                rule.accepts(address)
                    .then(|| vec![DecodedFieldValue::Bytes(bytes)])?
            }
            Self::Angle(axis, [_, _, _, direction]) => {
                let angle = Angle::parse(typed, *axis)?;
                vec![
                    DecodedFieldValue::Unsigned(angle.degrees),
                    DecodedFieldValue::Unsigned(angle.minutes),
                    DecodedFieldValue::Unsigned(angle.fraction),
                    number(direction, i32::from(angle.reversed)),
                ]
            }
            Self::Icon(_) => {
                let Code { table, symbol } = Code::parse(typed)?;
                vec![
                    DecodedFieldValue::Unsigned(table.into()),
                    DecodedFieldValue::Unsigned(symbol.into()),
                ]
            }
            Self::TimeZone(field) => vec![number(field, quarter_hours(typed)? + UTC)],
        };
        Some(Parsed { stored, units })
    }
}

/// The text for stored values the setting has no name for.
fn unknown(stored: &[DecodedFieldValue]) -> String {
    let parts: Vec<String> = stored
        .iter()
        .map(|value| match value {
            DecodedFieldValue::Unsigned(value) => value.to_string(),
            DecodedFieldValue::Signed(value) => value.to_string(),
            DecodedFieldValue::Bool(value) => u8::from(*value).to_string(),
            DecodedFieldValue::Text(text) => text.clone(),
            DecodedFieldValue::Bytes(bytes) => format!("{bytes:02X?}"),
        })
        .collect();
    format!("unknown ({})", parts.join(", "))
}

/// A stored number.
fn code(value: &DecodedFieldValue) -> Option<i32> {
    match value {
        DecodedFieldValue::Unsigned(value) => i32::try_from(*value).ok(),
        DecodedFieldValue::Signed(value) => i32::try_from(*value).ok(),
        DecodedFieldValue::Bool(value) => Some(i32::from(*value)),
        DecodedFieldValue::Text(_) | DecodedFieldValue::Bytes(_) => None,
    }
}

/// A stored number that has no sign.
fn whole(value: &DecodedFieldValue) -> Option<u64> {
    u64::try_from(code(value)?).ok()
}

/// `code` as the value type `field` stores.
pub(super) fn number(field: &FieldDescriptor, code: i32) -> DecodedFieldValue {
    match field.codec.spec() {
        CodecSpec::Bool | CodecSpec::BitBool { .. } => DecodedFieldValue::Bool(code != 0),
        CodecSpec::Signed { .. } => DecodedFieldValue::Signed(code.into()),
        _ => DecodedFieldValue::Unsigned(u64::try_from(code).unwrap_or_default()),
    }
}

fn on_or_off(typed: &str) -> Option<bool> {
    match squeeze(typed).as_str() {
        "on" | "true" => Some(true),
        "off" | "false" => Some(false),
        _ => None,
    }
}

/// Quarter hours from UTC for `UTC-05:00`, `-5`, `+5:30` or `UTC`.
fn quarter_hours(typed: &str) -> Option<i32> {
    let typed = typed.trim().to_ascii_uppercase();
    let offset = typed.strip_prefix("UTC").unwrap_or(&typed).trim();
    if offset.is_empty() {
        return typed.starts_with("UTC").then_some(0);
    }
    let (sign, clock) = offset.strip_prefix('-').map_or_else(
        || (1, offset.strip_prefix('+').unwrap_or(offset)),
        |clock| (-1, clock),
    );
    let (hours, minutes) = clock.split_once(':').unwrap_or((clock, "00"));
    let digits = |part: &str, most: usize| {
        let numeric =
            (1..=most).contains(&part.len()) && part.bytes().all(|digit| digit.is_ascii_digit());
        numeric.then(|| part.parse::<i32>().ok()).flatten()
    };
    let hours = digits(hours, 2)?;
    let minutes = digits(minutes, 2).filter(|minutes| *minutes < 60 && minutes % 15 == 0)?;
    let quarters = hours * 4 + minutes / 15;
    (quarters <= UTC).then_some(sign * quarters)
}
