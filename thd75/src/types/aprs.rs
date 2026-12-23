//! Settings of the APRS menus, 402 and 500 to 595.
//!
//! | Menu | Setting | Type |
//! |------|---------|------|
//! | 402 | how much of the position is left out | [`PositionAmbiguity`] |
//! | 500 | callsign | [`AprsCallsign`] |
//! | 501 | icon | [`AprsIcon`] |
//! | 502 | position comment | [`PositionComment`] |
//! | 503 | five status texts | [`StoredStatusText`], [`StatusTextSlot`] |
//! | 504 | packet path | [`PacketPath`] |
//! | 505 | speed | [`PacketDataRate`] |
//! | 506-509 | data band, busy channel, start delay, lock | [`TncDataBand`], [`DcdSense`], [`TxDelay`], [`AprsLock`] |
//! | 510-513 | when a beacon is sent | [`BeaconControl`] |
//! | 520-523 | voice frequency in a beacon | [`QsySettings`] |
//! | 530-535 | `SmartBeaconing` | [`StoredSmartBeaconingSettings`] |
//! | 540-542 | waypoints for a computer or GPS device | [`WaypointSettings`] |
//! | 550, 551 | which packets are shown | [`PacketFilter`] |
//! | 560 | twenty phrases for messages | [`UserPhrase`] |
//! | 561-564 | automatic answer to a message | [`AutoReplySettings`] |
//! | 570-574 | beeps, and how a packet is shown | [`NotificationSettings`], [`DisplayArea`], [`InterruptTime`] |
//! | 580-588 | digipeater | [`StoredDigipeaterSettings`] |
//! | 591 | network | [`AprsNetwork`] |
//! | 592, 593 | voice alert | [`VoiceAlertSettings`] |
//! | 594, 595 | groups of messages and bulletins | [`MessageGroupCodes`], [`BulletinGroupCodes`] |
//!
//! [`MemoryImage::menu_setting`](crate::MemoryImage::menu_setting) reads them
//! from a backup, by names such as `aprs.MyCallsign`, and
//! [`schema`](crate::memory::schema) changes them. The commands
//! [`CS`](AprsCallsign), [`AS`](PacketDataRate), [`PT`](BeaconMode) and
//! [`TN`](TncDataBand) reach some of them directly.
//!
//! The station list of the radio also has the stations that it heard through a
//! digipeater, with the path.

use std::{collections::HashSet, fmt};

use ax25_codec::{Ax25Address, Ax25Error, Callsign, Ssid};
use checked_newtype::{checked_integer_traits, checked_string_traits};

use crate::error::ValidationError;
use crate::types::{
    aprs_icon::AprsIcon,
    radio_params::{BeaconMode, PacketDataRate},
    settings::SpeedDistanceUnit,
    tone::CtcssCode,
};

/// The APRS settings as one value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AprsSettings {
    /// Own callsign (Menu 500), `None` if the radio has none.
    pub my_callsign: Option<AprsCallsign>,
    /// Own icon on the map (Menu 501).
    pub icon: AprsIcon,
    /// Comment that goes with the position (Menu 502).
    pub position_comment: PositionComment,
    /// The five status texts (Menu 503).
    pub status_texts: [StoredStatusText; 5],
    /// The status text that the radio sends (Menu 503).
    pub active_status_text: StatusTextSlot,
    /// Path through digipeaters (Menu 504).
    pub packet_path: PacketPath,
    /// Speed (Menu 505).
    pub data_rate: PacketDataRate,
    /// Band for packets (Menu 506).
    pub data_band: TncDataBand,
    /// When the radio waits for a free channel (Menu 507).
    pub dcd_sense: DcdSense,
    /// Time before the first data (Menu 508).
    pub tx_delay: TxDelay,
    /// When the radio sends its position (Menus 510 to 513).
    pub beacon_control: BeaconControl,
    /// Settings of `SmartBeaconing` (Menus 530 to 535).
    pub smart_beaconing: StoredSmartBeaconingSettings,
    /// What the APRS lock locks (Menu 509).
    pub aprs_lock: AprsLock,
    /// How much of the position is left out (Menu 402).
    pub position_ambiguity: PositionAmbiguity,
    /// Waypoints for a computer or GPS device (Menus 540 to 542).
    pub waypoint: WaypointSettings,
    /// Which packets the radio shows (Menus 550 and 551).
    pub packet_filter: PacketFilter,
    /// Phrases for messages (Menu 560).
    pub user_phrases: [UserPhrase; 20],
    /// Automatic answer to a message (Menus 561 to 564).
    pub auto_reply: AutoReplySettings,
    /// Beeps (Menus 570 to 572).
    pub notification: NotificationSettings,
    /// Digipeater (Menus 580 to 588).
    pub digipeater: StoredDigipeaterSettings,
    /// Voice frequency in a beacon (Menus 520 to 523).
    pub qsy: QsySettings,
    /// Whether the radio sends and edits objects (Menu 516).
    pub object_functions: bool,
    /// Voice alert (Menus 592 and 593).
    pub voice_alert: VoiceAlertSettings,
    /// Groups whose messages the radio shows (Menu 594).
    pub message_group_codes: MessageGroupCodes,
    /// Groups whose bulletins the radio shows (Menu 595).
    pub bulletin_group_codes: BulletinGroupCodes,
    /// Settings for NAVITRA.
    pub navitra: NavitraSettings,
    /// Network (Menu 591).
    pub network: AprsNetwork,
    /// Where the radio shows a packet (Menu 573).
    pub display_area: DisplayArea,
    /// How long it shows a packet (Menu 574).
    pub interrupt_time: InterruptTime,
    /// Whether the voice guidance speaks at an APRS packet (Menu 575, default off).
    pub aprs_voice: bool,
}

/// Callsign of an APRS station: 1 to 6 capital letters and digits, and an SSID
/// from `-1` to `-15` or none.
///
/// It is the own callsign in Menu 500 and in the command `CS`. `N0CALL-0` and
/// `N0CALL-07` are refused: no SSID means 0, and there is no leading zero.
///
/// ```
/// use kenwood_thd75::types::AprsCallsign;
///
/// let station = AprsCallsign::new("N0CALL-9")?;
/// assert_eq!(station.base_callsign().as_str(), "N0CALL");
/// assert_eq!(station.to_string(), "N0CALL-9");
/// assert!(AprsCallsign::new("N0CALL-0").is_err());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AprsCallsign(Ax25Address);

impl AprsCallsign {
    /// Most characters, with the SSID.
    pub const MAX_LEN: usize = 9;

    /// Reads a callsign.
    ///
    /// # Errors
    ///
    /// An [`Ax25Error`] for an empty text, a small letter, any other character,
    /// more than six characters before the SSID and an SSID in another form.
    pub fn new(value: &str) -> Result<Self, Ax25Error> {
        value.parse().map(Self)
    }

    /// The callsign of an AX.25 address.
    #[must_use]
    pub const fn from_address(address: Ax25Address) -> Self {
        Self(address)
    }

    /// The AX.25 address.
    #[must_use]
    pub const fn address(&self) -> &Ax25Address {
        &self.0
    }

    /// Turns the callsign into the AX.25 address.
    #[must_use]
    pub fn into_address(self) -> Ax25Address {
        self.0
    }

    /// The callsign without the SSID.
    #[must_use]
    pub const fn base_callsign(&self) -> &Callsign {
        &self.0.callsign
    }

    /// The SSID, 0 if there is none.
    #[must_use]
    pub const fn ssid(&self) -> Ssid {
        self.0.ssid
    }
}

impl fmt::Display for AprsCallsign {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::str::FromStr for AprsCallsign {
    type Err = Ax25Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl From<Ax25Address> for AprsCallsign {
    fn from(address: Ax25Address) -> Self {
        Self::from_address(address)
    }
}

/// Band for packets (Menu 506, default Band A). The command `TN` reads and sets
/// it together with the mode of the TNC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TncDataBand {
    /// Band A. Number 0.
    A,
    /// Band B. Number 1.
    B,
}

impl TncDataBand {
    /// Number of bands.
    pub const COUNT: u8 = 2;

    /// The band of a new radio, Band A.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self::A
    }
}

impl fmt::Display for TncDataBand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::A => "Band A",
            Self::B => "Band B",
        })
    }
}

impl TryFrom<u8> for TncDataBand {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::A),
            1 => Ok(Self::B),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "TNC data band",
                value,
                detail: "must be 0 (Band A) or 1 (Band B)",
            }),
        }
    }
}

impl From<TncDataBand> for u8 {
    fn from(value: TncDataBand) -> Self {
        match value {
            TncDataBand::A => 0,
            TncDataBand::B => 1,
        }
    }
}

/// What makes the radio wait before it sends a packet (Menu 507, default
/// `Busy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DcdSense {
    /// Any signal on the data band. Stored number 0.
    Busy,
    /// Packet data on the data band. Stored number 1.
    DetectData,
    /// Nothing: it sends at once, `Off (Ignore)` in the menu. Stored number 2.
    Off,
}

impl DcdSense {
    /// The value of a new radio, `Busy`.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self::Busy
    }
}

impl TryFrom<u8> for DcdSense {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Busy),
            1 => Ok(Self::DetectData),
            2 => Ok(Self::Off),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS DCD sense",
                value,
                detail: "must be 0 (Busy), 1 (Detect Data), or 2 (Off)",
            }),
        }
    }
}

impl From<DcdSense> for u8 {
    fn from(value: DcdSense) -> Self {
        match value {
            DcdSense::Busy => 0,
            DcdSense::DetectData => 1,
            DcdSense::Off => 2,
        }
    }
}

/// Time between the start of a transmission and its first data (Menu 508,
/// default 200 ms).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TxDelay {
    /// 100 ms. Stored number 0.
    Ms100,
    /// 150 ms. Stored number 1.
    Ms150,
    /// 200 ms. Stored number 2.
    Ms200,
    /// 300 ms. Stored number 3.
    Ms300,
    /// 400 ms. Stored number 4.
    Ms400,
    /// 500 ms. Stored number 5.
    Ms500,
    /// 750 ms. Stored number 6.
    Ms750,
    /// 1000 ms. Stored number 7.
    Ms1000,
}

impl TxDelay {
    /// The time of a new radio, 200 ms.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self::Ms200
    }

    /// The choice for a time in ms.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IntegerOutOfRange`] unless the menu has this time.
    pub const fn new(milliseconds: u16) -> Result<Self, ValidationError> {
        match milliseconds {
            100 => Ok(Self::Ms100),
            150 => Ok(Self::Ms150),
            200 => Ok(Self::Ms200),
            300 => Ok(Self::Ms300),
            400 => Ok(Self::Ms400),
            500 => Ok(Self::Ms500),
            750 => Ok(Self::Ms750),
            1000 => Ok(Self::Ms1000),
            _ => Err(ValidationError::IntegerOutOfRange {
                name: "APRS TX delay",
                value: milliseconds as i64,
                detail: "must be 100, 150, 200, 300, 400, 500, 750, or 1000 ms",
            }),
        }
    }

    /// The time in ms.
    #[must_use]
    pub const fn as_milliseconds(self) -> u16 {
        match self {
            Self::Ms100 => 100,
            Self::Ms150 => 150,
            Self::Ms200 => 200,
            Self::Ms300 => 300,
            Self::Ms400 => 400,
            Self::Ms500 => 500,
            Self::Ms750 => 750,
            Self::Ms1000 => 1000,
        }
    }

    /// The stored number, 0 to 7.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        match self {
            Self::Ms100 => 0,
            Self::Ms150 => 1,
            Self::Ms200 => 2,
            Self::Ms300 => 3,
            Self::Ms400 => 4,
            Self::Ms500 => 5,
            Self::Ms750 => 6,
            Self::Ms1000 => 7,
        }
    }
}

impl TryFrom<u8> for TxDelay {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Ms100),
            1 => Ok(Self::Ms150),
            2 => Ok(Self::Ms200),
            3 => Ok(Self::Ms300),
            4 => Ok(Self::Ms400),
            5 => Ok(Self::Ms500),
            6 => Ok(Self::Ms750),
            7 => Ok(Self::Ms1000),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS TX delay",
                value,
                detail: "must be raw 0-7 (100, 150, 200, 300, 400, 500, 750, or 1000 ms)",
            }),
        }
    }
}

impl From<TxDelay> for u8 {
    fn from(value: TxDelay) -> Self {
        value.as_raw()
    }
}

/// When the radio sends its position: Menus 510 to 513.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BeaconControl {
    /// What starts a beacon (Menu 510).
    pub method: BeaconMode,
    /// Time between two beacons in the mode `Auto` (Menu 511).
    pub initial_interval: BeaconInterval,
    /// Whether the time doubles after each beacon, up to 30 minutes (Menu 512,
    /// default on).
    pub decay: bool,
    /// Whether the packet path changes with the time since the last beacon (Menu
    /// 513, default on).
    pub proportional_pathing: bool,
}

impl BeaconControl {
    /// The settings of a new radio: `Auto`, 1 minute, and both others on.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self {
            method: BeaconMode::Auto,
            initial_interval: BeaconInterval::factory_default(),
            decay: true,
            proportional_pathing: true,
        }
    }
}

/// Time between two beacons in the mode `Auto` (Menu 511, default 1 minute).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BeaconInterval {
    /// 12 seconds, `0.2` in the menu. Stored number 0.
    Sec12,
    /// 30 seconds, `0.5` in the menu. Stored number 1.
    Sec30,
    /// 1 minute. Stored number 2.
    Min1,
    /// 2 minutes. Stored number 3.
    Min2,
    /// 3 minutes. Stored number 4.
    Min3,
    /// 5 minutes. Stored number 5.
    Min5,
    /// 10 minutes. Stored number 6.
    Min10,
    /// 20 minutes. Stored number 7.
    Min20,
    /// 30 minutes. Stored number 8.
    Min30,
    /// 60 minutes. Stored number 9.
    Min60,
}

