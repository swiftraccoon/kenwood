//! Telemetry reports and the descriptions of their channels (APRS 1.2, chapter
//! 13).

use std::fmt;

use checked_newtype::{
    checked_integer_traits, checked_string_traits, forward_formats, full_range_integer_traits,
};
use thiserror::Error;

use crate::error::AprsError;
use crate::text::{
    AprsTextError, AprsTextField, MessageText, free_text, validate_printable_ascii, validate_text,
    without_line_end,
};

/// What is wrong with a part of a telemetry report or of the description of its
/// channels.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum TelemetryValueError {
    /// The number of a report is above 999.
    #[error("APRS telemetry sequence must be 0..=999 (got {value})")]
    SequenceOutOfRange {
        /// The number.
        value: u16,
    },

    /// An analog reading is above 999.
    #[error("APRS telemetry analog value must be 0..=999 (got {value})")]
    AnalogValueOutOfRange {
        /// The reading.
        value: u16,
    },

    /// A comment, a project title or the name or unit of a channel is not a
    /// text that it can be.
    #[error(transparent)]
    Text(#[from] AprsTextError),

    /// There is no name or unit, not even for the first channel.
    #[error("APRS telemetry definition must contain at least the A1 field")]
    EmptyDefinitionFields,

    /// There are more names or units than channels.
    #[error("APRS telemetry definition has {actual} fields; maximum is {maximum}")]
    TooManyDefinitionFields {
        /// The number of channels, 13.
        maximum: usize,
        /// How many names or units there are.
        actual: usize,
    },

    /// There is no coefficient.
    #[error("APRS telemetry equation definition must contain at least one coefficient")]
    EmptyEquationCoefficients,

    /// There are more coefficients than three for each analog channel.
    #[error("APRS telemetry equation definition has {actual} coefficients; maximum is {maximum}")]
    TooManyEquationCoefficients {
        /// How many there can be, 15.
        maximum: usize,
        /// How many there are.
        actual: usize,
    },

    /// A coefficient is infinite or no number.
    #[error("APRS telemetry equation coefficient at index {index} must be finite")]
    NonFiniteEquationCoefficient {
        /// Where the coefficient is, counted from 0.
        index: usize,
    },

    /// The coefficients have too many digits for a message.
    #[error("APRS telemetry equation definition is {actual} bytes; maximum is {maximum} bytes")]
    EquationDefinitionTooLong {
        /// The bytes that the text of a message can have.
        maximum: usize,
        /// The bytes of the text with these coefficients.
        actual: usize,
    },
}

/// A bit for each of the eight digital channels. Channel B1 is the most
/// significant one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TelemetryBits(u8);

impl TelemetryBits {
    /// Make the bits of a byte.
    #[must_use]
    pub const fn new(bits: u8) -> Self {
        Self(bits)
    }

    /// Return the bits as a byte.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Return the bit of a digital channel, or `None` for an analog one.
    #[must_use]
    pub const fn channel(self, channel: TelemetryChannel) -> Option<bool> {
        let shift = match channel {
            TelemetryChannel::Digital1 => 7,
            TelemetryChannel::Digital2 => 6,
            TelemetryChannel::Digital3 => 5,
            TelemetryChannel::Digital4 => 4,
            TelemetryChannel::Digital5 => 3,
            TelemetryChannel::Digital6 => 2,
            TelemetryChannel::Digital7 => 1,
            TelemetryChannel::Digital8 => 0,
            TelemetryChannel::Analog1
            | TelemetryChannel::Analog2
            | TelemetryChannel::Analog3
            | TelemetryChannel::Analog4
            | TelemetryChannel::Analog5 => return None,
        };
        Some(self.0 & (1 << shift) != 0)
    }
}

full_range_integer_traits!(TelemetryBits, u8, bits);

impl fmt::Display for TelemetryBits {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:08b}", self.0)
    }
}

/// The coefficients that make a value of the reading `x` of an analog channel:
/// `a * x * x + b * x + c`.
///
/// ```
/// use aprs::TelemetryEquation;
///
/// let equation = TelemetryEquation::new(0.0, 0.5, -20.0)?;
/// assert_eq!(equation.value(100.0), 30.0);
/// # Ok::<(), aprs::TelemetryValueError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TelemetryEquation {
    a: f64,
    b: f64,
    c: f64,
}

impl TelemetryEquation {
    /// Make an equation.
    ///
    /// # Errors
    ///
    /// Returns [`TelemetryValueError::NonFiniteEquationCoefficient`] for a
    /// coefficient that is infinite or no number.
    pub fn new(a: f64, b: f64, c: f64) -> Result<Self, TelemetryValueError> {
        if let Some(index) = [a, b, c].iter().position(|value| !value.is_finite()) {
            return Err(TelemetryValueError::NonFiniteEquationCoefficient { index });
        }
        Ok(Self { a, b, c })
    }

    /// Return the coefficient of `x * x`.
    #[must_use]
    pub const fn a(self) -> f64 {
        self.a
    }
    /// Return the coefficient of `x`.
    #[must_use]
    pub const fn b(self) -> f64 {
        self.b
    }
    /// Return the constant.
    #[must_use]
    pub const fn c(self) -> f64 {
        self.c
    }

    /// Return the value of a reading.
    #[must_use]
    pub const fn value(self, reading: f64) -> f64 {
        self.a.mul_add(reading, self.b).mul_add(reading, self.c)
    }
}

/// One of the five analog and eight digital channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TelemetryChannel {
    /// Analog channel A1.
    Analog1,
    /// Analog channel A2.
    Analog2,
    /// Analog channel A3.
    Analog3,
    /// Analog channel A4.
    Analog4,
    /// Analog channel A5.
    Analog5,
    /// Digital channel B1.
    Digital1,
    /// Digital channel B2.
    Digital2,
    /// Digital channel B3.
    Digital3,
    /// Digital channel B4.
    Digital4,
    /// Digital channel B5.
    Digital5,
    /// Digital channel B6.
    Digital6,
    /// Digital channel B7.
    Digital7,
    /// Digital channel B8.
    Digital8,
}

