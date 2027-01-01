//! Levels, switches and other settings that commands read and change.
//!
//! Most of them are menu settings as well. [`settings`](crate::settings) reads
//! and changes every menu setting by its number or name.

use std::borrow::Cow;
use std::fmt;

use checked_newtype::{
    checked_integer_traits, checked_string_traits, forward_formats, full_range_integer_traits,
};

use crate::error::{SettingName, ValidationError};

/// The transmit power of a band (`PC`): one of the three levels that the
/// `[LOW]` key of the panel goes through. A radio that is too hot transmits
/// with less power, or not at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias = "Output Power")]
#[doc(alias = "High Temperature")]
pub enum PowerLevel {
    /// 50 watts, or 20 on 220 MHz (`0`).
    High = 0,
    /// 10 watts (`1`).
    Medium = 1,
    /// 5 watts (`2`).
    Low = 2,
}

impl PowerLevel {
    /// The number that the command carries.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for PowerLevel {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::High),
            1 => Ok(Self::Medium),
            2 => Ok(Self::Low),
            _ => Err(ValidationError::SettingOutOfRange {
                setting: SettingName::PowerLevel,
                value: u64::from(value),
                max: 2,
            }),
        }
    }
}

impl fmt::Display for PowerLevel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
        })
    }
}

/// The squelch level of a band (`SQ`), `0` to `31`.
///
/// [`Radio::set_squelch`](crate::Radio::set_squelch) says how long a level
/// lasts, and [`Setting::SMeterSquelchA`](crate::Setting::SMeterSquelchA) which
/// signal the S-meter squelch (Menu 103) needs for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SquelchLevel(u8);

checked_integer_traits!(SquelchLevel, u8, as_raw, ValidationError);
forward_formats!(SquelchLevel, as_raw: Display);

impl SquelchLevel {
    /// Always open.
    pub const OPEN: Self = Self(0);
    /// The highest level.
    pub const MAX: u8 = 31;

    /// Check a level.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > Self::MAX {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::SquelchLevel,
                value: value as u64,
                max: Self::MAX as u64,
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The level as a number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

/// The volume of a band (`AG`), `0` to `200`.
///
/// [`Radio::set_volume`](crate::Radio::set_volume) says how long a level lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VolumeLevel(u8);

checked_integer_traits!(VolumeLevel, u8, as_raw, ValidationError);
forward_formats!(VolumeLevel, as_raw: Display);

impl VolumeLevel {
    /// The lowest level.
    pub const MIN: Self = Self(0);
    /// The highest level.
    pub const MAX: u8 = 200;

    /// Check a level.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > Self::MAX {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::VolumeLevel,
                value: value as u64,
                max: Self::MAX as u64,
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The level as a number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

/// The signal strength that the radio reports (`SM`).
///
/// The radio has reported `0` to `9`. The manuals name no highest value, so
/// this type takes every number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SMeterReading(u8);

full_range_integer_traits!(SMeterReading, u8, as_raw);

impl SMeterReading {
    /// No signal.
    pub const ZERO: Self = Self(0);
    /// The highest value that a radio has reported.
    pub const OBSERVED_MAX: u8 = 9;

    /// Take any number.
    #[must_use]
    pub const fn new(value: u8) -> Self {
        Self(value)
    }

    /// The signal strength as a number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for SMeterReading {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "S{}", self.0)
    }
}

/// The highest audio frequency in AM (Menu 120, `SH`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AmHighCut {
    /// 3.0 kHz (`0`).
    Hz3000 = 0,
    /// 4.5 kHz (`1`).
    Hz4500 = 1,
    /// 6.0 kHz (`2`).
    Hz6000 = 2,
    /// 7.5 kHz (`3`).
    Hz7500 = 3,
}

impl AmHighCut {
    /// The number that the command carries.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self as u8
    }

    /// The frequency in hertz.
    #[must_use]
    pub const fn as_hz(self) -> u32 {
        match self {
            Self::Hz3000 => 3_000,
            Self::Hz4500 => 4_500,
            Self::Hz6000 => 6_000,
            Self::Hz7500 => 7_500,
        }
    }
}

impl TryFrom<u8> for AmHighCut {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Hz3000),
            1 => Ok(Self::Hz4500),
            2 => Ok(Self::Hz6000),
            3 => Ok(Self::Hz7500),
            _ => Err(ValidationError::SettingOutOfRange {
                setting: SettingName::AmHighCut,
                value: u64::from(value),
                max: 3,
            }),
        }
    }
}

impl fmt::Display for AmHighCut {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hz = self.as_hz();
        write!(formatter, "{}.{} kHz", hz / 1000, (hz % 1000) / 100)
    }
}

/// How long VOX goes on transmitting after the sound ends (Menu 152, `VD`).
///
/// A command carries the number of one of the [`Self::MILLISECONDS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VoxDelay(u8);

checked_integer_traits!(VoxDelay, u8, as_raw, ValidationError);

impl VoxDelay {
    /// The number of the longest delay.
    pub const MAX: u8 = 6;
    /// The delays in milliseconds. The first has the number 0.
    pub const MILLISECONDS: [u16; 7] = [250, 500, 750, 1000, 1500, 2000, 3000];

    /// The delay with this number.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > Self::MAX {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::VoxDelay,
                value: value as u64,
                max: Self::MAX as u64,
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The number of the delay.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }

    /// The delay in milliseconds.
    #[must_use]
    pub const fn as_milliseconds(self) -> u16 {
        match self.0 {
            0 => 250,
            1 => 500,
            2 => 750,
            3 => 1000,
            4 => 1500,
            5 => 2000,
            _ => 3000,
        }
    }
}

impl fmt::Display for VoxDelay {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} ms", self.as_milliseconds())
    }
}

/// How easily a sound starts VOX (Menu 151, `VG`), `0` to `9`. At `9` a quiet
/// voice is enough.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VoxGain(u8);

checked_integer_traits!(VoxGain, u8, as_raw, ValidationError);
forward_formats!(VoxGain, as_raw: Display);

impl VoxGain {
    /// The highest gain.
    pub const MAX: u8 = 9;

    /// Check a gain.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > Self::MAX {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::VoxGain,
                value: value as u64,
                max: Self::MAX as u64,
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The gain as a number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

/// Whether VOX is on, as the radio reports it (Menu 150, `VX`).
///
/// While it is on, a sound makes the radio transmit. [`VoxGain`] says how
/// easily.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VoxMode {
    /// Off (`0`).
    Off,
    /// On (AF) (`1`): on for the microphone and for sound over USB.
    Audio,
    /// On (Data) (`2`): on for sound over USB and from the DATA connector.
    Data,
    /// Another number, for which this crate has no name.
    Unnamed(UnnamedVoxMode),
}

unnamed_wire_value!(
    /// A number above 2 for VOX, for which this crate has no name.
    UnnamedVoxMode, [0..=2]
);