impl BeaconInterval {
    /// The time of a new radio, 1 minute.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self::Min1
    }

    /// The time in seconds.
    #[must_use]
    pub const fn as_seconds(self) -> u16 {
        match self {
            Self::Sec12 => 12,
            Self::Sec30 => 30,
            Self::Min1 => 60,
            Self::Min2 => 120,
            Self::Min3 => 180,
            Self::Min5 => 300,
            Self::Min10 => 600,
            Self::Min20 => 1200,
            Self::Min30 => 1800,
            Self::Min60 => 3600,
        }
    }

    /// The stored number, 0 to 9.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        match self {
            Self::Sec12 => 0,
            Self::Sec30 => 1,
            Self::Min1 => 2,
            Self::Min2 => 3,
            Self::Min3 => 4,
            Self::Min5 => 5,
            Self::Min10 => 6,
            Self::Min20 => 7,
            Self::Min30 => 8,
            Self::Min60 => 9,
        }
    }
}

impl TryFrom<u8> for BeaconInterval {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Sec12),
            1 => Ok(Self::Sec30),
            2 => Ok(Self::Min1),
            3 => Ok(Self::Min2),
            4 => Ok(Self::Min3),
            5 => Ok(Self::Min5),
            6 => Ok(Self::Min10),
            7 => Ok(Self::Min20),
            8 => Ok(Self::Min30),
            9 => Ok(Self::Min60),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS initial beacon interval",
                value,
                detail: "must be raw 0-9 (0.2, 0.5, 1, 2, 3, 5, 10, 20, 30, or 60 minutes)",
            }),
        }
    }
}

impl From<BeaconInterval> for u8 {
    fn from(value: BeaconInterval) -> Self {
        value.as_raw()
    }
}

/// What the APRS lock locks (Menu 509, default nothing). The three choices are
/// independent; the memory has a bit for each (`0x120A`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct AprsLock {
    frequency: bool,
    ptt: bool,
    aprs_key: bool,
}

impl AprsLock {
    /// Nothing is locked.
    pub const NONE: Self = Self {
        frequency: false,
        ptt: false,
        aprs_key: false,
    };

    /// All three are locked.
    pub const ALL: Self = Self {
        frequency: true,
        ptt: true,
        aprs_key: true,
    };

    /// Nothing is locked.
    #[must_use]
    pub const fn new() -> Self {
        Self::NONE
    }

    /// Locks or unlocks the frequency (bit 0).
    #[must_use]
    pub const fn with_frequency(mut self, locked: bool) -> Self {
        self.frequency = locked;
        self
    }

    /// Locks or unlocks `[PTT]` (bit 1).
    #[must_use]
    pub const fn with_ptt(mut self, locked: bool) -> Self {
        self.ptt = locked;
        self
    }

    /// Locks or unlocks the APRS key (bit 2).
    #[must_use]
    pub const fn with_aprs_key(mut self, locked: bool) -> Self {
        self.aprs_key = locked;
        self
    }

    /// Whether the frequency is locked.
    #[must_use]
    pub const fn frequency(self) -> bool {
        self.frequency
    }

    /// Whether `[PTT]` is locked.
    #[must_use]
    pub const fn ptt(self) -> bool {
        self.ptt
    }

    /// Whether the APRS key is locked.
    #[must_use]
    pub const fn aprs_key(self) -> bool {
        self.aprs_key
    }
}

impl TryFrom<u8> for AprsLock {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if value & !0x07 == 0 {
            Ok(Self {
                frequency: value & 0x01 != 0,
                ptt: value & 0x02 != 0,
                aprs_key: value & 0x04 != 0,
            })
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "APRS lock",
                value,
                detail: "must contain only Frequency (0x01), PTT (0x02), and APRS Key (0x04) bits",
            })
        }
    }
}

impl From<AprsLock> for u8 {
    fn from(value: AprsLock) -> Self {
        Self::from(value.frequency)
            | (Self::from(value.ptt) << 1)
            | (Self::from(value.aprs_key) << 2)
    }
}

/// Settings of `SmartBeaconing` (Menus 530 to 535): the radio sends its
/// position more often at high speed and after a turn.
///
/// | Speed | Time between two beacons |
/// |-------|--------------------------|
/// | below `low_speed` | `slow_rate` |
/// | between them | in between, the shorter the faster |
/// | `high_speed` and above | `fast_rate` |
///
/// A turn sends one too, if it has more degrees than `turn_angle` + 10 ×
/// `turn_slope` / speed and the last beacon is at least `turn_time` old.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredSmartBeaconingSettings {
    /// Unit of the speeds and of the slope (Menu 970).
    pub speed_distance_unit: SpeedDistanceUnit,
    /// Low speed (Menu 530).
    pub low_speed: StoredLowSpeed,
    /// High speed (Menu 530).
    pub high_speed: StoredHighSpeed,
    /// Time between two beacons at low speed (Menu 531).
    pub slow_rate: StoredSlowRateMinutes,
    /// Time between two beacons at high speed (Menu 532).
    pub fast_rate: StoredFastRateSeconds,
    /// Smallest turn (Menu 533).
    pub turn_angle: StoredTurnAngleDegrees,
    /// How much larger a turn must be at a lower speed (Menu 534). For speeds in
    /// km/h, multiply it as you do with a speed: by 1.609344 if the unit is mph,
    /// and by 1.852 if it is knots.
    pub turn_slope: StoredTurnSlope,
    /// Shortest time between two beacons because of a turn (Menu 535).
    pub turn_time: StoredTurnTimeSeconds,
}

impl StoredSmartBeaconingSettings {
    /// The settings of a new radio. The numbers are the same for all units.
    #[must_use]
    pub const fn factory_default(speed_distance_unit: SpeedDistanceUnit) -> Self {
        Self {
            speed_distance_unit,
            low_speed: StoredLowSpeed::factory_default(),
            high_speed: StoredHighSpeed::factory_default(),
            slow_rate: StoredSlowRateMinutes::factory_default(),
            fast_rate: StoredFastRateSeconds::factory_default(),
            turn_angle: StoredTurnAngleDegrees::factory_default(),
            turn_slope: StoredTurnSlope::factory_default(),
            turn_time: StoredTurnTimeSeconds::factory_default(),
        }
    }
}

/// Low speed of `SmartBeaconing`: 2 to 30 (Menu 530, default 5), in the unit of
/// Menu 970.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredLowSpeed(u8);

impl StoredLowSpeed {
    /// Lowest value.
    pub const MIN: u8 = 2;
    /// Highest value.
    pub const MAX: u8 = 30;
    /// Value of a new radio.
    pub const FACTORY_DEFAULT_CONFIGURED_UNITS: u8 = 5;

    /// The speed of a new radio, 5.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self(Self::FACTORY_DEFAULT_CONFIGURED_UNITS)
    }

    /// Checks a speed.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] unless it is 2 to 30.
    pub const fn new(configured_units: u8) -> Result<Self, ValidationError> {
        if configured_units >= Self::MIN && configured_units <= Self::MAX {
            Ok(Self(configured_units))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "SmartBeaconing low speed",
                value: configured_units,
                detail: "must be 2-30 in the Menu 970 speed unit",
            })
        }
    }

    /// The speed in the unit of Menu 970.
    #[must_use]
    pub const fn as_configured_units(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(StoredLowSpeed, u8, as_configured_units, ValidationError);

/// Time between two beacons at low speed: 1 to 100 minutes (Menu 531, default
/// 30).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredSlowRateMinutes(u8);

impl StoredSlowRateMinutes {
    /// Shortest time in minutes.
    pub const MIN: u8 = 1;
    /// Longest time in minutes.
    pub const MAX: u8 = 100;
    /// Time of a new radio in minutes.
    pub const FACTORY_DEFAULT_MINUTES: u8 = 30;

    /// The time of a new radio, 30 minutes.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self(Self::FACTORY_DEFAULT_MINUTES)
    }

    /// Checks a time in minutes.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] unless it is 1 to 100.
    pub const fn new(minutes: u8) -> Result<Self, ValidationError> {
        if minutes >= Self::MIN && minutes <= Self::MAX {
            Ok(Self(minutes))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "SmartBeaconing slow rate",
                value: minutes,
                detail: "must be 1-100 minutes",
            })
        }
    }

    /// The time in minutes.
    #[must_use]
    pub const fn as_minutes(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(StoredSlowRateMinutes, u8, as_minutes, ValidationError);

/// High speed of `SmartBeaconing`: 2 to 90 (Menu 530, default 70), in the unit
/// of Menu 970.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredHighSpeed(u8);

impl StoredHighSpeed {
    /// Lowest value.
    pub const MIN: u8 = 2;
    /// Highest value.
    pub const MAX: u8 = 90;
    /// Value of a new radio.
    pub const FACTORY_DEFAULT_CONFIGURED_UNITS: u8 = 70;

    /// The speed of a new radio, 70.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self(Self::FACTORY_DEFAULT_CONFIGURED_UNITS)
    }

    /// Checks a speed.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] unless it is 2 to 90.
    pub const fn new(configured_units: u8) -> Result<Self, ValidationError> {
        if configured_units >= Self::MIN && configured_units <= Self::MAX {
            Ok(Self(configured_units))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "SmartBeaconing high speed",
                value: configured_units,
                detail: "must be 2-90 in the Menu 970 speed unit",
            })
        }
    }

    /// The speed in the unit of Menu 970.
    #[must_use]
    pub const fn as_configured_units(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(StoredHighSpeed, u8, as_configured_units, ValidationError);

/// Time between two beacons at high speed: 10 to 180 seconds (Menu 532, default
/// 120).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredFastRateSeconds(u8);

impl StoredFastRateSeconds {
    /// Shortest time in seconds.
    pub const MIN: u8 = 10;
    /// Longest time in seconds.
    pub const MAX: u8 = 180;
    /// Time of a new radio in seconds.
    pub const FACTORY_DEFAULT_SECONDS: u8 = 120;

    /// The time of a new radio, 120 seconds.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self(Self::FACTORY_DEFAULT_SECONDS)
    }

    /// Checks a time in seconds.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] unless it is 10 to 180.
    pub const fn new(seconds: u8) -> Result<Self, ValidationError> {
        if seconds >= Self::MIN && seconds <= Self::MAX {
            Ok(Self(seconds))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "SmartBeaconing fast rate",
                value: seconds,
                detail: "must be 10-180 seconds",
            })
        }
    }

    /// The time in seconds.
    #[must_use]
    pub const fn as_seconds(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(StoredFastRateSeconds, u8, as_seconds, ValidationError);

/// Smallest turn that sends a beacon: 5 to 90 degrees (Menu 533, default 28).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredTurnAngleDegrees(u8);

impl StoredTurnAngleDegrees {
    /// Smallest angle in degrees.
    pub const MIN: u8 = 5;
    /// Largest angle in degrees.
    pub const MAX: u8 = 90;
    /// Angle of a new radio in degrees.
    pub const FACTORY_DEFAULT_DEGREES: u8 = 28;

    /// The angle of a new radio, 28 degrees.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self(Self::FACTORY_DEFAULT_DEGREES)
    }

    /// Checks an angle in degrees.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] unless it is 5 to 90.
    pub const fn new(degrees: u8) -> Result<Self, ValidationError> {
        if degrees >= Self::MIN && degrees <= Self::MAX {
            Ok(Self(degrees))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "SmartBeaconing turn angle",
                value: degrees,
                detail: "must be 5-90 degrees",
            })
        }
    }

    /// The angle in degrees.
    #[must_use]
    pub const fn as_degrees(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(StoredTurnAngleDegrees, u8, as_degrees, ValidationError);

/// How much larger a turn must be at a lower speed: 1 to 255 (Menu 534, default
/// 26), in 10 degrees per unit of speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredTurnSlope(u8);

impl StoredTurnSlope {
    /// Lowest value.
    pub const MIN: u8 = 1;
    /// Highest value.
    pub const MAX: u8 = u8::MAX;
    /// Value of a new radio.
    pub const FACTORY_DEFAULT_RAW: u8 = 26;

    /// The value of a new radio, 26.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self(Self::FACTORY_DEFAULT_RAW)
    }

    /// Checks a value.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] for 0.
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value >= Self::MIN {
            Ok(Self(value))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "SmartBeaconing turn slope",
                value,
                detail: "must be 1-255",
            })
        }
    }

    /// The value.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(StoredTurnSlope, u8, as_raw, ValidationError);

/// Shortest time between two beacons because of a turn: 5 to 180 seconds (Menu
/// 535, default 60).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredTurnTimeSeconds(u8);

impl StoredTurnTimeSeconds {
    /// Shortest time in seconds.
    pub const MIN: u8 = 5;
    /// Longest time in seconds.
    pub const MAX: u8 = 180;
    /// Time of a new radio in seconds.
    pub const FACTORY_DEFAULT_SECONDS: u8 = 60;

    /// The time of a new radio, 60 seconds.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self(Self::FACTORY_DEFAULT_SECONDS)
    }

    /// Checks a time in seconds.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] unless it is 5 to 180.
    pub const fn new(seconds: u8) -> Result<Self, ValidationError> {
        if seconds >= Self::MIN && seconds <= Self::MAX {
            Ok(Self(seconds))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "SmartBeaconing turn time",
                value: seconds,
                detail: "must be 5-180 seconds",
            })
        }
    }

    /// The time in seconds.
    #[must_use]
    pub const fn as_seconds(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(StoredTurnTimeSeconds, u8, as_seconds, ValidationError);

/// How many digits of the position the radio leaves out in a beacon, so that
/// others know only roughly where the station is (Menu 402, default `Full`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PositionAmbiguity {
    /// None, about 60 feet. Stored number 0.
    Full = 0,
    /// 1 digit, about 0.1 mile. Stored number 1.
    Level1 = 1,
    /// 2 digits, about 1 mile. Stored number 2.
    Level2 = 2,
    /// 3 digits, about 10 miles. Stored number 3.
    Level3 = 3,
    /// 4 digits, about 60 miles. Stored number 4.
    Level4 = 4,
}

