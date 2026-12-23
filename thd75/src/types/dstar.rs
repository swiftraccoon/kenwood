//! D-STAR: callsigns, messages, digital squelch and GPS data.
//!
//! | Menu | Setting | Type |
//! |------|---------|------|
//! | 610 | up to six own callsigns, each with a memo | [`DstarCallsignEntry`] |
//! | 611 | five messages, or off | [`DstarMessage`] |
//! | 615 | volume of emergency calls | [`EmrVolume`] |
//! | 620, 621 | digital squelch | [`DigitalSquelch`] |
//! | 630-632 | GPS data in a transmission | [`DstarGpsDataTxSettings`] |
//! | 650 | Reflector Terminal Mode | [`DvGatewayMode`](crate::types::DvGatewayMode) |
//!
//! Before you use D-STAR:
//!
//! - Enter your callsign in Menu 610, or store it with
//!   [`Radio::set_dstar_callsign`](crate::Radio::set_dstar_callsign). Without
//!   it, the radio does not transmit in DV and DR.
//! - To use gateways and reflectors, register the callsign at
//!   <https://regist.dstargateway.org>.
//!
//! In DV mode, the user enters the callsigns of the repeaters and of the
//! destination. In DR mode, the user chooses a repeater from the list (up to
//! 1500 repeaters and 30 hotspots) and a destination: a repeater, a callsign or
//! a reflector, from a list, from the calls before or with the keys. The radio
//! then fills in RPT1, RPT2 and UR. Both bands can receive D-STAR at the same
//! time.
//!
//! In Reflector Terminal Mode, the radio reaches a reflector without a hotspot,
//! through a program such as `BlueDV` (Windows, over USB or Bluetooth) or
//! `BlueDV` Connect (Android, over Bluetooth).

use checked_newtype::checked_integer_traits;
use dstar_gateway_core::{Callsign, SlowDataTextMessage, Suffix, TextFieldError};

use crate::error::ValidationError;

/// A callsign of D-STAR: up to 8 printable ASCII characters without a comma. An
/// empty one is allowed.
///
/// A module letter stands at the eighth place: `W1AW   B`.
///
/// ```
/// use kenwood_thd75::types::DstarCallsign;
///
/// let callsign = DstarCallsign::new("W1AW")?;
/// assert_eq!(callsign.as_str(), "W1AW");
/// assert_eq!(callsign.to_wire_bytes(), *b"W1AW    ");
/// # Ok::<(), kenwood_thd75::error::ValidationError>(())
/// ```
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct DstarCallsign(Callsign);

impl DstarCallsign {
    /// Most characters of a callsign.
    pub const MAX_LEN: usize = 8;

    /// Characters of a callsign in a command, a D-STAR header and the memory.
    pub const WIRE_LEN: usize = 8;

    /// Checks a callsign.
    ///
    /// # Errors
    ///
    /// [`ValidationError::CallsignTooLong`] above 8 bytes,
    /// [`ValidationError::InvalidDstarCallsignByte`] for a comma, a control
    /// character or a character outside ASCII.
    pub fn new(callsign: &str) -> Result<Self, ValidationError> {
        validate_dstar_identity(callsign, "callsign", Self::MAX_LEN)?;

        if callsign.bytes().all(|byte| byte == b' ') {
            return Ok(Self(Callsign::from_wire_bytes([b' '; Self::WIRE_LEN])));
        }

        match callsign.parse() {
            Ok(callsign) => Ok(Self(callsign)),
            Err(error) => {
                unreachable!("TH-D75 callsign policy accepted a core-invalid callsign: {error}")
            }
        }
    }

    /// `CQCQCQ`, the destination of a call to everyone.
    #[must_use]
    pub const fn cqcqcq() -> Self {
        Self(Callsign::from_wire_bytes(*b"CQCQCQ  "))
    }

