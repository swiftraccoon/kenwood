//! Values that the CAT commands of [`Radio`](crate::Radio) take and answer.
//!
//! | Command | Type | Menu |
//! |---------|------|------|
//! | `SQ` | [`SquelchLevel`] | |
//! | `AG` | [`AfGainLevel`] | |
//! | `SM` | [`SMeterReading`] | |
//! | `VM` | [`TuningMode`] | |
//! | `SH` | [`FilterWidthIndex`] | 120, 121, 122 |
//! | `BL` | [`BatteryLevel`] | 922 |
//! | `VG`, `VD` | [`VoxGain`], [`VoxDelay`] | 151, 152 |
//! | `AS` | [`PacketDataRate`] | 505 |
//! | `PT` | [`BeaconMode`] | 510 |
//! | `MS` | [`MyPositionSelection`] | 401 |
//! | `DS` | [`DstarSlot`] | |
//! | `BS` | [`AntennaInput`] | 104 |
//! | `DL` | [`BandMode`] | |
//! | `IO` | [`UsbAudioOutput`] | 102 |
//! | `GW` | [`DvGatewayMode`] | 650 |
//! | `TN` | [`TncState`] | |
//! | `GM` | [`GpsRadioMode`] | 403 |

use std::fmt;

use checked_newtype::{checked_integer_traits, forward_formats};

use crate::error::ValidationError;

/// Squelch of a band, 0 to 6: 0 is always open, 6 opens for the strongest
/// signals only.
///
/// On the radio: `[F]`, `[MONI]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SquelchLevel(u8);

impl SquelchLevel {
    /// Level 0, always open.
    pub const OPEN: Self = Self(0);
    /// Highest level.
    pub const MAX: u8 = 6;
    /// Number of levels.
    pub const COUNT: u8 = 7;

    /// Checks a level.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 6.
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > Self::MAX {
            Err(ValidationError::SettingOutOfRange {
                name: "squelch level",
                value,
                detail: "must be 0-6",
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The level.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(SquelchLevel, u8, as_raw, ValidationError);

impl fmt::Display for SquelchLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SQ{}", self.0)
    }
}

/// Volume, 0 (silent) to 200.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AfGainLevel(u8);

impl AfGainLevel {
    /// Volume 0, silent.
    pub const ZERO: Self = Self(0);
    /// Highest volume.
    pub const MAX: u8 = 200;

    /// Checks a volume.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 200.
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > Self::MAX {
            Err(ValidationError::SettingOutOfRange {
                name: "AF gain level",
                value,
                detail: "must be 0-200",
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The volume.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(AfGainLevel, u8, as_raw, ValidationError);
forward_formats!(AfGainLevel, as_raw: Display);

/// Strength of a received signal, 0 to 5. The numbers stand for S0, S1, S3, S5,
/// S7 and S9.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SMeterReading(u8);

impl SMeterReading {
    /// S0, no signal.
    pub const ZERO: Self = Self(0);
    /// Number of values.
    pub const COUNT: u8 = 6;

    /// Checks a number from the radio.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 5.
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > 5 {
            Err(ValidationError::SettingOutOfRange {
                name: "S-meter reading",
                value,
                detail: "must be 0-5",
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The number from the radio, 0 to 5.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }

    /// The strength as text, `S0` to `S9`.
    #[must_use]
    pub const fn s_unit(&self) -> &'static str {
        match self.0 {
            0 => "S0",
            1 => "S1",
            2 => "S3",
            3 => "S5",
            4 => "S7",
            5 => "S9",
            _ => "S?",
        }
    }

    /// The strength as a number: 0, 1, 3, 5, 7 or 9.
    #[must_use]
    pub const fn s_unit_value(&self) -> u8 {
        match self.0 {
            0 => 0,
            1 => 1,
            2 => 3,
            3 => 5,
            4 => 7,
            // `new` allows nothing above 5.
            _ => 9,
        }
    }
}

checked_integer_traits!(SMeterReading, u8, as_raw, ValidationError);

impl fmt::Display for SMeterReading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.s_unit())
    }
}

/// How a band chooses its frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TuningMode {
    /// VFO mode, `[VFO]`: any frequency of the range. Number 0.
    Vfo = 0,
    /// Memory mode, `[MR]`: a stored channel, that is a regular channel (0 to 999),
    /// a limit of a program scan or the priority channel. Number 1.
    Memory = 1,
    /// Call channel, `[CALL]`. A new TH-D75A has 146.520 and 446.000 MHz, a TH-D75E
    /// 145.500 and 433.500 MHz, all in FM. Number 2.
    Call = 2,
    /// DR mode: a repeater or hotspot of the D-STAR lists. Number 3.
    DStarRepeater = 3,
}

impl TuningMode {
    /// Number of modes.
    pub const COUNT: u8 = 4;

    /// All modes, in the order of their numbers.
    pub const ALL: [Self; Self::COUNT as usize] =
        [Self::Vfo, Self::Memory, Self::Call, Self::DStarRepeater];
}

impl fmt::Display for TuningMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vfo => f.write_str("VFO"),
            Self::Memory => f.write_str("Memory"),
            Self::Call => f.write_str("Call"),
            Self::DStarRepeater => f.write_str("DR"),
        }
    }
}

