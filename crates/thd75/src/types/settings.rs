//! Values of the settings menus: display, audio, transmitter and receiver,
//! keys, units and interfaces.
//!
//! Each type names its menu. [`SettingsAccess`](crate::memory::SettingsAccess)
//! reads the settings of a backup,
//! [`SettingsWriter`](crate::memory::SettingsWriter) changes them, and
//! [`schema`](crate::memory::schema) finds them by name.

use checked_newtype::{checked_integer_traits, checked_string_traits};

use crate::error::ValidationError;
use crate::types::gps::{CoordinateFormat, GridSquareFormat};

/// The display settings as one value: Menus 900 to 907.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplaySettings {
    /// When the display is lit (Menu 900).
    pub backlight_control: BacklightControl,
    /// How long the light stays on (Menu 901).
    pub backlight_timer: BacklightTimer,
    /// Brightness (Menu 902).
    pub lcd_brightness: LcdBrightness,
    /// Background color (Menu 906).
    pub background_color: BackgroundColor,
    /// Text at switching on (Menu 903).
    pub power_on_message: PowerOnMessage,
    /// What stands beside a single band (Menu 904).
    pub single_band_display: SingleBandDisplay,
    /// Look of the meter (Menu 905).
    pub meter_type: MeterType,
    /// What lights up at a notice (Menu 907).
    pub information_backlight: InformationBacklight,
}

/// When the display and the keys are lit (Menu 900, default `Auto`). The
/// command `LC` reads and sets it, too.
///
/// `[Power]` switches the light on for the time in Menu 901, or off while it is
/// on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BacklightControl {
    /// Only `[Power]` switches the light on and off. Stored number 0.
    Manual = 0,
    /// Always. Stored number 1.
    On = 1,
    /// After a key press or a turn of the dial, for the time in Menu 901; also at
    /// an APRS notice and when a scan pauses. Stored number 2.
    Auto = 2,
    /// As `Auto` on battery, always with external power. Stored number 3.
    AutoDcIn = 3,
}

impl BacklightControl {
    /// Number of choices.
    pub const COUNT: u8 = 4;

    /// All choices, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] =
        [Self::Manual, Self::On, Self::Auto, Self::AutoDcIn];
}

impl std::fmt::Display for BacklightControl {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Manual => "Manual",
            Self::On => "On",
            Self::Auto => "Auto",
            Self::AutoDcIn => "Auto (DC-IN)",
        })
    }
}

/// Brightness of the display (Menu 902, default `High`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum LcdBrightness {
    /// Low. Stored number 0.
    Low = 0,
    /// Medium. Stored number 1.
    Medium = 1,
    /// High. Stored number 2.
    High = 2,
}

impl LcdBrightness {
    /// Number of levels.
    pub const COUNT: u8 = 3;

    /// All levels, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [Self::Low, Self::Medium, Self::High];
}

impl std::fmt::Display for LcdBrightness {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        })
    }
}

/// Text that the display shows for about 2 seconds at switching on (Menu 903):
/// up to 16 printable ASCII characters. A new radio has `HELLO !!`.
///
/// Spaces at the start and the end stay. The program MCP-D75 can store a
/// picture instead.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct PowerOnMessage(String);

impl PowerOnMessage {
    /// Most characters of the text.
    pub const MAX_LEN: usize = 16;

    /// Bytes of the text in the memory; NUL fills a shorter text.
    pub const WIRE_LEN: usize = 16;

    /// Checks a text.
    ///
    /// # Errors
    ///
    /// [`ValidationError::PowerOnMessageTooLong`] above 16 bytes,
    /// [`ValidationError::InvalidPowerOnMessageByte`] at the first character that
    /// is not printable ASCII.
    pub fn new(text: &str) -> Result<Self, ValidationError> {
        Self::validate(text)?;
        Ok(Self(text.to_owned()))
    }

    fn validate(text: &str) -> Result<(), ValidationError> {
        if text.len() > Self::MAX_LEN {
            return Err(ValidationError::PowerOnMessageTooLong { len: text.len() });
        }

        if let Some((offset, value)) = text
            .bytes()
            .enumerate()
            .find(|(_, value)| !is_printable_ascii(*value))
        {
            return Err(ValidationError::InvalidPowerOnMessageByte { offset, value });
        }

        Ok(())
    }

    /// Reads the 16 bytes in the memory.
    ///
    /// # Errors
    ///
    /// [`ValidationError::PowerOnMessageDataAfterNul`] for anything but NUL after
    /// the first NUL, [`ValidationError::InvalidPowerOnMessageByte`] for a byte
    /// that is not printable ASCII.
    pub fn try_from_wire(bytes: [u8; Self::WIRE_LEN]) -> Result<Self, ValidationError> {
        let text_len = bytes
            .iter()
            .position(|&value| value == 0)
            .unwrap_or(Self::WIRE_LEN);

        if let Some((offset, &value)) = bytes
            .iter()
            .enumerate()
            .skip(text_len.saturating_add(1))
            .find(|(_, value)| **value != 0)
        {
            return Err(ValidationError::PowerOnMessageDataAfterNul {
                terminator_offset: text_len,
                offset,
                value,
            });
        }

        if let Some((offset, &value)) = bytes
            .iter()
            .take(text_len)
            .enumerate()
            .find(|(_, value)| !is_printable_ascii(**value))
        {
            return Err(ValidationError::InvalidPowerOnMessageByte { offset, value });
        }

        let text = bytes
            .iter()
            .take(text_len)
            .map(|&value| char::from(value))
            .collect();
        Ok(Self(text))
    }

    /// The 16 bytes in the memory.
    #[must_use]
    pub fn to_wire_bytes(&self) -> [u8; Self::WIRE_LEN] {
        let mut bytes = [0; Self::WIRE_LEN];
        bytes
            .iter_mut()
            .zip(self.0.bytes())
            .for_each(|(destination, source)| *destination = source);
        bytes
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether there is no text.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Number of characters.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }
}

checked_string_traits!(PowerOnMessage, ValidationError);

const fn is_printable_ascii(value: u8) -> bool {
    value == b' ' || value.is_ascii_graphic()
}

/// What the display shows beside the frequency when it shows one band (Menu
/// 904, default `Date`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SingleBandDisplay {
    /// Nothing. Stored number 0.
    Off = 0,
    /// The altitude from GPS. Stored number 1.
    GpsAltitude = 1,
    /// The speed from GPS. Stored number 2.
    GpsGroundSpeed = 2,
    /// The date. Stored number 3.
    Date = 3,
    /// The mode. Stored number 4.
    DemodulationMode = 4,
}

impl SingleBandDisplay {
    /// Number of choices.
    pub const COUNT: u8 = 5;

    /// All choices, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Off,
        Self::GpsAltitude,
        Self::GpsGroundSpeed,
        Self::Date,
        Self::DemodulationMode,
    ];
}

impl std::fmt::Display for SingleBandDisplay {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Off => "Off",
            Self::GpsAltitude => "GPS (Altitude)",
            Self::GpsGroundSpeed => "GPS (GS)",
            Self::Date => "Date",
            Self::DemodulationMode => "Demodulation Mode",
        })
    }
}

/// Look of the meter for signal strength and transmit power (Menu 905, default
/// `Type1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MeterType {
    /// Type 1. Stored number 0.
    Type1 = 0,
    /// Type 2. Stored number 1.
    Type2 = 1,
    /// Type 3. Stored number 2.
    Type3 = 2,
}

impl MeterType {
    /// Number of types.
    pub const COUNT: u8 = 3;

    /// All types, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [Self::Type1, Self::Type2, Self::Type3];
}

impl std::fmt::Display for MeterType {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Type1 => "Type1",
            Self::Type2 => "Type2",
            Self::Type3 => "Type3",
        })
    }
}

/// Background color of the display (Menu 906, default `Black`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BackgroundColor {
    /// Black. Stored number 0.
    Black = 0,
    /// White. Stored number 1.
    White = 1,
}

impl BackgroundColor {
    /// Number of colors.
    pub const COUNT: u8 = 2;

    /// All colors, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [Self::Black, Self::White];
}

impl std::fmt::Display for BackgroundColor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Black => "Black",
            Self::White => "White",
        })
    }
}

/// What lights up at an APRS or D-STAR notice and when a scan pauses or stops
/// (Menu 907, default `LcdAndKeys`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum InformationBacklight {
    /// Nothing. Stored number 0.
    Off = 0,
    /// The display. Stored number 1.
    Lcd = 1,
    /// The display and the keys. Stored number 2.
    LcdAndKeys = 2,
}

impl InformationBacklight {
    /// Number of choices.
    pub const COUNT: u8 = 3;

    /// All choices, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [Self::Off, Self::Lcd, Self::LcdAndKeys];
}

impl std::fmt::Display for InformationBacklight {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Off => "Off",
            Self::Lcd => "LCD",
            Self::LcdAndKeys => "LCD + Key",
        })
    }
}

/// When the LED is lit (Menu 181). The two choices are independent; the memory
/// has a bit for each (`0x1028`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LedControl {
    /// While a signal is received. Default on, bit 0.
    pub receive: bool,
    /// While broadcast FM plays. Default off, bit 1.
    pub fm_radio: bool,
}

impl LedControl {
    /// Never.
    pub const ALL_OFF: Self = Self {
        receive: false,
        fm_radio: false,
    };

    /// In both cases.
    pub const ALL_ON: Self = Self {
        receive: true,
        fm_radio: true,
    };

    /// Puts the two choices together.
    #[must_use]
    pub const fn new(receive: bool, fm_radio: bool) -> Self {
        Self { receive, fm_radio }
    }
}

/// The audio settings as one value: Menus 910 to 91A.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSettings {
    /// Volume of the two bands against each other (Menu 910).
    pub balance: AudioBalance,
    /// Equalizer of the microphone (Menus 911 and 912).
    pub tx_equalizer: TxEqualizer,
    /// Equalizer of the speaker (Menus 911 and 913).
    pub rx_equalizer: RxEqualizer,
    /// Whether keys beep (Menu 914, default on).
    pub beep: bool,
    /// Volume of the beep (Menu 915).
    pub beep_volume: LinkedVolumeLevel,
    /// When the voice guidance speaks (Menu 916).
    pub voice_announce: VoiceAnnounceMode,
    /// Volume of the voice guidance (Menu 917).
    pub voice_announce_volume: LinkedVolumeLevel,
    /// Speed of the voice guidance (Menu 918).
    pub voice_guidance_speed: VoiceGuideSpeed,
    /// How the voice guidance reads a callsign (Menu 919).
    pub callsign_readout: CallsignReadout,
    /// Level of the audio over USB (Menu 91A).
    pub usb_audio_output_level: UsbAudioOutputLevel,
}

/// Volume of Band A and Band B against each other, in percent (Menu 910,
/// default `A100B100`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AudioBalance {
    /// A 100, B 0. Stored number 0.
    A100B0 = 0,
    /// A 100, B 25. Stored number 1.
    A100B25 = 1,
    /// A 100, B 50. Stored number 2.
    A100B50 = 2,
    /// A 100, B 75. Stored number 3.
    A100B75 = 3,
    /// A 100, B 100. Stored number 4.
    A100B100 = 4,
    /// A 75, B 100. Stored number 5.
    A75B100 = 5,
    /// A 50, B 100. Stored number 6.
    A50B100 = 6,
    /// A 25, B 100. Stored number 7.
    A25B100 = 7,
    /// A 0, B 100. Stored number 8.
    A0B100 = 8,
    /// Only the operation band when both bands receive. Stored number 9.
    OperationBandOnly = 9,
}

impl AudioBalance {
    /// Number of choices.
    pub const COUNT: u8 = 10;

    /// All choices, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::A100B0,
        Self::A100B25,
        Self::A100B50,
        Self::A100B75,
        Self::A100B100,
        Self::A75B100,
        Self::A50B100,
        Self::A25B100,
        Self::A0B100,
        Self::OperationBandOnly,
    ];
}

impl std::fmt::Display for AudioBalance {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::A100B0 => "A:100/B:0",
            Self::A100B25 => "A:100/B:25",
            Self::A100B50 => "A:100/B:50",
            Self::A100B75 => "A:100/B:75",
            Self::A100B100 => "A:100/B:100",
            Self::A75B100 => "A:75/B:100",
            Self::A50B100 => "A:50/B:100",
            Self::A25B100 => "A:25/B:100",
            Self::A0B100 => "A:0/B:100",
            Self::OperationBandOnly => "Operation Band Only",
        })
    }
}