impl TelemetryChannel {
    /// The channels in the order in which a packet has them.
    pub const ALL: [Self; 13] = [
        Self::Analog1,
        Self::Analog2,
        Self::Analog3,
        Self::Analog4,
        Self::Analog5,
        Self::Digital1,
        Self::Digital2,
        Self::Digital3,
        Self::Digital4,
        Self::Digital5,
        Self::Digital6,
        Self::Digital7,
        Self::Digital8,
    ];

    /// Return how many characters the name and the unit of this channel can have
    /// (APRS 1.0.1 p.69, without the comma that is counted there).
    #[must_use]
    pub const fn definition_field_max_len(self) -> usize {
        match self {
            Self::Analog1 => 7,
            Self::Analog2 => 6,
            Self::Analog3 | Self::Analog4 | Self::Digital1 => 5,
            Self::Analog5 | Self::Digital2 => 4,
            Self::Digital3 | Self::Digital4 | Self::Digital5 => 3,
            Self::Digital6 | Self::Digital7 | Self::Digital8 => 2,
        }
    }
}

impl fmt::Display for TelemetryChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Analog1 => "A1",
            Self::Analog2 => "A2",
            Self::Analog3 => "A3",
            Self::Analog4 => "A4",
            Self::Analog5 => "A5",
            Self::Digital1 => "B1",
            Self::Digital2 => "B2",
            Self::Digital3 => "B3",
            Self::Digital4 => "B4",
            Self::Digital5 => "B5",
            Self::Digital6 => "B6",
            Self::Digital7 => "B7",
            Self::Digital8 => "B8",
        })
    }
}

/// The number of a telemetry report to send, 0 to 999, or `MIC` in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TelemetrySequence(TelemetrySequenceValue);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum TelemetrySequenceValue {
    Number(u16),
    Mic,
}

impl TelemetrySequence {
    /// The smallest number.
    pub const MIN: u16 = 0;
    /// The greatest number.
    pub const MAX: u16 = 999;
    /// The letters `MIC` in the place of a number.
    pub const MIC: Self = Self(TelemetrySequenceValue::Mic);

    /// Make a number.
    ///
    /// # Errors
    ///
    /// Returns [`TelemetryValueError::SequenceOutOfRange`] above 999.
    pub const fn new(value: u16) -> Result<Self, TelemetryValueError> {
        if value > Self::MAX {
            return Err(TelemetryValueError::SequenceOutOfRange { value });
        }
        Ok(Self(TelemetrySequenceValue::Number(value)))
    }

    /// Return the number, or `None` for [`Self::MIC`].
    #[must_use]
    pub const fn as_number(self) -> Option<u16> {
        match self.0 {
            TelemetrySequenceValue::Number(value) => Some(value),
            TelemetrySequenceValue::Mic => None,
        }
    }

    /// Return whether it is [`Self::MIC`].
    #[must_use]
    pub const fn is_mic(self) -> bool {
        matches!(self.0, TelemetrySequenceValue::Mic)
    }
}

impl fmt::Display for TelemetrySequence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            TelemetrySequenceValue::Number(value) => write!(f, "{value:03}"),
            TelemetrySequenceValue::Mic => f.write_str("MIC"),
        }
    }
}

impl TryFrom<u16> for TelemetrySequence {
    type Error = TelemetryValueError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// The reading of an analog channel in a report to send, 0 to 999.
///
/// APRS 1.0.1 ends at 255. APRS 1.2 uses all three digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TelemetryAnalogValue(u16);

impl TelemetryAnalogValue {
    /// The smallest reading.
    pub const MIN: u16 = 0;
    /// The greatest reading.
    pub const MAX: u16 = 999;

    /// Make a reading.
    ///
    /// # Errors
    ///
    /// Returns [`TelemetryValueError::AnalogValueOutOfRange`] above 999.
    pub const fn new(value: u16) -> Result<Self, TelemetryValueError> {
        if value > Self::MAX {
            return Err(TelemetryValueError::AnalogValueOutOfRange { value });
        }
        Ok(Self(value))
    }

    /// Return the reading.
    #[must_use]
    pub const fn value(self) -> u16 {
        self.0
    }
}

impl fmt::Display for TelemetryAnalogValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:03}", self.0)
    }
}

checked_integer_traits!(TelemetryAnalogValue, u16, value, TelemetryValueError);

forward_formats!(TelemetryAnalogValue, value: LowerExp, UpperExp);

/// The text at the end of a telemetry report to send: printable ASCII of any
/// length.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TelemetryComment(String);

impl TelemetryComment {
    /// Make a comment.
    ///
    /// # Errors
    ///
    /// Returns [`TelemetryValueError::Text`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, TelemetryValueError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), TelemetryValueError> {
        validate_printable_ascii(value, AprsTextField::TelemetryComment, usize::MAX, true)?;
        Ok(())
    }

    /// Return the text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_string_traits!(TelemetryComment, TelemetryValueError);

/// The names or the units of the channels to send, in the order of
/// [`TelemetryChannel::ALL`]. The list can stop after any channel, and all but
/// the first can be empty.
///
/// ```
/// use aprs::TelemetryLabels;
///
/// let names = TelemetryLabels::new(&["Battery", "Temp"])?;
/// assert_eq!(names.to_string(), "Battery,Temp");
/// # Ok::<(), aprs::TelemetryValueError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TelemetryLabels(Vec<String>);

impl TelemetryLabels {
    /// The number of channels.
    pub const MAX_FIELDS: usize = TelemetryChannel::ALL.len();
    /// The bytes of the message with the longest names, one more than
    /// [`MessageText::MAX_LEN`].
    pub const MAX_BODY_LEN: usize = 68;