impl From<u8> for VoxMode {
    fn from(value: u8) -> Self {
        match value {
            0 => Self::Off,
            1 => Self::Audio,
            2 => Self::Data,
            other => Self::Unnamed(UnnamedVoxMode(other)),
        }
    }
}

impl From<SelectableVoxMode> for VoxMode {
    fn from(mode: SelectableVoxMode) -> Self {
        match mode {
            SelectableVoxMode::Off => Self::Off,
            SelectableVoxMode::Audio => Self::Audio,
            SelectableVoxMode::Data => Self::Data,
        }
    }
}

impl From<VoxMode> for u8 {
    fn from(value: VoxMode) -> Self {
        match value {
            VoxMode::Off => 0,
            VoxMode::Audio => 1,
            VoxMode::Data => 2,
            VoxMode::Unnamed(raw) => raw.get(),
        }
    }
}

impl fmt::Display for VoxMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => formatter.write_str("off"),
            Self::Audio => formatter.write_str("on (AF)"),
            Self::Data => formatter.write_str("on (Data)"),
            Self::Unnamed(value) => write!(formatter, "unnamed value {value}"),
        }
    }
}

/// A setting of VOX for [`Radio::set_vox`](crate::Radio::set_vox) (Menu 150).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectableVoxMode {
    /// Off (`0`).
    Off,
    /// On (AF) (`1`): on for the microphone and for sound over USB.
    Audio,
    /// On (Data) (`2`): on for sound over USB and from the DATA connector.
    Data,
}

impl SelectableVoxMode {
    /// The number that the command carries.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Audio => 1,
            Self::Data => 2,
        }
    }
}

impl fmt::Display for SelectableVoxMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        VoxMode::from(*self).fmt(formatter)
    }
}

/// The setting for the light of the panel (`LC`), `0` to `3`.
///
/// All four do the same;
/// [`Radio::set_backlight_control`](crate::Radio::set_backlight_control) says
/// what changes the light.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BacklightControl(u8);

checked_integer_traits!(BacklightControl, u8, as_raw, ValidationError);
forward_formats!(BacklightControl, as_raw: Display);

impl BacklightControl {
    /// The highest value.
    pub const MAX: u8 = 3;

    /// Check a value.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > Self::MAX {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::BacklightControl,
                value: value as u64,
                max: Self::MAX as u64,
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The value as a number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

/// Whether the panel shows both bands or one (`DL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BandDisplay {
    /// Both bands (`0`).
    Dual = 0,
    /// One band (`1`).
    Single = 1,
}

impl BandDisplay {
    /// The number that the command carries.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for BandDisplay {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Dual),
            1 => Ok(Self::Single),
            _ => Err(ValidationError::SettingOutOfRange {
                setting: SettingName::BandDisplay,
                value: u64::from(value),
                max: 1,
            }),
        }
    }
}

impl fmt::Display for BandDisplay {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Dual => "dual band",
            Self::Single => "single band",
        })
    }
}

/// Which position APRS transmits (Menu 401, `MS`): `0` for that of the GPS
/// receiver, `1` to `5` for one of the five stored positions.
///
/// The memory has other numbers for the same setting: `0` to `4` for the stored
/// positions, and `5` for the GPS receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MyPositionSelection(u8);

checked_integer_traits!(MyPositionSelection, u8, as_raw, ValidationError);

impl MyPositionSelection {
    /// The position of the GPS receiver.
    pub const GPS: Self = Self(0);
    /// The number of the last stored position.
    pub const MAX: u8 = 5;

    /// Check a number.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] above [`Self::MAX`].
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > Self::MAX {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::MyPositionSelection,
                value: value as u64,
                max: Self::MAX as u64,
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The number that the command carries.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for MyPositionSelection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            0 => formatter.write_str("GPS"),
            number => write!(formatter, "My Position {number}"),
        }
    }
}

/// The number of one of the six callsigns MY for D-STAR, `1` to `6` (Menu 610,
/// `DS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DstarSlot(u8);

checked_integer_traits!(DstarSlot, u8, as_raw, ValidationError);

impl DstarSlot {
    /// The first number.
    pub const MIN: u8 = 1;
    /// The last number.
    pub const MAX: u8 = 6;

    /// Check a number.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] below [`Self::MIN`] or above
    /// [`Self::MAX`].
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value < Self::MIN || value > Self::MAX {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::DstarCallsignSlot,
                value: value as u64,
                max: Self::MAX as u64,
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

impl fmt::Display for DstarSlot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "MY{}", self.0)
    }
}

/// The callsign and the memo for [`DstarCallsignEntry::new`], which checks
/// them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DstarCallsignText<'input> {
    /// At most eight capital letters, digits, slashes and spaces.
    pub callsign: Cow<'input, str>,
    /// At most four printable ASCII characters, but no comma.
    pub memo: Cow<'input, str>,
}

/// One of the six callsigns MY for D-STAR, with its memo, as the command `DC`
/// has it.
///
/// The radio refuses other characters in a callsign. In a memo its menu can
/// store more than these: [`MyCallsignList`](crate::memory::MyCallsignList)
/// reads that.
///
/// ```
/// use kenwood_tmd750::types::{DstarCallsignEntry, DstarCallsignText, DstarSlot};
///
/// let text = DstarCallsignText { callsign: "N0CALL".into(), memo: "D750".into() };
/// let entry = DstarCallsignEntry::new(DstarSlot::new(1)?, text)?;
/// assert_eq!(entry.to_string(), "MY1 N0CALL (D750)");
/// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DstarCallsignEntry {
    /// Which of the six it is.
    pub slot: DstarSlot,
    /// At most eight characters.
    callsign: String,
    /// At most four characters.
    memo: String,
}

impl DstarCallsignEntry {
    /// The greatest length of the callsign.
    pub const MAX_CALLSIGN_LEN: usize = 8;
    /// The greatest length of the memo.
    pub const MAX_MEMO_LEN: usize = 4;

    /// Check a callsign and its memo. They are kept as they are, with their spaces.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidCallsignText`] for a text that is too
    /// long, or has a character that [`DstarCallsignText`] does not name, such as a
    /// small letter in the callsign.
    pub fn new(slot: DstarSlot, text: DstarCallsignText<'_>) -> Result<Self, ValidationError> {
        let DstarCallsignText { callsign, memo } = text;
        let in_callsign = |byte| matches!(byte, b'A'..=b'Z' | b'0'..=b'9' | b'/' | b' ');
        if callsign.len() > Self::MAX_CALLSIGN_LEN || !callsign.bytes().all(in_callsign) {
            return Err(ValidationError::InvalidCallsignText {
                text: callsign.into_owned(),
            });
        }
        let in_memo = |byte| matches!(byte, b' '..=b'~') && byte != b',';
        if memo.len() > Self::MAX_MEMO_LEN || !memo.bytes().all(in_memo) {
            return Err(ValidationError::InvalidCallsignText {
                text: memo.into_owned(),
            });
        }
        Ok(Self {
            slot,
            callsign: callsign.into_owned(),
            memo: memo.into_owned(),
        })
    }