/// How the voice guidance reads a callsign (Menu 919, default `Standard`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CallsignReadout {
    /// Letter by letter. Stored number 0.
    Standard = 0,
    /// With the words of the phonetic alphabet. Stored number 1.
    FullPhonetics = 1,
    /// With such words for the suffix only. Stored number 2.
    SuffixPhonetics = 2,
}

impl CallsignReadout {
    /// Number of choices.
    pub const COUNT: u8 = 3;

    /// All choices, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] =
        [Self::Standard, Self::FullPhonetics, Self::SuffixPhonetics];
}

impl std::fmt::Display for CallsignReadout {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Standard => "Standard",
            Self::FullPhonetics => "Phonetics (Full)",
            Self::SuffixPhonetics => "Phonetics (Suffix)",
        })
    }
}

/// Level of the audio that the radio sends to a computer over USB (Menu 91A,
/// default `Level7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum UsbAudioOutputLevel {
    /// Level 1, the lowest. Stored number 0.
    Level1 = 0,
    /// Level 2. Stored number 1.
    Level2 = 1,
    /// Level 3. Stored number 2.
    Level3 = 2,
    /// Level 4. Stored number 3.
    Level4 = 3,
    /// Level 5. Stored number 4.
    Level5 = 4,
    /// Level 6. Stored number 5.
    Level6 = 5,
    /// Level 7, the highest. Stored number 6.
    Level7 = 6,
}

impl UsbAudioOutputLevel {
    /// Number of levels.
    pub const COUNT: u8 = 7;

    /// All levels, the lowest first.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Level1,
        Self::Level2,
        Self::Level3,
        Self::Level4,
        Self::Level5,
        Self::Level6,
        Self::Level7,
    ];
}

impl std::fmt::Display for UsbAudioOutputLevel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Level1 => "Level 1",
            Self::Level2 => "Level 2",
            Self::Level3 => "Level 3",
            Self::Level4 => "Level 4",
            Self::Level5 => "Level 5",
            Self::Level6 => "Level 6",
            Self::Level7 => "Level 7",
        })
    }
}

/// Level of one frequency in the equalizer of the microphone: -9 to +3 dB (Menu
/// 912, default 0). The stored numbers are 0 to 12.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TxEqLevel(i8);

impl TxEqLevel {
    /// Lowest level in dB.
    pub const MIN_DB: i8 = -9;
    /// Highest level in dB.
    pub const MAX_DB: i8 = 3;
    /// 0 dB, no change.
    pub const FLAT: Self = Self(0);

    /// Checks a level in dB.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IntegerOutOfRange`] unless `db` is -9 to 3.
    pub const fn new(db: i8) -> Result<Self, ValidationError> {
        if db >= Self::MIN_DB && db <= Self::MAX_DB {
            Ok(Self(db))
        } else {
            Err(ValidationError::IntegerOutOfRange {
                name: "TX EQ level",
                value: db as i64,
                detail: "must be -9 through +3 dB",
            })
        }
    }

    /// The level for a stored number, `None` above 12.
    #[must_use]
    pub const fn from_raw(raw: u8) -> Option<Self> {
        if raw <= 12 {
            Some(Self(raw.cast_signed() - 9))
        } else {
            None
        }
    }

    /// The level in dB.
    #[must_use]
    pub const fn as_db(self) -> i8 {
        self.0
    }

    /// The stored number: the level plus 9.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        (self.0 + 9).cast_unsigned()
    }
}

impl Default for TxEqLevel {
    fn default() -> Self {
        Self::FLAT
    }
}

impl TryFrom<u8> for TxEqLevel {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_raw(value).ok_or(ValidationError::SettingOutOfRange {
            name: "TX EQ level",
            value,
            detail: "must be raw 0-12 (-9 through +3 dB)",
        })
    }
}

impl From<TxEqLevel> for u8 {
    fn from(value: TxEqLevel) -> Self {
        value.as_raw()
    }
}

/// Level of one frequency in the equalizer of the speaker: -9 to +9 dB (Menu
/// 913, default 0). The stored numbers are 0 to 18.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RxEqLevel(i8);

impl RxEqLevel {
    /// Lowest level in dB.
    pub const MIN_DB: i8 = -9;
    /// Highest level in dB.
    pub const MAX_DB: i8 = 9;
    /// 0 dB, no change.
    pub const FLAT: Self = Self(0);

    /// Checks a level in dB.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IntegerOutOfRange`] unless `db` is -9 to 9.
    pub const fn new(db: i8) -> Result<Self, ValidationError> {
        if db >= Self::MIN_DB && db <= Self::MAX_DB {
            Ok(Self(db))
        } else {
            Err(ValidationError::IntegerOutOfRange {
                name: "RX EQ level",
                value: db as i64,
                detail: "must be -9 through +9 dB",
            })
        }
    }

    /// The level for a stored number, `None` above 18.
    #[must_use]
    pub const fn from_raw(raw: u8) -> Option<Self> {
        if raw <= 18 {
            Some(Self(raw.cast_signed() - 9))
        } else {
            None
        }
    }

    /// The level in dB.
    #[must_use]
    pub const fn as_db(self) -> i8 {
        self.0
    }

    /// The stored number: the level plus 9.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        (self.0 + 9).cast_unsigned()
    }
}

impl Default for RxEqLevel {
    fn default() -> Self {
        Self::FLAT
    }
}

impl TryFrom<u8> for RxEqLevel {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_raw(value).ok_or(ValidationError::SettingOutOfRange {
            name: "RX EQ level",
            value,
            detail: "must be raw 0-18 (-9 through +9 dB)",
        })
    }
}

impl From<RxEqLevel> for u8 {
    fn from(value: RxEqLevel) -> Self {
        value.as_raw()
    }
}

/// Equalizer of the microphone. FM and DV switch it on separately (Menu 911)
/// and share its levels (Menu 912).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TxEqualizer {
    /// Whether it works in FM and NFM.
    pub fm_nfm_enabled: bool,
    /// Whether it works in DV.
    pub dv_enabled: bool,
    /// Level at 0.4 kHz.
    pub level_400_hz: TxEqLevel,
    /// Level at 0.8 kHz.
    pub level_800_hz: TxEqLevel,
    /// Level at 1.6 kHz.
    pub level_1_6_khz: TxEqLevel,
    /// Level at 3.2 kHz.
    pub level_3_2_khz: TxEqLevel,
}

impl Default for TxEqualizer {
    fn default() -> Self {
        Self {
            fm_nfm_enabled: false,
            dv_enabled: false,
            level_400_hz: TxEqLevel::FLAT,
            level_800_hz: TxEqLevel::FLAT,
            level_1_6_khz: TxEqLevel::FLAT,
            level_3_2_khz: TxEqLevel::FLAT,
        }
    }
}

/// Equalizer of the speaker (Menus 911 and 913).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RxEqualizer {
    /// Whether it works.
    pub enabled: bool,
    /// Level at 0.4 kHz.
    pub level_400_hz: RxEqLevel,
    /// Level at 0.8 kHz.
    pub level_800_hz: RxEqLevel,
    /// Level at 1.6 kHz.
    pub level_1_6_khz: RxEqLevel,
    /// Level at 3.2 kHz.
    pub level_3_2_khz: RxEqLevel,
    /// Level at 6.4 kHz. It changes nothing in DV and DR, whose audio ends at 4
    /// kHz.
    pub level_6_4_khz: RxEqLevel,
}

impl Default for RxEqualizer {
    fn default() -> Self {
        Self {
            enabled: false,
            level_400_hz: RxEqLevel::FLAT,
            level_800_hz: RxEqLevel::FLAT,
            level_1_6_khz: RxEqLevel::FLAT,
            level_3_2_khz: RxEqLevel::FLAT,
            level_6_4_khz: RxEqLevel::FLAT,
        }
    }
}

/// Sensitivity of the microphone, inside the radio or outside (Menu 112,
/// default `Medium`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MicSensitivity {
    /// High. Stored number 0.
    High = 0,
    /// Medium. Stored number 1.
    Medium = 1,
    /// Low. Stored number 2.
    Low = 2,
}

impl MicSensitivity {
    /// Number of choices.
    pub const COUNT: u8 = 3;

    /// All choices, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [Self::High, Self::Medium, Self::Low];
}

impl std::fmt::Display for MicSensitivity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
        })
    }
}

/// Speed of the voice guidance (Menu 918, default `Speed1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum VoiceGuideSpeed {
    /// Speed 1. Stored number 0.
    Speed1 = 0,
    /// Speed 2. Stored number 1.
    Speed2 = 1,
    /// Speed 3. Stored number 2.
    Speed3 = 2,
    /// Speed 4. Stored number 3.
    Speed4 = 3,
}

impl VoiceGuideSpeed {
    /// Number of speeds.
    pub const COUNT: u8 = 4;

    /// All speeds, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] =
        [Self::Speed1, Self::Speed2, Self::Speed3, Self::Speed4];
}

impl std::fmt::Display for VoiceGuideSpeed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Speed1 => "Speed 1",
            Self::Speed2 => "Speed 2",
            Self::Speed3 => "Speed 3",
            Self::Speed4 => "Speed 4",
        })
    }
}

/// Moves a tone that the radio itself causes out of the received signal (Menu
/// 101, default `Type1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BeatShift {
    /// Type 1. Stored number 0.
    Type1 = 0,
    /// Type 2. Stored number 1.
    Type2 = 1,
    /// Type 3. Stored number 2.
    Type3 = 2,
    /// Type 4. Stored number 3.
    Type4 = 3,
    /// Type 5. Stored number 4.
    Type5 = 4,
    /// Type 6. Stored number 5.
    Type6 = 5,
    /// Type 7. Stored number 6.
    Type7 = 6,
    /// Type 8. Stored number 7.
    Type8 = 7,
}

impl BeatShift {
    /// Number of types.
    pub const COUNT: u8 = 8;

    /// All types, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Type1,
        Self::Type2,
        Self::Type3,
        Self::Type4,
        Self::Type5,
        Self::Type6,
        Self::Type7,
        Self::Type8,
    ];
}

impl std::fmt::Display for BeatShift {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Type1 => "Type1",
            Self::Type2 => "Type2",
            Self::Type3 => "Type3",
            Self::Type4 => "Type4",
            Self::Type5 => "Type5",
            Self::Type6 => "Type6",
            Self::Type7 => "Type7",
            Self::Type8 => "Type8",
        })
    }
}

/// Longest transmission; then the radio stops it (Menu 111, default 10
/// minutes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TransmitTimeout {
    /// 30 seconds. Stored number 0.
    Seconds30 = 0,
    /// 1 minute. Stored number 1.
    Seconds60 = 1,
    /// 1.5 minutes. Stored number 2.
    Seconds90 = 2,
    /// 2 minutes. Stored number 3.
    Seconds120 = 3,
    /// 2.5 minutes. Stored number 4.
    Seconds150 = 4,
    /// 3 minutes. Stored number 5.
    Seconds180 = 5,
    /// 3.5 minutes. Stored number 6.
    Seconds210 = 6,
    /// 4 minutes. Stored number 7.
    Seconds240 = 7,
    /// 4.5 minutes. Stored number 8.
    Seconds270 = 8,
    /// 5 minutes. Stored number 9.
    Seconds300 = 9,
    /// 10 minutes. Stored number 10.
    Seconds600 = 10,
}

impl TransmitTimeout {
    /// Number of times.
    pub const COUNT: u8 = 11;

    /// All times, the shortest first.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Seconds30,
        Self::Seconds60,
        Self::Seconds90,
        Self::Seconds120,
        Self::Seconds150,
        Self::Seconds180,
        Self::Seconds210,
        Self::Seconds240,
        Self::Seconds270,
        Self::Seconds300,
        Self::Seconds600,
    ];

    /// The time in seconds.
    #[must_use]
    pub const fn as_seconds(self) -> u16 {
        match self {
            Self::Seconds30 => 30,
            Self::Seconds60 => 60,
            Self::Seconds90 => 90,
            Self::Seconds120 => 120,
            Self::Seconds150 => 150,
            Self::Seconds180 => 180,
            Self::Seconds210 => 210,
            Self::Seconds240 => 240,
            Self::Seconds270 => 270,
            Self::Seconds300 => 300,
            Self::Seconds600 => 600,
        }
    }
}

impl std::fmt::Display for TransmitTimeout {
    /// Writes the time in minutes, as the menu does.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Seconds30 => "0.5 min",
            Self::Seconds60 => "1.0 min",
            Self::Seconds90 => "1.5 min",
            Self::Seconds120 => "2.0 min",
            Self::Seconds150 => "2.5 min",
            Self::Seconds180 => "3.0 min",
            Self::Seconds210 => "3.5 min",
            Self::Seconds240 => "4.0 min",
            Self::Seconds270 => "4.5 min",
            Self::Seconds300 => "5.0 min",
            Self::Seconds600 => "10.0 min",
        })
    }
}