impl TryFrom<u8> for TuningMode {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Vfo),
            1 => Ok(Self::Memory),
            2 => Ok(Self::Call),
            3 => Ok(Self::DStarRepeater),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "tuning mode",
                value,
                detail: "must be 0-3",
            }),
        }
    }
}

impl From<TuningMode> for u8 {
    fn from(mode: TuningMode) -> Self {
        mode as Self
    }
}

/// Modes that have a receive filter of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterMode {
    /// LSB and USB (Menu 120). Number 0.
    Ssb = 0,
    /// CW (Menu 121). Number 1.
    Cw = 1,
    /// AM (Menu 122). Number 2.
    Am = 2,
}

impl FilterMode {
    /// Number of modes.
    pub const COUNT: u8 = 3;
}

impl fmt::Display for FilterMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ssb => f.write_str("SSB"),
            Self::Cw => f.write_str("CW"),
            Self::Am => f.write_str("AM"),
        }
    }
}

impl TryFrom<u8> for FilterMode {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Ssb),
            1 => Ok(Self::Cw),
            2 => Ok(Self::Am),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "filter mode",
                value,
                detail: "must be 0-2",
            }),
        }
    }
}

impl From<FilterMode> for u8 {
    fn from(mode: FilterMode) -> Self {
        mode as Self
    }
}

/// Charge of the battery (Menu 922).
///
/// A full battery KNB-75LA (7.4 V, 1820 mAh) lasts about 6 hours at `High`, 8
/// at `Medium`, 12 at `Low` and 15 at `ExtraLow`. This is for transmission,
/// reception and standby in the ratio 6:6:48, GPS off and battery saver on; GPS
/// takes about 10 % of the time. The case KBP-9 with six AAA cells lasts about
/// 3.5 hours at `Low`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BatteryLevel {
    /// Empty, red. Number 0.
    Empty = 0,
    /// One third, yellow. Number 1.
    OneThird = 1,
    /// Two thirds, green. Number 2.
    TwoThirds = 2,
    /// Full, green. Number 3.
    Full = 3,
    /// Charging over USB. Number 4.
    Charging = 4,
    /// Number 5. Its meaning is unknown.
    Unidentified5 = 5,
}

impl BatteryLevel {
    /// Number of values.
    pub const COUNT: u8 = 6;
}

impl fmt::Display for BatteryLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("Empty"),
            Self::OneThird => f.write_str("1/3"),
            Self::TwoThirds => f.write_str("2/3"),
            Self::Full => f.write_str("Full"),
            Self::Charging => f.write_str("Charging"),
            Self::Unidentified5 => f.write_str("State 5"),
        }
    }
}

impl TryFrom<u8> for BatteryLevel {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Empty),
            1 => Ok(Self::OneThird),
            2 => Ok(Self::TwoThirds),
            3 => Ok(Self::Full),
            4 => Ok(Self::Charging),
            5 => Ok(Self::Unidentified5),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "battery level",
                value,
                detail: "must be 0-5",
            }),
        }
    }
}

impl From<BatteryLevel> for u8 {
    fn from(level: BatteryLevel) -> Self {
        level as Self
    }
}

/// Sensitivity of VOX, 0 to 9 (Menu 151, default 4): 9 transmits even at a
/// quiet voice, 0 practically never.
///
/// VOX needs a headset: the speaker of the radio is too near to its microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VoxGain(u8);

impl VoxGain {
    /// Sensitivity 0.
    pub const ZERO: Self = Self(0);
    /// Highest sensitivity.
    pub const MAX: u8 = 9;