    /// The callsign without the spaces at its end.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self.0.text() {
            Ok(callsign) => callsign,
            Err(error) => {
                unreachable!("validated TH-D75 callsign became invalid: {error}")
            }
        }
    }

    /// The callsign with spaces up to 8 characters, as commands and D-STAR headers
    /// have it.
    #[must_use]
    pub const fn to_wire_bytes(&self) -> [u8; 8] {
        *self.0.as_bytes()
    }

    /// Reads a callsign that spaces fill up to 8 characters.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidDstarCallsignByte`] for a comma, a control
    /// character or a character outside ASCII.
    pub fn try_from_wire_bytes(bytes: [u8; Self::WIRE_LEN]) -> Result<Self, ValidationError> {
        validate_dstar_identity_bytes(&bytes, "callsign")?;
        Ok(Self(Callsign::from_wire_bytes(bytes)))
    }

    /// The callsign with NUL up to 8 characters, as the memory channels have it.
    #[must_use]
    pub fn to_flash_bytes(&self) -> [u8; Self::WIRE_LEN] {
        let mut bytes = [0; Self::WIRE_LEN];
        bytes
            .iter_mut()
            .zip(self.as_str().as_bytes())
            .for_each(|(destination, &source)| *destination = source);
        bytes
    }

    /// Reads a callsign that NUL fills up to 8 characters.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidDstarCallsignByte`] for a comma, a control
    /// character or a character outside ASCII,
    /// [`ValidationError::InvalidDstarCallsignPadding`] for a space at the end and
    /// for anything after the first NUL.
    pub fn try_from_flash_bytes(bytes: [u8; Self::WIRE_LEN]) -> Result<Self, ValidationError> {
        let content_length = bytes
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(bytes.len());

        let padding = bytes
            .get(content_length..)
            .unwrap_or_else(|| unreachable!("terminator index lies within the callsign field"));
        if let Some((relative_offset, &value)) =
            padding.iter().enumerate().find(|(_, byte)| **byte != 0)
        {
            return Err(ValidationError::InvalidDstarCallsignPadding {
                offset: content_length + relative_offset,
                value,
            });
        }

        let content = bytes
            .get(..content_length)
            .unwrap_or_else(|| unreachable!("terminator index lies within the callsign field"));
        let callsign = Self::from_ascii_bytes(content)?;
        if let Some((offset, (&value, _))) = bytes
            .iter()
            .zip(callsign.to_flash_bytes())
            .enumerate()
            .find(|(_, (actual, canonical))| **actual != *canonical)
        {
            return Err(ValidationError::InvalidDstarCallsignPadding { offset, value });
        }
        Ok(callsign)
    }

    fn from_ascii_bytes(bytes: &[u8]) -> Result<Self, ValidationError> {
        validate_dstar_identity_bytes(bytes, "callsign")?;
        let callsign: String = bytes.iter().map(|&byte| char::from(byte)).collect();
        Self::new(&callsign)
    }

    /// Whether this is `CQCQCQ`.
    #[must_use]
    pub fn is_cqcqcq(&self) -> bool {
        self.0.as_bytes() == b"CQCQCQ  "
    }

    /// Whether the callsign is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        let [first, second, third, fourth, fifth, sixth, seventh, eighth] = *self.0.as_bytes();
        first == b' '
            && second == b' '
            && third == b' '
            && fourth == b' '
            && fifth == b' '
            && sixth == b' '
            && seventh == b' '
            && eighth == b' '
    }
}

impl Default for DstarCallsign {
    fn default() -> Self {
        Self(Callsign::from_wire_bytes([b' '; Self::WIRE_LEN]))
    }
}

impl std::fmt::Debug for DstarCallsign {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("DstarCallsign")
            .field(&self.as_str())
            .finish()
    }
}

impl From<DstarCallsign> for Callsign {
    fn from(callsign: DstarCallsign) -> Self {
        callsign.0
    }
}

impl From<&DstarCallsign> for Callsign {
    fn from(callsign: &DstarCallsign) -> Self {
        callsign.0
    }
}

/// Memo of an own callsign, such as `D75A`: up to 4 printable ASCII characters
/// without a comma. An empty one is allowed.
///
/// D-STAR transmits it after the callsign, as [`Suffix`].
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct DstarMemo(Suffix);

impl DstarMemo {
    /// Most characters of a memo.
    pub const MAX_LEN: usize = 4;

    /// Characters of a memo in a command and a D-STAR header.
    pub const WIRE_LEN: usize = 4;

    /// Checks a memo.
    ///
    /// # Errors
    ///
    /// [`ValidationError::CallsignTooLong`] above 4 bytes,
    /// [`ValidationError::InvalidDstarCallsignByte`] for a comma, a control
    /// character or a character outside ASCII.
    pub fn new(memo: &str) -> Result<Self, ValidationError> {
        validate_dstar_identity(memo, "memo", Self::MAX_LEN)?;
        match memo.parse() {
            Ok(memo) => Ok(Self(memo)),
            Err(error) => {
                unreachable!("TH-D75 memo policy accepted a core-invalid suffix: {error}")
            }
        }
    }

    /// The memo without the spaces at its end.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self.0.text() {
            Ok(memo) => memo,
            Err(error) => unreachable!("validated TH-D75 memo became invalid: {error}"),
        }
    }

    /// The memo with spaces up to 4 characters.
    #[must_use]
    pub const fn to_wire_bytes(&self) -> [u8; Self::WIRE_LEN] {
        *self.0.as_bytes()
    }

    /// Reads a memo that spaces fill up to 4 characters.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidDstarCallsignByte`] for a comma, a control
    /// character or a character outside ASCII.
    pub fn try_from_wire_bytes(bytes: [u8; Self::WIRE_LEN]) -> Result<Self, ValidationError> {
        validate_dstar_identity_bytes(&bytes, "memo")?;
        Ok(Self(Suffix::from_wire_bytes(bytes)))
    }
}