/// Upper limit of the receive filter for LSB and USB (Menu 120, default 2.4
/// kHz). The lower limit is 200 Hz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SsbHighCut {
    /// 2.2 kHz. Stored number 0.
    Khz2_2 = 0,
    /// 2.4 kHz. Stored number 1.
    Khz2_4 = 1,
    /// 2.6 kHz. Stored number 2.
    Khz2_6 = 2,
    /// 2.8 kHz. Stored number 3.
    Khz2_8 = 3,
    /// 3.0 kHz. Stored number 4.
    Khz3_0 = 4,
}

impl SsbHighCut {
    /// Number of limits.
    pub const COUNT: u8 = 5;

    /// All limits, the lowest first.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Khz2_2,
        Self::Khz2_4,
        Self::Khz2_6,
        Self::Khz2_8,
        Self::Khz3_0,
    ];
}

impl std::fmt::Display for SsbHighCut {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Khz2_2 => "2.2 kHz",
            Self::Khz2_4 => "2.4 kHz",
            Self::Khz2_6 => "2.6 kHz",
            Self::Khz2_8 => "2.8 kHz",
            Self::Khz3_0 => "3.0 kHz",
        })
    }
}

/// Width of the receive filter for CW (Menu 121, default 1.0 kHz), around the
/// pitch in Menu 170.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CwFilterWidth {
    /// 0.3 kHz. Stored number 0.
    Khz0_3 = 0,
    /// 0.5 kHz. Stored number 1.
    Khz0_5 = 1,
    /// 1.0 kHz. Stored number 2.
    Khz1_0 = 2,
    /// 1.5 kHz. Stored number 3.
    Khz1_5 = 3,
    /// 2.0 kHz. Stored number 4.
    Khz2_0 = 4,
}

impl CwFilterWidth {
    /// Number of widths.
    pub const COUNT: u8 = 5;

    /// All widths, the narrowest first.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Khz0_3,
        Self::Khz0_5,
        Self::Khz1_0,
        Self::Khz1_5,
        Self::Khz2_0,
    ];
}

impl std::fmt::Display for CwFilterWidth {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Khz0_3 => "0.3 kHz",
            Self::Khz0_5 => "0.5 kHz",
            Self::Khz1_0 => "1.0 kHz",
            Self::Khz1_5 => "1.5 kHz",
            Self::Khz2_0 => "2.0 kHz",
        })
    }
}

/// Upper limit of the receive filter for AM (Menu 122, default 6.0 kHz). The
/// lower limit is 200 Hz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AmHighCut {
    /// 3.0 kHz. Stored number 0.
    Khz3_0 = 0,
    /// 4.5 kHz. Stored number 1.
    Khz4_5 = 1,
    /// 6.0 kHz. Stored number 2.
    Khz6_0 = 2,
    /// 7.5 kHz. Stored number 3.
    Khz7_5 = 3,
}

impl AmHighCut {
    /// Number of limits.
    pub const COUNT: u8 = 4;

    /// All limits, the lowest first.
    pub const ALL: [Self; Self::COUNT as usize] =
        [Self::Khz3_0, Self::Khz4_5, Self::Khz6_0, Self::Khz7_5];
}

impl std::fmt::Display for AmHighCut {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Khz3_0 => "3.0 kHz",
            Self::Khz4_5 => "4.5 kHz",
            Self::Khz6_0 => "6.0 kHz",
            Self::Khz7_5 => "7.5 kHz",
        })
    }
}

/// Wait before a scan goes on: 1 to 10 seconds. Menu 132 has one for the time
/// method (default 5), Menu 133 one for the carrier method (default 2), see
/// [`ScanResumeMethod`](crate::types::ScanResumeMethod).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScanRestartDelay(u8);

impl ScanRestartDelay {
    /// Checks a wait in seconds.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] unless `seconds` is 1 to 10.
    pub const fn new(seconds: u8) -> Result<Self, ValidationError> {
        if seconds >= 1 && seconds <= 10 {
            Ok(Self(seconds))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "scan restart delay",
                value: seconds,
                detail: "must be 1-10 seconds",
            })
        }
    }

    /// The wait in seconds.
    #[must_use]
    pub const fn as_seconds(self) -> u8 {
        self.0
    }
}

/// What `[CALL]` does (Menu 142). The default is `CallChannel` in the TH-D75A
/// and `Tone1750Hz` in the TH-D75E.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RepeaterCallKey {
    /// It goes to the call channel. Stored number 0.
    CallChannel = 0,
    /// It transmits the 1750 Hz tone that opens repeaters. Stored number 1.
    Tone1750Hz = 1,
}

impl RepeaterCallKey {
    /// Number of choices.
    pub const COUNT: u8 = 2;

    /// All choices, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [Self::CallChannel, Self::Tone1750Hz];
}

impl std::fmt::Display for RepeaterCallKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::CallChannel => "CALL",
            Self::Tone1750Hz => "1,750 [Hz]",
        })
    }
}

/// Length of a DTMF tone that a memory sends (Menu 160, default 100 ms). Some
/// repeaters do not understand the short ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DtmfToneDuration {
    /// 50 ms. Stored number 0.
    Ms50 = 0,
    /// 100 ms. Stored number 1.
    Ms100 = 1,
    /// 150 ms. Stored number 2.
    Ms150 = 2,
}

impl DtmfToneDuration {
    /// Number of lengths.
    pub const COUNT: u8 = 3;

    /// All lengths, the shortest first.
    pub const ALL: [Self; Self::COUNT as usize] = [Self::Ms50, Self::Ms100, Self::Ms150];

    /// The length in ms.
    #[must_use]
    pub const fn as_milliseconds(self) -> u16 {
        match self {
            Self::Ms50 => 50,
            Self::Ms100 => 100,
            Self::Ms150 => 150,
        }
    }
}

impl std::fmt::Display for DtmfToneDuration {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Ms50 => "50 ms",
            Self::Ms100 => "100 ms",
            Self::Ms150 => "150 ms",
        })
    }
}

/// How long broadcast FM stays silent after a signal on Band A or B ends: 1 to
/// 10 seconds (Menu 701, default 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AutoMuteReturnDelay(u8);

impl AutoMuteReturnDelay {
    /// Checks a time in seconds.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] unless `seconds` is 1 to 10.
    pub const fn new(seconds: u8) -> Result<Self, ValidationError> {
        if seconds >= 1 && seconds <= 10 {
            Ok(Self(seconds))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "automatic mute return delay",
                value: seconds,
                detail: "must be 1-10 seconds",
            })
        }
    }

    /// The time in seconds.
    #[must_use]
    pub const fn as_seconds(self) -> u8 {
        self.0
    }
}

/// How long the light of the display stays on: 3 to 60 seconds (Menu 901,
/// default 10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BacklightTimer(u8);

impl BacklightTimer {
    /// Checks a time in seconds.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] unless `seconds` is 3 to 60.
    pub const fn new(seconds: u8) -> Result<Self, ValidationError> {
        if seconds >= 3 && seconds <= 60 {
            Ok(Self(seconds))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "backlight timer",
                value: seconds,
                detail: "must be 3-60 seconds",
            })
        }
    }

    /// The time in seconds.
    #[must_use]
    pub const fn as_seconds(self) -> u8 {
        self.0
    }
}

/// Volume of the beep (Menu 915) or of the voice guidance (Menu 917): 1 to 7,
/// or 0 to follow the volume of the radio (`Volume Link`, default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LinkedVolumeLevel(u8);

impl LinkedVolumeLevel {
    /// Follows the volume of the radio.
    pub const VOLUME_LINK: Self = Self(0);

    /// Checks a stored number: 0 follows the volume of the radio, 1 to 7 is a
    /// level.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 7.
    pub const fn new(level: u8) -> Result<Self, ValidationError> {
        if level <= 7 {
            Ok(Self(level))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "linked volume level",
                value: level,
                detail: "must be 0-7, where 0 means VOL Link",
            })
        }
    }

    /// Checks a level.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] unless `level` is 1 to 7.
    pub const fn fixed(level: u8) -> Result<Self, ValidationError> {
        if level >= 1 && level <= 7 {
            Ok(Self(level))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "linked volume fixed level",
                value: level,
                detail: "must be 1-7",
            })
        }
    }

    /// The level, `None` if it follows the volume of the radio.
    #[must_use]
    pub const fn fixed_level(self) -> Option<u8> {
        if self.0 == 0 { None } else { Some(self.0) }
    }

    /// The stored number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

/// When the voice guidance speaks (Menu 916, default `Off`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum VoiceAnnounceMode {
    /// Never. Stored number 0.
    Off = 0,
    /// At the press of a key. Stored number 1.
    Manual = 1,
    /// By itself, `Auto1` in the menu. Stored number 2.
    Auto1 = 2,
    /// By itself, `Auto2` in the menu. Stored number 3.
    Auto2 = 3,
}

impl VoiceAnnounceMode {
    /// Number of modes.
    pub const COUNT: u8 = 4;

    /// All modes, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] =
        [Self::Off, Self::Manual, Self::Auto1, Self::Auto2];
}

impl std::fmt::Display for VoiceAnnounceMode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Off => "Off",
            Self::Manual => "Manual",
            Self::Auto1 => "Auto1",
            Self::Auto2 => "Auto2",
        })
    }
}

/// How long the battery saver switches the receiver off, again and again (Menu
/// 920, default 1 second).
///
/// In DV and DR it is always 200 ms. The battery saver does not work in APRS
/// and KISS mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BatterySaverInterval {
    /// Never. Stored number 0.
    Off = 0,
    /// 0.2 seconds. Stored number 1.
    Seconds0_2 = 1,
    /// 0.4 seconds. Stored number 2.
    Seconds0_4 = 2,
    /// 0.6 seconds. Stored number 3.
    Seconds0_6 = 3,
    /// 0.8 seconds. Stored number 4.
    Seconds0_8 = 4,
    /// 1 second. Stored number 5.
    Seconds1 = 5,
    /// 2 seconds. Stored number 6.
    Seconds2 = 6,
    /// 3 seconds. Stored number 7.
    Seconds3 = 7,
    /// 4 seconds. Stored number 8.
    Seconds4 = 8,
    /// 5 seconds. Stored number 9.
    Seconds5 = 9,
}

impl BatterySaverInterval {
    /// Number of times.
    pub const COUNT: u8 = 10;

    /// All times, the shortest first.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Off,
        Self::Seconds0_2,
        Self::Seconds0_4,
        Self::Seconds0_6,
        Self::Seconds0_8,
        Self::Seconds1,
        Self::Seconds2,
        Self::Seconds3,
        Self::Seconds4,
        Self::Seconds5,
    ];
}

impl std::fmt::Display for BatterySaverInterval {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Off => "Off",
            Self::Seconds0_2 => "0.2 s",
            Self::Seconds0_4 => "0.4 s",
            Self::Seconds0_6 => "0.6 s",
            Self::Seconds0_8 => "0.8 s",
            Self::Seconds1 => "1.0 s",
            Self::Seconds2 => "2.0 s",
            Self::Seconds3 => "3.0 s",
            Self::Seconds4 => "4.0 s",
            Self::Seconds5 => "5.0 s",
        })
    }
}

/// Interface for the data to and from a computer. Each kind of data has a menu
/// of its own: GPS 981, APRS 982, KISS 983, DV and DR 984, DV Gateway 985; the
/// default of all is `Usb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PcOutputInterface {
    /// USB. Stored number 0.
    Usb = 0,
    /// Bluetooth. Stored number 1.
    Bluetooth = 1,
}

impl PcOutputInterface {
    /// Number of interfaces.
    pub const COUNT: u8 = 2;

    /// All interfaces, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [Self::Usb, Self::Bluetooth];
}

impl std::fmt::Display for PcOutputInterface {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Usb => "USB",
            Self::Bluetooth => "Bluetooth",
        })
    }
}