    /// Checks a sensitivity.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 9.
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > 9 {
            Err(ValidationError::SettingOutOfRange {
                name: "VOX gain",
                value,
                detail: "must be 0-9",
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The sensitivity.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(VoxGain, u8, as_raw, ValidationError);
forward_formats!(VoxGain, as_raw: Display);

/// How long VOX goes on transmitting after the voice stops (Menu 152, default
/// 500 ms).
///
/// It does not apply while `[PTT]` is pressed. With DCS on, the radio then also
/// sends the turn-off code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VoxDelay(u8);

impl VoxDelay {
    /// 250 ms. Number 0.
    pub const MS_250: Self = Self(0);
    /// 500 ms. Number 1.
    pub const MS_500: Self = Self(1);
    /// 750 ms. Number 2.
    pub const MS_750: Self = Self(2);
    /// 1000 ms. Number 3.
    pub const MS_1000: Self = Self(3);
    /// 1500 ms. Number 4.
    pub const MS_1500: Self = Self(4);
    /// 2000 ms. Number 5.
    pub const MS_2000: Self = Self(5);
    /// 3000 ms. Number 6.
    pub const MS_3000: Self = Self(6);
    /// Highest number.
    pub const MAX: u8 = 6;

    const MILLISECONDS: [u16; 7] = [250, 500, 750, 1000, 1500, 2000, 3000];

    /// The time for a number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 6.
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > Self::MAX {
            Err(ValidationError::SettingOutOfRange {
                name: "VOX delay",
                value,
                detail: "raw index must be 0-6",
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

    /// The time in ms.
    #[must_use]
    pub const fn as_milliseconds(self) -> u16 {
        let [
            delay_0,
            delay_1,
            delay_2,
            delay_3,
            delay_4,
            delay_5,
            delay_6,
        ] = Self::MILLISECONDS;
        match self.0 {
            0 => delay_0,
            1 => delay_1,
            2 => delay_2,
            3 => delay_3,
            4 => delay_4,
            5 => delay_5,
            6 => delay_6,
            _ => 0,
        }
    }
}

checked_integer_traits!(VoxDelay, u8, as_raw, ValidationError);

impl fmt::Display for VoxDelay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}ms", self.as_milliseconds())
    }
}

/// Speed of packet data, for APRS and KISS (Menu 505, default 1200 bps).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PacketDataRate {
    /// 1200 bps. Number 0.
    Bps1200 = 0,
    /// 9600 bps. Number 1.
    Bps9600 = 1,
}

impl PacketDataRate {
    /// Number of speeds.
    pub const COUNT: u8 = 2;
}

impl fmt::Display for PacketDataRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bps1200 => f.write_str("1200 bps"),
            Self::Bps9600 => f.write_str("9600 bps"),
        }
    }
}

impl TryFrom<u8> for PacketDataRate {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Bps1200),
            1 => Ok(Self::Bps9600),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "packet data rate",
                value,
                detail: "must be 0-1: 1200/9600 bps",
            }),
        }
    }
}

impl From<PacketDataRate> for u8 {
    fn from(data_rate: PacketDataRate) -> Self {
        data_rate as Self
    }
}

/// When the radio sends its APRS position (Menu 510, default `Auto`).
///
/// In all modes but `Manual` the radio sends it without a key press for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BeaconMode {
    /// At a key press only. Number 0.
    Manual = 0,
    /// After each transmission with `[PTT]`. Number 1.
    Ptt = 1,
    /// At the interval in Menu 511. Number 2.
    Auto = 2,
    /// At an interval that depends on speed and direction (Menus 530 to 535).
    /// Number 3.
    SmartBeaconing = 3,
}

impl BeaconMode {
    /// Number of modes.
    pub const COUNT: u8 = 4;
}

impl fmt::Display for BeaconMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Manual => f.write_str("Manual"),
            Self::Ptt => f.write_str("PTT"),
            Self::Auto => f.write_str("Auto"),
            Self::SmartBeaconing => f.write_str("SmartBeaconing"),
        }
    }
}

impl TryFrom<u8> for BeaconMode {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Manual),
            1 => Ok(Self::Ptt),
            2 => Ok(Self::Auto),
            3 => Ok(Self::SmartBeaconing),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "beacon mode",
                value,
                detail: "must be 0-3",
            }),
        }
    }
}

impl From<BeaconMode> for u8 {
    fn from(mode: BeaconMode) -> Self {
        mode as Self
    }
}

/// The position that the radio sends (Menu 401, default GPS): 0 for GPS, 1 to 5
/// for a stored position.
///
/// The memory of the radio counts otherwise: 0 to 4 for a stored position and 5
/// for GPS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MyPositionSelection(u8);

impl MyPositionSelection {
    /// Number of values.
    pub const COUNT: u8 = 6;

    /// Checks a number of the command `MS`.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 5.
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value > 5 {
            Err(ValidationError::SettingOutOfRange {
                name: "My Position selection",
                value,
                detail: "must be 0-5",
            })
        } else {
            Ok(Self(value))
        }
    }

    /// Reads the stored number (`gps.MyPositionSelect` at `0x11C0`).
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 5.
    pub const fn from_mcp_byte(value: u8) -> Result<Self, ValidationError> {
        match value {
            0..=4 => Ok(Self(value + 1)),
            5 => Ok(Self(0)),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "gps.MyPositionSelect",
                value,
                detail: "expected a saved position index (0-4) or GPS (5)",
            }),
        }
    }

    /// The stored number.
    #[must_use]
    pub const fn as_mcp_byte(self) -> u8 {
        match self.0 {
            0 => 5,
            position => position - 1,
        }
    }

    /// The number of the command `MS`.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(MyPositionSelection, u8, as_raw, ValidationError);
forward_formats!(MyPositionSelection, as_raw: Display);

/// Number of one of the six own callsigns for D-STAR, 1 to 6 (Menu 610): `DS`
/// chooses the one that the radio transmits, `DC` reads and writes one.
///
/// It prints as `MY1` to `MY6`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DstarSlot(u8);

impl DstarSlot {
    /// First callsign.
    pub const MIN: u8 = 1;
    /// Last callsign.
    pub const MAX: u8 = 6;