    /// No callsign and no memo. Storing this erases what the radio has there.
    #[must_use]
    pub const fn empty(slot: DstarSlot) -> Self {
        Self {
            slot,
            callsign: String::new(),
            memo: String::new(),
        }
    }

    /// Whether there is a callsign.
    #[must_use]
    pub const fn is_set(&self) -> bool {
        !self.callsign.is_empty()
    }

    /// The callsign, empty when there is none.
    #[must_use]
    pub fn callsign(&self) -> &str {
        &self.callsign
    }

    /// The memo, empty when there is none.
    #[must_use]
    pub fn memo(&self) -> &str {
        &self.memo
    }
}

impl fmt::Display for DstarCallsignEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.callsign.is_empty() {
            write!(formatter, "{} unset", self.slot)
        } else if self.memo.is_empty() {
            write!(formatter, "{} {}", self.slot, self.callsign)
        } else {
            write!(formatter, "{} {} ({})", self.slot, self.callsign, self.memo)
        }
    }
}

/// The callsign that APRS transmits (`CS`), such as `N0CALL` or `N0CALL-9`.
///
/// It has 1 to 6 capital letters and digits, and may have an SSID of 1 to 15.
/// While none is set, the radio reports `NOCALL`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AprsCallsign(String);

checked_string_traits!(AprsCallsign, ValidationError);

impl AprsCallsign {
    /// The greatest length, with the SSID.
    pub const MAX_LEN: usize = 9;

    /// Check a callsign.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidCallsignText`] for any other form, also
    /// for the SSID 0 and for one with a leading zero. The radio refuses `-0` as
    /// well.
    pub fn new(text: &str) -> Result<Self, ValidationError> {
        Self::validate(text)?;
        Ok(Self(text.to_owned()))
    }

    fn validate(text: &str) -> Result<(), ValidationError> {
        if Self::is_canonical(text) {
            Ok(())
        } else {
            Err(ValidationError::InvalidCallsignText {
                text: text.to_owned(),
            })
        }
    }

    fn is_canonical(text: &str) -> bool {
        let (base, ssid) = match text.split_once('-') {
            Some((base, ssid)) => (base, Some(ssid)),
            None => (text, None),
        };
        let base_ok = (1..=6).contains(&base.len())
            && base
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());
        let ssid_ok = ssid.is_none_or(|digits| {
            digits
                .parse::<u8>()
                .is_ok_and(|value| (1..=15).contains(&value) && digits == value.to_string())
        });
        base_ok && ssid_ok
    }

    /// The callsign with its SSID.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The speed of packet data: for APRS (Menu 505, `AS`), or for the DATA
/// connector of the main unit (Menu 988, `ES`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PacketDataRate {
    /// 1200 bps (`0`).
    Bps1200 = 0,
    /// 9600 bps (`1`).
    Bps9600 = 1,
}

impl PacketDataRate {
    /// The number that the command carries.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for PacketDataRate {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Bps1200),
            1 => Ok(Self::Bps9600),
            _ => Err(ValidationError::SettingOutOfRange {
                setting: SettingName::PacketDataRate,
                value: u64::from(value),
                max: 1,
            }),
        }
    }
}

impl fmt::Display for PacketDataRate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Bps1200 => "1200 bps",
            Self::Bps9600 => "9600 bps",
        })
    }
}

/// What makes the radio transmit an APRS beacon while the TNC is in APRS mode
/// (Menu 510, `PT`).
///
/// All but [`Self::Manual`] do so only while the beacons are on
/// ([`Setting::AprsBeaconTx`](crate::Setting::AprsBeaconTx)). With these the
/// BCON key turns them on and off, and so does
/// [`Radio::toggle_aprs_beacons`](crate::Radio::toggle_aprs_beacons).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BeaconMethod {
    /// The BCON key, or [`Radio::send_aprs_beacon`](crate::Radio::send_aprs_beacon)
    /// (`0`).
    Manual = 0,
    /// The release of PTT, and the end of
    /// [`Radio::transmit`](crate::Radio::transmit) (`1`).
    ///
    /// With APRS on the control band and PTT on the other one, the radio did not
    /// stop transmitting on `RX`, until its time-out timer ended that
    /// ([`Setting::TimeOutTimer`](crate::Setting::TimeOutTimer), Menu 111).
    /// [`Radio::transmit`](crate::Radio::transmit) chooses another control band
    /// then. This was tried with firmware 1.02 and 1.03 in an emulator, and not
    /// with the PTT key.
    Ptt = 1,
    /// A fixed time between two beacons (`2`). The radio transmits by itself.
    Auto = 2,
    /// The speed and the course of the vehicle (`3`). The radio transmits by
    /// itself.
    SmartBeaconing = 3,
}

impl BeaconMethod {
    /// The number that the command carries.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for BeaconMethod {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Manual),
            1 => Ok(Self::Ptt),
            2 => Ok(Self::Auto),
            3 => Ok(Self::SmartBeaconing),
            _ => Err(ValidationError::SettingOutOfRange {
                setting: SettingName::BeaconMethod,
                value: u64::from(value),
                max: 3,
            }),
        }
    }
}

impl fmt::Display for BeaconMethod {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Manual => "Manual",
            Self::Ptt => "PTT",
            Self::Auto => "Auto",
            Self::SmartBeaconing => "SmartBeaconing",
        })
    }
}

/// A sentence of the GPS receiver (Menu 405).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NmeaSentence {
    /// `GGA`: time, position, altitude and quality of the fix.
    Gga = 0,
    /// `GLL`: position and time.
    Gll = 1,
    /// `GSA`: the satellites in use and the precision.
    Gsa = 2,
    /// `GSV`: the satellites in view.
    Gsv = 3,
    /// `RMC`: date, time, position, speed and course.
    Rmc = 4,
    /// `VTG`: course and speed.
    Vtg = 5,
}

impl NmeaSentence {
    /// All sentences in the order of `GS`.
    pub const ALL: [Self; 6] = [
        Self::Gga,
        Self::Gll,
        Self::Gsa,
        Self::Gsv,
        Self::Rmc,
        Self::Vtg,
    ];

    /// The three letters of the sentence, such as `GGA`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gga => "GGA",
            Self::Gll => "GLL",
            Self::Gsa => "GSA",
            Self::Gsv => "GSV",
            Self::Rmc => "RMC",
            Self::Vtg => "VTG",
        }
    }

    const fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

impl fmt::Display for NmeaSentence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Which sentences of the GPS receiver go to the computer (Menu 405, `GS`).
///
/// ```
/// use kenwood_tmd750::types::{NmeaSentence, NmeaSentences};
///
/// let sentences = NmeaSentences::new().with(NmeaSentence::Gga).with(NmeaSentence::Rmc);
/// assert_eq!(sentences.to_string(), "GGA,RMC");
/// assert!(!sentences.contains(NmeaSentence::Gsv));
/// ```
///
/// The radio refuses an empty selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct NmeaSentences(u8);