/// Function of the key `[PF1]` (Menu 940, default `Balance`) or `[PF2]` (Menu
/// 941, default `Gps`) of the radio. The text after the comma is that of the
/// menu.
///
/// The numbers 5, 23, 25 and 26 are not in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FrontPanelPfFunction {
    /// Recording. Stored number 0.
    Recording = 0,
    /// Voice message 1. Stored number 1.
    VoiceMessage1 = 1,
    /// Voice message 2. Stored number 2.
    VoiceMessage2 = 2,
    /// Voice message 3. Stored number 3.
    VoiceMessage3 = 3,
    /// Voice message 4. Stored number 4.
    VoiceMessage4 = 4,
    /// Voice guidance. Stored number 6.
    VoiceGuidance = 6,
    /// Battery level. Stored number 7.
    BatteryLevel = 7,
    /// VOX. Stored number 8.
    Vox = 8,
    /// Name of the memory group. Stored number 9.
    GroupName = 9,
    /// Balance of the two bands. Stored number 10.
    Balance = 10,
    /// GPS receiver. Stored number 11.
    Gps = 11,
    /// Track log. Stored number 12.
    TrackLog = 12,
    /// Squelch, `SQL`. Stored number 13.
    Squelch = 13,
    /// Direction of the repeater offset, `SHIFT`. Stored number 14.
    Shift = 14,
    /// Tuning step, `STEP`. Stored number 15.
    Step = 15,
    /// Transmit power, `LOW`. Stored number 16.
    Power = 16,
    /// Key lock. Stored number 17.
    KeyLock = 17,
    /// Scan lockout of a channel. Stored number 18.
    Lockout = 18,
    /// Copies a memory channel to the VFO, `M>V`. Stored number 19.
    MemoryToVfo = 19,
    /// Choice of the tone, `T.SEL`. Stored number 20.
    ToneSelect = 20,
    /// New memory channel, `NEW`. Stored number 21.
    NewMemory = 21,
    /// APRS voice alert. Stored number 22.
    VoiceAlert = 22,
    /// Brightness of the display. Stored number 24.
    LcdBrightness = 24,
    /// DTMF memory 0. Stored number 27.
    DtmfChannel0 = 27,
    /// `EchoLink` memory 0. Stored number 28.
    EcholinkChannel0 = 28,
    /// Transmits the 1750 Hz tone. Stored number 29.
    Tone1750Hz = 29,
    /// Stores a memory channel, `M.IN`. Stored number 30.
    MemoryInput = 30,
}

impl FrontPanelPfFunction {
    /// Number of functions.
    pub const COUNT: u8 = 27;

    /// All functions, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Recording,
        Self::VoiceMessage1,
        Self::VoiceMessage2,
        Self::VoiceMessage3,
        Self::VoiceMessage4,
        Self::VoiceGuidance,
        Self::BatteryLevel,
        Self::Vox,
        Self::GroupName,
        Self::Balance,
        Self::Gps,
        Self::TrackLog,
        Self::Squelch,
        Self::Shift,
        Self::Step,
        Self::Power,
        Self::KeyLock,
        Self::Lockout,
        Self::MemoryToVfo,
        Self::ToneSelect,
        Self::NewMemory,
        Self::VoiceAlert,
        Self::LcdBrightness,
        Self::DtmfChannel0,
        Self::EcholinkChannel0,
        Self::Tone1750Hz,
        Self::MemoryInput,
    ];
}

impl std::fmt::Display for FrontPanelPfFunction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Recording => "Recording",
            Self::VoiceMessage1 => "Voice Message 1",
            Self::VoiceMessage2 => "Voice Message 2",
            Self::VoiceMessage3 => "Voice Message 3",
            Self::VoiceMessage4 => "Voice Message 4",
            Self::VoiceGuidance => "Voice Guidance",
            Self::BatteryLevel => "Battery Level",
            Self::Vox => "VOX",
            Self::GroupName => "Group Name",
            Self::Balance => "Balance",
            Self::Gps => "GPS",
            Self::TrackLog => "Track LOG",
            Self::Squelch => "SQL",
            Self::Shift => "SHIFT",
            Self::Step => "STEP",
            Self::Power => "LOW",
            Self::KeyLock => "Key Lock",
            Self::Lockout => "Lockout",
            Self::MemoryToVfo => "M>V",
            Self::ToneSelect => "T.SEL",
            Self::NewMemory => "NEW",
            Self::VoiceAlert => "Voice Alert",
            Self::LcdBrightness => "LCD Brightness",
            Self::DtmfChannel0 => "DTMF CH0",
            Self::EcholinkChannel0 => "ECHOLINK CH0",
            Self::Tone1750Hz => "1,750 [Hz] Tone",
            Self::MemoryInput => "M.IN",
        })
    }
}

/// Function of a key of the microphone: `[PF1]` (Menu 942, default
/// `BandSelect`), `[PF2]` (Menu 943, default `Vfo`) or `[PF3]` (Menu 944,
/// default `MemoryRecall`). The text after the comma is that of the menu.
///
/// The first 26 functions have the same numbers as in [`FrontPanelPfFunction`].
/// The numbers 5, 23, 25, 26, 30 and 43 are not in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MicrophonePfFunction {
    /// Recording. Stored number 0.
    Recording = 0,
    /// Voice message 1. Stored number 1.
    VoiceMessage1 = 1,
    /// Voice message 2. Stored number 2.
    VoiceMessage2 = 2,
    /// Voice message 3. Stored number 3.
    VoiceMessage3 = 3,
    /// Voice message 4. Stored number 4.
    VoiceMessage4 = 4,
    /// Voice guidance. Stored number 6.
    VoiceGuidance = 6,
    /// Battery level. Stored number 7.
    BatteryLevel = 7,
    /// VOX. Stored number 8.
    Vox = 8,
    /// Name of the memory group. Stored number 9.
    GroupName = 9,
    /// Balance of the two bands. Stored number 10.
    Balance = 10,
    /// GPS receiver. Stored number 11.
    Gps = 11,
    /// Track log. Stored number 12.
    TrackLog = 12,
    /// Squelch, `SQL`. Stored number 13.
    Squelch = 13,
    /// Direction of the repeater offset, `SHIFT`. Stored number 14.
    Shift = 14,
    /// Tuning step, `STEP`. Stored number 15.
    Step = 15,
    /// Transmit power, `LOW`. Stored number 16.
    Power = 16,
    /// Key lock. Stored number 17.
    KeyLock = 17,
    /// Scan lockout of a channel. Stored number 18.
    Lockout = 18,
    /// Copies a memory channel to the VFO, `M>V`. Stored number 19.
    MemoryToVfo = 19,
    /// Choice of the tone, `T.SEL`. Stored number 20.
    ToneSelect = 20,
    /// New memory channel, `NEW`. Stored number 21.
    NewMemory = 21,
    /// APRS voice alert. Stored number 22.
    VoiceAlert = 22,
    /// Brightness of the display. Stored number 24.
    LcdBrightness = 24,
    /// DTMF memory 0. Stored number 27.
    DtmfChannel0 = 27,
    /// `EchoLink` memory 0. Stored number 28.
    EcholinkChannel0 = 28,
    /// Transmits the 1750 Hz tone. Stored number 29.
    Tone1750Hz = 29,
    /// Saves a picture of the display. Stored number 31.
    ScreenCapture = 31,
    /// Mode of the band, `MODE`. Stored number 32.
    Mode = 32,
    /// Menu, `MENU`. Stored number 33.
    Menu = 33,
    /// Band A or B, `A/B`. Stored number 34.
    BandSelect = 34,
    /// VFO mode, `VFO`. Stored number 35.
    Vfo = 35,
    /// Memory mode, `MR`. Stored number 36.
    MemoryRecall = 36,
    /// Call channel, `CALL`. Stored number 37.
    Call = 37,
    /// APRS messages, `MSG`. Stored number 38.
    Message = 38,
    /// List of the APRS stations, `LIST`. Stored number 39.
    List = 39,
    /// Sends an APRS beacon, `BCON`. Stored number 40.
    Beacon = 40,
    /// Exchanges the receive and the transmit frequency, `REV`. Stored number 41.
    Reverse = 41,
    /// Tone, `TONE`. Stored number 42.
    Tone = 42,
    /// Tuning in steps of 1 MHz, `MHz`. Stored number 44.
    Megahertz = 44,
    /// Position memory, `MARK`. Stored number 45.
    Mark = 45,
    /// One or both bands on the display, `DUAL`. Stored number 46.
    Dual = 46,
    /// APRS, `APRS`. Stored number 47.
    Aprs = 47,
    /// APRS object, `OBJ`. Stored number 48.
    Object = 48,
    /// Attenuator, `ATT`. Stored number 49.
    Attenuator = 49,
    /// Fine tuning, `FINE`. Stored number 50.
    Fine = 50,
    /// Position, `POS`. Stored number 51.
    Position = 51,
    /// Band, `BAND`. Stored number 52.
    Band = 52,
    /// Opens the squelch, `MONI`. Stored number 53.
    Monitor = 53,
    /// Up, `UP`. Stored number 54.
    Up = 54,
    /// Down, `DOWN`. Stored number 55.
    Down = 55,
}

impl MicrophonePfFunction {
    /// Number of functions.
    pub const COUNT: u8 = 50;

    /// All functions, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [
        Self::Recording,
        Self::VoiceMessage1,
        Self::VoiceMessage2,
        Self::VoiceMessage3,
        Self::VoiceMessage4,
        Self::VoiceGuidance,
        Self::BatteryLevel,
        Self::Vox,
        Self::GroupName,
        Self::Balance,
        Self::Gps,
        Self::TrackLog,
        Self::Squelch,
        Self::Shift,
        Self::Step,
        Self::Power,
        Self::KeyLock,
        Self::Lockout,
        Self::MemoryToVfo,
        Self::ToneSelect,
        Self::NewMemory,
        Self::VoiceAlert,
        Self::LcdBrightness,
        Self::DtmfChannel0,
        Self::EcholinkChannel0,
        Self::Tone1750Hz,
        Self::ScreenCapture,
        Self::Mode,
        Self::Menu,
        Self::BandSelect,
        Self::Vfo,
        Self::MemoryRecall,
        Self::Call,
        Self::Message,
        Self::List,
        Self::Beacon,
        Self::Reverse,
        Self::Tone,
        Self::Megahertz,
        Self::Mark,
        Self::Dual,
        Self::Aprs,
        Self::Object,
        Self::Attenuator,
        Self::Fine,
        Self::Position,
        Self::Band,
        Self::Monitor,
        Self::Up,
        Self::Down,
    ];
}

impl std::fmt::Display for MicrophonePfFunction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Recording => "Recording",
            Self::VoiceMessage1 => "Voice Message 1",
            Self::VoiceMessage2 => "Voice Message 2",
            Self::VoiceMessage3 => "Voice Message 3",
            Self::VoiceMessage4 => "Voice Message 4",
            Self::VoiceGuidance => "Voice Guidance",
            Self::BatteryLevel => "Battery Level",
            Self::Vox => "VOX",
            Self::GroupName => "Group Name",
            Self::Balance => "Balance",
            Self::Gps => "GPS",
            Self::TrackLog => "Track LOG",
            Self::Squelch => "SQL",
            Self::Shift => "SHIFT",
            Self::Step => "STEP",
            Self::Power => "LOW",
            Self::KeyLock => "Key Lock",
            Self::Lockout => "Lockout",
            Self::MemoryToVfo => "M>V",
            Self::ToneSelect => "T.SEL",
            Self::NewMemory => "NEW",
            Self::VoiceAlert => "Voice Alert",
            Self::LcdBrightness => "LCD Brightness",
            Self::DtmfChannel0 => "DTMF CH0",
            Self::EcholinkChannel0 => "ECHOLINK CH0",
            Self::Tone1750Hz => "1,750 [Hz] Tone",
            Self::ScreenCapture => "Screen Capture",
            Self::Mode => "MODE",
            Self::Menu => "MENU",
            Self::BandSelect => "A/B",
            Self::Vfo => "VFO",
            Self::MemoryRecall => "MR",
            Self::Call => "CALL",
            Self::Message => "MSG",
            Self::List => "LIST",
            Self::Beacon => "BCON",
            Self::Reverse => "REV",
            Self::Tone => "TONE",
            Self::Megahertz => "MHz",
            Self::Mark => "MARK",
            Self::Dual => "DUAL",
            Self::Aprs => "APRS",
            Self::Object => "OBJ",
            Self::Attenuator => "ATT",
            Self::Fine => "FINE",
            Self::Position => "POS",
            Self::Band => "BAND",
            Self::Monitor => "MONI",
            Self::Up => "UP",
            Self::Down => "DOWN",
        })
    }
}

/// When the cursor goes to the next character by itself while a text is entered
/// (Menu 945, default `Off`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CursorShift {
    /// Never. Stored number 0.
    Off = 0,
    /// After 1 second. Stored number 1.
    Seconds1 = 1,
    /// After 1.5 seconds. Stored number 2.
    Seconds1_5 = 2,
    /// After 2 seconds. Stored number 3.
    Seconds2 = 3,
}

impl CursorShift {
    /// Number of choices.
    pub const COUNT: u8 = 4;

    /// All choices, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] =
        [Self::Off, Self::Seconds1, Self::Seconds1_5, Self::Seconds2];
}