impl TryFrom<u8> for PositionAmbiguity {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Full),
            1 => Ok(Self::Level1),
            2 => Ok(Self::Level2),
            3 => Ok(Self::Level3),
            4 => Ok(Self::Level4),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "position ambiguity",
                value,
                detail: "must be 0-4",
            }),
        }
    }
}

impl From<PositionAmbiguity> for u8 {
    fn from(ambiguity: PositionAmbiguity) -> Self {
        ambiguity as Self
    }
}

/// Which digipeaters repeat the packets of the radio (Menu 504).
///
/// A new radio has `WIDE1-1,WIDE2-1`. The radio warns when the number of hops
/// is above 2, because such packets fill the channel.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PacketPath {
    /// The usual path: `WIDE1-1` and `WIDE2-n`. Stored number 0.
    NewN(NewNPacketPath),
    /// A path with `RELAY`, as in Europe. Stored number 1.
    Relay(RelayPacketPath),
    /// A path with the name of a region. Stored number 2.
    Region(RegionPacketPath),
    /// First free path, up to 79 characters. Stored number 3.
    Others1(Others1PacketPath),
    /// Second free path, up to 29 characters. Stored number 4.
    Others2(Others2PacketPath),
    /// Third free path, up to 29 characters. Stored number 5.
    Others3(Others3PacketPath),
}

impl PacketPath {
    /// The path of a new radio, `WIDE1-1,WIDE2-1`.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self::NewN(NewNPacketPath::factory_default())
    }
}

/// How many digipeaters may repeat a packet one after the other, 0 to 7.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PacketPathHops(u8);

impl PacketPathHops {
    /// Highest number.
    pub const MAX: u8 = 7;

    /// Checks a number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 7.
    pub const fn new(hops: u8) -> Result<Self, ValidationError> {
        if hops <= Self::MAX {
            Ok(Self(hops))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "APRS packet-path total hops",
                value: hops,
                detail: "must be 0-7",
            })
        }
    }

    /// The number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(PacketPathHops, u8, as_raw, ValidationError);

/// The path `New-N`: `WIDE1-1` on or off, and a number of hops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NewNPacketPath {
    wide1_1: bool,
    total_hops: PacketPathHops,
}

impl NewNPacketPath {
    /// `WIDE1-1` on and two hops, as the operating tips of Kenwood say. The menu
    /// list of the user manual gives one hop as the default.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self::new(true, PacketPathHops(2))
    }

    /// A path from its two parts.
    #[must_use]
    pub const fn new(wide1_1: bool, total_hops: PacketPathHops) -> Self {
        Self {
            wide1_1,
            total_hops,
        }
    }

    /// Whether the path begins with `WIDE1-1`.
    #[must_use]
    pub const fn wide1_1(self) -> bool {
        self.wide1_1
    }

    /// The number of hops, with `WIDE1-1`.
    #[must_use]
    pub const fn total_hops(self) -> PacketPathHops {
        self.total_hops
    }
}

/// The path `Relay`: `RELAY` on or off, and a number of hops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RelayPacketPath {
    relay: bool,
    total_hops: PacketPathHops,
}

impl RelayPacketPath {
    /// A path from its two parts.
    #[must_use]
    pub const fn new(relay: bool, total_hops: PacketPathHops) -> Self {
        Self { relay, total_hops }
    }

    /// Whether the path begins with `RELAY`.
    #[must_use]
    pub const fn relay(self) -> bool {
        self.relay
    }

    /// The number of hops.
    #[must_use]
    pub const fn total_hops(self) -> PacketPathHops {
        self.total_hops
    }
}

/// Name of a region in a packet path: up to 5 printable ASCII characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct PacketPathAbbreviation(String);

impl PacketPathAbbreviation {
    /// Most characters of a name.
    pub const MAX_LEN: usize = 5;

    /// Checks a name.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] above 5 bytes,
    /// [`ValidationError::InvalidTextByte`] at the first character that is not
    /// printable ASCII.
    pub fn new(value: &str) -> Result<Self, ValidationError> {
        validate_printable_ascii_within(
            value,
            Self::MAX_LEN,
            "APRS packet-path region abbreviation",
            "must be at most 5 encoded bytes",
        )?;
        Ok(Self(value.to_owned()))
    }

    /// The text of the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The path `Region`: the name of a region and a number of hops.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RegionPacketPath {
    abbreviation: PacketPathAbbreviation,
    total_hops: PacketPathHops,
}

impl RegionPacketPath {
    /// A path from its two parts.
    #[must_use]
    pub const fn new(abbreviation: PacketPathAbbreviation, total_hops: PacketPathHops) -> Self {
        Self {
            abbreviation,
            total_hops,
        }
    }

    /// The name of the region.
    #[must_use]
    pub const fn abbreviation(&self) -> &PacketPathAbbreviation {
        &self.abbreviation
    }

    /// The number of hops.
    #[must_use]
    pub const fn total_hops(&self) -> PacketPathHops {
        self.total_hops
    }
}

macro_rules! packet_path_text_type {
    ($name:ident, $maximum:expr, $description:literal, $error_name:literal) => {
        #[doc = $description]
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
        pub struct $name(String);

        impl $name {
            /// Most characters of a path.
            pub const MAX_LEN: usize = $maximum;

            /// Checks a path.
            ///
            /// # Errors
            ///
            /// [`ValidationError::TextLengthOutOfRange`] above
            /// [`MAX_LEN`](Self::MAX_LEN) bytes,
            /// [`ValidationError::InvalidTextByte`] at the first character
            /// that is not printable ASCII.
            pub fn new(value: &str) -> Result<Self, ValidationError> {
                Self::validate(value)?;
                Ok(Self(value.to_owned()))
            }

            fn validate(value: &str) -> Result<(), ValidationError> {
                validate_printable_ascii_within(
                    value,
                    Self::MAX_LEN,
                    $error_name,
                    concat!("must be at most ", stringify!($maximum), " encoded bytes"),
                )
            }

            /// The text of the path.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        checked_string_traits!($name, ValidationError);
    };
}

packet_path_text_type!(
    Others1PacketPath,
    79,
    "First free packet path (Menu 504, `Others1`): up to 79 printable ASCII characters, such as `WIDE1-1,WIDE2-1`.",
    "APRS Others1 packet path"
);
packet_path_text_type!(
    Others2PacketPath,
    29,
    "Second free packet path (Menu 504, `Others2`): up to 29 printable ASCII characters.",
    "APRS Others2 packet path"
);
packet_path_text_type!(
    Others3PacketPath,
    29,
    "Third free packet path (Menu 504, `Others3`): up to 29 printable ASCII characters.",
    "APRS Others3 packet path"
);

fn validate_printable_ascii_within(
    value: &str,
    maximum_bytes: usize,
    name: &'static str,
    length_detail: &'static str,
) -> Result<(), ValidationError> {
    if value.len() > maximum_bytes {
        return Err(ValidationError::TextLengthOutOfRange {
            name,
            len: value.len(),
            detail: length_detail,
        });
    }
    if let Some((offset, value)) = value
        .bytes()
        .enumerate()
        .find(|(_, byte)| *byte != b' ' && !byte.is_ascii_graphic())
    {
        return Err(ValidationError::InvalidTextByte {
            name,
            offset,
            value,
            detail: "must contain only printable ASCII bytes 0x20-0x7E",
        });
    }
    Ok(())
}

/// Comment that a beacon carries (Menu 502, default `InService`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PositionComment {
    /// `Off Duty`. Stored number 0.
    OffDuty,
    /// `Enroute`. Stored number 1.
    EnRoute,
    /// `In Service`. Stored number 2.
    InService,
    /// `Returning`. Stored number 3.
    Returning,
    /// `Committed`. Stored number 4.
    Committed,
    /// `Special`. Stored number 5.
    Special,
    /// `PRIORITY`. Stored number 6.
    Priority,
    /// `CUSTOM 0`. Stored number 7.
    Custom0,
    /// `CUSTOM 1`. Stored number 8.
    Custom1,
    /// `CUSTOM 2`. Stored number 9.
    Custom2,
    /// `CUSTOM 3`. Stored number 10.
    Custom3,
    /// `CUSTOM 4`. Stored number 11.
    Custom4,
    /// `CUSTOM 5`. Stored number 12.
    Custom5,
    /// `CUSTOM 6`. Stored number 13.
    Custom6,
    /// `EMERGENCY!`, for a real emergency only. Stored number 14.
    Emergency,
}

/// One of the five status texts (Menu 503): up to 42 printable ASCII
/// characters. The radio sends the chosen one with its beacons.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct StoredStatusText(String);

impl StoredStatusText {
    /// Most characters of a text.
    pub const MAX_LEN: usize = 42;

    /// Checks a text.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] above 42 bytes,
    /// [`ValidationError::InvalidTextByte`] at the first character that is not
    /// printable ASCII.
    pub fn new(text: &str) -> Result<Self, ValidationError> {
        validate_printable_ascii_within(
            text,
            Self::MAX_LEN,
            "stored APRS status text",
            "must be at most 42 encoded bytes",
        )?;
        Ok(Self(text.to_owned()))
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Number of a status text (Menu 503), counted from 0: 0 is text 1 of the menu,
/// 4 is text 5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StatusTextSlot(u8);

impl StatusTextSlot {
    /// Number of texts.
    pub const COUNT: u8 = 5;

    /// The text of a new radio, text 1.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self(0)
    }

    /// Checks a number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 4.
    pub const fn new(index: u8) -> Result<Self, ValidationError> {
        if index < Self::COUNT {
            Ok(Self(index))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "APRS status-text slot",
                value: index,
                detail: "must be 0-4",
            })
        }
    }

    /// The number, 0 to 4.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(StatusTextSlot, u8, as_raw, ValidationError);

/// How the radio passes the positions of other stations to a computer or GPS
/// device (Menus 540, 541 and 542).
///
/// It does so while Menu 590 (PC output) is on `Waypoints`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WaypointSettings {
    format: WaypointFormat,
    name_length: WaypointNameLength,
    output: WaypointOutput,
}

impl WaypointSettings {
    /// Settings from their three parts.
    #[must_use]
    pub const fn new(
        format: WaypointFormat,
        name_length: WaypointNameLength,
        output: WaypointOutput,
    ) -> Self {
        Self {
            format,
            name_length,
            output,
        }
    }

    /// Format of a waypoint (Menu 540).
    #[must_use]
    pub const fn format(self) -> WaypointFormat {
        self.format
    }

    /// Length of its name (Menu 541).
    #[must_use]
    pub const fn name_length(self) -> WaypointNameLength {
        self.name_length
    }

    /// Which stations become waypoints (Menu 542).
    #[must_use]
    pub const fn output(self) -> WaypointOutput {
        self.output
    }
}

/// Format of a waypoint (Menu 540, default `Nmea`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WaypointFormat {
    /// NMEA sentence `$GPWPL`. Stored number 0.
    Nmea,
    /// Format of Magellan. Stored number 1.
    Magellan,
    /// Format of Kenwood. Stored number 2.
    Kenwood,
}

impl TryFrom<u8> for WaypointFormat {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Nmea),
            1 => Ok(Self::Magellan),
            2 => Ok(Self::Kenwood),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS waypoint format",
                value,
                detail: "must be 0 (NMEA), 1 (Magellan), or 2 (Kenwood)",
            }),
        }
    }
}

impl From<WaypointFormat> for u8 {
    fn from(value: WaypointFormat) -> Self {
        match value {
            WaypointFormat::Nmea => 0,
            WaypointFormat::Magellan => 1,
            WaypointFormat::Kenwood => 2,
        }
    }
}

/// Characters in the name of a waypoint (Menu 541, default 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum WaypointNameLength {
    /// 6 characters. Stored number 6.
    Characters6 = 6,
    /// 7 characters. Stored number 7.
    Characters7 = 7,
    /// 8 characters. Stored number 8.
    Characters8 = 8,
    /// 9 characters. Stored number 9.
    Characters9 = 9,
}

impl WaypointNameLength {
    /// The number of characters.
    #[must_use]
    pub const fn as_characters(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for WaypointNameLength {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            6 => Ok(Self::Characters6),
            7 => Ok(Self::Characters7),
            8 => Ok(Self::Characters8),
            9 => Ok(Self::Characters9),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS waypoint-name length",
                value,
                detail: "must be 6, 7, 8, or 9 characters",
            }),
        }
    }
}

impl From<WaypointNameLength> for u8 {
    fn from(value: WaypointNameLength) -> Self {
        value.as_characters()
    }
}

/// Which stations become waypoints (Menu 542, default `All`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WaypointOutput {
    /// All that are received. Stored number 0.
    All,
    /// Those within the distance in Menu 550. Stored number 1.
    Local,
    /// Those that the packet filter lets through. Stored number 2.
    Filtered,
}

impl TryFrom<u8> for WaypointOutput {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::All),
            1 => Ok(Self::Local),
            2 => Ok(Self::Filtered),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS waypoint output",
                value,
                detail: "must be 0 (All), 1 (Local), or 2 (Filtered)",
            }),
        }
    }
}

impl From<WaypointOutput> for u8 {
    fn from(value: WaypointOutput) -> Self {
        match value {
            WaypointOutput::All => 0,
            WaypointOutput::Local => 1,
            WaypointOutput::Filtered => 2,
        }
    }
}