    /// Make a list.
    ///
    /// A name or unit is printable ASCII without `,`, `|`, `~` and `{`, and has
    /// at most [`TelemetryChannel::definition_field_max_len`] characters.
    ///
    /// # Errors
    ///
    /// Returns [`TelemetryValueError`] for no names or units, for more than
    /// there are channels, and for a text that is not allowed.
    pub fn new(fields: &[&str]) -> Result<Self, TelemetryValueError> {
        validate_definition_fields(fields)?;
        let owned = fields.iter().map(|field| (*field).to_owned()).collect();
        Ok(Self(owned))
    }

    /// Return the names or units.
    #[must_use]
    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    /// Go through the names or units.
    pub fn iter(&self) -> std::slice::Iter<'_, String> {
        self.0.iter()
    }
}

impl AsRef<[String]> for TelemetryLabels {
    fn as_ref(&self) -> &[String] {
        self.as_slice()
    }
}

impl IntoIterator for TelemetryLabels {
    type Item = String;
    type IntoIter = std::vec::IntoIter<String>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'labels> IntoIterator for &'labels TelemetryLabels {
    type Item = &'labels String;
    type IntoIter = std::slice::Iter<'labels, String>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl fmt::Display for TelemetryLabels {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, field) in self.0.iter().enumerate() {
            if index != 0 {
                formatter.write_str(",")?;
            }
            formatter.write_str(field)?;
        }
        Ok(())
    }
}

/// Makes a list of strings without copying them.
///
/// # Errors
///
/// As [`TelemetryLabels::new`].
impl TryFrom<Vec<String>> for TelemetryLabels {
    type Error = TelemetryValueError;

    fn try_from(fields: Vec<String>) -> Result<Self, Self::Error> {
        validate_definition_fields(&fields)?;
        Ok(Self(fields))
    }
}

impl From<TelemetryLabels> for Vec<String> {
    fn from(labels: TelemetryLabels) -> Self {
        labels.0
    }
}

/// The coefficients of the [equations](TelemetryEquation) of the analog
/// channels to send: `a`, `b` and `c` of the first channel, then those of the
/// second. The list can stop after any coefficient.
#[derive(Debug, Clone, PartialEq)]
pub struct TelemetryEquationCoefficients(Vec<f64>);

impl TelemetryEquationCoefficients {
    /// Three coefficients for each of five channels.
    pub const MAX_COUNT: usize = 15;
    /// The bytes that the message with the coefficients can have.
    pub const MAX_BODY_LEN: usize = MessageText::MAX_LEN;

    /// Make a list.
    ///
    /// # Errors
    ///
    /// Returns [`TelemetryValueError`] for no coefficients or more than 15, for
    /// one that is infinite or no number, and if their digits do not fit in a
    /// message.
    pub fn new(values: &[f64]) -> Result<Self, TelemetryValueError> {
        validate_equation_coefficients(values)?;
        Ok(Self(values.to_vec()))
    }

    /// Return the coefficients.
    #[must_use]
    pub fn as_slice(&self) -> &[f64] {
        &self.0
    }

    /// Go through the coefficients.
    pub fn iter(&self) -> std::slice::Iter<'_, f64> {
        self.0.iter()
    }
}

impl AsRef<[f64]> for TelemetryEquationCoefficients {
    fn as_ref(&self) -> &[f64] {
        self.as_slice()
    }
}

impl IntoIterator for TelemetryEquationCoefficients {
    type Item = f64;
    type IntoIter = std::vec::IntoIter<f64>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'coefficients> IntoIterator for &'coefficients TelemetryEquationCoefficients {
    type Item = &'coefficients f64;
    type IntoIter = std::slice::Iter<'coefficients, f64>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl fmt::Display for TelemetryEquationCoefficients {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, value) in self.0.iter().copied().enumerate() {
            if index != 0 {
                formatter.write_str(",")?;
            }
            formatter.write_str(&format_telemetry_float(value))?;
        }
        Ok(())
    }
}

/// Makes a list of a vector without copying it.
///
/// # Errors
///
/// As [`TelemetryEquationCoefficients::new`].
impl TryFrom<Vec<f64>> for TelemetryEquationCoefficients {
    type Error = TelemetryValueError;

    fn try_from(values: Vec<f64>) -> Result<Self, Self::Error> {
        validate_equation_coefficients(&values)?;
        Ok(Self(values))
    }
}

impl From<TelemetryEquationCoefficients> for Vec<f64> {
    fn from(coefficients: TelemetryEquationCoefficients) -> Self {
        coefficients.0
    }
}

impl TryFrom<[f64; 3]> for TelemetryEquation {
    type Error = TelemetryValueError;
    fn try_from([a, b, c]: [f64; 3]) -> Result<Self, Self::Error> {
        Self::new(a, b, c)
    }
}

impl From<TelemetryEquation> for [f64; 3] {
    fn from(value: TelemetryEquation) -> Self {
        [value.a(), value.b(), value.c()]
    }
}

/// The name of the project in a message to send: up to 23 printable ASCII
/// characters without `|`, `~` and `{`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TelemetryProjectTitle(String);

impl TelemetryProjectTitle {
    /// The most characters that a title can have.
    pub const MAX_LEN: usize = 23;

    /// Make a title.
    ///
    /// # Errors
    ///
    /// Returns [`TelemetryValueError::Text`] with what is wrong.
    pub fn new(value: &str) -> Result<Self, TelemetryValueError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), TelemetryValueError> {
        validate_text(
            value,
            AprsTextField::TelemetryProjectTitle,
            Self::MAX_LEN,
            b"|~{",
        )?;
        Ok(())
    }

    /// Return the title as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_string_traits!(TelemetryProjectTitle, TelemetryValueError);