impl Default for DstarMemo {
    fn default() -> Self {
        Self(Suffix::EMPTY)
    }
}

impl std::fmt::Debug for DstarMemo {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("DstarMemo")
            .field(&self.as_str())
            .finish()
    }
}

impl From<DstarMemo> for Suffix {
    fn from(memo: DstarMemo) -> Self {
        memo.0
    }
}

impl From<&DstarMemo> for Suffix {
    fn from(memo: &DstarMemo) -> Self {
        memo.0
    }
}

/// One of the six own callsigns with its memo, as the command `DC` reads it.
///
/// It prints as `N0CALL (D75A)`, without a memo as `N0CALL`, and as `unset` if
/// there is no callsign.
///
/// ```
/// use kenwood_thd75::types::{DstarCallsign, DstarCallsignEntry, DstarMemo};
///
/// let entry = DstarCallsignEntry::new(DstarCallsign::new("N0CALL")?, DstarMemo::new("D75A")?);
/// assert_eq!(entry.to_string(), "N0CALL (D75A)");
/// assert_eq!(DstarCallsignEntry::default().to_string(), "unset");
/// # Ok::<(), kenwood_thd75::error::ValidationError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct DstarCallsignEntry {
    /// The callsign, empty if there is none.
    pub callsign: DstarCallsign,
    /// Its memo.
    pub memo: DstarMemo,
}

impl DstarCallsignEntry {
    /// Puts the two parts together.
    #[must_use]
    pub const fn new(callsign: DstarCallsign, memo: DstarMemo) -> Self {
        Self { callsign, memo }
    }
}

impl std::fmt::Display for DstarCallsignEntry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.callsign.is_empty() {
            return formatter.write_str("unset");
        }
        formatter.write_str(self.callsign.as_str())?;
        match self.memo.as_str() {
            "" => Ok(()),
            memo => write!(formatter, " ({memo})"),
        }
    }
}

fn validate_dstar_identity(
    value: &str,
    field: &'static str,
    max: usize,
) -> Result<(), ValidationError> {
    if value.len() > max {
        return Err(ValidationError::CallsignTooLong {
            len: value.len(),
            max,
        });
    }

    validate_dstar_identity_bytes(value.as_bytes(), field)
}

fn validate_dstar_identity_bytes(value: &[u8], field: &'static str) -> Result<(), ValidationError> {
    if let Some((offset, &value)) = value
        .iter()
        .enumerate()
        .find(|(_, value)| !(b' '..=b'~').contains(&**value) || **value == b',')
    {
        return Err(ValidationError::InvalidDstarCallsignByte {
            field,
            offset,
            value,
        });
    }

    Ok(())
}

/// A sentence that the radio can send with a D-STAR transmission (Menu 631).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DstarGpsDataTxSentence {
    /// `$GPGGA`: position, altitude and quality of the fix. Bit 0.
    Gga,
    /// `$GPGLL`: position. Bit 1.
    Gll,
    /// `$GPGSA`: accuracy and the satellites in use. Bit 2.
    Gsa,
    /// `$GPGSV`: satellites in view. Bit 3.
    Gsv,
    /// `$GPRMC`: position, time, speed and direction. Bit 4.
    Rmc,
    /// `$GPVTG`: direction and speed. Bit 5.
    Vtg,
    /// The position in the format of APRS (D-PRS). Bit 6.
    Aprs,
}

impl DstarGpsDataTxSentence {
    const fn bit(self) -> u8 {
        match self {
            Self::Gga => 1 << 0,
            Self::Gll => 1 << 1,
            Self::Gsa => 1 << 2,
            Self::Gsv => 1 << 3,
            Self::Rmc => 1 << 4,
            Self::Vtg => 1 << 5,
            Self::Aprs => 1 << 6,
        }
    }

    /// The name in the menu without `$GP`, such as `GGA`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Gga => "GGA",
            Self::Gll => "GLL",
            Self::Gsa => "GSA",
            Self::Gsv => "GSV",
            Self::Rmc => "RMC",
            Self::Vtg => "VTG",
            Self::Aprs => "APRS",
        }
    }
}

/// The sentences that the radio sends with a D-STAR transmission (Menu 631): up
/// to four NMEA sentences, or the APRS sentence alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DstarGpsDataTxSentences(u8);

impl DstarGpsDataTxSentences {
    const VALID_BITS: u8 = 0x7F;
    const APRS_BIT: u8 = 1 << 6;