    /// Checks a number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] unless `value` is 1 to 6.
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value == 0 || value > 6 {
            Err(ValidationError::SettingOutOfRange {
                name: "D-STAR slot",
                value,
                detail: "must be 1-6",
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

checked_integer_traits!(DstarSlot, u8, as_raw, ValidationError);

impl fmt::Display for DstarSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MY{}", self.0)
    }
}

/// Antenna for medium and short wave (Menu 104, default the bar antenna).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AntennaInput {
    /// The antenna connector. Number 0.
    Connector,
    /// The bar antenna inside the radio. Number 1.
    InternalBar,
}

impl AntennaInput {
    /// The number of the command `BS`.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        match self {
            Self::Connector => 0,
            Self::InternalBar => 1,
        }
    }
}

impl From<AntennaInput> for u8 {
    fn from(input: AntennaInput) -> Self {
        input.as_raw()
    }
}

impl fmt::Display for AntennaInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connector => f.write_str("ANT connector"),
            Self::InternalBar => f.write_str("internal bar antenna"),
        }
    }
}

/// Whether the display shows both bands. `[F]`, `[A/B]` on the radio changes
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BandMode {
    /// Both bands. Number 0.
    Dual,
    /// The operation band only. Number 1.
    Single,
}

impl BandMode {
    /// The number of the command `DL`.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        match self {
            Self::Dual => 0,
            Self::Single => 1,
        }
    }
}

impl TryFrom<u8> for BandMode {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Dual),
            1 => Ok(Self::Single),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "band mode",
                value,
                detail: "must be 0 (dual) or 1 (single)",
            }),
        }
    }
}

impl From<BandMode> for u8 {
    fn from(mode: BandMode) -> Self {
        mode.as_raw()
    }
}

impl fmt::Display for BandMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dual => f.write_str("Dual Band"),
            Self::Single => f.write_str("Single Band"),
        }
    }
}

/// Signal that the radio sends to a computer over USB (Menu 102, default
/// `Audio`).
///
/// IF and Detect are signals of Band B for the software on the computer. They
/// need the display of Band B alone ([`BandMode::Single`]); Band A, the beeps
/// and the voice guidance are then silent. KISS mode excludes both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UsbAudioOutput {
    /// The received audio. Number 0.
    Audio = 0,
    /// The intermediate frequency around 12 kHz, 15 kHz wide, in AM, LSB, USB and
    /// CW. Number 1.
    IntermediateFrequency = 1,
    /// The signal of the detector. Not in DV. Number 2.
    Detect = 2,
}

impl UsbAudioOutput {
    /// Number of signals.
    pub const COUNT: u8 = 3;
}

impl fmt::Display for UsbAudioOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Audio => f.write_str("Audio"),
            Self::IntermediateFrequency => f.write_str("Intermediate Frequency"),
            Self::Detect => f.write_str("Detect"),
        }
    }
}

impl TryFrom<u8> for UsbAudioOutput {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Audio),
            1 => Ok(Self::IntermediateFrequency),
            2 => Ok(Self::Detect),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "detect output mode",
                value,
                detail: "must be 0-2",
            }),
        }
    }
}

impl From<UsbAudioOutput> for u8 {
    fn from(mode: UsbAudioOutput) -> Self {
        mode as Self
    }
}

/// Whether the radio is a terminal for D-STAR reflectors (Menu 650, default
/// `Off`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DvGatewayMode {
    /// It is not. Number 0.
    Off = 0,
    /// Reflector Terminal Mode: a program on a computer or phone connects the
    /// radio, over USB or Bluetooth, with a reflector. Number 1.
    ReflectorTerminal = 1,
}

impl DvGatewayMode {
    /// Number of modes.
    pub const COUNT: u8 = 2;
}

impl fmt::Display for DvGatewayMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => f.write_str("Off"),
            Self::ReflectorTerminal => f.write_str("Reflector TERM"),
        }
    }
}

impl TryFrom<u8> for DvGatewayMode {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Off),
            1 => Ok(Self::ReflectorTerminal),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "DV gateway mode",
                value,
                detail: "must be 0-1",
            }),
        }
    }
}

impl From<DvGatewayMode> for u8 {
    fn from(mode: DvGatewayMode) -> Self {
        mode as Self
    }
}

/// What the TNC of the radio does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TncMode {
    /// Nothing. Number 0.
    Off = 0,
    /// The radio itself receives and sends APRS. The display shows `APRS 12`, or
    /// `APRS 96` at 9600 bps. Number 1.
    Aprs = 1,
    /// A program sends and receives packets with the KISS protocol, see
    /// [`radio::kiss`](crate::radio::kiss). The display shows `KISS 12`. Number 2.
    Kiss = 2,
    /// MMDVM protocol. Number 3. Whether firmware `1.03.AZM` accepts it is
    /// unverified.
    Mmdvm = 3,
}

impl TncMode {
    /// Number of modes.
    pub const COUNT: u8 = 4;
}

impl fmt::Display for TncMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => f.write_str("off"),
            Self::Aprs => f.write_str("APRS"),
            Self::Kiss => f.write_str("KISS"),
            Self::Mmdvm => f.write_str("MMDVM"),
        }
    }
}