impl NmeaSentences {
    /// No sentence.
    pub const NONE: Self = Self(0);

    /// Begin with no sentence.
    #[must_use]
    pub const fn new() -> Self {
        Self::NONE
    }

    /// Whether no sentence is selected.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether `sentence` is selected.
    #[must_use]
    pub const fn contains(self, sentence: NmeaSentence) -> bool {
        self.0 & sentence.bit() != 0
    }

    /// These sentences and `sentence`.
    #[must_use]
    pub const fn with(self, sentence: NmeaSentence) -> Self {
        Self(self.0 | sentence.bit())
    }

    /// These sentences without `sentence`.
    #[must_use]
    pub const fn without(self, sentence: NmeaSentence) -> Self {
        Self(self.0 & !sentence.bit())
    }

    /// Whether each sentence of [`NmeaSentence::ALL`] is selected.
    #[must_use]
    pub const fn to_flags(self) -> [bool; 6] {
        [
            self.contains(NmeaSentence::Gga),
            self.contains(NmeaSentence::Gll),
            self.contains(NmeaSentence::Gsa),
            self.contains(NmeaSentence::Gsv),
            self.contains(NmeaSentence::Rmc),
            self.contains(NmeaSentence::Vtg),
        ]
    }

    /// Select the sentences of [`NmeaSentence::ALL`] whose flag is set.
    #[must_use]
    pub const fn from_flags([gga, gll, gsa, gsv, rmc, vtg]: [bool; 6]) -> Self {
        let selections = [
            (gga, NmeaSentence::Gga),
            (gll, NmeaSentence::Gll),
            (gsa, NmeaSentence::Gsa),
            (gsv, NmeaSentence::Gsv),
            (rmc, NmeaSentence::Rmc),
            (vtg, NmeaSentence::Vtg),
        ];
        let mut set = Self::NONE;
        let mut remaining: &[(bool, NmeaSentence)] = &selections;
        while let [(selected, sentence), rest @ ..] = remaining {
            if *selected {
                set = set.with(*sentence);
            }
            remaining = rest;
        }
        set
    }

    /// The selected sentences in the order of [`NmeaSentence::ALL`].
    #[must_use]
    pub const fn iter(self) -> NmeaSentenceIter {
        NmeaSentenceIter { remaining: self }
    }
}

/// The sentences of a [`NmeaSentences`], made by [`NmeaSentences::iter`].
#[derive(Debug, Clone)]
pub struct NmeaSentenceIter {
    remaining: NmeaSentences,
}

impl Iterator for NmeaSentenceIter {
    type Item = NmeaSentence;
    fn next(&mut self) -> Option<Self::Item> {
        let sentence = NmeaSentence::ALL
            .into_iter()
            .find(|sentence| self.remaining.contains(*sentence))?;
        self.remaining = self.remaining.without(sentence);
        Some(sentence)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl DoubleEndedIterator for NmeaSentenceIter {
    fn next_back(&mut self) -> Option<Self::Item> {
        let sentence = NmeaSentence::ALL
            .into_iter()
            .rev()
            .find(|sentence| self.remaining.contains(*sentence))?;
        self.remaining = self.remaining.without(sentence);
        Some(sentence)
    }
}

impl ExactSizeIterator for NmeaSentenceIter {
    fn len(&self) -> usize {
        self.remaining
            .to_flags()
            .into_iter()
            .filter(|enabled| *enabled)
            .count()
    }
}

impl std::iter::FusedIterator for NmeaSentenceIter {}

impl IntoIterator for NmeaSentences {
    type Item = NmeaSentence;
    type IntoIter = NmeaSentenceIter;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for &NmeaSentences {
    type Item = NmeaSentence;
    type IntoIter = NmeaSentenceIter;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl Extend<NmeaSentence> for NmeaSentences {
    fn extend<I: IntoIterator<Item = NmeaSentence>>(&mut self, sentences: I) {
        for sentence in sentences {
            *self = self.with(sentence);
        }
    }
}

impl From<[bool; 6]> for NmeaSentences {
    fn from(flags: [bool; 6]) -> Self {
        Self::from_flags(flags)
    }
}

impl From<NmeaSentences> for [bool; 6] {
    fn from(sentences: NmeaSentences) -> Self {
        sentences.to_flags()
    }
}

impl std::ops::BitOr for NmeaSentences {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitAnd for NmeaSentences {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

impl std::ops::BitXor for NmeaSentences {
    type Output = Self;
    fn bitxor(self, rhs: Self) -> Self {
        Self(self.0 ^ rhs.0)
    }
}

impl std::ops::Not for NmeaSentences {
    type Output = Self;
    fn not(self) -> Self {
        Self(!self.0 & 0x3F)
    }
}

impl std::ops::BitOrAssign for NmeaSentences {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = *self | rhs;
    }
}

impl std::ops::BitAndAssign for NmeaSentences {
    fn bitand_assign(&mut self, rhs: Self) {
        *self = *self & rhs;
    }
}

impl std::ops::BitXorAssign for NmeaSentences {
    fn bitxor_assign(&mut self, rhs: Self) {
        *self = *self ^ rhs;
    }
}

impl FromIterator<NmeaSentence> for NmeaSentences {
    fn from_iter<I: IntoIterator<Item = NmeaSentence>>(sentences: I) -> Self {
        let mut selected = Self::new();
        selected.extend(sentences);
        selected
    }
}

impl fmt::Display for NmeaSentences {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let enabled: Vec<&str> = self.iter().map(NmeaSentence::as_str).collect();
        if enabled.is_empty() {
            formatter.write_str("none")
        } else {
            formatter.write_str(&enabled.join(","))
        }
    }
}

/// Whether the GPS receiver is on, and whether its data goes to the computer
/// (`GP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GpsSettings {
    /// Whether the receiver is on (Menu 400).
    pub gps_enabled: bool,
    /// Whether its sentences go to the computer (Menu 403), on the port of
    /// Menu 982.
    pub pc_output: bool,
}

impl fmt::Display for GpsSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "GPS {}, PC output {}",
            if self.gps_enabled { "on" } else { "off" },
            if self.pc_output { "on" } else { "off" }
        )
    }
}

/// What the TNC does, as the radio reports it (`TN`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TncMode {
    /// It is off (`0`).
    Off,
    /// APRS (`1`): the radio receives and transmits packets itself.
    Aprs,
    /// KISS (`2`): a program on the computer receives and transmits packets as KISS
    /// frames.
    Kiss,
    /// Another number, for which this crate has no name.
    Unnamed(UnnamedTncMode),
}

unnamed_wire_value!(
    /// A number above 2 for the TNC, for which this crate has no name.
    UnnamedTncMode, [0..=2]
);