    /// The sentences of a new radio: GGA and RMC.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self(DstarGpsDataTxSentence::Gga.bit() | DstarGpsDataTxSentence::Rmc.bit())
    }

    /// The stored number, with one bit for each sentence.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Whether the radio sends `sentence`.
    #[must_use]
    pub const fn contains(self, sentence: DstarGpsDataTxSentence) -> bool {
        self.0 & sentence.bit() != 0
    }

    /// Adds a sentence.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] for a fifth NMEA sentence and for the
    /// APRS sentence beside another one.
    pub fn with(self, sentence: DstarGpsDataTxSentence) -> Result<Self, ValidationError> {
        Self::try_from(self.0 | sentence.bit())
    }

    /// Removes a sentence. The result can be empty; whether the radio allows that
    /// is unverified.
    #[must_use]
    pub const fn without(self, sentence: DstarGpsDataTxSentence) -> Self {
        Self(self.0 & !sentence.bit())
    }
}

impl TryFrom<u8> for DstarGpsDataTxSentences {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        let has_reserved_bits = value & !Self::VALID_BITS != 0;
        let combines_aprs = value & Self::APRS_BIT != 0 && value != Self::APRS_BIT;
        let too_many_nmea = value & Self::APRS_BIT == 0 && value.count_ones() > 4;
        if has_reserved_bits || combines_aprs || too_many_nmea {
            Err(ValidationError::SettingOutOfRange {
                name: "D-STAR GPS Data TX sentence selection",
                value,
                detail: "bits 0-5 allow at most four NMEA sentences; bit 6 APRS is exclusive",
            })
        } else {
            Ok(Self(value))
        }
    }
}

impl From<DstarGpsDataTxSentences> for u8 {
    fn from(sentences: DstarGpsDataTxSentences) -> Self {
        sentences.bits()
    }
}

/// How often the radio sends its GPS data by itself in DV and DR (Menu 632,
/// default `Off`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DstarGpsAutoTxInterval {
    /// Never. Stored number 0.
    Off = 0,
    /// Every 12 seconds, 0.2 min in the menu. Stored number 1.
    Seconds12 = 1,
    /// Every 30 seconds, 0.5 min in the menu. Stored number 2.
    Seconds30 = 2,
    /// Every minute. Stored number 3.
    OneMinute = 3,
    /// Every 2 minutes. Stored number 4.
    TwoMinutes = 4,
    /// Every 3 minutes. Stored number 5.
    ThreeMinutes = 5,
    /// Every 5 minutes. Stored number 6.
    FiveMinutes = 6,
    /// Every 10 minutes. Stored number 7.
    TenMinutes = 7,
    /// Every 20 minutes. Stored number 8.
    TwentyMinutes = 8,
    /// Every 30 minutes. Stored number 9.
    ThirtyMinutes = 9,
    /// Every 60 minutes. Stored number 10.
    SixtyMinutes = 10,
}

impl DstarGpsAutoTxInterval {
    /// The interval in seconds, `None` for `Off`.
    #[must_use]
    pub const fn as_seconds(self) -> Option<u16> {
        match self {
            Self::Off => None,
            Self::Seconds12 => Some(12),
            Self::Seconds30 => Some(30),
            Self::OneMinute => Some(60),
            Self::TwoMinutes => Some(120),
            Self::ThreeMinutes => Some(180),
            Self::FiveMinutes => Some(300),
            Self::TenMinutes => Some(600),
            Self::TwentyMinutes => Some(1200),
            Self::ThirtyMinutes => Some(1800),
            Self::SixtyMinutes => Some(3600),
        }
    }
}

impl TryFrom<u8> for DstarGpsAutoTxInterval {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Off),
            1 => Ok(Self::Seconds12),
            2 => Ok(Self::Seconds30),
            3 => Ok(Self::OneMinute),
            4 => Ok(Self::TwoMinutes),
            5 => Ok(Self::ThreeMinutes),
            6 => Ok(Self::FiveMinutes),
            7 => Ok(Self::TenMinutes),
            8 => Ok(Self::TwentyMinutes),
            9 => Ok(Self::ThirtyMinutes),
            10 => Ok(Self::SixtyMinutes),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "D-STAR GPS Auto TX interval",
                value,
                detail: "must be raw index 0-10",
            }),
        }
    }
}

impl From<DstarGpsAutoTxInterval> for u8 {
    fn from(interval: DstarGpsAutoTxInterval) -> Self {
        interval as Self
    }
}

/// GPS data in D-STAR transmissions (Menus 630, 631 and 632).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DstarGpsDataTxSettings {
    enabled: bool,
    sentences: DstarGpsDataTxSentences,
    auto_tx: DstarGpsAutoTxInterval,
}

impl DstarGpsDataTxSettings {
    /// Settings from their three parts.
    #[must_use]
    pub const fn new(
        enabled: bool,
        sentences: DstarGpsDataTxSentences,
        auto_tx: DstarGpsAutoTxInterval,
    ) -> Self {
        Self {
            enabled,
            sentences,
            auto_tx,
        }
    }