/// Which received packets the radio shows (Menus 550 and 551).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacketFilter {
    /// Largest distance of the station (Menu 550).
    pub position_limit: PacketFilterPositionLimit,
    /// Kinds of stations (Menu 551).
    pub filter_types: PacketFilterFlags,
}

impl Default for PacketFilter {
    fn default() -> Self {
        Self {
            position_limit: PacketFilterPositionLimit::Off,
            filter_types: PacketFilterFlags::ALL,
        }
    }
}

/// Largest distance of a station whose packets the radio shows (Menu 550,
/// default `Off`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PacketFilterPositionLimit {
    /// Any distance. Stored number 0.
    #[default]
    Off,
    /// Up to this distance. Stored numbers 1 to 250.
    Distance(PacketFilterDistance),
}

impl TryFrom<u8> for PacketFilterPositionLimit {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Off),
            1..=250 => Ok(Self::Distance(PacketFilterDistance(value))),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS packet-filter position limit",
                value,
                detail: "must be raw 0 (Off) or 1-250 (10-2500 configured distance units)",
            }),
        }
    }
}

impl From<PacketFilterPositionLimit> for u8 {
    fn from(value: PacketFilterPositionLimit) -> Self {
        match value {
            PacketFilterPositionLimit::Off => 0,
            PacketFilterPositionLimit::Distance(distance) => distance.as_raw(),
        }
    }
}

/// Distance for the packet filter: 10 to 2500 in steps of 10, in the unit of
/// Menu 970. The stored number is a tenth of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PacketFilterDistance(u8);

impl PacketFilterDistance {
    /// Shortest distance.
    pub const MIN: u16 = 10;
    /// Longest distance.
    pub const MAX: u16 = 2500;
    /// Step.
    pub const STEP: u16 = 10;

    /// Checks a distance.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IntegerOutOfRange`] unless it is 10 to 2500 and a
    /// multiple of 10.
    pub fn new(configured_units: u16) -> Result<Self, ValidationError> {
        if (Self::MIN..=Self::MAX).contains(&configured_units)
            && configured_units.is_multiple_of(Self::STEP)
        {
            u8::try_from(configured_units / Self::STEP)
                .map(Self)
                .map_err(|_| ValidationError::IntegerOutOfRange {
                    name: "APRS packet-filter position distance",
                    value: i64::from(configured_units),
                    detail: "must be 10-2500 configured distance units in steps of 10",
                })
        } else {
            Err(ValidationError::IntegerOutOfRange {
                name: "APRS packet-filter position distance",
                value: i64::from(configured_units),
                detail: "must be 10-2500 configured distance units in steps of 10",
            })
        }
    }

    /// The distance in the unit of Menu 970.
    #[must_use]
    pub fn as_configured_units(self) -> u16 {
        u16::from(self.0) * Self::STEP
    }

    /// The stored number, 1 to 250.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

/// Kinds of stations whose packets the radio shows (Menu 551). The choices are
/// independent; the memory has a bit for each (`0x1366`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the V1.03 UI and MCP byte expose seven independent checkbox bits"
)]
pub struct PacketFilterFlags {
    /// Weather stations. Bit 0.
    pub weather: bool,
    /// Digipeaters. Bit 1.
    pub digipeater: bool,
    /// Mobile stations. Bit 2.
    pub mobile: bool,
    /// Objects and items. Bit 3.
    pub object_item: bool,
    /// NAVITRA stations. Bit 4.
    pub navitra: bool,
    /// Stations that only send, `1-WAY` in the menu. Bit 5.
    pub one_way: bool,
    /// All others. Bit 6.
    pub others: bool,
}

impl PacketFilterFlags {
    /// No kind.
    pub const NONE: Self = Self {
        weather: false,
        digipeater: false,
        mobile: false,
        object_item: false,
        navitra: false,
        one_way: false,
        others: false,
    };

    /// All kinds.
    pub const ALL: Self = Self {
        weather: true,
        digipeater: true,
        mobile: true,
        object_item: true,
        navitra: true,
        one_way: true,
        others: true,
    };
}

impl Default for PacketFilterFlags {
    fn default() -> Self {
        Self::ALL
    }
}

impl TryFrom<u8> for PacketFilterFlags {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if value & !0x7F == 0 {
            Ok(Self {
                weather: value & 0x01 != 0,
                digipeater: value & 0x02 != 0,
                mobile: value & 0x04 != 0,
                object_item: value & 0x08 != 0,
                navitra: value & 0x10 != 0,
                one_way: value & 0x20 != 0,
                others: value & 0x40 != 0,
            })
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "APRS packet filter flags",
                value,
                detail: "must contain only the seven Menu 551 category bits (0x01-0x40)",
            })
        }
    }
}

impl From<PacketFilterFlags> for u8 {
    fn from(value: PacketFilterFlags) -> Self {
        Self::from(value.weather)
            | (Self::from(value.digipeater) << 1)
            | (Self::from(value.mobile) << 2)
            | (Self::from(value.object_item) << 3)
            | (Self::from(value.navitra) << 4)
            | (Self::from(value.one_way) << 5)
            | (Self::from(value.others) << 6)
    }
}

/// One of the twenty phrases to insert into a message (Menu 560), up to 32
/// bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct UserPhrase(String);

impl UserPhrase {
    /// Most bytes of a phrase.
    pub const MAX_LEN: usize = 32;

    /// Checks the length of a phrase.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] above 32 bytes.
    pub fn new(phrase: &str) -> Result<Self, ValidationError> {
        if phrase.len() <= Self::MAX_LEN {
            Ok(Self(phrase.to_owned()))
        } else {
            Err(ValidationError::TextLengthOutOfRange {
                name: "APRS user phrase",
                len: phrase.len(),
                detail: "must be at most 32 encoded bytes",
            })
        }
    }

    /// The phrase.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Automatic answer to an APRS message (Menus 561 to 564). While it is on, the
/// radio transmits by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoReplySettings {
    enabled: bool,
    reply_to: AutoReplyTarget,
    delay_time: AutoReplyDelay,
    message: ReplyMessage,
}

impl AutoReplySettings {
    /// Settings from their four parts.
    #[must_use]
    pub const fn new(
        enabled: bool,
        reply_to: AutoReplyTarget,
        delay_time: AutoReplyDelay,
        message: ReplyMessage,
    ) -> Self {
        Self {
            enabled,
            reply_to,
            delay_time,
            message,
        }
    }

    /// Whether the radio answers (Menu 561, default off).
    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Whom it answers (Menu 562).
    #[must_use]
    pub const fn reply_to(&self) -> &AutoReplyTarget {
        &self.reply_to
    }

    /// How long it waits before (Menu 563).
    #[must_use]
    pub const fn delay_time(&self) -> AutoReplyDelay {
        self.delay_time
    }

    /// What it answers (Menu 564).
    #[must_use]
    pub const fn message(&self) -> &ReplyMessage {
        &self.message
    }
}

impl Default for AutoReplySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            reply_to: AutoReplyTarget::Any,
            delay_time: AutoReplyDelay::None,
            message: ReplyMessage::default(),
        }
    }
}

/// Whom the radio answers by itself (Menu 562).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum AutoReplyTarget {
    /// Every station, `*`.
    #[default]
    Any,
    /// One station, such as `N0CALL-9`.
    Exact(AprsCallsign),
    /// All stations whose callsign begins so, such as `N0*`.
    Prefix(AutoReplyCallsignPrefix),
}

impl AutoReplyTarget {
    /// Reads `*`, a callsign, or the start of a callsign and `*`.
    ///
    /// # Errors
    ///
    /// [`ValidationError::InvalidTextValue`] for a callsign that
    /// [`AprsCallsign::new`] refuses, otherwise the error of
    /// [`AutoReplyCallsignPrefix::new`].
    pub fn new(value: &str) -> Result<Self, ValidationError> {
        if value == "*" {
            return Ok(Self::Any);
        }
        if let Some(prefix) = value.strip_suffix('*') {
            return AutoReplyCallsignPrefix::new(prefix).map(Self::Prefix);
        }
        AprsCallsign::new(value).map(Self::Exact).map_err(|error| {
            ValidationError::InvalidTextValue {
                name: "APRS auto-reply target",
                value: value.to_owned(),
                detail: "must be '*', a canonical APRS callsign, or an uppercase prefix followed by '*'",
                reason: error.to_string(),
            }
        })
    }
}

impl fmt::Display for AutoReplyTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Any => formatter.write_str("*"),
            Self::Exact(callsign) => callsign.fmt(formatter),
            Self::Prefix(prefix) => write!(formatter, "{}*", prefix.as_str()),
        }
    }
}

/// Start of a callsign: 1 to 8 capital letters, digits and hyphens.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AutoReplyCallsignPrefix(String);

impl AutoReplyCallsignPrefix {
    /// Most characters, without the `*`.
    pub const MAX_LEN: usize = 8;

    /// Checks a start.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] unless it has 1 to 8 bytes,
    /// [`ValidationError::InvalidTextByte`] at the first other character.
    pub fn new(value: &str) -> Result<Self, ValidationError> {
        if value.is_empty() || value.len() > Self::MAX_LEN {
            return Err(ValidationError::TextLengthOutOfRange {
                name: "APRS auto-reply callsign prefix",
                len: value.len(),
                detail: "must be 1-8 encoded bytes before the trailing wildcard",
            });
        }
        if let Some((offset, value)) = value
            .bytes()
            .enumerate()
            .find(|(_, byte)| !byte.is_ascii_uppercase() && !byte.is_ascii_digit() && *byte != b'-')
        {
            return Err(ValidationError::InvalidTextByte {
                name: "APRS auto-reply callsign prefix",
                offset,
                value,
                detail: "must contain only uppercase ASCII letters, digits, or hyphen",
            });
        }
        Ok(Self(value.to_owned()))
    }

    /// The text without the `*`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Wait before the automatic answer (Menu 563, default 10 seconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AutoReplyDelay {
    /// None. Stored number 0.
    #[default]
    None,
    /// 10 seconds. Stored number 1.
    Sec10,
    /// 20 seconds. Stored number 2.
    Sec20,
    /// 30 seconds. Stored number 3.
    Sec30,
    /// 60 seconds. Stored number 4.
    Sec60,
}

impl AutoReplyDelay {
    /// The wait in seconds.
    #[must_use]
    pub const fn as_seconds(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Sec10 => 10,
            Self::Sec20 => 20,
            Self::Sec30 => 30,
            Self::Sec60 => 60,
        }
    }

    /// The stored number, 0 to 4.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Sec10 => 1,
            Self::Sec20 => 2,
            Self::Sec30 => 3,
            Self::Sec60 => 4,
        }
    }
}

impl TryFrom<u8> for AutoReplyDelay {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::None),
            1 => Ok(Self::Sec10),
            2 => Ok(Self::Sec20),
            3 => Ok(Self::Sec30),
            4 => Ok(Self::Sec60),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS auto-reply delay",
                value,
                detail: "must be raw 0-4 (0, 10, 20, 30, or 60 seconds)",
            }),
        }
    }
}

impl From<AutoReplyDelay> for u8 {
    fn from(value: AutoReplyDelay) -> Self {
        value.as_raw()
    }
}

/// Text of the automatic answer (Menu 564): up to 50 printable ASCII
/// characters. The memory has room for 67, the menu takes 50.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ReplyMessage(String);

impl ReplyMessage {
    /// Most characters of a text.
    pub const MAX_LEN: usize = 50;

    /// Checks a text.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] above 50 bytes,
    /// [`ValidationError::InvalidTextByte`] at the first character that is not
    /// printable ASCII.
    pub fn new(text: &str) -> Result<Self, ValidationError> {
        validate_printable_ascii_within(
            text,
            Self::MAX_LEN,
            "APRS auto-reply message",
            "must be at most 50 encoded bytes",
        )?;
        Ok(Self(text.to_owned()))
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// When APRS beeps (Menus 570, 571 and 572).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NotificationSettings {
    rx_beep: RxBeep,
    tx_beep: bool,
    special_call: Option<AprsCallsign>,
}

impl NotificationSettings {
    /// Settings from their three parts.
    #[must_use]
    pub const fn new(rx_beep: RxBeep, tx_beep: bool, special_call: Option<AprsCallsign>) -> Self {
        Self {
            rx_beep,
            tx_beep,
            special_call,
        }
    }

    /// Which received packets beep (Menu 570).
    #[must_use]
    pub const fn rx_beep(&self) -> RxBeep {
        self.rx_beep
    }

    /// Whether a beacon that the radio sends by itself beeps (Menu 571, default
    /// on).
    #[must_use]
    pub const fn tx_beep(&self) -> bool {
        self.tx_beep
    }

    /// Station whose messages have a sound of their own (Menu 572).
    #[must_use]
    pub const fn special_call(&self) -> Option<&AprsCallsign> {
        self.special_call.as_ref()
    }
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            rx_beep: RxBeep::Off,
            tx_beep: false,
            special_call: None,
        }
    }
}

/// Which received packets beep (Menu 570, default `All`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RxBeep {
    /// All, also repeated and invalid ones. Stored number 0.
    All,
    /// New data, and messages to this station. Stored number 1.
    AllNew,
    /// The own data that a digipeater repeats, and messages to this station. Stored
    /// number 2.
    Mine,
    /// Messages to this station. Stored number 3.
    MessageOnly,
    /// None. Stored number 4.
    #[default]
    Off,
}

impl TryFrom<u8> for RxBeep {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::All),
            1 => Ok(Self::AllNew),
            2 => Ok(Self::Mine),
            3 => Ok(Self::MessageOnly),
            4 => Ok(Self::Off),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS RX beep",
                value,
                detail: "must be raw 0-4 (All, All New, Mine, Message Only, or Off)",
            }),
        }
    }
}