impl TryFrom<u8> for TncMode {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Off),
            1 => Ok(Self::Aprs),
            2 => Ok(Self::Kiss),
            3 => Ok(Self::Mmdvm),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "TNC mode",
                value,
                detail: "must be 0-3",
            }),
        }
    }
}

impl From<TncMode> for u8 {
    fn from(mode: TncMode) -> Self {
        mode as Self
    }
}

/// The TNC modes in which the radio still answers commands.
///
/// [`Radio::enter_kiss`](crate::Radio::enter_kiss) and
/// [`Radio::enter_mmdvm`](crate::Radio::enter_mmdvm) enter the other two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TncControlMode {
    /// The TNC does nothing.
    Off,
    /// The radio itself receives and sends APRS.
    Aprs,
}

impl From<TncControlMode> for TncMode {
    fn from(mode: TncControlMode) -> Self {
        match mode {
            TncControlMode::Off => Self::Off,
            TncControlMode::Aprs => Self::Aprs,
        }
    }
}

/// Mode and band of the TNC: the answer to the command `TN`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TncState {
    /// What the TNC does.
    pub mode: TncMode,
    /// The band that it uses.
    pub data_band: crate::types::TncDataBand,
}

/// Width of a receive filter. The filters work on Band B.
///
/// | Number | SSB (Menu 120) | CW (Menu 121) | AM (Menu 122) |
/// |--------|----------------|---------------|---------------|
/// | 0 | 2.2 kHz | 0.3 kHz | 3.0 kHz |
/// | 1 | 2.4 kHz, default | 0.5 kHz | 4.5 kHz |
/// | 2 | 2.6 kHz | 1.0 kHz, default | 6.0 kHz, default |
/// | 3 | 2.8 kHz | 1.5 kHz | 7.5 kHz |
/// | 4 | 3.0 kHz | 2.0 kHz | |
///
/// For SSB and AM this is the upper limit; the lower limit is 200 Hz. The CW
/// filter lies around the pitch in Menu 170.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FilterWidthIndex {
    mode: FilterMode,
    index: u8,
}

impl FilterWidthIndex {
    /// Highest number for SSB and CW.
    const MAX_SSB_CW: u8 = 4;
    /// Highest number for AM.
    const MAX_AM: u8 = 3;

    /// Checks a number for a mode.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 4, for AM above 3.
    pub const fn new(mode: FilterMode, index: u8) -> Result<Self, ValidationError> {
        let max = match mode {
            FilterMode::Ssb | FilterMode::Cw => Self::MAX_SSB_CW,
            FilterMode::Am => Self::MAX_AM,
        };
        if index > max {
            Err(ValidationError::SettingOutOfRange {
                name: "filter width index",
                value: index,
                detail: match mode {
                    FilterMode::Ssb | FilterMode::Cw => "must be 0-4 for SSB/CW",
                    FilterMode::Am => "must be 0-3 for AM",
                },
            })
        } else {
            Ok(Self { mode, index })
        }
    }

    /// The mode of the filter.
    #[must_use]
    pub const fn mode(self) -> FilterMode {
        self.mode
    }

    /// The number in the table.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.index
    }
}

forward_formats!(FilterWidthIndex, as_raw: Display, Binary, Octal, LowerHex, UpperHex);

/// Whether the radio is a transceiver or only a GPS receiver (Menu 403, default
/// `Normal`).
///
/// The library only reads it. The command `GM 1` restarts the radio as a GPS
/// receiver: it then answers no command until the user switches it off and on
/// again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GpsRadioMode {
    /// A transceiver. Number 0.
    Normal = 0,
    /// A GPS receiver. Number 1.
    GpsReceiver = 1,
}

impl GpsRadioMode {
    /// Number of modes.
    pub const COUNT: u8 = 2;
}

impl TryFrom<u8> for GpsRadioMode {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Normal),
            1 => Ok(Self::GpsReceiver),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "GPS radio mode",
                value,
                detail: "must be 0-1",
            }),
        }
    }
}

impl From<GpsRadioMode> for u8 {
    fn from(mode: GpsRadioMode) -> Self {
        mode as Self
    }
}

impl fmt::Display for GpsRadioMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Normal => write!(f, "Normal"),
            Self::GpsReceiver => write!(f, "GPS Receiver"),
        }
    }
}

/// Size of the memory that a read can reach: the command has six hexadecimal
/// digits for the offset. The last byte of a read must lie below it.
pub const MEMORY_READ_WIRE_BOUND: u32 = 0x0100_0000;

/// Memory that a patched firmware 1.03 reads with the command `GM`.
///
/// There are two patches with the same command. The installed patch determines
/// which memory answers; the command does not name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemoryReadTarget {
    /// Patch `normal-gm-ddr-read`: the DDR memory, from address `0xC0000000`.
    DdrV103,
    /// Patch `normal-gm-nor-read`: the flash memory (NOR), from address
    /// `0x60000000`.
    ///
    /// The first 2 MiB were checked on a radio. The library refuses reads beyond
    /// them.
    LowNorV103,
}