    /// Whether a transmission contains GPS data (Menu 630).
    #[must_use]
    pub const fn enabled(self) -> bool {
        self.enabled
    }

    /// Which sentences it contains (Menu 631).
    #[must_use]
    pub const fn sentences(self) -> DstarGpsDataTxSentences {
        self.sentences
    }

    /// How often the radio sends them by itself (Menu 632).
    #[must_use]
    pub const fn auto_tx(self) -> DstarGpsAutoTxInterval {
        self.auto_tx
    }

    /// The settings of a new radio: off, GGA and RMC, no transmission by itself.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self::new(
            false,
            DstarGpsDataTxSentences::factory_default(),
            DstarGpsAutoTxInterval::Off,
        )
    }
}

/// Code of the digital squelch, 0 to 99, shown as `00` to `99` (Menu 621).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DigitalSquelchCode(u8);

impl DigitalSquelchCode {
    /// Number of codes.
    pub const COUNT: u8 = 100;

    /// Checks a code.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 99.
    pub const fn new(code: u8) -> Result<Self, ValidationError> {
        if code <= 99 {
            Ok(Self(code))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "digital squelch code",
                value: code,
                detail: "must be 0-99",
            })
        }
    }

    /// The code.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(DigitalSquelchCode, u8, as_raw, ValidationError);

impl std::fmt::Display for DigitalSquelchCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02}", self.0)
    }
}

/// Digital squelch: which D-STAR transmissions the radio lets the user hear.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DigitalSquelch {
    /// What a transmission must match (Menu 620).
    pub squelch_type: DigitalSquelchType,
    /// The code for [`DigitalSquelchType::CodeSquelch`] (Menu 621).
    pub code: DigitalSquelchCode,
    /// The callsign for [`DigitalSquelchType::CallsignSquelch`].
    pub callsign: DstarCallsign,
}

impl Default for DigitalSquelch {
    fn default() -> Self {
        Self {
            squelch_type: DigitalSquelchType::Off,
            code: DigitalSquelchCode::default(),
            callsign: DstarCallsign::default(),
        }
    }
}

/// What a D-STAR transmission must match to be heard (Menu 620, default `Off`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DigitalSquelchType {
    /// Nothing: all are heard. Stored number 0.
    #[default]
    Off = 0,
    /// The code in Menu 621. Stored number 1.
    CodeSquelch = 1,
    /// The callsign of the sender. Stored number 2.
    CallsignSquelch = 2,
}

impl DigitalSquelchType {
    /// Number of types.
    pub const COUNT: u8 = 3;
}

impl TryFrom<u8> for DigitalSquelchType {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Off),
            1 => Ok(Self::CodeSquelch),
            2 => Ok(Self::CallsignSquelch),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "digital squelch type",
                value,
                detail: "must be 0-2",
            }),
        }
    }
}

impl From<DigitalSquelchType> for u8 {
    fn from(squelch_type: DigitalSquelchType) -> Self {
        squelch_type as Self
    }
}

/// Text that goes with a D-STAR transmission (Menu 611): up to 20 printable
/// ASCII characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DstarMessage(SlowDataTextMessage);

impl DstarMessage {
    /// Most characters of a message.
    pub const MAX_LEN: usize = SlowDataTextMessage::LEN;

    /// Checks a message.
    ///
    /// # Errors
    ///
    /// [`TextFieldError::TooLong`] above 20 bytes, not counting spaces at the
    /// end, [`TextFieldError::NonPrintable`] at the first byte that is not
    /// printable ASCII.
    pub fn new(text: &str) -> Result<Self, TextFieldError> {
        text.parse().map(Self)
    }

    /// The message without the spaces at its end.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.text().unwrap_or_else(|error| {
            unreachable!("validated D-STAR transmit message became invalid: {error}")
        })
    }

    /// The message with spaces up to 20 characters, as the radio sends it.
    #[must_use]
    pub const fn as_wire_bytes(&self) -> &[u8; Self::MAX_LEN] {
        self.0.as_bytes()
    }
}

impl Default for DstarMessage {
    fn default() -> Self {
        Self(SlowDataTextMessage::from_wire_bytes([b' '; Self::MAX_LEN]))
    }
}

impl TryFrom<&str> for DstarMessage {
    type Error = TextFieldError;

    fn try_from(text: &str) -> Result<Self, Self::Error> {
        Self::new(text)
    }
}

impl From<DstarMessage> for SlowDataTextMessage {
    fn from(message: DstarMessage) -> Self {
        message.0
    }
}

/// Volume for a D-STAR call in emergency mode (EMR) of the other station: 1 to
/// 50 (Menu 615, default 25). The radio turns its volume up to this level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EmrVolume(u8);