/// A received telemetry report: the readings of five analog and eight digital
/// channels. What they mean is in the messages of a [`TelemetryDefinition`].
///
/// To send one, use a [`TelemetryReport`](crate::TelemetryReport).
///
/// ```
/// use aprs::AprsTelemetry;
///
/// let report = AprsTelemetry::from_bytes(b"T#005,199,-7.3,,91,0,1010Garden")?;
/// assert_eq!(report.sequence(), Some(5));
/// assert_eq!(report.analog(), [Some(199.0), Some(-7.3), None, Some(91.0), Some(0.0)]);
/// let [first, second, .., last] = report.digital();
/// assert_eq!([first, second, last], [Some(true), Some(false), None]);
/// assert_eq!(report.comment(), "Garden");
/// # Ok::<(), aprs::AprsError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct AprsTelemetry {
    sequence: Option<u32>,
    analog: [Option<f64>; 5],
    digital: [Option<bool>; 8],
    comment: String,
}

// A reading is never NaN.
impl Eq for AprsTelemetry {}

impl AprsTelemetry {
    /// Read the information of a telemetry report:
    /// `T#005,199,000,255,073,123,01101001` and a comment.
    ///
    /// The analog readings can have any number of digits, a point and a minus.
    /// One of them can be empty, and there can be fewer than eight digital
    /// channels. A text that is no reading begins the comment.
    ///
    /// `MIC` can stand in the place of the number of the report, with or without
    /// the comma behind it.
    ///
    /// # Errors
    ///
    /// Returns [`AprsError::InvalidFormat`] if the information does not begin
    /// with `T#`, a number up to [`u32::MAX`] and a comma, or with `T#MIC`.
    pub fn from_bytes(info: &[u8]) -> Result<Self, AprsError> {
        let (sequence, mut text) = without_line_end(info)
            .strip_prefix(b"T#")
            .and_then(read_sequence)
            .ok_or(AprsError::InvalidFormat)?;
        let mut report = Self {
            sequence,
            analog: [None; 5],
            digital: [None; 8],
            comment: String::new(),
        };
        for channel in &mut report.analog {
            let Some((reading, rest)) = read_analog_channel(text) else {
                report.comment = free_text(text);
                return Ok(report);
            };
            *channel = reading;
            text = rest;
        }
        (report.digital, text) = read_digital_channels(text);
        report.comment = free_text(text);
        Ok(report)
    }

    /// Return the number of the report, or `None` for `MIC`.
    #[must_use]
    pub const fn sequence(&self) -> Option<u32> {
        self.sequence
    }
    /// Return the readings of the analog channels A1 to A5, `None` for a channel
    /// that the report leaves out.
    #[must_use]
    pub const fn analog(&self) -> [Option<f64>; 5] {
        self.analog
    }
    /// Return the digital channels B1 to B8, `None` for a channel that the
    /// report leaves out.
    #[must_use]
    pub const fn digital(&self) -> [Option<bool>; 8] {
        self.digital
    }
    /// Return the comment, empty if there is none.
    #[must_use]
    pub fn comment(&self) -> &str {
        &self.comment
    }
}

/// Read the number of a report and the comma behind it, or `MIC` with or
/// without one. Returns the text behind them.
fn read_sequence(text: &[u8]) -> Option<(Option<u32>, &[u8])> {
    if let Some(rest) = text.strip_prefix(b"MIC") {
        return Some((None, rest.strip_prefix(b",").unwrap_or(rest)));
    }
    let mut parts = text.splitn(2, |byte| *byte == b',');
    let (number, rest) = (parts.next()?, parts.next()?);
    if !number.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let number = str::from_utf8(number).ok()?.parse().ok()?;
    Some((Some(number), rest))
}

/// Read what stands in front of the next comma, or of the end: a reading, or
/// nothing for a channel that is left out. Returns the text behind the comma,
/// or `None` if something else stands there.
fn read_analog_channel(text: &[u8]) -> Option<(Option<f64>, &[u8])> {
    let mut parts = text.splitn(2, |byte| *byte == b',');
    let (reading, rest) = (parts.next()?, parts.next().unwrap_or_default());
    let reading = str::from_utf8(reading).ok()?.trim();
    if reading.is_empty() {
        return Some((None, rest));
    }
    Some((Some(decimal(reading)?), rest))
}

/// Read the digital channels at the start of `text`: up to eight digits `0` or
/// `1`. Returns the text behind them.
fn read_digital_channels(mut text: &[u8]) -> ([Option<bool>; 8], &[u8]) {
    let mut channels = [None; 8];
    for channel in &mut channels {
        let (is_set, rest) = match text {
            [b'0', rest @ ..] => (false, rest),
            [b'1', rest @ ..] => (true, rest),
            _ => break,
        };
        *channel = Some(is_set);
        text = rest;
    }
    (channels, text)
}

/// Read a finite number, which can have a sign, a point and an exponent.
fn decimal(text: &str) -> Option<f64> {
    text.parse().ok().filter(|number: &f64| number.is_finite())
}

/// What a station tells about the channels of its [telemetry](AprsTelemetry),
/// in a message whose text begins with a keyword.
///
/// ```
/// use aprs::{AprsMessage, AprsTelemetry, TelemetryDefinition};
///
/// let report = AprsTelemetry::from_bytes(b"T#005,199,000,255,073,123,01101001")?;
/// let [Some(reading), ..] = report.analog() else {
///     return Err("no reading".into());
/// };
///
/// let message = AprsMessage::from_bytes(b":N0CALL   :EQNS.0,0.5,-20,0,1,0")?;
/// let Some(TelemetryDefinition::Equations([Some(equation), ..])) =
///     TelemetryDefinition::from_text(message.text())
/// else {
///     return Err("no equation".into());
/// };
/// assert_eq!(equation.value(reading), 79.5);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub enum TelemetryDefinition {
    /// `PARM.`: the names of the channels in the order of
    /// [`TelemetryChannel::ALL`]. The list can stop before the last channel, and
    /// a name can be empty.
    Parameters(Vec<String>),
    /// `UNIT.`: the units of the channels, in a list like that of the names.
    Units(Vec<String>),
    /// `EQNS.`: the equations of the analog channels A1 to A5. It is `None` for
    /// a channel whose coefficients are left out or are no numbers. If the list
    /// stops within an equation, the rest of its coefficients are 0.
    Equations([Option<TelemetryEquation>; 5]),
    /// `BITS.`: when a digital channel is active, and the name of the project.
    Bits {
        /// For each digital channel B1 to B8, the value that means active, or
        /// `None` if the message leaves it out.
        bits: [Option<bool>; 8],
        /// The name of the project, empty if there is none.
        title: String,
    },
}