impl From<u8> for TncMode {
    fn from(value: u8) -> Self {
        match value {
            0 => Self::Off,
            1 => Self::Aprs,
            2 => Self::Kiss,
            other => Self::Unnamed(UnnamedTncMode(other)),
        }
    }
}

impl From<TncMode> for u8 {
    fn from(value: TncMode) -> Self {
        match value {
            TncMode::Off => 0,
            TncMode::Aprs => 1,
            TncMode::Kiss => 2,
            TncMode::Unnamed(raw) => raw.get(),
        }
    }
}

impl From<SelectableTncMode> for TncMode {
    fn from(mode: SelectableTncMode) -> Self {
        match mode {
            SelectableTncMode::Off => Self::Off,
            SelectableTncMode::Aprs => Self::Aprs,
        }
    }
}

impl fmt::Display for TncMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => formatter.write_str("off"),
            Self::Aprs => formatter.write_str("APRS"),
            Self::Kiss => formatter.write_str("KISS"),
            Self::Unnamed(value) => write!(formatter, "unnamed value {value}"),
        }
    }
}

/// A mode of the TNC for [`Radio::set_tnc_mode`](crate::Radio::set_tnc_mode),
/// which says what the radio does in each.
///
/// KISS mode has methods of its own, because one port of the radio carries
/// packets then and no commands:
/// [`Radio::enter_kiss`](crate::Radio::enter_kiss) for this port and
/// [`Radio::start_kiss_on_other_port`](crate::Radio::start_kiss_on_other_port)
/// for another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectableTncMode {
    /// Off (`0`).
    Off,
    /// APRS (`1`).
    Aprs,
}

impl SelectableTncMode {
    /// The number that the command carries.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Aprs => 1,
        }
    }
}

/// What the TNC does, and on which band (`TN`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TncState {
    /// What it does.
    pub mode: TncMode,
    /// The band on which it receives and transmits.
    pub data_band: crate::types::Band,
}

impl fmt::Display for TncState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} on band {}", self.mode, self.data_band)
    }
}

/// A date and a time of day, from which [`RealTimeClock::new`] makes a checked
/// one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClockComponents {
    /// The year, 2000 to 2099.
    pub year: u16,
    /// The month, 1 to 12.
    pub month: u8,
    /// The day of the month, from 1.
    pub day: u8,
    /// The hour, 0 to 23.
    pub hour: u8,
    /// The minute, 0 to 59.
    pub minute: u8,
    /// The second, 0 to 59.
    pub second: u8,
}

/// A date and a time of the radio's clock (`RT`), from 2000 to 2099.
///
/// The clock has no time zone: it shows the local time to which somebody has
/// set it.
///
/// ```
/// use kenwood_tmd750::types::{ClockComponents, RealTimeClock};
///
/// let noon = ClockComponents { year: 2026, month: 6, day: 1, hour: 12, minute: 0, second: 0 };
/// assert_eq!(RealTimeClock::new(noon)?.to_string(), "2026-06-01 12:00:00");
/// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
/// ```
///
/// [`Self::from_unix_time`] makes it from the clock of a computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RealTimeClock(ClockComponents);

impl RealTimeClock {
    /// The number of digits in a command: `YYMMDDHHMMSS`.
    pub const WIRE_DIGITS: usize = 12;

    /// Check a date and a time.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`], which names the first part
    /// that is wrong. A day that the month does not have is wrong as well.
    pub const fn new(components: ClockComponents) -> Result<Self, ValidationError> {
        let ClockComponents {
            year,
            month,
            day,
            hour,
            minute,
            second,
        } = components;
        if year < 2000 || year > 2099 {
            return Err(ValidationError::SettingOutOfRange {
                setting: SettingName::ClockYear,
                value: year as u64,
                max: 2099,
            });
        }
        if month < 1 || month > 12 {
            return Err(ValidationError::SettingOutOfRange {
                setting: SettingName::ClockMonth,
                value: month as u64,
                max: 12,
            });
        }
        let maximum_day = days_in_month(year, month);
        if day < 1 || day > maximum_day {
            return Err(ValidationError::SettingOutOfRange {
                setting: SettingName::ClockDay,
                value: day as u64,
                max: maximum_day as u64,
            });
        }
        if hour > 23 {
            return Err(ValidationError::SettingOutOfRange {
                setting: SettingName::ClockHour,
                value: hour as u64,
                max: 23,
            });
        }
        if minute > 59 {
            return Err(ValidationError::SettingOutOfRange {
                setting: SettingName::ClockMinute,
                value: minute as u64,
                max: 59,
            });
        }
        if second > 59 {
            return Err(ValidationError::SettingOutOfRange {
                setting: SettingName::ClockSecond,
                value: second as u64,
                max: 59,
            });
        }
        Ok(Self(components))
    }

    /// The date and the time so many seconds after 1970-01-01 00:00:00.
    ///
    /// The clock of a computer counts these seconds in UTC. Add the seconds by
    /// which the local time is ahead of UTC, and subtract those by which it is
    /// behind:
    ///
    /// ```
    /// use std::time::SystemTime;
    ///
    /// use kenwood_tmd750::types::RealTimeClock;
    ///
    /// let utc = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_secs();
    /// let four_hours_behind = RealTimeClock::from_unix_time(i64::try_from(utc)? - 4 * 3600)?;
    /// # let _ = four_hours_behind;
    /// assert_eq!(RealTimeClock::from_unix_time(1_780_315_200)?.to_string(), "2026-06-01 12:00:00");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::UnixTimeOutOfRange`] outside the years 2000 to
    /// 2099.
    pub fn from_unix_time(seconds: i64) -> Result<Self, ValidationError> {
        let mut days = (2000..2100)
            .flat_map(|year| (1..=12).map(move |month| (year, month)))
            .flat_map(|(year, month)| {
                (1..=days_in_month(year, month)).map(move |day| (year, month, day))
            });
        let (year, month, day) = usize::try_from(seconds.div_euclid(DAY) - DAYS_FROM_1970_TO_2000)
            .ok()
            .and_then(|day| days.nth(day))
            .ok_or(ValidationError::UnixTimeOutOfRange { seconds })?;
        let time = seconds.rem_euclid(DAY);
        let part = |value: i64| {
            u8::try_from(value).unwrap_or_else(|_| unreachable!("no part of a time is above 59"))
        };
        Self::new(ClockComponents {
            year,
            month,
            day,
            hour: part(time / 3600),
            minute: part(time / 60 % 60),
            second: part(time % 60),
        })
    }

    /// The seconds from 1970-01-01 00:00:00 to this date and time, from which
    /// [`Self::from_unix_time`] makes it again.
    ///
    /// Two clocks are compared with it:
    ///
    /// ```
    /// use kenwood_tmd750::types::RealTimeClock;
    ///
    /// let computer = RealTimeClock::from_unix_time(1_780_315_200)?;
    /// let radio = RealTimeClock::from_wire_str("260601115848")?;
    /// assert_eq!(computer.to_unix_time() - radio.to_unix_time(), 72);
    /// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
    /// ```
    #[must_use]
    pub fn to_unix_time(self) -> i64 {
        DAYS_FROM_1970_TO_2000 * DAY + i64::from(self.seconds_since_2000())
    }