impl std::fmt::Display for CursorShift {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Off => "Off",
            Self::Seconds1 => "1.0 s",
            Self::Seconds1_5 => "1.5 s",
            Self::Seconds2 => "2.0 s",
        })
    }
}

/// Time zone of the clock (Menu 951), as its stored number: 0 to 52, 56 to 112
/// or 201 to 203. Which zone each number means is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredTimeZone(u8);

impl StoredTimeZone {
    /// Checks a number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] for 53 to 55, 113 to 200 and
    /// above 203.
    pub const fn new(selector: u8) -> Result<Self, ValidationError> {
        if matches!(selector, 0..=52 | 56..=112 | 201..=203) {
            Ok(Self(selector))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "stored time-zone selector",
                value: selector,
                detail: "must be 0-52, 56-112, or 201-203",
            })
        }
    }

    /// The number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

/// What the radio is for a computer (Menu 980, default `ComAndAudioOutput`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum UsbFunction {
    /// A serial port and an audio device. Stored number 0.
    ComAndAudioOutput = 0,
    /// A drive with the microSD card. This library cannot reach the radio then.
    /// Stored number 1.
    MassStorage = 1,
}

impl UsbFunction {
    /// Number of functions.
    pub const COUNT: u8 = 2;

    /// All functions, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [Self::ComAndAudioOutput, Self::MassStorage];
}

impl std::fmt::Display for UsbFunction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::ComAndAudioOutput => "COM + AF/IF Output",
            Self::MassStorage => "Mass Storage",
        })
    }
}

/// Stored number of a key function that the menu does not have. It can be read
/// but not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OffMenuPfCode(u8);

impl OffMenuPfCode {
    pub(crate) const fn from_raw(raw: u8) -> Self {
        Self(raw)
    }

    /// The number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

/// Function of `[PF1]` or `[PF2]` as the memory has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoredFrontPanelPfAssignment {
    /// A function of the menu.
    Official(FrontPanelPfFunction),
    /// Any other number.
    OffMenu(OffMenuPfCode),
}

impl StoredFrontPanelPfAssignment {
    /// The stored number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        match self {
            Self::Official(function) => function as u8,
            Self::OffMenu(code) => code.as_raw(),
        }
    }
}

/// The settings of Menus 920 to 990 as one value.
///
/// The names of the Bluetooth device (Menu 935) and the secret code (Menu 946)
/// are not among them.
#[expect(
    clippy::struct_excessive_bools,
    reason = "Each bool is a distinct MCP menu field; combining unrelated settings into flags \
              would erase their independent names and storage cells."
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemSettings {
    /// How long the battery saver switches the receiver off (Menu 920).
    pub battery_saver: BatterySaverInterval,
    /// When the radio switches itself off (Menu 921).
    pub auto_power_off: AutoPowerOff,
    /// Whether the battery is charged while the radio is on (Menu 923, default on).
    ///
    /// The radio takes 5 V from USB and does not use USB Power Delivery. A full
    /// charge takes about 5.5 hours at 1.5 A and 13 hours at 0.5 A, with the radio
    /// off.
    pub charging_while_powered_on: bool,
    /// Whether Bluetooth is on (Menu 930, default off).
    pub bluetooth_enabled: bool,
    /// Whether the radio connects with the last Bluetooth device by itself (Menu
    /// 936, default on).
    pub bluetooth_auto_connect: bool,
    /// Function of `[PF1]` on the radio (Menu 940).
    pub front_panel_pf1: FrontPanelPfFunction,
    /// Function of `[PF2]` on the radio (Menu 941).
    pub front_panel_pf2: FrontPanelPfFunction,
    /// Function of `[PF1]` on the microphone (Menu 942).
    pub microphone_pf1: MicrophonePfFunction,
    /// Function of `[PF2]` on the microphone (Menu 943).
    pub microphone_pf2: MicrophonePfFunction,
    /// Function of `[PF3]` on the microphone (Menu 944).
    pub microphone_pf3: MicrophonePfFunction,
    /// When the cursor goes on by itself (Menu 945).
    pub cursor_shift: CursorShift,
    /// Time zone (Menu 951).
    pub time_zone: StoredTimeZone,
    /// What the key lock locks (Menu 960).
    pub key_lock: KeyLockSelection,
    /// Whether the DTMF keys are locked while the radio transmits (Menu 961,
    /// default off).
    pub dtmf_keys_locked: bool,
    /// Whether the keys of the microphone are locked (Menu 962, default off).
    pub microphone_keys_locked: bool,
    /// Whether the volume knob is locked (Menu 963, default off).
    pub volume_locked: bool,
    /// Units (Menus 970 to 974).
    pub display_units: DisplayUnits,
    /// What the radio is for a computer (Menu 980).
    pub usb_function: UsbFunction,
    /// Interface for GPS data (Menu 981).
    pub gps_output_interface: PcOutputInterface,
    /// Interface for APRS data (Menu 982).
    pub aprs_output_interface: PcOutputInterface,
    /// Interface for KISS (Menu 983).
    pub kiss_interface: PcOutputInterface,
    /// Interface for DV and DR (Menu 984).
    pub digital_mode_interface: PcOutputInterface,
    /// Interface for the DV Gateway (Menu 985).
    pub dv_gateway_interface: PcOutputInterface,
    /// Language of the menus (Menu 990).
    pub language: Language,
}

/// When the radio switches itself off if nobody uses it (Menu 921, default 30
/// minutes).
///
/// One minute before, `APO` blinks and a tone sounds, even if the beep is off.
/// The radio does not switch itself off during a scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AutoPowerOff {
    /// Never. Stored number 0.
    Off = 0,
    /// After 15 minutes. Stored number 1.
    Min15 = 1,
    /// After 30 minutes. Stored number 2.
    Min30 = 2,
    /// After 60 minutes. Stored number 3.
    Min60 = 3,
}

impl AutoPowerOff {
    /// Number of choices.
    pub const COUNT: u8 = 4;

    /// All choices, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] =
        [Self::Off, Self::Min15, Self::Min30, Self::Min60];
}

impl std::fmt::Display for AutoPowerOff {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Off => "Off",
            Self::Min15 => "15 min",
            Self::Min30 => "30 min",
            Self::Min60 => "60 min",
        })
    }
}

/// What the key lock locks (Menu 960, default the keys). Both, one or none can
/// be chosen; the memory has a bit for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyLockSelection {
    /// The keys, `Key Lock`. Bit 0.
    pub keys: bool,
    /// The frequency, `Frequency Lock`. Bit 1.
    pub frequency: bool,
}

impl KeyLockSelection {
    /// Number of combinations.
    pub const COUNT: u8 = 4;
}

/// Units on the display: Menus 970 to 974.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DisplayUnits {
    /// Speed and distance (Menu 970).
    pub speed_distance: SpeedDistanceUnit,
    /// Altitude and rain (Menu 971).
    pub altitude_rain: AltitudeRainUnit,
    /// Temperature (Menu 972).
    pub temperature: TemperatureUnit,
    /// Latitude and longitude (Menu 973).
    pub coordinates: CoordinateFormat,
    /// Grid square (Menu 974).
    pub grid_square: GridSquareFormat,
}

/// Unit of speed and distance (Menu 970). The default is miles in the TH-D75A
/// and kilometers in the TH-D75E.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SpeedDistanceUnit {
    /// Miles per hour, miles. Stored number 0.
    MilesPerHour = 0,
    /// Kilometers per hour, kilometers. Stored number 1.
    KilometersPerHour = 1,
    /// Knots, nautical miles. Stored number 2.
    Knots = 2,
}

impl SpeedDistanceUnit {
    /// Number of units.
    pub const COUNT: u8 = 3;

    /// All units, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] =
        [Self::MilesPerHour, Self::KilometersPerHour, Self::Knots];
}

impl std::fmt::Display for SpeedDistanceUnit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::MilesPerHour => "mi/h , mile",
            Self::KilometersPerHour => "km/h , km",
            Self::Knots => "knots , nm",
        })
    }
}

/// Unit of altitude and rain (Menu 971). The default is feet in the TH-D75A and
/// meters in the TH-D75E.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AltitudeRainUnit {
    /// Feet, inches. Stored number 0.
    FeetInch = 0,
    /// Meters, millimeters. Stored number 1.
    MetersMm = 1,
}

impl AltitudeRainUnit {
    /// Number of units.
    pub const COUNT: u8 = 2;

    /// All units, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [Self::FeetInch, Self::MetersMm];
}

impl std::fmt::Display for AltitudeRainUnit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::FeetInch => "feet , inch",
            Self::MetersMm => "m , mm",
        })
    }
}

/// Unit of temperature (Menu 972). The default is Fahrenheit in the TH-D75A and
/// Celsius in the TH-D75E.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TemperatureUnit {
    /// Fahrenheit. Stored number 0.
    Fahrenheit = 0,
    /// Celsius. Stored number 1.
    Celsius = 1,
}

impl TemperatureUnit {
    /// Number of units.
    pub const COUNT: u8 = 2;

    /// All units, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [Self::Fahrenheit, Self::Celsius];
}

impl std::fmt::Display for TemperatureUnit {
    /// Writes `degree F` or `degree C`, as the menu does.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Fahrenheit => "degree F",
            Self::Celsius => "degree C",
        })
    }
}

/// Language of the menus (Menu 990, default `English`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Language {
    /// English. Stored number 0.
    English = 0,
    /// Japanese. Stored number 1.
    Japanese = 1,
}

impl Language {
    /// Number of languages.
    pub const COUNT: u8 = 2;

    /// All languages, in the order of their stored numbers.
    pub const ALL: [Self; Self::COUNT as usize] = [Self::English, Self::Japanese];
}

impl std::fmt::Display for Language {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::English => "English",
            Self::Japanese => "Japanese",
        })
    }
}

macro_rules! impl_raw_setting_enum {
    ($type:ty, $name:literal, $detail:literal, {$($raw:literal => $variant:path),+ $(,)?}) => {
        impl TryFrom<u8> for $type {
            type Error = ValidationError;

            fn try_from(value: u8) -> Result<Self, Self::Error> {
                match value {
                    $($raw => Ok($variant),)+
                    _ => Err(ValidationError::SettingOutOfRange {
                        name: $name,
                        value,
                        detail: $detail,
                    }),
                }
            }
        }

        impl From<$type> for u8 {
            fn from(value: $type) -> Self {
                match value {
                    $($variant => $raw,)+
                }
            }
        }
    };
}

impl_raw_setting_enum!(LcdBrightness, "LCD brightness", "must be 0-2", {
    0 => LcdBrightness::Low,
    1 => LcdBrightness::Medium,
    2 => LcdBrightness::High,
});

impl_raw_setting_enum!(SingleBandDisplay, "single-band display", "must be 0-4", {
    0 => SingleBandDisplay::Off,
    1 => SingleBandDisplay::GpsAltitude,
    2 => SingleBandDisplay::GpsGroundSpeed,
    3 => SingleBandDisplay::Date,
    4 => SingleBandDisplay::DemodulationMode,
});

impl_raw_setting_enum!(MeterType, "meter type", "must be 0-2", {
    0 => MeterType::Type1,
    1 => MeterType::Type2,
    2 => MeterType::Type3,
});

impl_raw_setting_enum!(BackgroundColor, "background color", "must be 0-1", {
    0 => BackgroundColor::Black,
    1 => BackgroundColor::White,
});

impl_raw_setting_enum!(InformationBacklight, "information backlight", "must be 0-2", {
    0 => InformationBacklight::Off,
    1 => InformationBacklight::Lcd,
    2 => InformationBacklight::LcdAndKeys,
});

impl_raw_setting_enum!(AudioBalance, "audio balance", "must be 0-9", {
    0 => AudioBalance::A100B0,
    1 => AudioBalance::A100B25,
    2 => AudioBalance::A100B50,
    3 => AudioBalance::A100B75,
    4 => AudioBalance::A100B100,
    5 => AudioBalance::A75B100,
    6 => AudioBalance::A50B100,
    7 => AudioBalance::A25B100,
    8 => AudioBalance::A0B100,
    9 => AudioBalance::OperationBandOnly,
});

impl_raw_setting_enum!(CallsignReadout, "callsign readout", "must be 0-2", {
    0 => CallsignReadout::Standard,
    1 => CallsignReadout::FullPhonetics,
    2 => CallsignReadout::SuffixPhonetics,
});

impl_raw_setting_enum!(UsbAudioOutputLevel, "USB audio output level", "must be 0-6", {
    0 => UsbAudioOutputLevel::Level1,
    1 => UsbAudioOutputLevel::Level2,
    2 => UsbAudioOutputLevel::Level3,
    3 => UsbAudioOutputLevel::Level4,
    4 => UsbAudioOutputLevel::Level5,
    5 => UsbAudioOutputLevel::Level6,
    6 => UsbAudioOutputLevel::Level7,
});