impl MemoryReadTarget {
    /// First offset that the library does not read: `0x1000000` for DDR, `0x200000`
    /// for NOR.
    #[must_use]
    pub const fn bound(self) -> u32 {
        match self {
            Self::DdrV103 => MEMORY_READ_WIRE_BOUND,
            Self::LowNorV103 => 0x0020_0000,
        }
    }

    /// Name for logs and errors.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DdrV103 => "DDR V1.03",
            Self::LowNorV103 => "low NOR V1.03",
        }
    }
}

/// Offset of a memory read, 0 to `0xFFFFFF`, counted from the start of the
/// [`MemoryReadTarget`].
///
/// [`MemoryReader`](crate::radio::memory_read::MemoryReader) checks whether the
/// whole read lies in that memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MemoryReadOffset(u32);

impl MemoryReadOffset {
    /// Offset 0.
    pub const ZERO: Self = Self(0);
    /// Highest offset.
    pub const MAX: u32 = 0x00FF_FFFF;

    /// An offset known at compile time. The caller ensures that it is at most
    /// `0xFFFFFF`.
    pub(crate) const fn new_const(value: u32) -> Self {
        debug_assert!(
            value <= 0x00FF_FFFF,
            "compile-time memory-read offset exceeds the six-digit wire domain"
        );
        Self(value)
    }

    /// Checks an offset.
    ///
    /// # Errors
    ///
    /// [`ValidationError::MemoryParamOutOfRange`] above `0xFFFFFF`.
    pub const fn new(value: u32) -> Result<Self, ValidationError> {
        if value > Self::MAX {
            Err(ValidationError::MemoryParamOutOfRange {
                name: "memory-read offset",
                value,
                detail: "must be 0-0xFFFFFF",
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The offset.
    #[must_use]
    pub const fn as_raw(self) -> u32 {
        self.0
    }
}

checked_integer_traits!(MemoryReadOffset, u32, as_raw, ValidationError);

impl fmt::Display for MemoryReadOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:06X}", self.0)
    }
}

/// Number of bytes of a memory read, 1 to 256. The command sends 256 as `00`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReadLen(u8);

impl ReadLen {
    /// Most bytes of a read.
    pub const MAX: u16 = 256;

    /// Checks a number of bytes.
    ///
    /// # Errors
    ///
    /// [`ValidationError::MemoryParamOutOfRange`] for 0 and above 256.
    pub const fn new(value: u16) -> Result<Self, ValidationError> {
        if value == 0 || value > 256 {
            return Err(ValidationError::MemoryParamOutOfRange {
                name: "read length",
                value: value as u32,
                detail: "must be 1-256",
            });
        }
        // The mask turns 256 into 0, which is what the command sends.
        Ok(Self((value & 0xFF) as u8))
    }

    /// The number of bytes, 1 to 256.
    #[must_use]
    pub fn as_bytes(self) -> u16 {
        if self.0 == 0 { 256 } else { u16::from(self.0) }
    }

    /// The number as the command sends it: 0 for 256.
    #[must_use]
    pub const fn as_wire(self) -> u8 {
        self.0
    }
}

impl fmt::Display for ReadLen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02X}", self.as_wire())
    }
}

checked_integer_traits!(ReadLen, u16, as_bytes, ValidationError);

#[cfg(test)]
mod memread_param_tests {
    use super::{MEMORY_READ_WIRE_BOUND, MemoryReadOffset, MemoryReadTarget, ReadLen};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn offset_accepts_zero_and_max() -> TestResult {
        assert_eq!(MemoryReadOffset::new(0)?.as_raw(), 0);
        assert_eq!(MemoryReadOffset::new(0x00FF_FFFF)?.as_raw(), 0x00FF_FFFF);
        assert_eq!(MemoryReadOffset::MAX, 0x00FF_FFFF);
        assert_eq!(MemoryReadOffset::ZERO.as_raw(), 0);
        Ok(())
    }

    #[test]
    fn offset_rejects_above_24_bits() {
        let result = MemoryReadOffset::new(0x0100_0000);
        assert!(
            result.is_err(),
            "0x1000000 must be rejected, got {result:?}"
        );
    }

    #[test]
    fn offset_displays_as_six_hex_digits() -> TestResult {
        assert_eq!(format!("{}", MemoryReadOffset::new(0x17_D1BC)?), "17D1BC");
        assert_eq!(format!("{}", MemoryReadOffset::ZERO), "000000");
        Ok(())
    }

