//! D-STAR: callsigns, messages, digital squelch and GPS data.
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 610 | up to six own callsigns, each with a memo, [`DstarCallsignEntry`] | command `DC` | |
//! | 611 | five messages of up to 20 printable ASCII characters | `dv.MyDvMessageList[0].MyDvMessage` to `[4]` | |
//! | 611 | which of them goes with a transmission: none, or 1 to 5 | `dv.MyDvMessageSelect` | none |
//! | 612 | Direct Reply | `dv.DirectReplyTxRx` | on |
//! | 613 | how long the radio waits before it answers a call by itself, 0 to 60 seconds | `dv.AutoReplyTimingTxRx` | 0 |
//! | 614 | Data TX End Timing, 0 to 2 seconds | `dv.DataTxEndTimingTxRx` | off |
//! | 615 | volume of emergency calls, [`EmrVolume`] | `dv.EmrVolumeLevelTxRx` | 25 |
//! | 616 | automatic frequency control of the receiver | `dv.RxAfcTxRx` | off |
//! | 617 | whether the radio recognizes an FM signal in DV mode | `dv.FmAutoDetOnDvTxRx` | off |
//! | 618 | which received data a computer gets: all, what the digital squelch lets through, or that of the data mode | `dv.DataFrameOutputTxRx` | all |
//! | 620, 621 | digital squelch, [`DigitalSquelchType`] and [`DigitalSquelchCode`] | commands `FO`, `ME` | off, 00 |
//! | 630 | whether a transmission contains GPS data | `dv.GpsInfoInFrameGpsDataTx` | off |
//! | 631 | which sentences it contains | `dv.SentenceGpsDataTx_Gpgga` and others | GGA and RMC |
//! | 632 | how often the radio sends them by itself in DV and DR, every 12 seconds to 60 minutes | `dv.AutoTxGpsDataTx` | never |
//! | 640 | which received calls the display shows: none, all, those that the digital squelch lets through, or those to this station | `dv.DisplayMethodRxNotification` | all |
//! | 641, 642 | whether it shows a call on half of the display or all of it, with one band and with two | `dv.SingleDisplaySizeRxNotification`, `dv.DualDisplaySizeRxNotification` | all of it |
//! | 643 | for how long: 0 to 60 seconds, or without an end | `dv.DisplayHoldTimeRxNotification` | 10 seconds |
//! | 644 | of which received calls the radio says the callsign: none, short ones (`Kerchunk`), all but these, those to this station, or all | `dv.CallsignAnnounceRxNotification` | none |
//! | 645 | Standby Beep | `dv.StandbyBeepRxNotification` | off |
//! | 650 | Reflector Terminal Mode, [`DvGatewayMode`](crate::types::DvGatewayMode) | `dv.DvGatewayModeDvGateway` | off |
//! | 651 | six own callsigns for this mode, each with a memo | `dv.MyCallsignDvGatewayList[0].MyCallsignDvGateway` to `[5]`, `dv.MyCallsignDvGatewayList[0].MemoDvGateway` to `[5]` | |
//! | 651 | which of them it uses, 0 to 5 for 1 to 6 | `dv.MyCallsignSelectDvGateway` | |
//! | 652, 653 | its repeater callsigns RPT1 and RPT2 | `dv.RPT1DvGateway`, `dv.RPT2DvGateway` | |
//! | 654 | its device name of up to 16 characters | `dv.DeviceNameDvGateway` | |
//!
//! `dv.MyDvMessageSelect` takes 0 to 5. That 0 means none is unverified.
//!
//! Menu 631 takes up to four of the sentences in
//! [`NmeaSentence`](crate::types::NmeaSentence), or the position in the format
//! of APRS (D-PRS, `dv.SentenceGpsDataTx_Aprs`) alone. Whether it takes none is
//! unverified.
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
use dstar_gateway_core::{Callsign, Suffix};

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
}