impl From<RxBeep> for u8 {
    fn from(value: RxBeep) -> Self {
        match value {
            RxBeep::All => 0,
            RxBeep::AllNew => 1,
            RxBeep::Mine => 2,
            RxBeep::MessageOnly => 3,
            RxBeep::Off => 4,
        }
    }
}

/// Where the radio shows a received packet (Menu 573, default `EntireAlways`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DisplayArea {
    /// On the whole display. Stored number 2.
    EntireAlways,
    /// New data on the whole display, repeated and own data on one line. Stored
    /// number 1.
    EntireDisplay,
    /// On one line at the top. Stored number 0.
    OneLine,
}

impl TryFrom<u8> for DisplayArea {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::OneLine),
            1 => Ok(Self::EntireDisplay),
            2 => Ok(Self::EntireAlways),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS display area",
                value,
                detail: "must be raw 0 (One Line), 1 (Entire Display), or 2 (Entire Always)",
            }),
        }
    }
}

impl From<DisplayArea> for u8 {
    fn from(value: DisplayArea) -> Self {
        match value {
            DisplayArea::OneLine => 0,
            DisplayArea::EntireDisplay => 1,
            DisplayArea::EntireAlways => 2,
        }
    }
}

/// How long the radio shows a received packet (Menu 574, default 10 seconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InterruptTime {
    /// 3 seconds. Stored number 0.
    Sec3,
    /// 5 seconds. Stored number 1.
    Sec5,
    /// 10 seconds. Stored number 2.
    Sec10,
    /// 20 seconds. Stored number 3.
    Sec20,
    /// 30 seconds. Stored number 4.
    Sec30,
    /// 60 seconds. Stored number 5.
    Sec60,
    /// Until a key is pressed. Stored number 6.
    Infinite,
}

impl InterruptTime {
    /// The time in seconds, `None` for `Infinite`.
    #[must_use]
    pub const fn as_seconds(self) -> Option<u8> {
        match self {
            Self::Sec3 => Some(3),
            Self::Sec5 => Some(5),
            Self::Sec10 => Some(10),
            Self::Sec20 => Some(20),
            Self::Sec30 => Some(30),
            Self::Sec60 => Some(60),
            Self::Infinite => None,
        }
    }
}

impl TryFrom<u8> for InterruptTime {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Sec3),
            1 => Ok(Self::Sec5),
            2 => Ok(Self::Sec10),
            3 => Ok(Self::Sec20),
            4 => Ok(Self::Sec30),
            5 => Ok(Self::Sec60),
            6 => Ok(Self::Infinite),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS interrupt time",
                value,
                detail: "must be raw 0-6 (3, 5, 10, 20, 30, 60 seconds, or Infinite)",
            }),
        }
    }
}

impl From<InterruptTime> for u8 {
    fn from(value: InterruptTime) -> Self {
        match value {
            InterruptTime::Sec3 => 0,
            InterruptTime::Sec5 => 1,
            InterruptTime::Sec10 => 2,
            InterruptTime::Sec20 => 3,
            InterruptTime::Sec30 => 4,
            InterruptTime::Sec60 => 5,
            InterruptTime::Infinite => 6,
        }
    }
}

/// The radio as a digipeater (Menus 580 to 588). While a function is on, the
/// radio transmits by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDigipeaterSettings {
    /// What it repeats (Menus 580, 582, 584 and 587, default nothing).
    pub enabled_functions: HashSet<DigipeaterFunction>,
    /// How long it does not repeat the same packet again (Menu 581).
    pub ui_check: UiCheckSeconds,
    /// Names for `UIdigipeat` (Menu 583).
    pub ui_digi_aliases: [UiDigiAlias; 4],
    /// Name for `UIflood` (Menu 585).
    pub ui_flood_alias: FloodAlias,
    /// Whether `UIflood` puts in the own callsign (Menu 586).
    pub ui_flood_substitution: UiFloodSubstitution,
    /// Name for `UItrace` (Menu 588).
    pub ui_trace_alias: TraceAlias,
}

/// A packet that the radio repeats as a digipeater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DigipeaterFunction {
    /// One whose path names the own callsign: `Digipeat(MyCall)`, Menu 580.
    MyCallsign,
    /// One whose path has a name from Menu 583: `UIdigipeat`, Menu 582.
    UiDigipeat,
    /// One whose path has the name from Menu 585 and a number of hops: `UIflood`,
    /// Menu 584.
    UiFlood,
    /// One whose path has the name from Menu 588 and a number of hops: `UItrace`,
    /// Menu 587.
    UiTrace,
}

/// How long the digipeater does not repeat the same packet again: 0 to 250
/// seconds (Menu 581, default 28).
///
/// The menu list of the user manual begins at 1, its description of the menu
/// and the memory allow 0. What the radio does at 0 is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UiCheckSeconds(u8);

impl UiCheckSeconds {
    /// Longest time in seconds.
    pub const MAX: u8 = 250;
    /// Time of a new radio in seconds.
    pub const FACTORY_DEFAULT_SECONDS: u8 = 28;

    /// The time of a new radio, 28 seconds.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self(Self::FACTORY_DEFAULT_SECONDS)
    }

    /// Checks a time in seconds.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 250.
    pub const fn new(seconds: u8) -> Result<Self, ValidationError> {
        if seconds <= Self::MAX {
            Ok(Self(seconds))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "APRS UIcheck interval",
                value: seconds,
                detail: "must be 0-250 seconds",
            })
        }
    }

    /// The time in seconds.
    #[must_use]
    pub const fn as_seconds(self) -> u8 {
        self.0
    }

    /// The stored number, the time in seconds.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(UiCheckSeconds, u8, as_raw, ValidationError);

/// One of the four names for `UIdigipeat` (Menu 583): up to 9 printable ASCII
/// characters without a comma.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct UiDigiAlias(String);

impl UiDigiAlias {
    /// Most characters of a name.
    pub const MAX_LEN: usize = 9;

    /// Checks a name.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] above 9 bytes,
    /// [`ValidationError::InvalidTextByte`] for a comma and at the first character
    /// that is not printable ASCII.
    pub fn new(alias: &str) -> Result<Self, ValidationError> {
        validate_printable_ascii_within(
            alias,
            Self::MAX_LEN,
            "APRS UIdigi alias",
            "must be at most 9 encoded bytes",
        )?;
        if let Some(offset) = alias.bytes().position(|value| value == b',') {
            return Err(ValidationError::InvalidTextByte {
                name: "APRS UIdigi alias",
                offset,
                value: b',',
                detail: "must not contain the comma storage delimiter",
            });
        }
        Ok(Self(alias.to_owned()))
    }

    /// The text of the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Name for `UIflood` (Menu 585): up to 5 capital letters and digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct FloodAlias(String);

impl FloodAlias {
    /// Most characters of a name.
    pub const MAX_LEN: usize = 5;

    /// Checks a name.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] above 5 bytes,
    /// [`ValidationError::InvalidTextByte`] at the first other character.
    pub fn new(alias: &str) -> Result<Self, ValidationError> {
        validate_printable_ascii_within(
            alias,
            Self::MAX_LEN,
            "APRS UIflood alias",
            "must be at most 5 encoded bytes",
        )?;
        if let Some((offset, value)) = alias
            .bytes()
            .enumerate()
            .find(|(_, value)| !value.is_ascii_uppercase() && !value.is_ascii_digit())
        {
            return Err(ValidationError::InvalidTextByte {
                name: "APRS UIflood alias",
                offset,
                value,
                detail: "must contain only uppercase ASCII letters or digits",
            });
        }
        Ok(Self(alias.to_owned()))
    }

    /// The text of the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Name for `UItrace` (Menu 588), such as `WIDE2`: up to 5 printable ASCII
/// characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TraceAlias(String);

impl TraceAlias {
    /// Most characters of a name.
    pub const MAX_LEN: usize = 5;

    /// The name of a new radio, `TEMP`.
    #[must_use]
    pub fn factory_default() -> Self {
        Self("TEMP".to_owned())
    }

    /// Checks a name.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] above 5 bytes,
    /// [`ValidationError::InvalidTextByte`] at the first character that is not
    /// printable ASCII.
    pub fn new(alias: &str) -> Result<Self, ValidationError> {
        validate_printable_ascii_within(
            alias,
            Self::MAX_LEN,
            "APRS UItrace alias",
            "must be at most 5 encoded bytes",
        )?;
        Ok(Self(alias.to_owned()))
    }

    /// The text of the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Whether `UIflood` puts the own callsign into the path of a packet (Menu 586,
/// default `First`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiFloodSubstitution {
    /// Always, also in place of another one, `ID` in the menu. Stored number 0.
    Id,
    /// Never, `NOID` in the menu. Stored number 1.
    NoId,
    /// Only if there is none, `First` in the menu. Stored number 2.
    First,
}

impl UiFloodSubstitution {
    /// The value of a new radio, `First`.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self::First
    }

    /// The stored number, 0 to 2.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        match self {
            Self::Id => 0,
            Self::NoId => 1,
            Self::First => 2,
        }
    }
}

impl TryFrom<u8> for UiFloodSubstitution {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Id),
            1 => Ok(Self::NoId),
            2 => Ok(Self::First),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS UIflood substitution",
                value,
                detail: "must be 0 (ID), 1 (NOID), or 2 (First)",
            }),
        }
    }
}

impl From<UiFloodSubstitution> for u8 {
    fn from(value: UiFloodSubstitution) -> Self {
        value.as_raw()
    }
}

/// QSY information: the voice frequency that a beacon carries, so that others
/// can call the station there (Menus 520 to 523).
///
/// | Mode of the voice band | A beacon carries |
/// |------------------------|------------------|
/// | FM | the frequency of Band A or Band B |
/// | DV | the frequency |
/// | DR | the frequency and the callsign of the repeater |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct QsySettings {
    info_in_status: bool,
    tone_narrow: bool,
    shift_offset: bool,
    limit_distance: QsyLimitDistance,
}

impl QsySettings {
    /// All off, no limit: the settings of a new radio.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            info_in_status: false,
            tone_narrow: false,
            shift_offset: false,
            limit_distance: QsyLimitDistance::Off,
        }
    }

    /// Switches the information in the status text on or off (Menu 520).
    #[must_use]
    pub const fn with_info_in_status(mut self, enabled: bool) -> Self {
        self.info_in_status = enabled;
        self
    }

    /// Switches tone and narrow FM in the information on or off (Menu 521).
    #[must_use]
    pub const fn with_tone_narrow(mut self, enabled: bool) -> Self {
        self.tone_narrow = enabled;
        self
    }

    /// Switches the repeater offset in the information on or off (Menu 522).
    #[must_use]
    pub const fn with_shift_offset(mut self, enabled: bool) -> Self {
        self.shift_offset = enabled;
        self
    }

    /// Sets the largest distance (Menu 523).
    #[must_use]
    pub const fn with_limit_distance(mut self, limit: QsyLimitDistance) -> Self {
        self.limit_distance = limit;
        self
    }

    /// Whether the status text carries the information (Menu 520).
    #[must_use]
    pub const fn info_in_status(self) -> bool {
        self.info_in_status
    }

    /// Whether the information has tone and narrow FM (Menu 521).
    #[must_use]
    pub const fn tone_narrow(self) -> bool {
        self.tone_narrow
    }

    /// Whether the information has the repeater offset (Menu 522).
    #[must_use]
    pub const fn shift_offset(self) -> bool {
        self.shift_offset
    }

    /// Largest distance of a station whose information the radio shows (Menu 523).
    #[must_use]
    pub const fn limit_distance(self) -> QsyLimitDistance {
        self.limit_distance
    }
}

/// Largest distance of a station whose QSY information the radio shows (Menu
/// 523, default `Off`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum QsyLimitDistance {
    /// Any distance. Stored number 0.
    #[default]
    Off,
    /// Up to this distance. Stored numbers 1 to 250.
    Distance(QsyDistance),
}

/// Distance for the QSY information: 10 to 2500 in steps of 10, in the unit of
/// Menu 970. The stored number is a tenth of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct QsyDistance(u8);

impl QsyDistance {
    /// Shortest distance.
    pub const MIN: u16 = 10;
    /// Longest distance.
    pub const MAX: u16 = 2500;
    /// Step.
    pub const STEP: u16 = 10;

    /// Checks a distance.
    ///
    /// # Errors
    ///
    /// [`ValidationError::IntegerOutOfRange`] unless it is 10 to 2500 and a
    /// multiple of 10.
    pub fn new(configured_units: u16) -> Result<Self, ValidationError> {
        if (Self::MIN..=Self::MAX).contains(&configured_units)
            && configured_units.is_multiple_of(Self::STEP)
        {
            u8::try_from(configured_units / Self::STEP)
                .map(Self)
                .map_err(|_| ValidationError::IntegerOutOfRange {
                    name: "APRS QSY limit distance",
                    value: i64::from(configured_units),
                    detail: "must be 10-2500 configured distance units in steps of 10",
                })
        } else {
            Err(ValidationError::IntegerOutOfRange {
                name: "APRS QSY limit distance",
                value: i64::from(configured_units),
                detail: "must be 10-2500 configured distance units in steps of 10",
            })
        }
    }

    /// The distance in the unit of Menu 970.
    #[must_use]
    pub fn as_configured_units(self) -> u16 {
        u16::from(self.0) * Self::STEP
    }

    /// The stored number, 1 to 250.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for QsyLimitDistance {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Off),
            1..=250 => Ok(Self::Distance(QsyDistance(value))),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS QSY limit distance",
                value,
                detail: "must be raw 0 (Off) or 1-250 (10-2500 configured distance units)",
            }),
        }
    }
}