    /// Read the twelve digits of a command.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidWireDigits`] for anything but twelve
    /// digits, and the error of [`Self::new`].
    pub fn from_wire_str(text: &str) -> Result<Self, ValidationError> {
        if text.len() != Self::WIRE_DIGITS || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(ValidationError::InvalidWireDigits {
                text: text.to_owned(),
                digits: Self::WIRE_DIGITS,
            });
        }
        let mut pairs = text.as_bytes().as_chunks::<2>().0.iter().map(|pair| {
            pair.iter()
                .fold(0_u8, |value, byte| value * 10 + (byte - b'0'))
        });
        let mut next = || pairs.next().unwrap_or_default();
        let year = 2000 + u16::from(next());
        let (month, day, hour, minute, second) = (next(), next(), next(), next(), next());
        Self::new(ClockComponents {
            year,
            month,
            day,
            hour,
            minute,
            second,
        })
    }

    /// The twelve digits for a command.
    #[must_use]
    pub fn to_wire_string(self) -> String {
        format!(
            "{:02}{:02}{:02}{:02}{:02}{:02}",
            self.0.year - 2000,
            self.0.month,
            self.0.day,
            self.0.hour,
            self.0.minute,
            self.0.second
        )
    }

    /// The parts of the date and the time.
    #[must_use]
    pub const fn components(self) -> ClockComponents {
        self.0
    }

    /// Seconds from 2000-01-01 00:00:00 to this time.
    pub(crate) fn seconds_since_2000(self) -> u32 {
        let ClockComponents {
            year,
            month,
            day,
            hour,
            minute,
            second,
        } = self.0;
        let years = u32::from(year - 2000);
        let earlier_months: u32 = (1..month)
            .map(|earlier| u32::from(days_in_month(year, earlier)))
            .sum();
        let days = years * 365 + years.div_ceil(4) + earlier_months + u32::from(day - 1);
        ((days * 24 + u32::from(hour)) * 60 + u32::from(minute)) * 60 + u32::from(second)
    }
}

/// The seconds of a day.
const DAY: i64 = 24 * 60 * 60;
/// The days from 1970-01-01 to 2000-01-01.
const DAYS_FROM_1970_TO_2000: i64 = 10_957;

/// The days in `month`. From 2000 to 2099 every fourth year is a leap year.
const fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        2 if year.is_multiple_of(4) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl fmt::Display for RealTimeClock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.0.year, self.0.month, self.0.day, self.0.hour, self.0.minute, self.0.second
        )
    }
}

/// The serial number and the model code that the radio reports (`AE`).
///
/// The manuals do not explain the model code. A radio for North America reports
/// `K01`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SerialInformation {
    serial_number: String,
    model_code: String,
}

impl SerialInformation {
    /// The length of the serial number.
    pub const SERIAL_LEN: usize = 8;
    /// The length of the model code.
    pub const MODEL_CODE_LEN: usize = 3;

    /// Check both texts.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidSerialText`] for a text of another length,
    /// and for a space or a character that is not printable ASCII.
    pub fn new(serial_number: &str, model_code: &str) -> Result<Self, ValidationError> {
        let valid = |text: &str, len: usize| {
            text.len() == len && text.bytes().all(|byte| byte.is_ascii_graphic())
        };
        if !valid(serial_number, Self::SERIAL_LEN) {
            return Err(ValidationError::InvalidSerialText {
                text: serial_number.to_owned(),
            });
        }
        if !valid(model_code, Self::MODEL_CODE_LEN) {
            return Err(ValidationError::InvalidSerialText {
                text: model_code.to_owned(),
            });
        }
        Ok(Self {
            serial_number: serial_number.to_owned(),
            model_code: model_code.to_owned(),
        })
    }

    /// The serial number, eight characters.
    #[must_use]
    pub fn serial_number(&self) -> &str {
        &self.serial_number
    }

    /// The model code, three characters.
    #[must_use]
    pub fn model_code(&self) -> &str {
        &self.model_code
    }
}

impl fmt::Display for SerialInformation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} ({})", self.serial_number, self.model_code)
    }
}

/// What [`Radio::reset`](crate::Radio::reset) puts back to its defaults (`SR`).
///
/// | | VFO | Partial | Full |
/// |---|---|---|---|
/// | The VFO and its settings | yes | yes | yes |
/// | Menu settings and callsigns | no | yes | yes |
/// | Memory channels, DTMF memories | no | no | yes |
/// | Repeater list, hotspot list, clock | no | no | no |
///
/// This is what the Startup Guide says. The radio has a fourth kind, PM Reset
/// (Menu 999), which no command starts.
/// [`Configuration::reset_profile`](crate::Configuration::reset_profile) does
/// the same for one profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResetKind {
    /// VFO reset (`0`).
    Vfo = 0,
    /// Partial reset (`1`).
    Partial = 1,
    /// Full reset (`2`).
    Full = 2,
}

impl ResetKind {
    /// The number that the command carries.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self as u8
    }
}