    #[test]
    fn numeric_memory_read_traits_preserve_logical_counts_and_format_flags() -> TestResult {
        let offset = MemoryReadOffset::try_from(0x00FF_FFFF)?;
        assert_eq!(u32::from(offset), 0x00FF_FFFF);
        assert_eq!(
            format!("{offset:#010X}"),
            format!("{:#010X}", 0x00FF_FFFF_u32)
        );
        assert_eq!(
            format!("{offset:#030b}"),
            format!("{:#030b}", 0x00FF_FFFF_u32)
        );
        let length = ReadLen::try_from(256)?;
        assert_eq!(u16::from(length), 256);
        assert_eq!(format!("{length:#08x}"), format!("{:#08x}", 256_u16));
        assert_eq!(format!("{length:#08o}"), format!("{:#08o}", 256_u16));
        assert_eq!(length.as_wire(), 0);
        assert!(MemoryReadOffset::try_from(0x0100_0000).is_err());
        assert!(ReadLen::try_from(0).is_err());
        assert!(ReadLen::try_from(257).is_err());
        Ok(())
    }

    #[test]
    fn read_len_wire_encoding() -> TestResult {
        assert_eq!(ReadLen::new(1)?.as_wire(), 1);
        assert_eq!(ReadLen::new(255)?.as_wire(), 255);
        // 256 is sent as 0.
        assert_eq!(ReadLen::new(256)?.as_wire(), 0);
        assert_eq!(ReadLen::new(256)?.as_bytes(), 256);
        assert_eq!(ReadLen::MAX, 256);
        Ok(())
    }

    #[test]
    fn read_len_rejects_zero_and_over_256() {
        let zero = ReadLen::new(0);
        assert!(zero.is_err(), "zero length must be rejected, got {zero:?}");
        let over = ReadLen::new(257);
        assert!(over.is_err(), "257 must be rejected, got {over:?}");
    }

    #[test]
    fn bound_is_one_past_max_offset() {
        assert_eq!(MEMORY_READ_WIRE_BOUND, MemoryReadOffset::MAX + 1);
    }