impl From<QsyLimitDistance> for u8 {
    fn from(value: QsyLimitDistance) -> Self {
        match value {
            QsyLimitDistance::Off => 0,
            QsyLimitDistance::Distance(distance) => distance.as_raw(),
        }
    }
}

/// Voice alert (Menus 592 and 593): a CTCSS tone goes with the packets, and a
/// radio with the same tone lets its user hear them. So the user notices a
/// station near by and can call it.
///
/// How loud it is against the other band depends on Menu 910.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VoiceAlertSettings {
    mode: VoiceAlertMode,
    tone_code: CtcssCode,
}

impl VoiceAlertSettings {
    /// The settings of a new radio: off, 100.0 Hz.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self {
            mode: VoiceAlertMode::Off,
            tone_code: CtcssCode::TONE_100HZ,
        }
    }

    /// Settings from their two parts.
    #[must_use]
    pub const fn new(mode: VoiceAlertMode, tone_code: CtcssCode) -> Self {
        Self { mode, tone_code }
    }

    /// Whether the radio sends and hears the tone (Menu 592).
    #[must_use]
    pub const fn mode(self) -> VoiceAlertMode {
        self.mode
    }

    /// The tone (Menu 593, default 100.0 Hz).
    #[must_use]
    pub const fn tone_code(self) -> CtcssCode {
        self.tone_code
    }
}

/// Whether the voice alert works (Menu 592, default `Off`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum VoiceAlertMode {
    /// It is off. Stored number 0.
    #[default]
    Off,
    /// The radio sends the tone with its packets and listens for it. Stored
    /// number 1.
    On,
    /// The radio only listens for the tone. Stored number 2.
    RxOnly,
}

impl TryFrom<u8> for VoiceAlertMode {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Off),
            1 => Ok(Self::On),
            2 => Ok(Self::RxOnly),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS voice-alert mode",
                value,
                detail: "must be 0 (Off), 1 (On), or 2 (RX Only)",
            }),
        }
    }
}

impl From<VoiceAlertMode> for u8 {
    fn from(value: VoiceAlertMode) -> Self {
        match value {
            VoiceAlertMode::Off => 0,
            VoiceAlertMode::On => 1,
            VoiceAlertMode::RxOnly => 2,
        }
    }
}

/// Name of a group of stations to which a message goes (Menu 594): 1 to 9
/// capital letters, digits, `-` and `*`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageGroupCode(String);

impl MessageGroupCode {
    /// Most characters of a name.
    pub const MAX_LEN: usize = 9;

    /// Checks a name.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] unless it has 1 to 9 bytes,
    /// [`ValidationError::InvalidTextByte`] at the first other character.
    pub fn new(value: &str) -> Result<Self, ValidationError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(code: &str) -> Result<(), ValidationError> {
        if code.is_empty() || code.len() > Self::MAX_LEN {
            return Err(ValidationError::TextLengthOutOfRange {
                name: "APRS message group code",
                len: code.len(),
                detail: "must be 1-9 encoded bytes",
            });
        }
        if let Some((offset, value)) = code.bytes().enumerate().find(|(_, byte)| {
            !byte.is_ascii_uppercase() && !byte.is_ascii_digit() && !matches!(*byte, b'-' | b'*')
        }) {
            return Err(ValidationError::InvalidTextByte {
                name: "APRS message group code",
                offset,
                value,
                detail: "must contain only uppercase ASCII letters, digits, hyphen, or wildcard",
            });
        }
        Ok(())
    }

    /// The text of the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Groups whose messages the radio shows (Menu 594), up to six. `Display` and
/// `FromStr` have them with commas between, as the memory has.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageGroupCodes(Vec<MessageGroupCode>);

impl MessageGroupCodes {
    /// Most groups.
    pub const MAX_CODES: usize = 6;

    /// The groups of a new radio: `ALL`, `QST`, `CQ` and `KWD`.
    #[must_use]
    pub fn factory_default() -> Self {
        Self(
            ["ALL", "QST", "CQ", "KWD"]
                .into_iter()
                .map(|code| MessageGroupCode(code.to_owned()))
                .collect(),
        )
    }

    /// Checks the number of groups.
    ///
    /// # Errors
    ///
    /// [`ValidationError::CollectionLengthOutOfRange`] above 6.
    pub fn new(codes: Vec<MessageGroupCode>) -> Result<Self, ValidationError> {
        if codes.len() <= Self::MAX_CODES {
            Ok(Self(codes))
        } else {
            Err(ValidationError::CollectionLengthOutOfRange {
                name: "APRS message group code list",
                len: codes.len(),
                detail: "must contain at most 6 entries",
            })
        }
    }

    /// Reads groups with commas between; an empty text is no group.
    ///
    /// # Errors
    ///
    /// [`ValidationError::CollectionLengthOutOfRange`] above 6 groups, otherwise
    /// the error of [`MessageGroupCode::new`].
    pub fn from_csv(value: &str) -> Result<Self, ValidationError> {
        if value.is_empty() {
            return Ok(Self(Vec::new()));
        }
        let count = value.split(',').count();
        if count > Self::MAX_CODES {
            return Err(ValidationError::CollectionLengthOutOfRange {
                name: "APRS message group code list",
                len: count,
                detail: "must contain at most 6 entries",
            });
        }
        let codes = value
            .split(',')
            .map(MessageGroupCode::new)
            .collect::<Result<Vec<_>, _>>()?;
        Self::new(codes)
    }

    /// The groups in their order.
    #[must_use]
    pub fn as_slice(&self) -> &[MessageGroupCode] {
        &self.0
    }

    /// The groups in their order.
    pub fn iter(&self) -> std::slice::Iter<'_, MessageGroupCode> {
        self.0.iter()
    }

    /// Number of groups.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there is no group.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for MessageGroupCodes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, code) in self.0.iter().enumerate() {
            if index != 0 {
                formatter.write_str(",")?;
            }
            formatter.write_str(code.as_str())?;
        }
        Ok(())
    }
}

/// Name of a group of bulletins (Menu 595): 1 to 5 capital letters, digits and
/// `-`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BulletinGroupCode(String);

impl BulletinGroupCode {
    /// Most characters of a name.
    pub const MAX_LEN: usize = 5;

    /// Checks a name.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] unless it has 1 to 5 bytes,
    /// [`ValidationError::InvalidTextByte`] at the first other character.
    pub fn new(value: &str) -> Result<Self, ValidationError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(code: &str) -> Result<(), ValidationError> {
        if code.is_empty() || code.len() > Self::MAX_LEN {
            return Err(ValidationError::TextLengthOutOfRange {
                name: "APRS bulletin group code",
                len: code.len(),
                detail: "must be 1-5 encoded bytes",
            });
        }
        if let Some((offset, value)) = code
            .bytes()
            .enumerate()
            .find(|(_, byte)| !byte.is_ascii_uppercase() && !byte.is_ascii_digit() && *byte != b'-')
        {
            return Err(ValidationError::InvalidTextByte {
                name: "APRS bulletin group code",
                offset,
                value,
                detail: "must contain only uppercase ASCII letters, digits, or hyphen",
            });
        }
        Ok(())
    }

    /// The text of the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Groups whose bulletins the radio shows (Menu 595), up to six. `Display` and
/// `FromStr` have them with commas between, as the memory has.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct BulletinGroupCodes(Vec<BulletinGroupCode>);

impl BulletinGroupCodes {
    /// Most groups.
    pub const MAX_CODES: usize = 6;

    /// Checks the number of groups.
    ///
    /// # Errors
    ///
    /// [`ValidationError::CollectionLengthOutOfRange`] above 6.
    pub fn new(codes: Vec<BulletinGroupCode>) -> Result<Self, ValidationError> {
        if codes.len() <= Self::MAX_CODES {
            Ok(Self(codes))
        } else {
            Err(ValidationError::CollectionLengthOutOfRange {
                name: "APRS bulletin group code list",
                len: codes.len(),
                detail: "must contain at most 6 entries",
            })
        }
    }

    /// Reads groups with commas between; an empty text is no group.
    ///
    /// # Errors
    ///
    /// [`ValidationError::CollectionLengthOutOfRange`] above 6 groups, otherwise
    /// the error of [`BulletinGroupCode::new`].
    pub fn from_csv(value: &str) -> Result<Self, ValidationError> {
        if value.is_empty() {
            return Ok(Self(Vec::new()));
        }
        let count = value.split(',').count();
        if count > Self::MAX_CODES {
            return Err(ValidationError::CollectionLengthOutOfRange {
                name: "APRS bulletin group code list",
                len: count,
                detail: "must contain at most 6 entries",
            });
        }
        let codes = value
            .split(',')
            .map(BulletinGroupCode::new)
            .collect::<Result<Vec<_>, _>>()?;
        Self::new(codes)
    }

    /// The groups in their order.
    #[must_use]
    pub fn as_slice(&self) -> &[BulletinGroupCode] {
        &self.0
    }

    /// The groups in their order.
    pub fn iter(&self) -> std::slice::Iter<'_, BulletinGroupCode> {
        self.0.iter()
    }

    /// Number of groups.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there is no group.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for BulletinGroupCodes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, code) in self.0.iter().enumerate() {
            if index != 0 {
                formatter.write_str(",")?;
            }
            formatter.write_str(code.as_str())?;
        }
        Ok(())
    }
}

checked_string_traits!(MessageGroupCode, ValidationError);
checked_string_traits!(BulletinGroupCode, ValidationError);

macro_rules! group_collection_traits {
    ($collection:ty, $code:ty) => {
        impl TryFrom<Vec<$code>> for $collection {
            type Error = ValidationError;
            fn try_from(codes: Vec<$code>) -> Result<Self, Self::Error> {
                Self::new(codes)
            }
        }
        impl From<$collection> for Vec<$code> {
            fn from(codes: $collection) -> Self {
                codes.0
            }
        }
        impl AsRef<[$code]> for $collection {
            fn as_ref(&self) -> &[$code] {
                self.as_slice()
            }
        }
        impl std::str::FromStr for $collection {
            type Err = ValidationError;
            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::from_csv(value)
            }
        }
        impl<'input> IntoIterator for &'input $collection {
            type Item = &'input $code;
            type IntoIter = std::slice::Iter<'input, $code>;
            fn into_iter(self) -> Self::IntoIter {
                self.iter()
            }
        }
        impl IntoIterator for $collection {
            type Item = $code;
            type IntoIter = std::vec::IntoIter<$code>;
            fn into_iter(self) -> Self::IntoIter {
                self.0.into_iter()
            }
        }
    };
}

group_collection_traits!(MessageGroupCodes, MessageGroupCode);
group_collection_traits!(BulletinGroupCodes, BulletinGroupCode);

/// Settings for NAVITRA, a Japanese system for positions that is much like
/// APRS. The menu list of the user manual has only a packet filter for it (Menu
/// 551).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavitraSettings {
    group_mode: NavitraGroupMode,
    group_code: NavitraGroupCode,
    messages: [NavitraMessage; 5],
    active_message: NavitraMessageSlot,
}

impl NavitraSettings {
    /// Settings from their four parts.
    #[must_use]
    pub const fn new(
        mode: NavitraGroupMode,
        code: NavitraGroupCode,
        messages: [NavitraMessage; 5],
        active_message: NavitraMessageSlot,
    ) -> Self {
        Self {
            group_mode: mode,
            group_code: code,
            messages,
            active_message,
        }
    }

    /// Whether only one group is shown.
    #[must_use]
    pub const fn group_mode(&self) -> NavitraGroupMode {
        self.group_mode
    }

    /// The code of the group.
    #[must_use]
    pub const fn group_code(&self) -> &NavitraGroupCode {
        &self.group_code
    }

    /// The five messages.
    #[must_use]
    pub const fn messages(&self) -> &[NavitraMessage; 5] {
        &self.messages
    }

    /// The message that the radio sends.
    #[must_use]
    pub const fn active_message(&self) -> NavitraMessageSlot {
        self.active_message
    }
}

/// Whether the radio shows only the stations of one NAVITRA group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NavitraGroupMode {
    /// It shows all stations.
    #[default]
    Off,
    /// It shows the group with the stored code.
    On,
}

/// Code of a NAVITRA group: up to 3 printable ASCII characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct NavitraGroupCode(String);

impl NavitraGroupCode {
    /// Most characters of a code.
    pub const MAX_LEN: usize = 3;

    /// Checks a code.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] above 3 bytes,
    /// [`ValidationError::InvalidTextByte`] at the first character that is not
    /// printable ASCII.
    pub fn new(code: &str) -> Result<Self, ValidationError> {
        validate_printable_ascii_within(
            code,
            Self::MAX_LEN,
            "NAVITRA group code",
            "must be at most 3 encoded bytes",
        )?;
        Ok(Self(code.to_owned()))
    }

    /// The text of the code.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Number of a NAVITRA message, 0 to 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NavitraMessageSlot(u8);

impl NavitraMessageSlot {
    /// Number of messages.
    pub const COUNT: u8 = 5;

    /// Checks a number.
    ///
    /// # Errors
    ///
    /// [`ValidationError::SettingOutOfRange`] above 4.
    pub const fn new(index: u8) -> Result<Self, ValidationError> {
        if index < Self::COUNT {
            Ok(Self(index))
        } else {
            Err(ValidationError::SettingOutOfRange {
                name: "NAVITRA message slot",
                value: index,
                detail: "must be 0-4",
            })
        }
    }

    /// The number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

checked_integer_traits!(NavitraMessageSlot, u8, as_raw, ValidationError);

/// One of the five NAVITRA messages: up to 20 printable ASCII characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct NavitraMessage(String);

impl NavitraMessage {
    /// Most characters of a message.
    pub const MAX_LEN: usize = 20;