impl_raw_setting_enum!(CursorShift, "cursor shift", "must be 0-3", {
    0 => CursorShift::Off,
    1 => CursorShift::Seconds1,
    2 => CursorShift::Seconds1_5,
    3 => CursorShift::Seconds2,
});

impl_raw_setting_enum!(UsbFunction, "USB function", "must be 0-1", {
    0 => UsbFunction::ComAndAudioOutput,
    1 => UsbFunction::MassStorage,
});

impl_raw_setting_enum!(MicrophonePfFunction, "microphone PF function", "must be an official menu code", {
    0 => MicrophonePfFunction::Recording,
    1 => MicrophonePfFunction::VoiceMessage1,
    2 => MicrophonePfFunction::VoiceMessage2,
    3 => MicrophonePfFunction::VoiceMessage3,
    4 => MicrophonePfFunction::VoiceMessage4,
    6 => MicrophonePfFunction::VoiceGuidance,
    7 => MicrophonePfFunction::BatteryLevel,
    8 => MicrophonePfFunction::Vox,
    9 => MicrophonePfFunction::GroupName,
    10 => MicrophonePfFunction::Balance,
    11 => MicrophonePfFunction::Gps,
    12 => MicrophonePfFunction::TrackLog,
    13 => MicrophonePfFunction::Squelch,
    14 => MicrophonePfFunction::Shift,
    15 => MicrophonePfFunction::Step,
    16 => MicrophonePfFunction::Power,
    17 => MicrophonePfFunction::KeyLock,
    18 => MicrophonePfFunction::Lockout,
    19 => MicrophonePfFunction::MemoryToVfo,
    20 => MicrophonePfFunction::ToneSelect,
    21 => MicrophonePfFunction::NewMemory,
    22 => MicrophonePfFunction::VoiceAlert,
    24 => MicrophonePfFunction::LcdBrightness,
    27 => MicrophonePfFunction::DtmfChannel0,
    28 => MicrophonePfFunction::EcholinkChannel0,
    29 => MicrophonePfFunction::Tone1750Hz,
    31 => MicrophonePfFunction::ScreenCapture,
    32 => MicrophonePfFunction::Mode,
    33 => MicrophonePfFunction::Menu,
    34 => MicrophonePfFunction::BandSelect,
    35 => MicrophonePfFunction::Vfo,
    36 => MicrophonePfFunction::MemoryRecall,
    37 => MicrophonePfFunction::Call,
    38 => MicrophonePfFunction::Message,
    39 => MicrophonePfFunction::List,
    40 => MicrophonePfFunction::Beacon,
    41 => MicrophonePfFunction::Reverse,
    42 => MicrophonePfFunction::Tone,
    44 => MicrophonePfFunction::Megahertz,
    45 => MicrophonePfFunction::Mark,
    46 => MicrophonePfFunction::Dual,
    47 => MicrophonePfFunction::Aprs,
    48 => MicrophonePfFunction::Object,
    49 => MicrophonePfFunction::Attenuator,
    50 => MicrophonePfFunction::Fine,
    51 => MicrophonePfFunction::Position,
    52 => MicrophonePfFunction::Band,
    53 => MicrophonePfFunction::Monitor,
    54 => MicrophonePfFunction::Up,
    55 => MicrophonePfFunction::Down,
});

impl_raw_setting_enum!(TransmitTimeout, "transmit timeout", "must be 0-10", {
    0 => TransmitTimeout::Seconds30,
    1 => TransmitTimeout::Seconds60,
    2 => TransmitTimeout::Seconds90,
    3 => TransmitTimeout::Seconds120,
    4 => TransmitTimeout::Seconds150,
    5 => TransmitTimeout::Seconds180,
    6 => TransmitTimeout::Seconds210,
    7 => TransmitTimeout::Seconds240,
    8 => TransmitTimeout::Seconds270,
    9 => TransmitTimeout::Seconds300,
    10 => TransmitTimeout::Seconds600,
});

impl_raw_setting_enum!(SsbHighCut, "SSB high-cut filter", "must be 0-4", {
    0 => SsbHighCut::Khz2_2,
    1 => SsbHighCut::Khz2_4,
    2 => SsbHighCut::Khz2_6,
    3 => SsbHighCut::Khz2_8,
    4 => SsbHighCut::Khz3_0,
});

impl_raw_setting_enum!(CwFilterWidth, "CW filter width", "must be 0-4", {
    0 => CwFilterWidth::Khz0_3,
    1 => CwFilterWidth::Khz0_5,
    2 => CwFilterWidth::Khz1_0,
    3 => CwFilterWidth::Khz1_5,
    4 => CwFilterWidth::Khz2_0,
});

impl_raw_setting_enum!(AmHighCut, "AM high-cut filter", "must be 0-3", {
    0 => AmHighCut::Khz3_0,
    1 => AmHighCut::Khz4_5,
    2 => AmHighCut::Khz6_0,
    3 => AmHighCut::Khz7_5,
});

impl_raw_setting_enum!(RepeaterCallKey, "repeater CALL key", "must be 0-1", {
    0 => RepeaterCallKey::CallChannel,
    1 => RepeaterCallKey::Tone1750Hz,
});

impl_raw_setting_enum!(DtmfToneDuration, "DTMF tone duration", "must be 0-2", {
    0 => DtmfToneDuration::Ms50,
    1 => DtmfToneDuration::Ms100,
    2 => DtmfToneDuration::Ms150,
});

impl_raw_setting_enum!(VoiceAnnounceMode, "voice announce mode", "must be 0-3", {
    0 => VoiceAnnounceMode::Off,
    1 => VoiceAnnounceMode::Manual,
    2 => VoiceAnnounceMode::Auto1,
    3 => VoiceAnnounceMode::Auto2,
});

impl_raw_setting_enum!(BatterySaverInterval, "battery saver interval", "must be 0-9", {
    0 => BatterySaverInterval::Off,
    1 => BatterySaverInterval::Seconds0_2,
    2 => BatterySaverInterval::Seconds0_4,
    3 => BatterySaverInterval::Seconds0_6,
    4 => BatterySaverInterval::Seconds0_8,
    5 => BatterySaverInterval::Seconds1,
    6 => BatterySaverInterval::Seconds2,
    7 => BatterySaverInterval::Seconds3,
    8 => BatterySaverInterval::Seconds4,
    9 => BatterySaverInterval::Seconds5,
});

impl_raw_setting_enum!(PcOutputInterface, "PC output interface", "must be 0-1", {
    0 => PcOutputInterface::Usb,
    1 => PcOutputInterface::Bluetooth,
});

impl_raw_setting_enum!(FrontPanelPfFunction, "front-panel PF function", "must be an official menu code", {
    0 => FrontPanelPfFunction::Recording,
    1 => FrontPanelPfFunction::VoiceMessage1,
    2 => FrontPanelPfFunction::VoiceMessage2,
    3 => FrontPanelPfFunction::VoiceMessage3,
    4 => FrontPanelPfFunction::VoiceMessage4,
    6 => FrontPanelPfFunction::VoiceGuidance,
    7 => FrontPanelPfFunction::BatteryLevel,
    8 => FrontPanelPfFunction::Vox,
    9 => FrontPanelPfFunction::GroupName,
    10 => FrontPanelPfFunction::Balance,
    11 => FrontPanelPfFunction::Gps,
    12 => FrontPanelPfFunction::TrackLog,
    13 => FrontPanelPfFunction::Squelch,
    14 => FrontPanelPfFunction::Shift,
    15 => FrontPanelPfFunction::Step,
    16 => FrontPanelPfFunction::Power,
    17 => FrontPanelPfFunction::KeyLock,
    18 => FrontPanelPfFunction::Lockout,
    19 => FrontPanelPfFunction::MemoryToVfo,
    20 => FrontPanelPfFunction::ToneSelect,
    21 => FrontPanelPfFunction::NewMemory,
    22 => FrontPanelPfFunction::VoiceAlert,
    24 => FrontPanelPfFunction::LcdBrightness,
    27 => FrontPanelPfFunction::DtmfChannel0,
    28 => FrontPanelPfFunction::EcholinkChannel0,
    29 => FrontPanelPfFunction::Tone1750Hz,
    30 => FrontPanelPfFunction::MemoryInput,
});

checked_integer_traits!(ScanRestartDelay, u8, as_seconds, ValidationError);

checked_integer_traits!(AutoMuteReturnDelay, u8, as_seconds, ValidationError);

checked_integer_traits!(BacklightTimer, u8, as_seconds, ValidationError);

checked_integer_traits!(LinkedVolumeLevel, u8, as_raw, ValidationError);

impl From<u8> for StoredFrontPanelPfAssignment {
    fn from(raw: u8) -> Self {
        FrontPanelPfFunction::try_from(raw).map_or_else(
            |_| Self::OffMenu(OffMenuPfCode::from_raw(raw)),
            Self::Official,
        )
    }
}

impl TryFrom<u8> for BacklightControl {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Manual),
            1 => Ok(Self::On),
            2 => Ok(Self::Auto),
            3 => Ok(Self::AutoDcIn),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "backlight control",
                value,
                detail: "must be 0-3",
            }),
        }
    }
}

impl From<BacklightControl> for u8 {
    fn from(control: BacklightControl) -> Self {
        control as Self
    }
}

impl TryFrom<u8> for LedControl {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if value & !0x03 == 0 {
            Ok(Self {
                receive: value & 0x01 != 0,
                fm_radio: value & 0x02 != 0,
            })
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "LED control",
                value,
                detail: "must contain only RX (0x01) and FM Radio (0x02) bits",
            })
        }
    }
}

impl From<LedControl> for u8 {
    fn from(value: LedControl) -> Self {
        Self::from(value.receive) | (Self::from(value.fm_radio) << 1)
    }
}

impl TryFrom<u8> for MicSensitivity {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::High),
            1 => Ok(Self::Medium),
            2 => Ok(Self::Low),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "mic sensitivity",
                value,
                detail: "must be 0-2",
            }),
        }
    }
}

impl From<MicSensitivity> for u8 {
    fn from(value: MicSensitivity) -> Self {
        value as Self
    }
}

impl TryFrom<u8> for VoiceGuideSpeed {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Speed1),
            1 => Ok(Self::Speed2),
            2 => Ok(Self::Speed3),
            3 => Ok(Self::Speed4),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "voice guide speed",
                value,
                detail: "must be 0-3",
            }),
        }
    }
}

impl From<VoiceGuideSpeed> for u8 {
    fn from(value: VoiceGuideSpeed) -> Self {
        value as Self
    }
}

impl TryFrom<u8> for BeatShift {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Type1),
            1 => Ok(Self::Type2),
            2 => Ok(Self::Type3),
            3 => Ok(Self::Type4),
            4 => Ok(Self::Type5),
            5 => Ok(Self::Type6),
            6 => Ok(Self::Type7),
            7 => Ok(Self::Type8),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "beat shift",
                value,
                detail: "must be 0-7",
            }),
        }
    }
}

impl From<BeatShift> for u8 {
    fn from(bs: BeatShift) -> Self {
        bs as Self
    }
}

impl TryFrom<u8> for AutoPowerOff {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Off),
            1 => Ok(Self::Min15),
            2 => Ok(Self::Min30),
            3 => Ok(Self::Min60),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "auto power off",
                value,
                detail: "must be 0-3",
            }),
        }
    }
}

impl From<AutoPowerOff> for u8 {
    fn from(apo: AutoPowerOff) -> Self {
        apo as Self
    }
}

impl TryFrom<u8> for KeyLockSelection {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if value & !0x03 == 0 {
            Ok(Self {
                keys: value & 0x01 != 0,
                frequency: value & 0x02 != 0,
            })
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "key lock selection",
                value,
                detail: "must contain only Key Lock (0x01) and Frequency Lock (0x02) bits",
            })
        }
    }
}

impl From<KeyLockSelection> for u8 {
    fn from(value: KeyLockSelection) -> Self {
        Self::from(value.keys) | (Self::from(value.frequency) << 1)
    }
}

checked_integer_traits!(StoredTimeZone, u8, as_raw, ValidationError);

impl TryFrom<u8> for Language {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::English),
            1 => Ok(Self::Japanese),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "language",
                value,
                detail: "must be 0-1",
            }),
        }
    }
}

impl From<Language> for u8 {
    fn from(value: Language) -> Self {
        value as Self
    }
}

impl TryFrom<u8> for SpeedDistanceUnit {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::MilesPerHour),
            1 => Ok(Self::KilometersPerHour),
            2 => Ok(Self::Knots),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "speed and distance unit",
                value,
                detail: "must be 0-2",
            }),
        }
    }
}