impl TelemetryDefinition {
    /// Read a definition from the [text](crate::AprsMessage::text) of a message.
    /// What a list has behind its last channel is left out.
    ///
    /// Returns `None` when the text does not begin with one of the four
    /// keywords.
    #[must_use]
    pub fn from_text(text: &str) -> Option<Self> {
        let (keyword, body) = text.split_once('.')?;
        let names = || {
            body.split(',')
                .take(TelemetryChannel::ALL.len())
                .map(str::to_owned)
                .collect()
        };
        match keyword {
            "PARM" => Some(Self::Parameters(names())),
            "UNIT" => Some(Self::Units(names())),
            "EQNS" => {
                let coefficients: Vec<_> = body.split(',').collect();
                let mut equations = coefficients.chunks(3).map(read_equation);
                Some(Self::Equations(std::array::from_fn(|_| {
                    equations.next().flatten()
                })))
            }
            "BITS" => {
                let (bits, rest) = read_digital_channels(body.as_bytes());
                let title = body.get(body.len() - rest.len()..)?;
                Some(Self::Bits {
                    bits,
                    title: title.strip_prefix(',').unwrap_or(title).to_owned(),
                })
            }
            _ => None,
        }
    }
}

/// Read the one to three coefficients of a channel.
fn read_equation(coefficients: &[&str]) -> Option<TelemetryEquation> {
    let mut values = [0.0; 3];
    for (value, text) in values.iter_mut().zip(coefficients) {
        *value = decimal(text.trim())?;
    }
    TelemetryEquation::try_from(values).ok()
}

fn validate_definition_fields<S: AsRef<str>>(fields: &[S]) -> Result<(), TelemetryValueError> {
    if fields.is_empty() {
        return Err(TelemetryValueError::EmptyDefinitionFields);
    }
    if fields.len() > TelemetryLabels::MAX_FIELDS {
        return Err(TelemetryValueError::TooManyDefinitionFields {
            maximum: TelemetryLabels::MAX_FIELDS,
            actual: fields.len(),
        });
    }

    for (field, channel) in fields.iter().zip(TelemetryChannel::ALL) {
        validate_definition_field(field.as_ref(), channel)?;
    }
    Ok(())
}

fn validate_definition_field(
    value: &str,
    channel: TelemetryChannel,
) -> Result<(), TelemetryValueError> {
    let field = AprsTextField::TelemetryDefinition(channel);
    if channel == TelemetryChannel::Analog1 && value.is_empty() {
        return Err(AprsTextError::Empty { field }.into());
    }
    validate_text(value, field, channel.definition_field_max_len(), b",|~{")?;
    Ok(())
}

fn validate_equation_coefficients(values: &[f64]) -> Result<(), TelemetryValueError> {
    if values.is_empty() {
        return Err(TelemetryValueError::EmptyEquationCoefficients);
    }
    if values.len() > TelemetryEquationCoefficients::MAX_COUNT {
        return Err(TelemetryValueError::TooManyEquationCoefficients {
            maximum: TelemetryEquationCoefficients::MAX_COUNT,
            actual: values.len(),
        });
    }
    if let Some(index) = values.iter().position(|value| !value.is_finite()) {
        return Err(TelemetryValueError::NonFiniteEquationCoefficient { index });
    }

    let coefficients_len = values
        .iter()
        .copied()
        .map(format_telemetry_float)
        .map(|value| value.len())
        .sum::<usize>();
    let separators = values.len().saturating_sub(1);
    let actual = "EQNS."
        .len()
        .saturating_add(coefficients_len)
        .saturating_add(separators);
    if actual > TelemetryEquationCoefficients::MAX_BODY_LEN {
        return Err(TelemetryValueError::EquationDefinitionTooLong {
            maximum: TelemetryEquationCoefficients::MAX_BODY_LEN,
            actual,
        });
    }
    Ok(())
}