    /// Checks a message.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] above 20 bytes,
    /// [`ValidationError::InvalidTextByte`] at the first character that is not
    /// printable ASCII.
    pub fn new(text: &str) -> Result<Self, ValidationError> {
        validate_printable_ascii_within(
            text,
            Self::MAX_LEN,
            "NAVITRA message",
            "must be at most 20 encoded bytes",
        )?;
        Ok(Self(text.to_owned()))
    }

    /// The text of the message.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Network of the packets (Menu 591): APRS, or another one with its own
/// address.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AprsNetwork {
    /// Which of the two.
    pub network_type: AprsNetworkType,
    /// The address for [`AprsNetworkType::Altnet`].
    pub altnet_address: AltnetAddress,
}

/// Which network the radio works in (Menu 591, default `AprsApk005`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AprsNetworkType {
    /// APRS. The radio sends to the address `APK005`. Stored number 0.
    AprsApk005,
    /// Another network, for special uses: the radio sends to its address and
    /// receives only packets with it. Stored number 1.
    Altnet,
}

impl AprsNetworkType {
    /// The network of a new radio, APRS.
    #[must_use]
    pub const fn factory_default() -> Self {
        Self::AprsApk005
    }
}

impl TryFrom<u8> for AprsNetworkType {
    type Error = ValidationError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::AprsApk005),
            1 => Ok(Self::Altnet),
            _ => Err(ValidationError::SettingOutOfRange {
                name: "APRS network type",
                value,
                detail: "must be 0 (APRS/APK005) or 1 (Altnet)",
            }),
        }
    }
}

impl From<AprsNetworkType> for u8 {
    fn from(value: AprsNetworkType) -> Self {
        match value {
            AprsNetworkType::AprsApk005 => 0,
            AprsNetworkType::Altnet => 1,
        }
    }
}

/// Address of another network (Menu 591): up to 6 printable ASCII characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct AltnetAddress(String);

impl AltnetAddress {
    /// Most characters of an address.
    pub const MAX_LEN: usize = 6;

    /// Checks an address.
    ///
    /// # Errors
    ///
    /// [`ValidationError::TextLengthOutOfRange`] above 6 bytes,
    /// [`ValidationError::InvalidTextByte`] at the first character that is not
    /// printable ASCII.
    pub fn new(address: &str) -> Result<Self, ValidationError> {
        validate_printable_ascii_within(
            address,
            Self::MAX_LEN,
            "APRS Altnet address",
            "must be at most 6 encoded bytes",
        )?;
        Ok(Self(address.to_owned()))
    }

    /// The text of the address.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An APRS message from one station to another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAprsMessage {
    /// Callsign of the sender.
    pub from: AprsCallsign,
    /// Callsign of the receiver.
    pub to: AprsCallsign,
    /// The text. APRS allows 67 characters.
    pub text: String,
    /// Number for the acknowledgment, 0 if none is wanted.
    pub message_number: u32,
    /// Whether the receiver acknowledged it.
    pub acknowledged: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn aprs_callsign_valid() -> TestResult {
        let cs = AprsCallsign::new("N0CALL-9")?;
        assert_eq!(cs.to_string(), "N0CALL-9");
        assert_eq!(cs.base_callsign().as_str(), "N0CALL");
        assert_eq!(cs.ssid(), Ssid::new(9)?);
        Ok(())
    }

    #[test]
    fn aprs_callsign_max_length() -> TestResult {
        let cs = AprsCallsign::new("N0CALL-15")?;
        assert_eq!(cs.to_string(), "N0CALL-15");
        Ok(())
    }

    #[test]
    fn aprs_callsign_rejects_noncanonical_and_wire_unsafe_text() {
        for invalid in [
            "",
            "n0call-7",
            "N0 CALL",
            "N0CALL!",
            "N0CALL-0",
            "N0CALL-07",
            "N0CALL-16",
            "N0CALL-150",
            "NØCALL",
            "N0CALL\rID",
            "N0CALL\n",
        ] {
            assert!(
                AprsCallsign::new(invalid).is_err(),
                "accepted invalid APRS callsign {invalid:?}"
            );
        }
    }

    #[test]
    fn status_text_valid() -> TestResult {
        let st = StoredStatusText::new("Testing 1 2 3")?;
        assert_eq!(st.as_str(), "Testing 1 2 3");
        Ok(())
    }

    #[test]
    fn status_text_max_length() {
        let text = "a".repeat(42);
        assert!(StoredStatusText::new(&text).is_ok());
    }

    #[test]
    fn status_text_rejects_unrepresentable_input() {
        assert!(StoredStatusText::new(&"a".repeat(43)).is_err());
        assert!(StoredStatusText::new("line\nbreak").is_err());
        assert!(StoredStatusText::new("café").is_err());
    }

    #[test]
    fn tx_delay_accepts_exact_menu_choices() -> TestResult {
        for (raw, milliseconds) in [100, 150, 200, 300, 400, 500, 750, 1000]
            .into_iter()
            .enumerate()
        {
            let delay = TxDelay::new(milliseconds)?;
            assert_eq!(delay.as_milliseconds(), milliseconds);
            assert_eq!(usize::from(u8::from(delay)), raw);
            assert_eq!(TxDelay::try_from(u8::try_from(raw)?)?, delay);
        }
        Ok(())
    }

    #[test]
    fn tx_delay_rejects_non_menu_values() {
        assert!(TxDelay::new(0).is_err());
        assert!(TxDelay::new(250).is_err());
        assert!(TxDelay::new(1001).is_err());
        assert!(TxDelay::try_from(8).is_err());
    }

    #[test]
    fn tx_delay_factory_default_is_200ms() {
        let d = TxDelay::factory_default();
        assert_eq!(d, TxDelay::Ms200);
        assert_eq!(d.as_milliseconds(), 200);
        assert_eq!(d.as_raw(), 2);
    }

    #[test]
    fn beacon_control_uses_v103_defaults_and_discrete_intervals() -> TestResult {
        let control = BeaconControl::factory_default();
        assert_eq!(control.method, BeaconMode::Auto);
        assert_eq!(control.initial_interval, BeaconInterval::Min1);
        assert!(control.decay);
        assert!(control.proportional_pathing);

        let expected_seconds = [12, 30, 60, 120, 180, 300, 600, 1200, 1800, 3600];
        for (raw, seconds) in expected_seconds.into_iter().enumerate() {
            let interval = BeaconInterval::try_from(u8::try_from(raw)?)?;
            assert_eq!(interval.as_seconds(), seconds);
            assert_eq!(usize::from(u8::from(interval)), raw);
        }
        assert!(BeaconInterval::try_from(10).is_err());
        Ok(())
    }

    #[test]
    fn smart_beaconing_factory_defaults_require_explicit_units() {
        let sb = StoredSmartBeaconingSettings::factory_default(SpeedDistanceUnit::MilesPerHour);
        assert_eq!(sb.speed_distance_unit, SpeedDistanceUnit::MilesPerHour);
        assert_eq!(sb.low_speed.as_configured_units(), 5);
        assert_eq!(sb.high_speed.as_configured_units(), 70);
        assert_eq!(sb.fast_rate.as_seconds(), 120);
        assert_eq!(sb.slow_rate.as_minutes(), 30);
        assert_eq!(sb.turn_angle.as_degrees(), 28);
        assert_eq!(sb.turn_slope.as_raw(), 26);
        assert_eq!(sb.turn_time.as_seconds(), 60);
        assert_eq!(
            StoredSmartBeaconingSettings::factory_default(SpeedDistanceUnit::KilometersPerHour)
                .speed_distance_unit,
            SpeedDistanceUnit::KilometersPerHour
        );
    }

    #[test]
    fn smart_beaconing_low_speed_enforces_stored_domain() -> TestResult {
        for raw in StoredLowSpeed::MIN..=StoredLowSpeed::MAX {
            let speed = StoredLowSpeed::try_from(raw)?;
            assert_eq!(speed.as_configured_units(), raw);
            assert_eq!(u8::from(speed), raw);
        }
        assert!(StoredLowSpeed::try_from(1).is_err());
        assert!(StoredLowSpeed::try_from(31).is_err());
        Ok(())
    }

    #[test]
    fn smart_beaconing_slow_rate_enforces_stored_minutes() -> TestResult {
        for raw in StoredSlowRateMinutes::MIN..=StoredSlowRateMinutes::MAX {
            let rate = StoredSlowRateMinutes::try_from(raw)?;
            assert_eq!(rate.as_minutes(), raw);
            assert_eq!(u8::from(rate), raw);
        }
        assert!(StoredSlowRateMinutes::try_from(0).is_err());
        assert!(StoredSlowRateMinutes::try_from(101).is_err());
        Ok(())
    }

    #[test]
    fn remaining_smart_beaconing_fields_enforce_stored_domains() -> TestResult {
        for raw in StoredHighSpeed::MIN..=StoredHighSpeed::MAX {
            let value = StoredHighSpeed::try_from(raw)?;
            assert_eq!(value.as_configured_units(), raw);
            assert_eq!(u8::from(value), raw);
        }
        assert!(StoredHighSpeed::try_from(1).is_err());
        assert!(StoredHighSpeed::try_from(91).is_err());

        for raw in StoredFastRateSeconds::MIN..=StoredFastRateSeconds::MAX {
            let value = StoredFastRateSeconds::try_from(raw)?;
            assert_eq!(value.as_seconds(), raw);
            assert_eq!(u8::from(value), raw);
        }
        assert!(StoredFastRateSeconds::try_from(9).is_err());
        assert!(StoredFastRateSeconds::try_from(181).is_err());

        for raw in StoredTurnAngleDegrees::MIN..=StoredTurnAngleDegrees::MAX {
            let value = StoredTurnAngleDegrees::try_from(raw)?;
            assert_eq!(value.as_degrees(), raw);
            assert_eq!(u8::from(value), raw);
        }
        assert!(StoredTurnAngleDegrees::try_from(4).is_err());
        assert!(StoredTurnAngleDegrees::try_from(91).is_err());

        for raw in StoredTurnSlope::MIN..=StoredTurnSlope::MAX {
            let value = StoredTurnSlope::try_from(raw)?;
            assert_eq!(value.as_raw(), raw);
            assert_eq!(u8::from(value), raw);
        }
        assert!(StoredTurnSlope::try_from(0).is_err());

        for raw in StoredTurnTimeSeconds::MIN..=StoredTurnTimeSeconds::MAX {
            let value = StoredTurnTimeSeconds::try_from(raw)?;
            assert_eq!(value.as_seconds(), raw);
            assert_eq!(u8::from(value), raw);
        }
        assert!(StoredTurnTimeSeconds::try_from(4).is_err());
        assert!(StoredTurnTimeSeconds::try_from(181).is_err());
        Ok(())
    }

    #[test]
    fn user_phrase_valid() -> TestResult {
        let phrase = UserPhrase::new("On my way")?;
        assert_eq!(phrase.as_str(), "On my way");
        Ok(())
    }

    #[test]
    fn user_phrase_too_long() {
        assert!(UserPhrase::new(&"x".repeat(33)).is_err());
    }

    #[test]
    fn user_phrase_accepts_exact_32_byte_slot() -> TestResult {
        let phrase = UserPhrase::new(&"x".repeat(32))?;
        assert_eq!(phrase.as_str().len(), 32);
        Ok(())
    }

    #[test]
    fn packet_filter_position_limit_round_trips_stored_domain() -> TestResult {
        for raw in 0..=250 {
            let limit = PacketFilterPositionLimit::try_from(raw)?;
            assert_eq!(u8::from(limit), raw);
            match (raw, limit) {
                (0, PacketFilterPositionLimit::Off) => {}
                (1..=250, PacketFilterPositionLimit::Distance(distance)) => {
                    assert_eq!(distance.as_configured_units(), u16::from(raw) * 10);
                }
                _ => return Err("position-limit variant did not match raw value".into()),
            }
        }
        assert!(PacketFilterPositionLimit::try_from(251).is_err());
        assert!(PacketFilterPositionLimit::try_from(u8::MAX).is_err());
        Ok(())
    }

    #[test]
    fn packet_filter_distance_validates_step_and_range() -> TestResult {
        let minimum = PacketFilterDistance::new(10)?;
        let maximum = PacketFilterDistance::new(2500)?;
        assert_eq!(minimum.as_raw(), 1);
        assert_eq!(maximum.as_raw(), 250);
        assert!(PacketFilterDistance::new(0).is_err());
        assert!(PacketFilterDistance::new(15).is_err());
        assert!(PacketFilterDistance::new(2510).is_err());
        Ok(())
    }

    #[test]
    fn position_ambiguity_round_trips_exact_stored_domain() -> TestResult {
        let values = [
            PositionAmbiguity::Full,
            PositionAmbiguity::Level1,
            PositionAmbiguity::Level2,
            PositionAmbiguity::Level3,
            PositionAmbiguity::Level4,
        ];
        for (raw, expected) in (0_u8..=4).zip(values) {
            assert_eq!(PositionAmbiguity::try_from(raw)?, expected);
            assert_eq!(u8::from(expected), raw);
        }
        assert!(PositionAmbiguity::try_from(5).is_err());
        Ok(())
    }

    #[test]
    fn reply_message_valid() -> TestResult {
        let rm = ReplyMessage::new("I am away")?;
        assert_eq!(rm.as_str(), "I am away");
        Ok(())
    }

    #[test]
    fn reply_message_too_long() {
        assert!(ReplyMessage::new(&"a".repeat(50)).is_ok());
        assert!(ReplyMessage::new(&"a".repeat(51)).is_err());
        assert!(ReplyMessage::new("bad\ntext").is_err());
    }

    #[test]
    fn aprs_lock_preserves_independent_bits() -> TestResult {
        for raw in 0..=7 {
            let lock = AprsLock::try_from(raw)?;
            assert_eq!(u8::from(lock), raw);
        }
        assert_eq!(
            AprsLock::try_from(5)?,
            AprsLock::new().with_frequency(true).with_aprs_key(true)
        );
        assert!(AprsLock::try_from(8).is_err());
        Ok(())
    }