    #[test]
    fn memory_read_targets_have_distinct_qualified_bounds() {
        assert_eq!(MemoryReadTarget::DdrV103.bound(), MEMORY_READ_WIRE_BOUND);
        assert_eq!(MemoryReadTarget::LowNorV103.bound(), 0x0020_0000);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn squelch_level_valid() -> TestResult {
        for v in 0..SquelchLevel::COUNT {
            let val = SquelchLevel::new(v)?;
            assert_eq!(val.as_raw(), v, "SquelchLevel round-trip failed at {v}");
        }
        assert!(SquelchLevel::new(SquelchLevel::COUNT).is_err());
        Ok(())
    }

    #[test]
    fn squelch_level_round_trip() -> TestResult {
        let sq = SquelchLevel::new(4)?;
        assert_eq!(u8::from(sq), 4);
        assert_eq!(sq.as_raw(), 4);
        Ok(())
    }

    #[test]
    fn af_gain_valid() -> TestResult {
        assert_eq!(AfGainLevel::new(0)?.as_raw(), 0);
        assert_eq!(AfGainLevel::new(99)?.as_raw(), 99);
        assert_eq!(AfGainLevel::new(200)?.as_raw(), 200);
        assert!(AfGainLevel::new(201).is_err());
        assert_eq!(AfGainLevel::try_from(200)?.as_raw(), 200);
        assert!(AfGainLevel::try_from(201).is_err());
        Ok(())
    }

    #[test]
    fn smeter_s_units() -> TestResult {
        assert_eq!(SMeterReading::new(0)?.s_unit(), "S0");
        assert_eq!(SMeterReading::new(SMeterReading::COUNT - 1)?.s_unit(), "S9");
        assert!(SMeterReading::new(SMeterReading::COUNT).is_err());
        Ok(())
    }

    #[test]
    fn tuning_mode_round_trip() -> TestResult {
        for v in 0..TuningMode::COUNT {
            let mode = TuningMode::try_from(v)?;
            assert_eq!(u8::from(mode), v);
        }
        assert!(TuningMode::try_from(TuningMode::COUNT).is_err());
        Ok(())
    }

    #[test]
    fn filter_mode_round_trip() -> TestResult {
        for v in 0..FilterMode::COUNT {
            let mode = FilterMode::try_from(v)?;
            assert_eq!(u8::from(mode), v);
        }
        assert!(FilterMode::try_from(FilterMode::COUNT).is_err());
        Ok(())
    }

    #[test]
    fn battery_level_round_trip() -> TestResult {
        for v in 0..BatteryLevel::COUNT {
            let bl = BatteryLevel::try_from(v)?;
            assert_eq!(u8::from(bl), v);
        }
        assert!(BatteryLevel::try_from(BatteryLevel::COUNT).is_err());
        Ok(())
    }

    #[test]
    fn battery_level_charging() -> TestResult {
        assert_eq!(BatteryLevel::try_from(4)?, BatteryLevel::Charging);
        assert_eq!(BatteryLevel::try_from(5)?, BatteryLevel::Unidentified5);
        Ok(())
    }

    #[test]
    fn vox_gain_valid() {
        assert!(VoxGain::new(0).is_ok());
        assert!(VoxGain::new(VoxGain::MAX).is_ok());
        assert!(VoxGain::new(VoxGain::MAX + 1).is_err());
    }

    #[test]
    fn vox_delay_millis() -> TestResult {
        let expected = [250, 500, 750, 1000, 1500, 2000, 3000];
        for (raw, millis) in expected.into_iter().enumerate() {
            let delay = VoxDelay::new(u8::try_from(raw)?)?;
            assert_eq!(delay.as_milliseconds(), millis);
        }
        assert!(VoxDelay::new(VoxDelay::MAX + 1).is_err());
        Ok(())
    }

    #[test]
    fn packet_data_rate_round_trip() -> TestResult {
        for v in 0..PacketDataRate::COUNT {
            let val = PacketDataRate::try_from(v)?;
            assert_eq!(u8::from(val), v, "PacketDataRate round-trip failed at {v}");
        }
        assert!(PacketDataRate::try_from(PacketDataRate::COUNT).is_err());
        Ok(())
    }

    #[test]
    fn beacon_mode_round_trip() -> TestResult {
        for v in 0..BeaconMode::COUNT {
            let mode = BeaconMode::try_from(v)?;
            assert_eq!(u8::from(mode), v);
        }
        assert!(BeaconMode::try_from(BeaconMode::COUNT).is_err());
        Ok(())
    }

    #[test]
    fn dstar_slot_valid() {
        assert!(DstarSlot::new(DstarSlot::MIN - 1).is_err());
        assert!(DstarSlot::new(DstarSlot::MIN).is_ok());
        assert!(DstarSlot::new(DstarSlot::MAX).is_ok());
        assert!(DstarSlot::new(DstarSlot::MAX + 1).is_err());
    }

    #[test]
    fn tnc_mode_round_trip() -> TestResult {
        for v in 0..TncMode::COUNT {
            let mode = TncMode::try_from(v)?;
            assert_eq!(u8::from(mode), v);
        }
        assert!(TncMode::try_from(TncMode::COUNT).is_err());
        Ok(())
    }

    #[test]
    fn tnc_mode_kiss() -> TestResult {
        assert_eq!(TncMode::try_from(2)?, TncMode::Kiss);
        Ok(())
    }

    #[test]
    fn filter_width_ssb_cw_range() {
        for v in 0..=4 {
            assert!(FilterWidthIndex::new(FilterMode::Ssb, v).is_ok());
            assert!(FilterWidthIndex::new(FilterMode::Cw, v).is_ok());
        }
        assert!(FilterWidthIndex::new(FilterMode::Ssb, 5).is_err());
        assert!(FilterWidthIndex::new(FilterMode::Cw, 5).is_err());
    }

    #[test]
    fn filter_width_am_range() {
        for v in 0..=3 {
            assert!(FilterWidthIndex::new(FilterMode::Am, v).is_ok());
        }
        assert!(FilterWidthIndex::new(FilterMode::Am, 4).is_err());
    }

    #[test]
    fn filter_width_retains_the_mode_that_defines_its_domain() -> TestResult {
        let width = FilterWidthIndex::new(FilterMode::Cw, 4)?;
        assert_eq!(width.mode(), FilterMode::Cw);
        assert_eq!(width.as_raw(), 4);
        Ok(())
    }

    #[test]
    fn detect_output_mode_round_trip() -> TestResult {
        for v in 0..UsbAudioOutput::COUNT {
            let val = UsbAudioOutput::try_from(v)?;
            assert_eq!(u8::from(val), v, "UsbAudioOutput round-trip failed at {v}");
        }
        assert!(UsbAudioOutput::try_from(UsbAudioOutput::COUNT).is_err());
        Ok(())
    }

    #[test]
    fn dv_gateway_mode_round_trip() -> TestResult {
        for v in 0..DvGatewayMode::COUNT {
            let val = DvGatewayMode::try_from(v)?;
            assert_eq!(u8::from(val), v, "DvGatewayMode round-trip failed at {v}");
        }
        assert!(DvGatewayMode::try_from(DvGatewayMode::COUNT).is_err());
        Ok(())
    }

    #[test]
    fn gps_radio_mode_round_trip() -> TestResult {
        for v in 0..GpsRadioMode::COUNT {
            let val = GpsRadioMode::try_from(v)?;
            assert_eq!(u8::from(val), v, "GpsRadioMode round-trip failed at {v}");
        }
        assert!(GpsRadioMode::try_from(GpsRadioMode::COUNT).is_err());
        Ok(())
    }

    #[test]
    fn tuning_mode_all_lists_every_wire_value_in_order() {
        for (raw, mode) in (0_u8..).zip(TuningMode::ALL) {
            assert_eq!(u8::from(mode), raw);
        }
        assert_eq!(TuningMode::ALL.len(), usize::from(TuningMode::COUNT));
    }

    #[test]
    fn s_meter_numeric_s_units_match_the_display_table() -> TestResult {
        for (raw, s_unit) in [(0, 0), (1, 1), (2, 3), (3, 5), (4, 7), (5, 9)] {
            let reading = SMeterReading::new(raw)?;
            assert_eq!(
                reading.s_unit_value(),
                s_unit,
                "raw {raw} must report S{s_unit}"
            );
        }
        Ok(())
    }
}
