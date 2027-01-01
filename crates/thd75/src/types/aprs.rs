//! Settings of the APRS menus, 402 and 500 to 595.
//!
//! [`MemoryImage::menu_setting`](crate::MemoryImage::menu_setting) reads a
//! setting from a backup by its name, and [`schema`](crate::memory::schema)
//! changes it. The commands [`CS`](AprsCallsign),
//! [`AS`](crate::types::PacketDataRate), [`PT`](BeaconMode) and
//! [`TN`](TncDataBand) reach some of them directly.
//!
//! # Station and beacon
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 402 | digits of the position that are left out, [`PositionAmbiguity`] | `gps.PositionAmbiguity` | none |
//! | 500 | callsign, [`AprsCallsign`] | `aprs.MyCallsign` | |
//! | 501 | [icon](#icons) | `aprs.IconTableOverlay`, `aprs.IconSymbol` | Person |
//! | 502 | comment of a beacon; `EMERGENCY!` is for a real emergency only | `aprs.PositionComment` | In Service |
//! | 503 | five status texts, [`StoredStatusText`] | `aprs.StatusTextList[0].StatusText` to `[4]` | |
//! | 503 | status text in the beacons, [`StatusTextSlot`] | `aprs.StatusTextSelect` | text 1 |
//! | 504 | path through digipeaters, [`PacketPath`] | `aprs.PacketPathType` and others | New-N |
//! | 505 | speed, [`PacketDataRate`](crate::types::PacketDataRate) | `aprs.TncDataSpeed` | 1200 bps |
//! | 506 | data band, [`TncDataBand`] | `aprs.TncDataBand` | Band A |
//! | 507 | what makes the radio wait, [`DcdSense`] | `aprs.TncDcdSense` | Busy |
//! | 508 | time before the first data, [`TxDelay`] | `aprs.TncTxDelay` | 200 ms |
//! | 509 | whether the APRS lock locks the frequency, `[PTT]` and the APRS key | `aprs.Frequency`, `aprs.Ptt`, `aprs.AprsKey` | none of them |
//! | 510-513 | when a beacon is sent, [`BeaconControl`] | `aprs.BeaconTxMethod`, `aprs.BeaconTxInterval`, `aprs.BeaconTxDecay`, `aprs.BeaconTxProportion` | Auto, 1 minute, on, on |
//! | 514, 515 | whether a beacon carries the speed, and the altitude | `aprs.BeaconSpeedOff`, `aprs.BeaconAltitudeOff` | speed yes, altitude no |
//! | 516 | three objects with name, position, [icon](#icons) and comment | `aprs.ObjectList[0].Name` and others, to `[2]` | |
//! | 530-535 | `SmartBeaconing`, [`StoredSmartBeaconingSettings`] | `aprs.LowSpeedSpeed` and others | |
//!
//! Whether `true` in the settings of Menus 514 and 515 means that a beacon
//! carries the value, or as their names say that it does not, is unverified.
//!
//! # Voice frequency in a beacon (QSY information)
//!
//! A beacon can carry the frequency on which others can call the station: in FM
//! that of Band A or Band B, in DV the frequency, in DR the frequency and the
//! callsign of the repeater.
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 520 | the status text carries it | `aprs.QsyInStatus` | off |
//! | 521 | with tone and narrow FM | `aprs.QsyToneNarrow` | off |
//! | 522 | with the repeater offset | `aprs.QsyShiftOffset` | off |
//! | 523 | largest [distance](#distances) of a station whose frequency is shown | `aprs.QsyLimit` | any |
//!
//! # Received packets
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 540-542 | waypoints for a computer or GPS device, [`WaypointSettings`] | `aprs.WaypointFormat`, `aprs.WaypointLength`, `aprs.WaypointOutput` | NMEA, 6, All |
//! | 550 | largest [distance](#distances) of a station whose packets are shown | `aprs.FilterPositionLimit` | any |
//! | 551 | whether packets of weather stations, digipeaters, mobile stations and NAVITRA stations are shown | `aprs.FilterType_Weather`, `aprs.FilterType_Digipeater`, `aprs.FilterType_Mobile`, `aprs.FilterType_Navitra` | |
//! | 551 | the same for objects and items, stations that only send, and all others | `aprs.FilterType_Object`, `aprs.FilterType_1Way`, `aprs.FilterType_Others` | |
//! | 570 | which packets beep | `aprs.RxBeepType` | All |
//! | 571 | whether a beacon that the radio sends by itself beeps | `aprs.TxBeepOnOff` | on |
//! | 572 | station whose messages have a sound of their own | `aprs.SpecialCall` | |
//! | 573 | where a packet is shown | `aprs.InterruptDisplayArea` | Entire Always |
//! | 574 | how long it is shown; `Infinite` is until a key is pressed | `aprs.InterruptDisplayTime` | 10 seconds |
//! | 575 | whether the voice guidance speaks at a packet | `aprs.AprsVoice` | off |
//! | 590 | what a computer gets of them: nothing, the raw packets or waypoints | `aprs.PcOutput` | nothing |
//!
//! | Menu 570 | Packets that beep |
//! |----------|-------------------|
//! | All | all, also repeated and invalid ones |
//! | All New | new data, and messages to this station |
//! | Mine | the own data that a digipeater repeats, and messages to this station |
//! | Message Only | messages to this station |
//!
//! | Menu 573 | A packet is shown |
//! |----------|-------------------|
//! | Entire Always | on the whole display |
//! | Entire Display | on the whole display; repeated and own data on one line |
//! | One Line | on one line at the top |
//!
//! The station list of the radio also has the stations that it heard through a
//! digipeater, with the path.
//!
//! # Messages
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 560 | twenty phrases of up to 32 bytes to insert into a message | `aprs.UserPhraseList[0].UserPhrase` to `[19]` | |
//! | 561 | whether the radio answers a message by itself | `aprs.AutoReplyOnOff` | off |
//! | 562 | whom it answers: one station, or all (`*`), or all whose callsign begins with 1 to 8 characters (`N0*`) | `aprs.AutoReplyTargetCall` | |
//! | 563 | how long it waits before the answer | `aprs.AutoReplyDelayTime` | 10 seconds |
//! | 564 | the answer | `aprs.AutoReplyMessage` | |
//! | 594 | up to six groups whose messages are shown | `aprs.MessageGroup` | `ALL,QST,CQ,KWD` |
//! | 595 | up to six groups whose bulletins are shown | `aprs.BulletinGroup` | |
//!
//! - The answer has up to 50 characters. The memory has room for 67.
//! - The names of the groups are separated by commas. That of a message group
//!   has 1 to 9 capital letters, digits, `-` and `*`, that of a bulletin group
//!   1 to 5 capital letters, digits and `-`.
//!
//! # Digipeater
//!
//! While one of these functions is on, the radio transmits by itself.
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 580 | repeats a packet whose path has the own callsign | `aprs.DigipeatMyCallsign` | off |
//! | 581 | seconds in which it does not repeat the same packet again, 0 to 250 | `aprs.UIcheck` | 28 |
//! | 582 | repeats a packet whose path has a name of Menu 583 | `aprs.UIdigipeat` | off |
//! | 583 | four names of up to 9 characters, separated by commas | `aprs.UIdigiAliases` | |
//! | 584 | repeats a packet whose path has the name of Menu 585 and a number of hops | `aprs.UIflood` | off |
//! | 585 | name of up to 5 capital letters and digits | `aprs.UIfloodAliases` | |
//! | 586 | whether `UIflood` puts the own callsign into the path | `aprs.UIfloodSubstitution` | First |
//! | 587 | repeats a packet whose path has the name of Menu 588 and a number of hops | `aprs.UItrace` | off |
//! | 588 | name of up to 5 characters | `aprs.UItraceAliases` | `TEMP` |
//!
//! | Menu 586 | The own callsign is put in |
//! |----------|----------------------------|
//! | ID | always, also in place of another one |
//! | NOID | never |
//! | First | only if there is none |
//!
//! The menu list of the user manual begins Menu 581 at 1; its description of
//! the menu and the memory allow 0. What the radio does at 0 is unknown.
//!
//! # Network, voice alert and NAVITRA
//!
//! | Menu | Setting | Name | New radio |
//! |------|---------|------|-----------|
//! | 591 | APRS or another network | `aprs.NetworkType` | APRS |
//! | 591 | address of the other network, up to 6 characters | `aprs.AltnetAddress` | |
//! | 592 | voice alert: off, on, or only for the receiver | `aprs.VoiceAlertOnOff` | off |
//! | 593 | its tone | `aprs.VoiceAlertToneNo` | 100.0 Hz |
//! | | whether only the stations of one NAVITRA group are shown, and its code of up to 3 characters | `aprs.NavitraGroupModeOnOff`, `aprs.NavitraGroupCode` | |
//! | | five NAVITRA messages of up to 20 characters, and which one is sent | `aprs.NavitraMessageList[0].NavitraMessage` to `[4]`, `aprs.NavitraMessageSelect` | |
//!
//! - In the APRS network, the radio sends to the address `APK005`. In another
//!   one, which is for special uses, it sends to the address of that network
//!   and receives only packets with it.
//! - With the voice alert, a CTCSS tone goes with the packets, and a radio with
//!   the same tone lets its user hear them. So the user notices a station near
//!   by and can call it. How loud it is against the other band depends on Menu
//!   910.
//! - NAVITRA is a Japanese system for positions that is much like APRS. The
//!   menu list of the user manual has only the packet filter for it (Menu 551).
//!
//! # Distances
//!
//! Menus 523 and 550 take 10 to 2500 in steps of 10, in the unit of Menu 970.
//! The stored number is a tenth of it, and 0 for any distance.
//!
//! # Icons
//!
//! APRS names an icon by two characters: a table, and a visible ASCII character
//! for the symbol in it. The table is `/`, `\`, or a digit or capital letter
//! that is drawn over an icon of the table `\`. The objects of Menu 516 have
//! settings such as `aprs.ObjectList[0].ObjectTable` and
//! `aprs.ObjectList[0].ObjectSymbol` for it. The settings refuse the table `\`;
//! how the radio stores an icon of it is unverified.
//!
//! The menu has 68 icons with names. Their characters are those in the same
//! menu of the TM-D750, and unverified on a TH-D75:
//!
//! ```text
//! /[ Person             /X Helicopter           /# Digipeater
//! /b Bicycle            /' Aircraft             /m Mic-E Repeater
//! /< Motorcycle         /^ Large Aircraft       /r QSO Repeater
//! /> Car                /S Shuttle              \0 Circle
//! /U Bus                \S Satellite            I0 IRLP
//! /= Railroad Engine    /p Rover                E0 EchoLink
//! /- Home               /E Eyeball              /n Node
//! /y Yagi@QTH           /; Portable (Tent)      /& GATEway
//! \K KENWOOD            \h HAM Store            /\ DF station
//! \Y Radio              /K School               /` Dish Antenna
//! /R RV                 /h Hospital             /L PC user
//! /v Van                /+ Red Cross            /T SSTV
//! /j Jeep               \L Lighthouse           /V ATV
//! /k Truck              \m Speed Signpost       /B BBS
//! /u Truck(18-wheeler)  \j WorkZone             \A APRStt
//! /P Police             \x Wreck/Obstruction    \c RACES
//! /a Ambulance          /! Sheriff              \a ARRL
//! /f Fire Truck         /: Fire                 /. X
//! /C Canoe              \U Sunny                \n Triangle
//! /s Boat               \g Gale Flags           \o Small Circle
//! /Y Sailboat           \t Tornado              // Red Dot
//! /O Balloon            /W National WX Service  \. Big Question Mark
//! /g Glider             /_ WX(Weather station)
//! ```