    #[test]
    fn packet_filter_flags_round_trip_every_valid_byte() -> TestResult {
        for raw in 0..=0x7F {
            let flags = PacketFilterFlags::try_from(raw)?;
            assert_eq!(u8::from(flags), raw);
        }
        assert!(PacketFilterFlags::try_from(0x80).is_err());
        Ok(())
    }

    #[test]
    fn bounded_group_collection_conversions_preserve_order_without_truncation() -> TestResult {
        let codes = ["A", "B", "C", "D", "E", "F"]
            .into_iter()
            .map(MessageGroupCode::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        let allocation = codes.as_ptr();
        let groups = MessageGroupCodes::try_from(codes)?;
        assert_eq!(groups.len(), 6);
        assert_eq!(groups.as_ref().as_ptr(), allocation);
        assert_eq!(
            (&groups)
                .into_iter()
                .map(MessageGroupCode::as_str)
                .collect::<Vec<_>>(),
            ["A", "B", "C", "D", "E", "F"]
        );
        let recovered = Vec::<MessageGroupCode>::from(groups);
        assert_eq!(recovered.as_ptr(), allocation);
        let seventh = vec![MessageGroupCode::new("A")?; 7];
        assert!(matches!(
            MessageGroupCodes::try_from(seventh),
            Err(ValidationError::CollectionLengthOutOfRange { len: 7, .. })
        ));
        assert!(matches!(
            "A,B,C,D,E,F,G".parse::<MessageGroupCodes>(),
            Err(ValidationError::CollectionLengthOutOfRange { len: 7, .. })
        ));

        let input = String::from("WX");
        let allocation = input.as_ptr();
        let code = BulletinGroupCode::try_from(input)?;
        assert_eq!(code.as_ref().as_ptr(), allocation);
        let groups = BulletinGroupCodes::try_from(vec![code, BulletinGroupCode::new("ARES")?])?;
        assert_eq!(
            groups
                .iter()
                .map(BulletinGroupCode::as_str)
                .collect::<Vec<_>>(),
            ["WX", "ARES"]
        );
        assert_eq!(
            groups.into_iter().map(String::from).collect::<Vec<_>>(),
            ["WX", "ARES"]
        );
        assert!(matches!(
            BulletinGroupCodes::try_from(vec![BulletinGroupCode::new("WX")?; 7]),
            Err(ValidationError::CollectionLengthOutOfRange { len: 7, .. })
        ));
        assert!(matches!(
            "A,B,C,D,E,F,G".parse::<BulletinGroupCodes>(),
            Err(ValidationError::CollectionLengthOutOfRange { len: 7, .. })
        ));
        Ok(())
    }

    #[test]
    fn aprs_network_is_apk005_or_altnet() -> TestResult {
        assert_eq!(
            AprsNetworkType::factory_default(),
            AprsNetworkType::AprsApk005
        );
        assert_eq!(AprsNetworkType::try_from(0)?, AprsNetworkType::AprsApk005);
        assert_eq!(AprsNetworkType::try_from(1)?, AprsNetworkType::Altnet);
        assert_eq!(u8::from(AprsNetworkType::AprsApk005), 0);
        assert_eq!(u8::from(AprsNetworkType::Altnet), 1);
        assert!(AprsNetworkType::try_from(2).is_err());

        let address = AltnetAddress::new("ALTNET")?;
        assert_eq!(address.as_str(), "ALTNET");
        assert!(AltnetAddress::new("TOO-LONG").is_err());
        Ok(())
    }

    #[test]
    fn digipeater_settings_match_menus_580_through_588() -> TestResult {
        assert_eq!(UiCheckSeconds::factory_default().as_seconds(), 28);
        assert_eq!(UiCheckSeconds::new(0)?.as_raw(), 0);
        assert_eq!(UiCheckSeconds::new(250)?.as_raw(), 250);
        assert!(UiCheckSeconds::new(251).is_err());

        let ui_digi_aliases = [
            UiDigiAlias::new("WIDE1-1")?,
            UiDigiAlias::new("WIDE2-1")?,
            UiDigiAlias::default(),
            UiDigiAlias::default(),
        ];
        let flood = FloodAlias::new("WIDE1")?;
        let trace = TraceAlias::new("TRACE")?;
        let settings = StoredDigipeaterSettings {
            enabled_functions: HashSet::from([
                DigipeaterFunction::UiDigipeat,
                DigipeaterFunction::UiTrace,
            ]),
            ui_check: UiCheckSeconds::factory_default(),
            ui_digi_aliases,
            ui_flood_alias: flood.clone(),
            ui_flood_substitution: UiFloodSubstitution::First,
            ui_trace_alias: trace.clone(),
        };
        assert!(
            !settings
                .enabled_functions
                .contains(&DigipeaterFunction::MyCallsign)
        );
        assert!(
            settings
                .enabled_functions
                .contains(&DigipeaterFunction::UiDigipeat)
        );
        assert!(
            settings
                .enabled_functions
                .contains(&DigipeaterFunction::UiTrace)
        );
        assert!(
            !settings
                .enabled_functions
                .contains(&DigipeaterFunction::UiFlood)
        );
        let [first_alias, second_alias, _, _] = &settings.ui_digi_aliases;
        assert_eq!(first_alias.as_str(), "WIDE1-1");
        assert_eq!(second_alias.as_str(), "WIDE2-1");
        assert_eq!(flood.as_str(), "WIDE1");
        assert_eq!(trace.as_str(), "TRACE");
        assert_eq!(TraceAlias::factory_default().as_str(), "TEMP");

        for invalid in ["BAD\n", "BAD\0", "é", "123456"] {
            assert!(FloodAlias::new(invalid).is_err());
            assert!(TraceAlias::new(invalid).is_err());
        }
        for invalid in ["lower", "BAD-1"] {
            assert!(FloodAlias::new(invalid).is_err());
        }
        for invalid in ["BAD\r", "BAD\u{7F}", "ネット", "1234567890", "WIDE1,WIDE2"] {
            assert!(UiDigiAlias::new(invalid).is_err());
        }

        assert_eq!(
            UiFloodSubstitution::factory_default(),
            UiFloodSubstitution::First
        );
        for (raw, expected) in [
            (0, UiFloodSubstitution::Id),
            (1, UiFloodSubstitution::NoId),
            (2, UiFloodSubstitution::First),
        ] {
            let substitution = UiFloodSubstitution::try_from(raw)?;
            assert_eq!(substitution, expected);
            assert_eq!(u8::from(substitution), raw);
        }
        assert!(UiFloodSubstitution::try_from(3).is_err());
        Ok(())
    }

    #[test]
    fn group_codes_enforce_count_length_and_character_domains() -> TestResult {
        let messages = MessageGroupCodes::from_csv("ALL,QST,CQ,KWD")?;
        assert_eq!(messages.as_slice().len(), 4);
        assert_eq!(messages.to_string(), "ALL,QST,CQ,KWD");
        assert!(MessageGroupCodes::from_csv("A,B,C,D,E,F,G").is_err());
        assert!(MessageGroupCodes::from_csv("lower").is_err());
        assert!(MessageGroupCode::new("123456789").is_ok());
        assert!(MessageGroupCode::new("1234567890").is_err());

        let bulletins = BulletinGroupCodes::from_csv("WX,ARES")?;
        assert_eq!(bulletins.to_string(), "WX,ARES");
        assert!(BulletinGroupCode::new("12345").is_ok());
        assert!(BulletinGroupCode::new("123456").is_err());
        assert!(BulletinGroupCode::new("WX*").is_err());
        Ok(())
    }

    #[test]
    fn menu_enum_domains_round_trip_exact_schema_values() -> TestResult {
        assert_eq!(TncDataBand::factory_default(), TncDataBand::A);
        assert_eq!(DcdSense::factory_default(), DcdSense::Busy);
        assert_eq!(StatusTextSlot::factory_default().as_raw(), 0);
        let voice_alert = VoiceAlertSettings::factory_default();
        assert_eq!(voice_alert.mode(), VoiceAlertMode::Off);
        assert_eq!(voice_alert.tone_code(), CtcssCode::TONE_100HZ);

        for raw in 0..=1 {
            let band = TncDataBand::try_from(raw)?;
            assert_eq!(u8::from(band), raw);
        }
        assert!(TncDataBand::try_from(2).is_err());

        for raw in 0..=2 {
            let sense = DcdSense::try_from(raw)?;
            assert_eq!(u8::from(sense), raw);
            let format = WaypointFormat::try_from(raw)?;
            assert_eq!(u8::from(format), raw);
            let output = WaypointOutput::try_from(raw)?;
            assert_eq!(u8::from(output), raw);
            let display = DisplayArea::try_from(raw)?;
            assert_eq!(u8::from(display), raw);
            let voice_alert = VoiceAlertMode::try_from(raw)?;
            assert_eq!(u8::from(voice_alert), raw);
        }
        assert!(DcdSense::try_from(3).is_err());

        for raw in 6..=9 {
            let length = WaypointNameLength::try_from(raw)?;
            assert_eq!(u8::from(length), raw);
        }
        assert!(WaypointNameLength::try_from(5).is_err());
        assert!(WaypointNameLength::try_from(10).is_err());

        for raw in 0..=4 {
            let beep = RxBeep::try_from(raw)?;
            assert_eq!(u8::from(beep), raw);
            let delay = AutoReplyDelay::try_from(raw)?;
            assert_eq!(u8::from(delay), raw);
        }
        assert!(RxBeep::try_from(5).is_err());

        for raw in 0..=6 {
            let interrupt = InterruptTime::try_from(raw)?;
            assert_eq!(u8::from(interrupt), raw);
        }
        assert!(InterruptTime::try_from(7).is_err());
        Ok(())
    }

    #[test]
    fn packet_path_models_every_menu_shape_without_raw_invalid_values() -> TestResult {
        let default_path = PacketPath::factory_default();
        let PacketPath::NewN(new_n) = default_path else {
            return Err("default packet path was not New-N".into());
        };
        assert!(new_n.wide1_1());
        assert_eq!(new_n.total_hops().as_raw(), 2);

        assert_eq!(PacketPathHops::try_from(7)?.as_raw(), 7);
        assert!(PacketPathHops::try_from(8).is_err());
        assert!(PacketPathAbbreviation::new("ABCDE").is_ok());
        assert!(PacketPathAbbreviation::new("ABCDEF").is_err());
        assert!(Others1PacketPath::new(&"A".repeat(79)).is_ok());
        assert!(Others1PacketPath::new(&"A".repeat(80)).is_err());
        assert!(Others2PacketPath::new(&"A".repeat(29)).is_ok());
        assert!(Others2PacketPath::new(&"A".repeat(30)).is_err());
        assert!(Others3PacketPath::new("A\nB").is_err());
        Ok(())
    }

    #[test]
    fn waypoint_constructor_and_notification_neutral_default() {
        let waypoint = WaypointSettings::new(
            WaypointFormat::Nmea,
            WaypointNameLength::Characters6,
            WaypointOutput::All,
        );
        assert_eq!(waypoint.format(), WaypointFormat::Nmea);
        assert_eq!(waypoint.name_length(), WaypointNameLength::Characters6);
        assert_eq!(waypoint.output(), WaypointOutput::All);

        let notification = NotificationSettings::default();
        assert_eq!(notification.rx_beep(), RxBeep::Off);
        assert!(!notification.tx_beep());
        assert!(notification.special_call().is_none());
    }

    #[test]
    fn auto_reply_target_supports_exact_and_trailing_wildcard_forms() -> TestResult {
        assert_eq!(AutoReplyTarget::new("*")?.to_string(), "*");
        assert_eq!(AutoReplyTarget::new("N0CALL-7")?.to_string(), "N0CALL-7",);
        assert_eq!(AutoReplyTarget::new("JA1*")?.to_string(), "JA1*",);
        assert!(AutoReplyTarget::new("ja1*").is_err());
        assert!(AutoReplyTarget::new("N0*CALL").is_err());
        assert_eq!(
            AutoReplySettings::default().delay_time(),
            AutoReplyDelay::None
        );
        Ok(())
    }

    #[test]
    fn navitra_settings_have_five_bounded_messages_and_three_byte_group_code() -> TestResult {
        let settings = NavitraSettings::new(
            NavitraGroupMode::Off,
            NavitraGroupCode::default(),
            Default::default(),
            NavitraMessageSlot::new(0)?,
        );
        assert_eq!(settings.group_mode(), NavitraGroupMode::Off);
        assert_eq!(settings.group_code().as_str(), "");
        assert_eq!(settings.messages().len(), 5);
        assert_eq!(settings.active_message().as_raw(), 0);
        assert!(NavitraGroupCode::new("123").is_ok());
        assert!(NavitraGroupCode::new("1234").is_err());
        assert!(NavitraMessage::new(&"A".repeat(20)).is_ok());
        assert!(NavitraMessage::new(&"A".repeat(21)).is_err());
        assert!(NavitraMessageSlot::try_from(4).is_ok());
        assert!(NavitraMessageSlot::try_from(5).is_err());
        Ok(())
    }

    #[test]
    fn qsy_settings_defaults() -> TestResult {
        let qsy = QsySettings::default();
        assert!(!qsy.info_in_status());
        assert_eq!(qsy.limit_distance(), QsyLimitDistance::Off);
        assert_eq!(u8::from(QsyLimitDistance::try_from(250)?), 250);
        assert!(QsyLimitDistance::try_from(251).is_err());
        assert_eq!(QsyDistance::new(2500)?.as_raw(), 250,);
        assert!(QsyDistance::new(15).is_err());
        Ok(())
    }
}