impl From<SpeedDistanceUnit> for u8 {
    fn from(value: SpeedDistanceUnit) -> Self {
        value as Self
    }
}

impl TryFrom<u8> for AltitudeRainUnit {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::FeetInch),
            1 => Ok(Self::MetersMm),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "altitude and rain unit",
                value,
                detail: "must be 0-1",
            }),
        }
    }
}

impl From<AltitudeRainUnit> for u8 {
    fn from(value: AltitudeRainUnit) -> Self {
        value as Self
    }
}

impl TryFrom<u8> for TemperatureUnit {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Fahrenheit),
            1 => Ok(Self::Celsius),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "temperature unit",
                value,
                detail: "must be 0-1",
            }),
        }
    }
}

impl From<TemperatureUnit> for u8 {
    fn from(value: TemperatureUnit) -> Self {
        value as Self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_settings_cover_menus_900_through_907() -> Result<(), ValidationError> {
        let settings = DisplaySettings {
            backlight_control: BacklightControl::Auto,
            backlight_timer: BacklightTimer::try_from(10)?,
            lcd_brightness: LcdBrightness::High,
            background_color: BackgroundColor::Black,
            power_on_message: PowerOnMessage::new("HELLO !!")?,
            single_band_display: SingleBandDisplay::Off,
            meter_type: MeterType::Type1,
            information_backlight: InformationBacklight::LcdAndKeys,
        };

        assert_eq!(settings.power_on_message.as_str(), "HELLO !!");
        assert_eq!(u8::from(settings.lcd_brightness), 2);
        assert_eq!(u8::from(settings.background_color), 0);
        Ok(())
    }

    #[test]
    fn audio_settings_cover_menus_910_through_91a() -> Result<(), ValidationError> {
        let settings = AudioSettings {
            balance: AudioBalance::A100B100,
            tx_equalizer: TxEqualizer::default(),
            rx_equalizer: RxEqualizer::default(),
            beep: true,
            beep_volume: LinkedVolumeLevel::try_from(4)?,
            voice_announce: VoiceAnnounceMode::Off,
            voice_announce_volume: LinkedVolumeLevel::VOLUME_LINK,
            voice_guidance_speed: VoiceGuideSpeed::Speed1,
            callsign_readout: CallsignReadout::Standard,
            usb_audio_output_level: UsbAudioOutputLevel::Level1,
        };

        assert!(settings.beep);
        assert_eq!(settings.beep_volume.fixed_level(), Some(4));
        assert_eq!(u8::from(settings.balance), 4);
        Ok(())
    }

    #[test]
    fn led_control_preserves_independent_bits() -> Result<(), ValidationError> {
        for raw in 0..=3 {
            let controls = LedControl::try_from(raw)?;
            assert_eq!(u8::from(controls), raw);
        }
        assert_eq!(LedControl::try_from(1)?, LedControl::new(true, false));
        assert_eq!(LedControl::try_from(2)?, LedControl::new(false, true));
        assert!(LedControl::try_from(4).is_err());
        Ok(())
    }

    #[test]
    fn tx_eq_level_validates_and_round_trips_raw() -> Result<(), Box<dyn std::error::Error>> {
        for db in TxEqLevel::MIN_DB..=TxEqLevel::MAX_DB {
            let level = TxEqLevel::new(db)?;
            assert_eq!(TxEqLevel::from_raw(level.as_raw()), Some(level));
            assert_eq!(TxEqLevel::try_from(u8::from(level))?, level);
            assert_eq!(level.as_db(), db);
        }
        assert!(TxEqLevel::new(-10).is_err());
        assert!(TxEqLevel::new(4).is_err());
        assert!(TxEqLevel::from_raw(13).is_none());
        assert!(TxEqLevel::try_from(13).is_err());
        Ok(())
    }

    #[test]
    fn rx_eq_level_validates_and_round_trips_raw() -> Result<(), Box<dyn std::error::Error>> {
        for db in RxEqLevel::MIN_DB..=RxEqLevel::MAX_DB {
            let level = RxEqLevel::new(db)?;
            assert_eq!(RxEqLevel::from_raw(level.as_raw()), Some(level));
            assert_eq!(RxEqLevel::try_from(u8::from(level))?, level);
            assert_eq!(level.as_db(), db);
        }
        assert!(RxEqLevel::new(-10).is_err());
        assert!(RxEqLevel::new(10).is_err());
        assert!(RxEqLevel::from_raw(19).is_none());
        assert!(RxEqLevel::try_from(19).is_err());
        Ok(())
    }

    #[test]
    fn power_on_message_preserves_printable_ascii_and_spaces() -> Result<(), ValidationError> {
        let msg = PowerOnMessage::new(" TH-D75~ ")?;
        assert_eq!(msg.as_str(), " TH-D75~ ");
        assert_eq!(msg.as_ref(), " TH-D75~ ");
        assert_eq!(msg.to_string(), " TH-D75~ ");
        assert_eq!(msg.len(), 9);
        assert!(!msg.is_empty());

        let empty = PowerOnMessage::try_from("")?;
        assert!(empty.is_empty());
        assert_eq!(empty.to_wire_bytes(), [0; PowerOnMessage::WIRE_LEN]);
        Ok(())
    }

    #[test]
    fn power_on_message_accepts_exact_text_byte_boundaries() -> Result<(), ValidationError> {
        let msg = PowerOnMessage::new(" ~")?;
        assert_eq!(msg.as_str(), " ~");
        assert_eq!(msg.to_wire_bytes().get(..2), Some(&b" ~"[..]));
        Ok(())
    }

    #[test]
    fn power_on_message_max_length_round_trips_without_a_terminator() -> Result<(), ValidationError>
    {
        let msg = PowerOnMessage::new("1234567890123456")?;
        assert_eq!(msg.len(), PowerOnMessage::MAX_LEN);
        assert_eq!(msg.to_wire_bytes(), *b"1234567890123456");
        assert_eq!(PowerOnMessage::try_from_wire(msg.to_wire_bytes())?, msg);
        Ok(())
    }

    #[test]
    fn power_on_message_short_wire_value_round_trips_with_nul_padding()
    -> Result<(), ValidationError> {
        let msg = PowerOnMessage::new("TH-D75 Ready")?;
        assert_eq!(msg.as_str(), "TH-D75 Ready");
        assert_eq!(msg.to_wire_bytes(), *b"TH-D75 Ready\0\0\0\0");
        assert_eq!(PowerOnMessage::try_from_wire(msg.to_wire_bytes())?, msg);
        Ok(())
    }

    #[test]
    fn power_on_message_reports_exact_length_error() {
        assert!(matches!(
            PowerOnMessage::new("12345678901234567"),
            Err(ValidationError::PowerOnMessageTooLong { len: 17 })
        ));
    }

    #[test]
    fn power_on_message_rejects_every_non_printable_boundary_with_exact_offset() {
        for (text, offset, value) in [
            ("\u{1f}", 0, 0x1F),
            ("D75\nREADY", 3, b'\n'),
            ("D75\0READY", 3, 0),
            ("\u{7f}", 0, 0x7F),
            ("D75 ✓", 4, 0xE2),
        ] {
            assert!(matches!(
                PowerOnMessage::new(text),
                Err(ValidationError::InvalidPowerOnMessageByte {
                    offset: actual_offset,
                    value: actual_value,
                }) if actual_offset == offset && actual_value == value
            ));
        }
    }

    #[test]
    fn power_on_message_wire_decode_rejects_control_bytes_and_data_after_nul() {
        let mut control = [0; PowerOnMessage::WIRE_LEN];
        control[0] = b'D';
        control[1] = 0x1F;
        assert!(matches!(
            PowerOnMessage::try_from_wire(control),
            Err(ValidationError::InvalidPowerOnMessageByte {
                offset: 1,
                value: 0x1F,
            })
        ));

        let mut data_after_nul = [0; PowerOnMessage::WIRE_LEN];
        data_after_nul[..5].copy_from_slice(b"D\0BAD");
        assert!(matches!(
            PowerOnMessage::try_from_wire(data_after_nul),
            Err(ValidationError::PowerOnMessageDataAfterNul {
                terminator_offset: 1,
                offset: 2,
                value: b'B',
            })
        ));
    }

    #[test]
    fn exact_selector_types_round_trip_and_reject_out_of_domain_values()
    -> Result<(), ValidationError> {
        for raw in 0..=10 {
            let value = TransmitTimeout::try_from(raw)?;
            assert_eq!(u8::from(value), raw);
        }
        assert_eq!(TransmitTimeout::Seconds600.as_seconds(), 600);
        assert!(TransmitTimeout::try_from(11).is_err());

        for raw in 0..=4 {
            assert_eq!(u8::from(SsbHighCut::try_from(raw)?), raw);
            assert_eq!(u8::from(CwFilterWidth::try_from(raw)?), raw);
        }
        assert!(SsbHighCut::try_from(5).is_err());
        assert!(CwFilterWidth::try_from(5).is_err());

        for raw in 0..=3 {
            assert_eq!(u8::from(AmHighCut::try_from(raw)?), raw);
            assert_eq!(u8::from(VoiceAnnounceMode::try_from(raw)?), raw);
            assert_eq!(u8::from(VoiceGuideSpeed::try_from(raw)?), raw);
        }
        assert!(AmHighCut::try_from(4).is_err());
        assert!(VoiceAnnounceMode::try_from(4).is_err());
        assert!(VoiceGuideSpeed::try_from(4).is_err());

        for raw in 0..=9 {
            assert_eq!(u8::from(BatterySaverInterval::try_from(raw)?), raw);
            assert_eq!(u8::from(AudioBalance::try_from(raw)?), raw);
        }
        assert!(BatterySaverInterval::try_from(10).is_err());
        assert!(AudioBalance::try_from(10).is_err());

        for raw in 0..=2 {
            assert_eq!(u8::from(DtmfToneDuration::try_from(raw)?), raw);
            assert_eq!(u8::from(MicSensitivity::try_from(raw)?), raw);
            assert_eq!(u8::from(LcdBrightness::try_from(raw)?), raw);
            assert_eq!(u8::from(MeterType::try_from(raw)?), raw);
            assert_eq!(u8::from(InformationBacklight::try_from(raw)?), raw);
            assert_eq!(u8::from(CallsignReadout::try_from(raw)?), raw);
        }
        assert!(DtmfToneDuration::try_from(3).is_err());
        assert!(MicSensitivity::try_from(3).is_err());
        assert!(LcdBrightness::try_from(3).is_err());
        assert!(MeterType::try_from(3).is_err());
        assert!(InformationBacklight::try_from(3).is_err());
        assert!(CallsignReadout::try_from(3).is_err());

        for raw in 0..=4 {
            assert_eq!(u8::from(SingleBandDisplay::try_from(raw)?), raw);
        }
        assert!(SingleBandDisplay::try_from(5).is_err());

        for raw in 0..=6 {
            assert_eq!(u8::from(UsbAudioOutputLevel::try_from(raw)?), raw);
        }
        assert!(UsbAudioOutputLevel::try_from(7).is_err());

        for raw in 0..KeyLockSelection::COUNT {
            assert_eq!(u8::from(KeyLockSelection::try_from(raw)?), raw);
        }
        assert!(KeyLockSelection::try_from(KeyLockSelection::COUNT).is_err());
        Ok(())
    }

    #[test]
    fn microphone_pf_domain_preserves_registry_gaps() -> Result<(), ValidationError> {
        const GAPS: &[u8] = &[5, 23, 25, 26, 30, 43];
        for raw in 0..=55 {
            if GAPS.contains(&raw) {
                assert!(MicrophonePfFunction::try_from(raw).is_err());
            } else {
                assert_eq!(u8::from(MicrophonePfFunction::try_from(raw)?), raw);
            }
        }
        assert!(MicrophonePfFunction::try_from(56).is_err());
        Ok(())
    }

    #[test]
    fn stored_time_zone_validates_registry_selector_domain() -> Result<(), ValidationError> {
        for raw in (0..=52).chain(56..=112).chain(201..=203) {
            assert_eq!(u8::from(StoredTimeZone::try_from(raw)?), raw);
        }
        for raw in [53, 54, 55, 113, 200, 204, u8::MAX] {
            assert!(StoredTimeZone::try_from(raw).is_err());
        }
        Ok(())
    }

    #[test]
    fn bounded_settings_newtypes_reject_values_instead_of_clamping() -> Result<(), ValidationError>
    {
        assert!(ScanRestartDelay::new(0).is_err());
        assert_eq!(ScanRestartDelay::try_from(1)?.as_seconds(), 1);
        assert_eq!(ScanRestartDelay::try_from(10)?.as_seconds(), 10);
        assert!(ScanRestartDelay::new(11).is_err());

        assert!(AutoMuteReturnDelay::new(0).is_err());
        assert_eq!(AutoMuteReturnDelay::try_from(1)?.as_seconds(), 1);
        assert_eq!(AutoMuteReturnDelay::try_from(10)?.as_seconds(), 10);
        assert!(AutoMuteReturnDelay::new(11).is_err());

        assert!(BacklightTimer::new(2).is_err());
        assert_eq!(BacklightTimer::try_from(3)?.as_seconds(), 3);
        assert_eq!(BacklightTimer::try_from(60)?.as_seconds(), 60);
        assert!(BacklightTimer::new(61).is_err());

        assert_eq!(
            LinkedVolumeLevel::try_from(0)?,
            LinkedVolumeLevel::VOLUME_LINK
        );
        assert_eq!(LinkedVolumeLevel::try_from(7)?.fixed_level(), Some(7));
        assert!(LinkedVolumeLevel::try_from(8).is_err());
        Ok(())
    }

    #[test]
    fn pf_assignments_preserve_off_menu_bytes_without_making_them_writable()
    -> Result<(), ValidationError> {
        for raw in 0..=30 {
            let official = FrontPanelPfFunction::try_from(raw);
            if matches!(raw, 5 | 23 | 25 | 26) {
                assert!(official.is_err());
                assert!(matches!(
                    StoredFrontPanelPfAssignment::from(raw),
                    StoredFrontPanelPfAssignment::OffMenu(_)
                ));
            } else {
                let value = official?;
                assert_eq!(u8::from(value), raw);
                assert_eq!(
                    StoredFrontPanelPfAssignment::from(raw),
                    StoredFrontPanelPfAssignment::Official(value)
                );
            }
        }
        let off_menu = StoredFrontPanelPfAssignment::from(0xFF);
        assert_eq!(off_menu.as_raw(), 0xFF);
        assert!(matches!(off_menu, StoredFrontPanelPfAssignment::OffMenu(_)));
        Ok(())
    }

    #[test]
    fn display_units_include_coordinate_and_grid_formats() {
        let units = DisplayUnits {
            speed_distance: SpeedDistanceUnit::MilesPerHour,
            altitude_rain: AltitudeRainUnit::FeetInch,
            temperature: TemperatureUnit::Fahrenheit,
            coordinates: CoordinateFormat::Dmm,
            grid_square: GridSquareFormat::Maidenhead,
        };
        assert_eq!(units.coordinates, CoordinateFormat::Dmm);
        assert_eq!(units.grid_square, GridSquareFormat::Maidenhead);
    }

    fn assert_closed_settings_domain<T>(
        all: &[T],
        count: u8,
    ) -> Result<(), Box<dyn std::error::Error>>
    where
        T: Copy + PartialEq + std::fmt::Debug + TryFrom<u8, Error = ValidationError> + Into<u8>,
    {
        assert_eq!(all.len(), usize::from(count), "ALL length must equal COUNT");
        for (previous, current) in all.iter().zip(all.iter().skip(1)) {
            let previous_raw: u8 = (*previous).into();
            let current_raw: u8 = (*current).into();
            assert!(
                previous_raw < current_raw,
                "ALL must ascend by raw value: {previous:?} then {current:?}"
            );
        }
        for &variant in all {
            let raw: u8 = variant.into();
            let decoded = T::try_from(raw)?;
            assert_eq!(decoded, variant, "raw {raw} must decode back to ALL entry");
        }
        Ok(())
    }

    #[test]
    fn all_constants_cover_each_closed_settings_domain_in_raw_order()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_closed_settings_domain(&BacklightControl::ALL, BacklightControl::COUNT)?;
        assert_closed_settings_domain(&LcdBrightness::ALL, LcdBrightness::COUNT)?;
        assert_closed_settings_domain(&SingleBandDisplay::ALL, SingleBandDisplay::COUNT)?;
        assert_closed_settings_domain(&MeterType::ALL, MeterType::COUNT)?;
        assert_closed_settings_domain(&BackgroundColor::ALL, BackgroundColor::COUNT)?;
        assert_closed_settings_domain(&InformationBacklight::ALL, InformationBacklight::COUNT)?;
        assert_closed_settings_domain(&AudioBalance::ALL, AudioBalance::COUNT)?;
        assert_closed_settings_domain(&CallsignReadout::ALL, CallsignReadout::COUNT)?;
        assert_closed_settings_domain(&UsbAudioOutputLevel::ALL, UsbAudioOutputLevel::COUNT)?;
        assert_closed_settings_domain(&MicSensitivity::ALL, MicSensitivity::COUNT)?;
        assert_closed_settings_domain(&VoiceGuideSpeed::ALL, VoiceGuideSpeed::COUNT)?;
        assert_closed_settings_domain(&BeatShift::ALL, BeatShift::COUNT)?;
        assert_closed_settings_domain(&TransmitTimeout::ALL, TransmitTimeout::COUNT)?;
        assert_closed_settings_domain(&SsbHighCut::ALL, SsbHighCut::COUNT)?;
        assert_closed_settings_domain(&CwFilterWidth::ALL, CwFilterWidth::COUNT)?;
        assert_closed_settings_domain(&AmHighCut::ALL, AmHighCut::COUNT)?;
        assert_closed_settings_domain(&RepeaterCallKey::ALL, RepeaterCallKey::COUNT)?;
        assert_closed_settings_domain(&DtmfToneDuration::ALL, DtmfToneDuration::COUNT)?;
        assert_closed_settings_domain(&VoiceAnnounceMode::ALL, VoiceAnnounceMode::COUNT)?;
        assert_closed_settings_domain(&BatterySaverInterval::ALL, BatterySaverInterval::COUNT)?;
        assert_closed_settings_domain(&PcOutputInterface::ALL, PcOutputInterface::COUNT)?;
        assert_closed_settings_domain(&FrontPanelPfFunction::ALL, FrontPanelPfFunction::COUNT)?;
        assert_closed_settings_domain(&MicrophonePfFunction::ALL, MicrophonePfFunction::COUNT)?;
        assert_closed_settings_domain(&CursorShift::ALL, CursorShift::COUNT)?;
        assert_closed_settings_domain(&UsbFunction::ALL, UsbFunction::COUNT)?;
        assert_closed_settings_domain(&AutoPowerOff::ALL, AutoPowerOff::COUNT)?;
        assert_closed_settings_domain(&SpeedDistanceUnit::ALL, SpeedDistanceUnit::COUNT)?;
        assert_closed_settings_domain(&AltitudeRainUnit::ALL, AltitudeRainUnit::COUNT)?;
        assert_closed_settings_domain(&TemperatureUnit::ALL, TemperatureUnit::COUNT)?;
        assert_closed_settings_domain(&Language::ALL, Language::COUNT)?;
        Ok(())
    }