impl EmrVolume {
    /// Lowest volume.
    pub const MIN: u8 = 1;
    /// Highest volume.
    pub const MAX: u8 = 50;
    /// Volume of a new radio.
    pub const FACTORY_DEFAULT_LEVEL: u8 = 25;

    /// The volume of a new radio, 25.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self(Self::FACTORY_DEFAULT_LEVEL)
    }

    /// Checks a volume.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] unless `level` is 1 to 50.
    pub const fn new(level: u8) -> Result<Self, ValidationError> {
        if level >= Self::MIN && level <= Self::MAX {
            Ok(Self(level))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "D-STAR EMR volume",
                value: level,
                detail: "must be 1-50",
            })
        }
    }

    /// The volume.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn dstar_callsign_valid() -> TestResult {
        let cs = DstarCallsign::new("N0CALL")?;
        assert_eq!(cs.as_str(), "N0CALL");
        Ok(())
    }

    #[test]
    fn dstar_callsign_max_length() -> TestResult {
        let cs = DstarCallsign::new("JR6YPR A")?;
        assert_eq!(cs.as_str(), "JR6YPR A");
        Ok(())
    }

    #[test]
    fn dstar_callsign_too_long() {
        assert!(DstarCallsign::new("123456789").is_err());
    }

    #[test]
    fn dstar_callsign_trims_trailing_spaces() -> TestResult {
        let cs = DstarCallsign::new("N0CALL  ")?;
        assert_eq!(cs.as_str(), "N0CALL");
        Ok(())
    }

    #[test]
    fn dstar_callsign_wire_bytes_padded() -> TestResult {
        let cs = DstarCallsign::new("N0CALL")?;
        let bytes = cs.to_wire_bytes();
        assert_eq!(&bytes, b"N0CALL  ");
        Ok(())
    }

    #[test]
    fn dstar_callsign_flash_bytes_are_nul_padded() -> TestResult {
        let callsign = DstarCallsign::new("CQCQCQ")?;
        let bytes = callsign.to_flash_bytes();
        assert_eq!(bytes, *b"CQCQCQ\0\0");
        assert_eq!(DstarCallsign::try_from_flash_bytes(bytes)?, callsign);
        assert_eq!(
            DstarCallsign::try_from_flash_bytes([0; DstarCallsign::WIRE_LEN])?,
            DstarCallsign::default()
        );
        Ok(())
    }

    #[test]
    fn dstar_callsign_from_wire_bytes() -> TestResult {
        let bytes = *b"JR6YPR B";
        let cs = DstarCallsign::try_from_wire_bytes(bytes)?;
        assert_eq!(cs.as_str(), "JR6YPR B");
        Ok(())
    }

    #[test]
    fn an_entry_prints_its_memo_only_if_it_has_one() -> TestResult {
        let callsign = DstarCallsign::new("N0CALL")?;
        for (entry, text) in [
            (
                DstarCallsignEntry::new(callsign.clone(), DstarMemo::new("D75A")?),
                "N0CALL (D75A)",
            ),
            (
                DstarCallsignEntry::new(callsign, DstarMemo::default()),
                "N0CALL",
            ),
            (
                DstarCallsignEntry::new(DstarCallsign::default(), DstarMemo::new("D75A")?),
                "unset",
            ),
        ] {
            assert_eq!(entry.to_string(), text, "text of {entry:?}");
        }
        Ok(())
    }

    #[test]
    fn dstar_callsign_cqcqcq() {
        let cs = DstarCallsign::cqcqcq();
        assert!(cs.is_cqcqcq());
        assert_eq!(cs.as_str(), "CQCQCQ");
    }

    #[test]
    fn dstar_memo_valid() -> TestResult {
        let s = DstarMemo::new("/P")?;
        assert_eq!(s.as_str(), "/P");
        assert_eq!(s.to_wire_bytes(), *b"/P  ");
        Ok(())
    }

    #[test]
    fn dstar_identity_converts_to_core_without_changing_wire_bytes() -> TestResult {
        let callsign = DstarCallsign::new("N0CALL")?;
        let borrowed_callsign: Callsign = (&callsign).into();
        let owned_callsign: Callsign = callsign.into();
        assert_eq!(borrowed_callsign.as_bytes(), b"N0CALL  ");
        assert_eq!(owned_callsign.as_bytes(), b"N0CALL  ");

        let empty_callsign = DstarCallsign::new("")?;
        assert!(
            empty_callsign.is_empty(),
            "empty callsign must remain empty"
        );
        let core_empty_callsign: Callsign = empty_callsign.into();
        assert_eq!(core_empty_callsign.as_bytes(), b"        ");
        assert_eq!(core_empty_callsign.text(), Ok(""));

        let memo = DstarMemo::new("/P")?;
        let borrowed_memo: Suffix = (&memo).into();
        let owned_memo: Suffix = memo.into();
        assert_eq!(borrowed_memo.as_bytes(), b"/P  ");
        assert_eq!(owned_memo.as_bytes(), b"/P  ");
        assert_eq!(Suffix::from(DstarMemo::default()), Suffix::EMPTY);
        Ok(())
    }

    #[test]
    fn dstar_identity_preserves_exact_radio_policy_errors() {
        assert!(
            matches!(
                DstarCallsign::new("123456789"),
                Err(ValidationError::CallsignTooLong { len: 9, max: 8 })
            ),
            "overlength callsign must retain its precise error"
        );
        assert!(
            matches!(
                DstarCallsign::new("N0,CALL"),
                Err(ValidationError::InvalidDstarCallsignByte {
                    field: "callsign",
                    offset: 2,
                    value: b',',
                })
            ),
            "CAT delimiter must retain its byte offset"
        );
        assert!(
            matches!(
                DstarMemo::new("P\n"),
                Err(ValidationError::InvalidDstarCallsignByte {
                    field: "memo",
                    offset: 1,
                    value: b'\n',
                })
            ),
            "memo control byte must retain its byte offset"
        );
        assert!(
            matches!(
                DstarCallsign::try_from_flash_bytes(*b"A\0B\0\0\0\0\0"),
                Err(ValidationError::InvalidDstarCallsignPadding {
                    offset: 2,
                    value: b'B',
                })
            ),
            "non-NUL data after the flash terminator must retain its offset"
        );
    }

    #[test]
    fn dstar_memo_too_long() {
        assert!(DstarMemo::new("12345").is_err());
    }

    #[test]
    fn dstar_identity_rejects_cat_delimiters_controls_and_non_ascii() {
        for value in ["N0,CALL", "N0\rCALL", "N0\nCALL", "NØCALL"] {
            assert!(
                DstarCallsign::new(value).is_err(),
                "invalid D-STAR callsign accepted: {value:?}"
            );
        }
        for value in ["C,L", "C\r", "C\n", "CØ"] {
            assert!(
                DstarMemo::new(value).is_err(),
                "invalid D-STAR memo accepted: {value:?}"
            );
        }
    }

    #[test]
    fn dstar_identity_rejects_invalid_wire_bytes() {
        assert!(DstarCallsign::try_from_wire_bytes(*b"N0\rCALL ").is_err());
        assert!(DstarCallsign::try_from_wire_bytes([0xFF; 8]).is_err());
        assert!(DstarMemo::try_from_wire_bytes(*b"C,L ").is_err());
        assert!(DstarCallsign::try_from_flash_bytes(*b"N0\0CALL ").is_err());
        assert!(DstarCallsign::try_from_flash_bytes([0xFF; 8]).is_err());
    }

    #[test]
    fn flash_callsigns_reject_padding_that_would_change_the_stored_bytes() -> TestResult {
        for bytes in [*b"A \0\0\0\0\0\0", *b"ABCDEFG ", [b' '; 8]] {
            assert!(
                DstarCallsign::try_from_flash_bytes(bytes).is_err(),
                "noncanonical flash bytes accepted: {bytes:?}"
            );
        }
        for bytes in [*b"A\0\0\0\0\0\0\0", *b"N0CALL A", [0; 8]] {
            assert_eq!(
                DstarCallsign::try_from_flash_bytes(bytes)?.to_flash_bytes(),
                bytes
            );
        }
        Ok(())
    }

    #[test]
    fn dstar_gps_data_tx_sentences_enforce_menu_constraints() -> TestResult {
        let factory = DstarGpsDataTxSentences::factory_default();
        assert_eq!(factory.bits(), 0x11);
        assert!(factory.contains(DstarGpsDataTxSentence::Gga));
        assert!(factory.contains(DstarGpsDataTxSentence::Rmc));

        assert_eq!(DstarGpsDataTxSentences::try_from(0)?.bits(), 0);
        assert_eq!(DstarGpsDataTxSentences::try_from(0x0F)?.bits(), 0x0F);
        assert!(DstarGpsDataTxSentences::try_from(0x1F).is_err());
        assert_eq!(DstarGpsDataTxSentences::try_from(0x40)?.bits(), 0x40);
        assert!(DstarGpsDataTxSentences::try_from(0x41).is_err());
        assert!(DstarGpsDataTxSentences::try_from(0x80).is_err());
        assert!(factory.with(DstarGpsDataTxSentence::Aprs).is_err());
        Ok(())
    }

    #[test]
    fn dstar_gps_auto_tx_uses_documented_discrete_domain() -> TestResult {
        let intervals = [
            (DstarGpsAutoTxInterval::Off, None),
            (DstarGpsAutoTxInterval::Seconds12, Some(12)),
            (DstarGpsAutoTxInterval::Seconds30, Some(30)),
            (DstarGpsAutoTxInterval::OneMinute, Some(60)),
            (DstarGpsAutoTxInterval::TwoMinutes, Some(120)),
            (DstarGpsAutoTxInterval::ThreeMinutes, Some(180)),
            (DstarGpsAutoTxInterval::FiveMinutes, Some(300)),
            (DstarGpsAutoTxInterval::TenMinutes, Some(600)),
            (DstarGpsAutoTxInterval::TwentyMinutes, Some(1200)),
            (DstarGpsAutoTxInterval::ThirtyMinutes, Some(1800)),
            (DstarGpsAutoTxInterval::SixtyMinutes, Some(3600)),
        ];
        for (raw, (expected, seconds)) in (0_u8..=10).zip(intervals) {
            assert_eq!(DstarGpsAutoTxInterval::try_from(raw)?, expected);
            assert_eq!(u8::from(expected), raw);
            assert_eq!(expected.as_seconds(), seconds);
        }
        assert!(DstarGpsAutoTxInterval::try_from(11).is_err());
        Ok(())
    }

    #[test]
    fn dstar_gps_data_tx_factory_default_models_all_three_fields() {
        let data_tx = DstarGpsDataTxSettings::factory_default();
        assert!(!data_tx.enabled());
        assert_eq!(
            data_tx.sentences(),
            DstarGpsDataTxSentences::factory_default()
        );
        assert_eq!(data_tx.auto_tx(), DstarGpsAutoTxInterval::Off);
    }

    #[test]
    fn emr_volume_valid_range() -> Result<(), ValidationError> {
        for i in EmrVolume::MIN..=EmrVolume::MAX {
            assert!(EmrVolume::new(i).is_ok());
        }
        assert_eq!(EmrVolume::new(EmrVolume::MIN)?.as_raw(), 1);
        assert_eq!(EmrVolume::new(EmrVolume::MAX)?.as_raw(), 50);
        Ok(())
    }

    #[test]
    fn emr_volume_rejects_values_outside_stock_domain() {
        assert!(EmrVolume::new(0).is_err());
        assert!(EmrVolume::new(51).is_err());
        assert!(EmrVolume::new(u8::MAX).is_err());
    }

    #[test]
    fn emr_volume_factory_default_is_level_twenty_five() {
        assert_eq!(
            EmrVolume::factory_default().as_raw(),
            EmrVolume::FACTORY_DEFAULT_LEVEL
        );
    }

    #[test]
    fn dstar_message_accepts_printable_ascii() -> TestResult {
        let msg = DstarMessage::new(" A B~")?;
        assert_eq!(msg.as_str(), " A B~");
        assert_eq!(
            msg.as_wire_bytes(),
            b" A B~               ",
            "short text must use exact space padding"
        );
        let core_message: SlowDataTextMessage = msg.into();
        assert_eq!(core_message.as_bytes(), b" A B~               ");
        Ok(())
    }

    #[test]
    fn dstar_message_accepts_exact_twenty_byte_boundary() -> TestResult {
        let msg = DstarMessage::try_from("ABCDEFGHIJKLMNOPQRST")?;
        assert_eq!(msg.as_str(), "ABCDEFGHIJKLMNOPQRST");
        assert_eq!(msg.as_wire_bytes(), b"ABCDEFGHIJKLMNOPQRST");
        Ok(())
    }

    #[test]
    fn dstar_message_default_is_empty_transmit_text() {
        let msg = DstarMessage::default();
        assert_eq!(msg.as_str(), "");
        assert_eq!(msg.as_wire_bytes(), b"                    ");
    }

    #[test]
    fn dstar_message_rejects_overlength_without_truncation() {
        let text = "a".repeat(DstarMessage::MAX_LEN + 1);
        assert_eq!(
            DstarMessage::new(&text),
            Err(TextFieldError::TooLong {
                got: 21,
                max: DstarMessage::MAX_LEN,
            })
        );
    }

    #[test]
    fn dstar_message_rejects_control_bytes_at_exact_offset() {
        assert_eq!(
            DstarMessage::new("A\nB"),
            Err(TextFieldError::NonPrintable {
                offset: 1,
                byte: b'\n',
            })
        );
    }

    #[test]
    fn dstar_message_rejects_non_ascii_at_first_utf8_byte() {
        assert_eq!(
            DstarMessage::new("Aé"),
            Err(TextFieldError::NonPrintable {
                offset: 1,
                byte: 0xC3,
            })
        );
    }

    #[test]
    fn dstar_message_try_from_uses_the_same_validation() -> TestResult {
        let msg = DstarMessage::try_from("Hello D-STAR")?;
        assert_eq!(msg.as_str(), "Hello D-STAR");
        Ok(())
    }

    #[test]
    fn digital_squelch_default() {
        let sq = DigitalSquelch::default();
        assert_eq!(sq.squelch_type, DigitalSquelchType::Off);
        assert_eq!(sq.code.as_raw(), 0);
    }
}