impl fmt::Display for ResetKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Vfo => "VFO reset",
            Self::Partial => "partial reset",
            Self::Full => "full reset",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn bounded_settings_reject_the_first_value_past_their_domain() -> TestResult {
        assert_eq!(PowerLevel::try_from(2)?, PowerLevel::Low);
        assert!(PowerLevel::try_from(3).is_err());
        assert_eq!(SquelchLevel::new(31)?.as_raw(), 31);
        assert!(SquelchLevel::new(32).is_err());
        assert_eq!(VolumeLevel::new(200)?.as_raw(), VolumeLevel::MAX);
        assert_eq!(VolumeLevel::new(0)?, VolumeLevel::MIN);
        assert!(VolumeLevel::new(201).is_err());
        assert_eq!(AmHighCut::try_from(3)?.to_string(), "7.5 kHz");
        assert!(AmHighCut::try_from(4).is_err());
        assert_eq!(VoxDelay::new(6)?.as_milliseconds(), 3000);
        assert_eq!(VoxDelay::new(1)?.to_string(), "500 ms");
        assert!(VoxDelay::new(7).is_err());
        assert_eq!(VoxGain::new(9)?.as_raw(), 9);
        assert!(VoxGain::new(10).is_err());
        assert_eq!(BacklightControl::new(3)?.as_raw(), 3);
        assert!(BacklightControl::new(4).is_err());
        assert_eq!(BandDisplay::try_from(1)?, BandDisplay::Single);
        assert!(BandDisplay::try_from(2).is_err());
        assert_eq!(MyPositionSelection::new(5)?.to_string(), "My Position 5");
        assert_eq!(MyPositionSelection::GPS.to_string(), "GPS");
        assert!(MyPositionSelection::new(6).is_err());
        assert_eq!(DstarSlot::new(6)?.to_string(), "MY6");
        assert!(DstarSlot::new(0).is_err());
        assert!(DstarSlot::new(7).is_err());
        assert_eq!(PacketDataRate::try_from(1)?, PacketDataRate::Bps9600);
        assert!(PacketDataRate::try_from(2).is_err());
        assert_eq!(BeaconMethod::try_from(3)?, BeaconMethod::SmartBeaconing);
        assert!(BeaconMethod::try_from(4).is_err());
        assert_eq!(SMeterReading::new(9).to_string(), "S9");
        assert_eq!(VoxMode::from(3), VoxMode::Unnamed(UnnamedVoxMode(3)));
        assert_eq!(u8::from(VoxMode::Unnamed(UnnamedVoxMode(3))), 3);
        for (raw, mode, label) in [
            (0, SelectableVoxMode::Off, "off"),
            (1, SelectableVoxMode::Audio, "on (AF)"),
            (2, SelectableVoxMode::Data, "on (Data)"),
        ] {
            assert_eq!(mode.as_raw(), raw, "{mode:?}");
            assert_eq!(VoxMode::from(raw), VoxMode::from(mode), "{mode:?}");
            assert_eq!(u8::from(VoxMode::from(mode)), raw, "{mode:?}");
            assert_eq!(mode.to_string(), label, "{mode:?}");
        }
        assert_eq!(
            [ResetKind::Vfo, ResetKind::Partial, ResetKind::Full].map(ResetKind::as_raw),
            [0, 1, 2]
        );
        assert_eq!(TncMode::from(1), TncMode::Aprs);
        assert_eq!(TncMode::from(2), TncMode::Kiss);
        assert_eq!(TncMode::from(3), TncMode::Unnamed(UnnamedTncMode(3)));
        assert_eq!(u8::from(TncMode::Kiss), 2);
        assert_eq!(u8::from(TncMode::Off), 0);
        for mode in [SelectableTncMode::Off, SelectableTncMode::Aprs] {
            assert_eq!(u8::from(TncMode::from(mode)), mode.as_raw(), "{mode:?}");
        }
        Ok(())
    }

    #[test]
    fn callsign_entries_bound_both_fields() -> TestResult {
        let entry = DstarCallsignEntry::new(
            DstarSlot::new(1)?,
            DstarCallsignText {
                callsign: "".into(),
                memo: "".into(),
            },
        )?;
        assert_eq!(entry.to_string(), "MY1 unset");
        let entry = DstarCallsignEntry::new(
            DstarSlot::new(2)?,
            DstarCallsignText {
                callsign: "W1AW".into(),
                memo: "D750".into(),
            },
        )?;
        assert_eq!(entry.to_string(), "MY2 W1AW (D750)");
        assert!(
            DstarCallsignEntry::new(
                DstarSlot::new(1)?,
                DstarCallsignText {
                    callsign: "W1AWW1AWW".into(),
                    memo: "".into()
                }
            )
            .is_err()
        );
        assert!(
            DstarCallsignEntry::new(
                DstarSlot::new(1)?,
                DstarCallsignText {
                    callsign: "W1AW".into(),
                    memo: "D750A".into()
                }
            )
            .is_err()
        );
        assert!(
            DstarCallsignEntry::new(
                DstarSlot::new(1)?,
                DstarCallsignText {
                    callsign: "W1\rAW".into(),
                    memo: "".into()
                }
            )
            .is_err()
        );
        let unset = DstarCallsignEntry::empty(DstarSlot::new(3)?);
        assert_eq!(
            unset,
            DstarCallsignEntry::new(
                DstarSlot::new(3)?,
                DstarCallsignText {
                    callsign: "".into(),
                    memo: "".into()
                }
            )?
        );
        assert!(!unset.is_set());
        assert!(
            DstarCallsignEntry::new(
                DstarSlot::new(3)?,
                DstarCallsignText {
                    callsign: "W1AW".into(),
                    memo: "".into()
                }
            )?
            .is_set()
        );
        assert!(
            !DstarCallsignEntry::new(
                DstarSlot::new(3)?,
                DstarCallsignText {
                    callsign: "".into(),
                    memo: "MEMO".into()
                }
            )?
            .is_set()
        );
        Ok(())
    }

    #[test]
    fn named_callsign_fields_transfer_owned_text_and_reject_command_delimiters() -> TestResult {
        let callsign = String::from("W1AW");
        let memo = String::from("TEST");
        let callsign_allocation = callsign.as_ptr();
        let memo_allocation = memo.as_ptr();
        let entry = DstarCallsignEntry::new(
            DstarSlot::new(1)?,
            DstarCallsignText {
                callsign: callsign.into(),
                memo: memo.into(),
            },
        )?;
        assert_eq!(entry.callsign().as_ptr(), callsign_allocation);
        assert_eq!(entry.memo().as_ptr(), memo_allocation);
        for (callsign, memo) in [
            ("W1\rAW", ""),
            ("w1aw", ""),
            ("W1AW-9", ""),
            ("W1AW", "T,ST"),
            ("W1AW", "12345"),
            ("W1AW", "é"),
        ] {
            let result = DstarCallsignEntry::new(
                DstarSlot::new(1)?,
                DstarCallsignText {
                    callsign: callsign.to_owned().into(),
                    memo: memo.to_owned().into(),
                },
            );
            assert!(
                matches!(result, Err(ValidationError::InvalidCallsignText { .. })),
                "{result:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn aprs_callsign_accepts_the_radio_domain_and_rejects_the_rest() -> TestResult {
        for text in ["NOCALL", "AB1CDE", "A", "AB1CD", "AB1CDE-1", "AB1CDE-15"] {
            let callsign = AprsCallsign::new(text)?;
            assert_eq!(callsign.as_str(), text);
            assert_eq!(callsign.to_string(), text);
        }
        assert_eq!(
            AprsCallsign::new("AB1CDE-15")?.as_str().len(),
            AprsCallsign::MAX_LEN
        );
        for text in [
            "",
            "ab1cde",
            "ABCDEFG",
            "AB1CDE-0",
            "AB1CDE-16",
            "AB1CDE-",
            "AB1CDE-05",
            "AB1-CDE",
        ] {
            assert!(AprsCallsign::new(text).is_err(), "{text} must be rejected");
        }
        Ok(())
    }

    #[test]
    fn vox_delay_table_matches_the_index_lookup() -> TestResult {
        for (index, milliseconds) in VoxDelay::MILLISECONDS.into_iter().enumerate() {
            let delay = VoxDelay::new(u8::try_from(index)?)?;
            assert_eq!(delay.as_milliseconds(), milliseconds);
        }
        Ok(())
    }

    #[test]
    fn sentences_and_gps_settings_display_their_flags() {
        let sentences = NmeaSentences::from_flags([true, false, false, false, true, false]);
        assert_eq!(sentences.to_string(), "GGA,RMC");
        assert_eq!(NmeaSentences::default().to_string(), "none");
        assert_eq!(
            sentences.to_flags(),
            [true, false, false, false, true, false]
        );
        assert!(sentences.contains(NmeaSentence::Rmc));
        assert!(!sentences.contains(NmeaSentence::Vtg));
        assert_eq!(
            sentences
                .with(NmeaSentence::Vtg)
                .without(NmeaSentence::Gga)
                .to_string(),
            "RMC,VTG"
        );
        let collected: NmeaSentences = [NmeaSentence::Gsv, NmeaSentence::Gga].into_iter().collect();
        assert_eq!(
            collected.iter().collect::<Vec<_>>(),
            [NmeaSentence::Gga, NmeaSentence::Gsv]
        );
        assert_eq!(NmeaSentence::Vtg.to_string(), "VTG");
        let gps = GpsSettings {
            gps_enabled: true,
            pc_output: false,
        };
        assert_eq!(gps.to_string(), "GPS on, PC output off");
    }

    #[test]
    fn sentence_sets_preserve_selection_through_standard_collection_interfaces() {
        let mut selected = NmeaSentences::new();
        selected.extend([NmeaSentence::Rmc, NmeaSentence::Gga, NmeaSentence::Rmc]);
        let mut iter = (&selected).into_iter();
        assert_eq!(iter.len(), 2);
        assert_eq!(iter.next_back(), Some(NmeaSentence::Rmc));
        assert_eq!(iter.next(), Some(NmeaSentence::Gga));
        assert_eq!(iter.len(), 0);
        assert_eq!(iter.next(), None);
        let complement = !selected;
        assert_eq!(complement.into_iter().count(), 4);
        assert_eq!(selected & complement, NmeaSentences::new());
        assert!((selected & complement).is_empty(), "{selected}");
        assert!(!selected.is_empty(), "{selected}");
        assert_eq!(
            (selected | complement).into_iter().collect::<Vec<_>>(),
            NmeaSentence::ALL
        );
        assert_eq!((selected ^ complement).into_iter().count(), 6);
        assert_eq!(NmeaSentences::from(<[bool; 6]>::from(selected)), selected);
    }

    #[test]
    fn clock_construction_checks_the_full_calendar_and_protects_serialization() -> TestResult {
        let valid = ClockComponents {
            year: 2024,
            month: 2,
            day: 29,
            hour: 23,
            minute: 59,
            second: 59,
        };
        let clock = RealTimeClock::new(valid)?;
        assert_eq!(clock.to_wire_string(), "240229235959");
        let mut changed = clock.components();
        changed.year = 1999;
        changed.month = 1;
        changed.day = 1;
        assert!(matches!(
            RealTimeClock::new(changed),
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::ClockYear,
                ..
            })
        ));
        changed.year = 2100;
        assert!(matches!(
            RealTimeClock::new(changed),
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::ClockYear,
                ..
            })
        ));
        assert_eq!(
            clock.components(),
            valid,
            "changing a projection cannot mutate the checked clock"
        );
        for text in ["230229000000", "240230000000", "240431000000"] {
            assert!(
                matches!(
                    RealTimeClock::from_wire_str(text),
                    Err(ValidationError::SettingOutOfRange {
                        setting: SettingName::ClockDay,
                        ..
                    })
                ),
                "{text}"
            );
        }
        Ok(())
    }

    #[test]
    fn clock_counts_seconds_across_months_years_and_leap_days() -> TestResult {
        for (text, seconds) in [
            ("000101000000", 0),
            ("000301000000", 5_184_000),
            ("010101000000", 31_622_400),
            ("240229235959", 762_566_399),
            ("240301000000", 762_566_400),
            ("261231235959", 852_076_799),
            ("270101000000", 852_076_800),
            ("991231235959", 3_155_759_999),
        ] {
            assert_eq!(
                RealTimeClock::from_wire_str(text)?.seconds_since_2000(),
                seconds,
                "{text}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_unix_time_becomes_a_date_and_a_time_of_the_century() -> TestResult {
        for (seconds, text) in [
            (946_684_800, "2000-01-01 00:00:00"),
            (951_782_399, "2000-02-28 23:59:59"),
            (951_782_400, "2000-02-29 00:00:00"),
            (951_868_800, "2000-03-01 00:00:00"),
            (1_234_567_890, "2009-02-13 23:31:30"),
            (1_709_251_199, "2024-02-29 23:59:59"),
            (1_798_761_599, "2026-12-31 23:59:59"),
            (1_798_761_600, "2027-01-01 00:00:00"),
            (4_102_444_799, "2099-12-31 23:59:59"),
        ] {
            let clock = RealTimeClock::from_unix_time(seconds)?;
            assert_eq!(clock.to_string(), text, "{seconds}");
            assert_eq!(clock.to_unix_time(), seconds, "{text}");
        }
        for seconds in [946_684_799, 4_102_444_800, 0, -1, i64::MIN, i64::MAX] {
            let refused = RealTimeClock::from_unix_time(seconds);
            assert!(
                matches!(refused, Err(ValidationError::UnixTimeOutOfRange { seconds: named }) if named == seconds),
                "{seconds}: {refused:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn clock_round_trips_the_twelve_digit_field() -> TestResult {
        let clock = RealTimeClock::from_wire_str("260921003607")?;
        assert_eq!(clock.to_string(), "2026-09-21 00:36:07");
        assert_eq!(clock.to_wire_string(), "260921003607");
        for text in ["26092100360", "2609210036070", "26092100360x", ""] {
            assert!(
                matches!(
                    RealTimeClock::from_wire_str(text),
                    Err(ValidationError::InvalidWireDigits { .. })
                ),
                "{text:?}"
            );
        }
        for (text, setting) in [
            ("261321003607", SettingName::ClockMonth),
            ("260900003607", SettingName::ClockDay),
            ("260921243607", SettingName::ClockHour),
            ("260921006007", SettingName::ClockMinute),
            ("260921003660", SettingName::ClockSecond),
        ] {
            let result = RealTimeClock::from_wire_str(text);
            assert!(
                matches!(result, Err(ValidationError::SettingOutOfRange { setting: actual, .. }) if actual == setting),
                "{text:?}: {result:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn serial_information_requires_exact_lengths() -> TestResult {
        let info = SerialInformation::new("A1234567", "K01")?;
        assert_eq!(info.serial_number(), "A1234567");
        assert_eq!(info.model_code(), "K01");
        assert_eq!(info.to_string(), "A1234567 (K01)");
        assert!(SerialInformation::new("A123456", "K01").is_err());
        assert!(SerialInformation::new("A1234567", "K1").is_err());
        assert!(SerialInformation::new("A123 567", "K01").is_err());
        Ok(())
    }
}