/// The text of a coefficient, without `.0` at the end of a whole number.
fn format_telemetry_float(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a finite integral f64 with abs < 1e15 fits in i64 exactly"
        )]
        let integer = value as i64;
        return integer.to_string();
    }
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_sequence_and_a_reading_have_a_range_and_three_digits() -> TestResult {
        let zero = TelemetrySequence::new(0)?;
        let maximum = TelemetrySequence::new(999)?;
        assert_eq!(zero.to_string(), "000");
        assert_eq!(maximum.to_string(), "999");
        assert_eq!(maximum.as_number(), Some(999));
        assert_eq!(TelemetrySequence::MIC.to_string(), "MIC");
        assert!(TelemetrySequence::MIC.is_mic(), "MIC must identify itself");
        assert_eq!(
            TelemetrySequence::new(1000),
            Err(TelemetryValueError::SequenceOutOfRange { value: 1000 })
        );

        let reading = TelemetryAnalogValue::new(7)?;
        assert_eq!(reading.value(), 7);
        assert_eq!(reading.to_string(), "007");
        assert_eq!(
            TelemetryAnalogValue::new(1000),
            Err(TelemetryValueError::AnalogValueOutOfRange { value: 1000 })
        );
        Ok(())
    }

    #[test]
    fn the_first_digital_channel_is_the_highest_bit() -> TestResult {
        let first = TelemetryBits::new(0x80);
        assert_eq!(first.channel(TelemetryChannel::Digital1), Some(true));
        assert_eq!(first.channel(TelemetryChannel::Digital8), Some(false));
        let last = TelemetryBits::new(1);
        assert_eq!(last.channel(TelemetryChannel::Digital1), Some(false));
        assert_eq!(last.channel(TelemetryChannel::Digital8), Some(true));
        assert_eq!(first.channel(TelemetryChannel::Analog1), None);
        assert_eq!(first.to_string(), "10000000");
        assert_eq!(format!("{first:#04X}"), "0x80");
        assert_eq!(
            format!("{:#06x}", TelemetryAnalogValue::new(255)?),
            "0x00ff"
        );
        let equation = TelemetryEquation::new(1.0, 2.0, 3.0)?;
        assert_eq!(
            <[f64; 3]>::from(equation).map(f64::to_bits),
            [1.0_f64, 2.0, 3.0].map(f64::to_bits)
        );
        assert!(matches!(
            TelemetryEquation::new(1.0, f64::NAN, 3.0),
            Err(TelemetryValueError::NonFiniteEquationCoefficient { index: 1 })
        ));
        assert!(matches!(
            TelemetryEquation::new(1.0, 2.0, f64::INFINITY),
            Err(TelemetryValueError::NonFiniteEquationCoefficient { index: 2 })
        ));
        Ok(())
    }

    #[test]
    fn a_comment_to_send_is_printable_ascii() -> TestResult {
        let comment = TelemetryComment::new(" pump 1,OK")?;
        assert_eq!(comment.as_str(), " pump 1,OK", "text of the comment");
        assert_eq!(comment.to_string(), " pump 1,OK", "display of the comment");
        assert_eq!(
            TelemetryComment::new("")?,
            TelemetryComment::default(),
            "a report needs no comment"
        );
        let field = AprsTextField::TelemetryComment;
        for (text, error) in [
            (
                "A\n",
                AprsTextError::NonPrintableAscii {
                    field,
                    index: 1,
                    byte: b'\n',
                },
            ),
            (
                "Aé",
                AprsTextError::NonAscii {
                    field,
                    index: 1,
                    character: 'é',
                },
            ),
        ] {
            assert_eq!(TelemetryComment::new(text), Err(error.into()), "{text:?}");
        }
        Ok(())
    }

    #[test]
    fn telemetry_channels_expose_spec_field_widths() {
        let expected = [
            (TelemetryChannel::Analog1, "A1", 7),
            (TelemetryChannel::Analog2, "A2", 6),
            (TelemetryChannel::Analog3, "A3", 5),
            (TelemetryChannel::Analog4, "A4", 5),
            (TelemetryChannel::Analog5, "A5", 4),
            (TelemetryChannel::Digital1, "B1", 5),
            (TelemetryChannel::Digital2, "B2", 4),
            (TelemetryChannel::Digital3, "B3", 3),
            (TelemetryChannel::Digital4, "B4", 3),
            (TelemetryChannel::Digital5, "B5", 3),
            (TelemetryChannel::Digital6, "B6", 2),
            (TelemetryChannel::Digital7, "B7", 2),
            (TelemetryChannel::Digital8, "B8", 2),
        ];
        for (channel, wire_name, maximum) in expected {
            assert_eq!(channel.to_string(), wire_name);
            assert_eq!(channel.definition_field_max_len(), maximum);
        }
    }

    #[test]
    fn labels_have_a_greatest_length_for_each_channel() -> TestResult {
        let labels = TelemetryLabels::new(&[
            "AAAAAAA", "BBBBBB", "CCCCC", "DDDDD", "EEEE", "FFFFF", "GGGG", "HHH", "III", "JJJ",
            "KK", "LL", "MM",
        ])?;
        assert_eq!(
            labels.to_string(),
            "AAAAAAA,BBBBBB,CCCCC,DDDDD,EEEE,FFFFF,GGGG,HHH,III,JJJ,KK,LL,MM"
        );
        assert_eq!(
            format!("PARM.{labels}").len(),
            TelemetryLabels::MAX_BODY_LEN,
            "every field has its longest text"
        );

        let skipped = TelemetryLabels::new(&["A", "", "B", ""])?;
        assert_eq!(skipped.to_string(), "A,,B,");
        assert_eq!(skipped.as_slice().len(), 4);

        for (index, channel) in TelemetryChannel::ALL.iter().copied().enumerate() {
            let maximum = channel.definition_field_max_len();
            let mut fields = vec![String::from("A"); index + 1];
            if let Some(field) = fields.get_mut(index) {
                *field = "X".repeat(maximum + 1);
            }
            assert_eq!(
                TelemetryLabels::try_from(fields),
                Err(AprsTextError::TooLong {
                    field: AprsTextField::TelemetryDefinition(channel),
                    maximum,
                    actual: maximum + 1,
                }
                .into())
            );
        }
        Ok(())
    }

    #[test]
    fn telemetry_labels_reject_missing_extra_or_malformed_fields() {
        assert_eq!(
            TelemetryLabels::new(&[]),
            Err(TelemetryValueError::EmptyDefinitionFields)
        );
        assert_eq!(
            TelemetryLabels::new(&["", "A2"]),
            Err(AprsTextError::Empty {
                field: AprsTextField::TelemetryDefinition(TelemetryChannel::Analog1),
            }
            .into())
        );

        let too_many = vec![String::from("A"); TelemetryLabels::MAX_FIELDS + 1];
        assert_eq!(
            TelemetryLabels::try_from(too_many),
            Err(TelemetryValueError::TooManyDefinitionFields {
                maximum: 13,
                actual: 14,
            })
        );
        let field = AprsTextField::TelemetryDefinition(TelemetryChannel::Analog2);
        let refused = TelemetryLabels::new(&["A", "é"]);
        assert_eq!(
            refused,
            Err(AprsTextError::NonAscii {
                field,
                index: 0,
                character: 'é',
            }
            .into())
        );
        assert_eq!(
            refused.map_err(|error| error.to_string()),
            Err(
                "APRS telemetry definition field A2 contains non-ASCII character 'é' \
                 at byte index 0"
                    .to_owned()
            ),
            "the text of the error names the channel"
        );
        assert_eq!(
            TelemetryLabels::new(&["A", "B\n"]),
            Err(AprsTextError::NonPrintableAscii {
                field,
                index: 1,
                byte: b'\n',
            }
            .into())
        );
        for character in [',', '|', '~', '{'] {
            let value = format!("B{character}C");
            assert_eq!(
                TelemetryLabels::new(&["A", &value]),
                Err(AprsTextError::ReservedCharacter {
                    field,
                    index: 1,
                    character,
                }
                .into())
            );
        }
    }

    #[test]
    fn there_are_one_to_fifteen_finite_coefficients() -> TestResult {
        let coefficients = TelemetryEquationCoefficients::new(&[0.0, 5.2, -32.0])?;
        assert_eq!(coefficients.to_string(), "0,5.2,-32");
        assert_eq!(coefficients.as_slice(), &[0.0, 5.2, -32.0]);
        assert_eq!(
            TelemetryEquationCoefficients::new(&[]),
            Err(TelemetryValueError::EmptyEquationCoefficients)
        );
        assert_eq!(
            TelemetryEquationCoefficients::new(&[0.0; 16]),
            Err(TelemetryValueError::TooManyEquationCoefficients {
                maximum: 15,
                actual: 16,
            })
        );
        assert_eq!(
            TelemetryEquationCoefficients::new(&[0.0, f64::NAN]),
            Err(TelemetryValueError::NonFiniteEquationCoefficient { index: 1 })
        );
        assert!(
            matches!(
                TelemetryEquationCoefficients::new(&[f64::MAX]),
                Err(TelemetryValueError::EquationDefinitionTooLong {
                    maximum: 67,
                    actual,
                }) if actual > 67
            ),
            "one number is longer than a message",
        );
        Ok(())
    }

    #[test]
    fn telemetry_project_title_enforces_bits_field_contract() -> TestResult {
        assert_eq!(TelemetryProjectTitle::new("")?.as_str(), "");
        assert_eq!(
            TelemetryProjectTitle::new("Weather, north")?.as_str(),
            "Weather, north"
        );
        let maximum = "P".repeat(TelemetryProjectTitle::MAX_LEN);
        assert_eq!(TelemetryProjectTitle::new(&maximum)?.as_str(), maximum);
        let field = AprsTextField::TelemetryProjectTitle;
        assert_eq!(
            TelemetryProjectTitle::new(&"P".repeat(TelemetryProjectTitle::MAX_LEN + 1)),
            Err(AprsTextError::TooLong {
                field,
                maximum: 23,
                actual: 24,
            }
            .into())
        );
        assert_eq!(
            TelemetryProjectTitle::new("Aé"),
            Err(AprsTextError::NonAscii {
                field,
                index: 1,
                character: 'é',
            }
            .into())
        );
        assert_eq!(
            TelemetryProjectTitle::new("A\r"),
            Err(AprsTextError::NonPrintableAscii {
                field,
                index: 1,
                byte: b'\r',
            }
            .into())
        );
        for character in ['|', '~', '{'] {
            let value = format!("A{character}");
            assert_eq!(
                TelemetryProjectTitle::new(&value),
                Err(AprsTextError::ReservedCharacter {
                    field,
                    index: 1,
                    character,
                }
                .into())
            );
        }
        Ok(())
    }

    /// The digital channels of digits such as `101`. The others are left out.
    fn digital(digits: &str) -> [Option<bool>; 8] {
        let mut channels = digits.chars().map(|digit| digit == '1');
        std::array::from_fn(|_| channels.next())
    }

    #[test]
    fn a_report_has_a_number_readings_and_a_comment() -> TestResult {
        let five = [199.0, 0.0, 255.0, 73.0, 123.0].map(Some);
        for (text, sequence, analog, bits, comment) in [
            (
                "005,199,000,255,073,123,01101001",
                Some(5),
                five,
                "01101001",
                "",
            ),
            (
                "MIC199,000,255,073,123,01101001",
                None,
                five,
                "01101001",
                "",
            ),
            (
                "MIC,199,000,255,073,123,01101001",
                None,
                five,
                "01101001",
                "",
            ),
            (
                "151,45.7,2.3,190.0,91.0,-7.3,00001100",
                Some(151),
                [45.7, 2.3, 190.0, 91.0, -7.3].map(Some),
                "00001100",
                "",
            ),
            (
                "4294967295,1000,.5,5.,-0.25,1e3,11111111 pump,OK",
                Some(u32::MAX),
                [1000.0, 0.5, 5.0, -0.25, 1000.0].map(Some),
                "11111111",
                " pump,OK",
            ),
            (
                "1, 10, 20, 30, 40, 50,101010101",
                Some(1),
                [10.0, 20.0, 30.0, 40.0, 50.0].map(Some),
                "10101010",
                "1",
            ),
        ] {
            let report = AprsTelemetry::from_bytes(format!("T#{text}").as_bytes())?;
            assert_eq!(report.sequence(), sequence, "{text}");
            assert_eq!(report.analog(), analog, "{text}");
            assert_eq!(report.digital(), digital(bits), "{text}");
            assert_eq!(report.comment(), comment, "{text}");
        }
        Ok(())
    }

    #[test]
    fn a_report_can_leave_out_channels() -> TestResult {
        for (text, analog, bits) in [
            (
                "042,10,,30, ,50,1010",
                [Some(10.0), None, Some(30.0), None, Some(50.0)],
                "1010",
            ),
            ("042,,,,,,1", [None; 5], "1"),
            ("042,", [None; 5], ""),
            ("042,10,20", [Some(10.0), Some(20.0), None, None, None], ""),
            ("042,1,2,3,4,5", [1.0, 2.0, 3.0, 4.0, 5.0].map(Some), ""),
        ] {
            let report = AprsTelemetry::from_bytes(format!("T#{text}").as_bytes())?;
            assert_eq!(report.sequence(), Some(42), "{text}");
            assert_eq!(report.analog(), analog, "{text}");
            assert_eq!(report.digital(), digital(bits), "{text}");
            assert_eq!(report.comment(), "", "{text}");
        }
        Ok(())
    }

    #[test]
    fn a_text_in_the_place_of_a_reading_begins_the_comment() -> TestResult {
        for (readings, comment) in [
            ("", "Pump on"),
            ("10,", "20 C,30,1010"),
            ("10,", "1-1"),
            ("10,20,", "inf,1"),
            ("10,20,30,", "NaN"),
            ("10,20,30,40,", "\u{FFFD}"),
            ("10,20,30,40,50,", "Pump on"),
            ("10,20,30,40,50,1010", "2"),
        ] {
            let mut info = format!("T#042,{readings}{comment}").into_bytes();
            if comment == "\u{FFFD}" {
                info.truncate(info.len() - comment.len());
                info.push(0xFF);
            }
            let report = AprsTelemetry::from_bytes(&info)?;
            assert_eq!(report.comment(), comment, "{}", info.escape_ascii());
            let mut expected = readings.split_terminator(',').map(str::parse);
            for reading in report.analog() {
                assert_eq!(
                    reading,
                    expected.next().transpose()?,
                    "{}",
                    info.escape_ascii()
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_report_begins_with_its_number() {
        for info in [
            "T001,001,002,003,004,005,00000000",
            "T#",
            "T#001",
            "T#,001,002,003,004,005,00000000",
            "T#ABC,001,002,003,004,005,00000000",
            "T#mic,001,002,003,004,005,00000000",
            "T#+01,001,002,003,004,005,00000000",
            "T#-01,001,002,003,004,005,00000000",
            "T#1.0,001,002,003,004,005,00000000",
            "T#4294967296,001,002,003,004,005,00000000",
        ] {
            assert_eq!(
                AprsTelemetry::from_bytes(info.as_bytes()),
                Err(AprsError::InvalidFormat),
                "{info}"
            );
        }
    }

    #[test]
    fn a_definition_has_names_and_units_of_any_length() {
        for (text, expected) in [
            (
                "Battery,Btemp,ATemp,Pres,Alt,Camra,Chut,Sun,10m,ATV",
                vec![
                    "Battery", "Btemp", "ATemp", "Pres", "Alt", "Camra", "Chut", "Sun", "10m",
                    "ATV",
                ],
            ),
            (
                "Battery voltage,Außentemperatur",
                vec!["Battery voltage", "Außentemperatur"],
            ),
            ("°C,%", vec!["°C", "%"]),
            (",B,", vec!["", "B", ""]),
            ("", vec![""]),
            (
                "a,b,c,d,e,f,g,h,i,j,k,l,m,n",
                vec![
                    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m",
                ],
            ),
        ] {
            let expected: Vec<String> = expected.into_iter().map(str::to_owned).collect();
            assert_eq!(
                TelemetryDefinition::from_text(&format!("PARM.{text}")),
                Some(TelemetryDefinition::Parameters(expected.clone())),
                "{text}"
            );
            assert_eq!(
                TelemetryDefinition::from_text(&format!("UNIT.{text}")),
                Some(TelemetryDefinition::Units(expected)),
                "{text}"
            );
        }
    }

    #[test]
    fn a_definition_has_an_equation_for_each_analog_channel() -> TestResult {
        let equation = |a, b, c| TelemetryEquation::new(a, b, c).map(Some);
        let one = equation(0.0, 1.0, 0.0)?;
        for (text, expected) in [
            (
                "0,5.2,0,0,.53,-32,3,4.39,49,-32,3,18,1,2,3",
                [
                    equation(0.0, 5.2, 0.0)?,
                    equation(0.0, 0.53, -32.0)?,
                    equation(3.0, 4.39, 49.0)?,
                    equation(-32.0, 3.0, 18.0)?,
                    equation(1.0, 2.0, 3.0)?,
                ],
            ),
            (
                "0, 0.10, 0,1e-3,-2",
                [
                    equation(0.0, 0.1, 0.0)?,
                    equation(0.001, -2.0, 0.0)?,
                    None,
                    None,
                    None,
                ],
            ),
            ("0,1,0,,,,0,1,0", [one, None, one, None, None]),
            ("0,1,0,0,hello,0,0,1,0", [one, None, one, None, None]),
            ("NaN,1,0,inf,1,0,0,1", [None, None, one, None, None]),
            ("", [None; 5]),
            // One more than there are.
            ("0,1,0,0,1,0,0,1,0,0,1,0,0,1,0,7", [one; 5]),
        ] {
            assert_eq!(
                TelemetryDefinition::from_text(&format!("EQNS.{text}")),
                Some(TelemetryDefinition::Equations(expected)),
                "{text}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_definition_has_the_active_values_and_the_project() {
        for (text, bits, title) in [
            (
                "10110000,WX station, north",
                "10110000",
                "WX station, north",
            ),
            (
                "10110000,A project with a longer name",
                "10110000",
                "A project with a longer name",
            ),
            ("10110000Großer Ballon", "10110000", "Großer Ballon"),
            ("11111111", "11111111", ""),
            ("101,Balloon", "101", "Balloon"),
            (",Balloon", "", "Balloon"),
            ("", "", ""),
        ] {
            assert_eq!(
                TelemetryDefinition::from_text(&format!("BITS.{text}")),
                Some(TelemetryDefinition::Bits {
                    bits: digital(bits),
                    title: title.to_owned(),
                }),
                "{text}"
            );
        }
    }

    #[test]
    fn a_text_without_a_keyword_is_no_definition() {
        for text in [
            "",
            "hello world",
            "PARM",
            "parm.A",
            "PARMS.A",
            "Meet at 8. Bring food",
        ] {
            assert_eq!(TelemetryDefinition::from_text(text), None, "{text}");
        }
    }

    #[test]
    fn an_equation_makes_a_value_of_a_reading() -> TestResult {
        let equation = TelemetryEquation::new(2.0, -3.0, 0.5)?;
        for (reading, value) in [(0.0, 0.5), (1.0, -0.5), (-2.0, 14.5), (10.0, 170.5)] {
            assert!(
                (equation.value(reading) - value).abs() < 1e-9,
                "{reading}: {}",
                equation.value(reading)
            );
        }
        Ok(())
    }
}