use std::fmt;

use ax25_codec::{Ax25Address, Ax25Error, Callsign, Ssid};
use checked_newtype::{checked_integer_traits, checked_string_traits};

use crate::error::ValidationError;
use crate::types::{radio_params::BeaconMode, settings::SpeedDistanceUnit};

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
    fn menu_enum_domains_round_trip_exact_schema_values() -> TestResult {
        assert_eq!(TncDataBand::factory_default(), TncDataBand::A);
        assert_eq!(DcdSense::factory_default(), DcdSense::Busy);
        assert_eq!(StatusTextSlot::factory_default().as_raw(), 0);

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
        }
        assert!(DcdSense::try_from(3).is_err());

        for raw in 6..=9 {
            let length = WaypointNameLength::try_from(raw)?;
            assert_eq!(u8::from(length), raw);
        }
        assert!(WaypointNameLength::try_from(5).is_err());
        assert!(WaypointNameLength::try_from(10).is_err());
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
    fn a_waypoint_setting_keeps_its_three_parts() {
        let waypoint = WaypointSettings::new(
            WaypointFormat::Nmea,
            WaypointNameLength::Characters6,
            WaypointOutput::All,
        );
        assert_eq!(waypoint.format(), WaypointFormat::Nmea);
        assert_eq!(waypoint.name_length(), WaypointNameLength::Characters6);
        assert_eq!(waypoint.output(), WaypointOutput::All);
    }
}