    #[test]
    fn display_labels_render_display_and_audio_menu_text() {
        assert_eq!(BacklightControl::Manual.to_string(), "Manual");
        assert_eq!(BacklightControl::AutoDcIn.to_string(), "Auto (DC-IN)");
        assert_eq!(LcdBrightness::Low.to_string(), "Low");
        assert_eq!(LcdBrightness::High.to_string(), "High");
        assert_eq!(SingleBandDisplay::GpsAltitude.to_string(), "GPS (Altitude)");
        assert_eq!(
            SingleBandDisplay::DemodulationMode.to_string(),
            "Demodulation Mode"
        );
        assert_eq!(MeterType::Type1.to_string(), "Type1");
        assert_eq!(MeterType::Type3.to_string(), "Type3");
        assert_eq!(BackgroundColor::Black.to_string(), "Black");
        assert_eq!(BackgroundColor::White.to_string(), "White");
        assert_eq!(InformationBacklight::Lcd.to_string(), "LCD");
        assert_eq!(InformationBacklight::LcdAndKeys.to_string(), "LCD + Key");
        assert_eq!(AudioBalance::A100B0.to_string(), "A:100/B:0");
        assert_eq!(
            AudioBalance::OperationBandOnly.to_string(),
            "Operation Band Only"
        );
        assert_eq!(CallsignReadout::Standard.to_string(), "Standard");
        assert_eq!(
            CallsignReadout::SuffixPhonetics.to_string(),
            "Phonetics (Suffix)"
        );
        assert_eq!(UsbAudioOutputLevel::Level1.to_string(), "Level 1");
        assert_eq!(UsbAudioOutputLevel::Level7.to_string(), "Level 7");
        assert_eq!(VoiceAnnounceMode::Off.to_string(), "Off");
        assert_eq!(VoiceAnnounceMode::Auto2.to_string(), "Auto2");
        assert_eq!(VoiceGuideSpeed::Speed1.to_string(), "Speed 1");
        assert_eq!(VoiceGuideSpeed::Speed4.to_string(), "Speed 4");
    }

    #[test]
    fn display_labels_render_txrx_and_system_menu_text() {
        assert_eq!(MicSensitivity::High.to_string(), "High");
        assert_eq!(MicSensitivity::Low.to_string(), "Low");
        assert_eq!(BeatShift::Type1.to_string(), "Type1");
        assert_eq!(BeatShift::Type8.to_string(), "Type8");
        assert_eq!(TransmitTimeout::Seconds30.to_string(), "0.5 min");
        assert_eq!(TransmitTimeout::Seconds600.to_string(), "10.0 min");
        assert_eq!(SsbHighCut::Khz2_2.to_string(), "2.2 kHz");
        assert_eq!(SsbHighCut::Khz3_0.to_string(), "3.0 kHz");
        assert_eq!(CwFilterWidth::Khz0_3.to_string(), "0.3 kHz");
        assert_eq!(CwFilterWidth::Khz2_0.to_string(), "2.0 kHz");
        assert_eq!(AmHighCut::Khz3_0.to_string(), "3.0 kHz");
        assert_eq!(AmHighCut::Khz7_5.to_string(), "7.5 kHz");
        assert_eq!(RepeaterCallKey::CallChannel.to_string(), "CALL");
        assert_eq!(RepeaterCallKey::Tone1750Hz.to_string(), "1,750 [Hz]");
        assert_eq!(DtmfToneDuration::Ms50.to_string(), "50 ms");
        assert_eq!(DtmfToneDuration::Ms150.to_string(), "150 ms");
        assert_eq!(BatterySaverInterval::Off.to_string(), "Off");
        assert_eq!(BatterySaverInterval::Seconds0_2.to_string(), "0.2 s");
        assert_eq!(BatterySaverInterval::Seconds5.to_string(), "5.0 s");
        assert_eq!(AutoPowerOff::Off.to_string(), "Off");
        assert_eq!(AutoPowerOff::Min60.to_string(), "60 min");
        assert_eq!(CursorShift::Off.to_string(), "Off");
        assert_eq!(CursorShift::Seconds1_5.to_string(), "1.5 s");
        assert_eq!(SpeedDistanceUnit::MilesPerHour.to_string(), "mi/h , mile");
        assert_eq!(SpeedDistanceUnit::Knots.to_string(), "knots , nm");
        assert_eq!(AltitudeRainUnit::FeetInch.to_string(), "feet , inch");
        assert_eq!(AltitudeRainUnit::MetersMm.to_string(), "m , mm");
        assert_eq!(TemperatureUnit::Fahrenheit.to_string(), "degree F");
        assert_eq!(TemperatureUnit::Celsius.to_string(), "degree C");
        assert_eq!(Language::English.to_string(), "English");
        assert_eq!(Language::Japanese.to_string(), "Japanese");
    }

    #[test]
    fn display_labels_render_pf_key_and_interface_menu_text() {
        assert_eq!(FrontPanelPfFunction::Squelch.to_string(), "SQL");
        assert_eq!(FrontPanelPfFunction::Power.to_string(), "LOW");
        assert_eq!(
            FrontPanelPfFunction::Tone1750Hz.to_string(),
            "1,750 [Hz] Tone"
        );
        assert_eq!(FrontPanelPfFunction::MemoryInput.to_string(), "M.IN");
        assert_eq!(MicrophonePfFunction::BandSelect.to_string(), "A/B");
        assert_eq!(MicrophonePfFunction::Megahertz.to_string(), "MHz");
        assert_eq!(MicrophonePfFunction::Down.to_string(), "DOWN");
        assert_eq!(PcOutputInterface::Usb.to_string(), "USB");
        assert_eq!(PcOutputInterface::Bluetooth.to_string(), "Bluetooth");
        assert_eq!(
            UsbFunction::ComAndAudioOutput.to_string(),
            "COM + AF/IF Output"
        );
        assert_eq!(UsbFunction::MassStorage.to_string(), "Mass Storage");
    }
}
