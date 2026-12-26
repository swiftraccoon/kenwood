//! The values of the radio: frequencies, channels, modes and menu settings.
//!
//! | For | Module |
//! |-----|--------|
//! | Band, frequency, mode, step, power | [`band`], [`frequency`], [`mode`] |
//! | Memory channels, their names and groups | [`channel`], [`channel_display_name`] |
//! | Tones, repeater, scan | [`tone`], [`repeater`], [`scan`] |
//! | Squelch, volume, filter, VOX, battery, TNC and other values of CAT commands | [`radio_params`] |
//! | Menus for display, sound, keys, units and interfaces | [`settings`] |
//! | Clock and identity of the radio | [`system`], [`identity`] |
//! | APRS | [`aprs`], [`aprs_icon`] |
//! | D-STAR | [`dstar`] |
//! | GPS receiver, saved positions, track log | [`gps`] |
//! | CW, DTMF, `EchoLink`, broadcast FM | [`cw`], [`dtmf`], [`echolink`], [`fm`] |
//! | Voice messages, weather alert, remote control | [`voice`], [`weather`], [`wireless`] |
//! | What Bluetooth offers | [`bluetooth`] |
//!
//! # How the types work
//!
//! - A type holds only values that the radio takes. `new` and `TryFrom` check
//!   the input and return a [`ValidationError`](crate::error::ValidationError)
//!   that names the setting, the value and the allowed range.
//! - Most settings have a *stored number*, the one in the memory of the radio.
//!   `TryFrom<u8>` makes a value from it, `u8::from` or `as_raw` returns it.
//!   CAT commands use the same number unless the type says otherwise.
//! - `ALL` lists the choices in the order of their stored numbers and `COUNT`
//!   is how many there are. `MIN` and `MAX` are the limits of a range.
//! - `Display` writes a choice as the menu shows it. Types that a user types in
//!   also have `FromStr`.
//! - `factory_default` is the setting of a new radio. `Default` is an empty,
//!   neutral or switched-off value and says nothing about the radio.
//! - `Stored` in a name means: as in the memory of the radio. `Cat` means: as
//!   in a CAT command. `Unidentified` and names such as `ChannelByte0eBits3To2`
//!   hold bits of unknown meaning, so that a record keeps them when it is
//!   written back.
//!
//! Menu numbers are those of the radio, 100 to 999.

pub use aprs::{
    AltnetAddress, AprsCallsign, AprsLock, AprsNetwork, AprsNetworkType, AprsSettings,
    AutoReplyCallsignPrefix, AutoReplyDelay, AutoReplySettings, AutoReplyTarget, BeaconControl,
    BeaconInterval, BulletinGroupCode, BulletinGroupCodes, DcdSense, DigipeaterFunction,
    DisplayArea, FloodAlias, InterruptTime, MessageGroupCode, MessageGroupCodes, NavitraGroupCode,
    NavitraGroupMode, NavitraMessage, NavitraMessageSlot, NavitraSettings, NewNPacketPath,
    NotificationSettings, Others1PacketPath, Others2PacketPath, Others3PacketPath, PacketFilter,
    PacketFilterDistance, PacketFilterFlags, PacketFilterPositionLimit, PacketPath,
    PacketPathAbbreviation, PacketPathHops, PositionAmbiguity, PositionComment, QsyDistance,
    QsyLimitDistance, QsySettings, RegionPacketPath, RelayPacketPath, ReplyMessage, RxBeep,
    StatusTextSlot, StoredAprsMessage, StoredDigipeaterSettings, StoredFastRateSeconds,
    StoredHighSpeed, StoredLowSpeed, StoredSlowRateMinutes, StoredSmartBeaconingSettings,
    StoredStatusText, StoredTurnAngleDegrees, StoredTurnSlope, StoredTurnTimeSeconds, TncDataBand,
    TraceAlias, TxDelay, UiCheckSeconds, UiDigiAlias, UiFloodSubstitution, UserPhrase,
    VoiceAlertMode, VoiceAlertSettings, WaypointFormat, WaypointNameLength, WaypointOutput,
    WaypointSettings,
};
pub use aprs_icon::{AprsIcon, AprsSymbolCode, AprsSymbolTable};
pub use band::Band;
pub use channel::{
    CatChannelRecord, CatMemoryChannelRecord, ChannelByte0eBits3To2, ChannelCodeUnidentifiedBits,
    ChannelTransmitValue, CrossToneField, CrossToneType, CurrentMemorySelector, FineStep,
    MemoryChannelAddress, MemoryChannelBand, MemoryGroup, StoredChannel, StoredChannelData,
    StoredChannelFlag, StoredChannelSlot,
};
pub use channel_display_name::{ChannelDisplayName, RegularChannel};
pub use cw::{CwDelay, CwPitch, CwSettings};
pub use dstar::{
    DigitalSquelch, DigitalSquelchCode, DigitalSquelchType, DstarCallsign, DstarCallsignEntry,
    DstarGpsAutoTxInterval, DstarGpsDataTxSentence, DstarGpsDataTxSentences,
    DstarGpsDataTxSettings, DstarMemo, DstarMessage, EmrVolume,
};
pub use dtmf::{
    DtmfDigits, DtmfMemory, DtmfName, DtmfPause, DtmfSettings, DtmfSlot, is_valid_dtmf,
};
pub use echolink::{EchoLinkCode, EchoLinkMemory, EchoLinkName, EchoLinkSlot};
pub use fm::{FM_RADIO_CHANNEL_COUNT, FM_RADIO_MAX, FM_RADIO_MIN, FmRadioChannel, FmRadioMode};
pub use frequency::Frequency;
pub use gps::{
    CoordinateFormat, GpsBatterySaver, GpsSettings, GridSquareFormat, MyPosition, NmeaSentence,
    NmeaSentences, PositionAltitudeMeters, PositionName, TrackDistanceHundredths,
    TrackIntervalSeconds, TrackLogSettings, TrackRecordMethod,
};
pub use identity::{
    FirmwareIdentity, HardwareVariant, ModelCode, RadioModel, RadioRegion, RadioType,
    SerialInformation, SerialNumber,
};
pub use mode::{ChannelMode, OperatingMode, PowerLevel, ShiftDirection, StepSize};
pub use radio_params::{
    AfGainLevel, AntennaInput, BandMode, BatteryLevel, BeaconMode, DstarSlot, DvGatewayMode,
    FilterMode, FilterWidthIndex, GpsRadioMode, MEMORY_READ_WIRE_BOUND, MemoryReadOffset,
    MemoryReadTarget, MyPositionSelection, PacketDataRate, ReadLen, SMeterReading, SquelchLevel,
    TncControlMode, TncMode, TncState, TuningMode, UsbAudioOutput, VoxDelay, VoxGain,
};
pub use repeater::{RepeaterSettings, ToneBurstHold};
pub use scan::{ScanResumeMethod, ScanType, VisualRange, VisualScanRange};
pub use settings::{
    AltitudeRainUnit, AmHighCut, AudioBalance, AudioSettings, AutoMuteReturnDelay, AutoPowerOff,
    BackgroundColor, BacklightControl, BacklightTimer, BatterySaverInterval, BeatShift,
    CallsignReadout, CursorShift, CwFilterWidth, DisplaySettings, DisplayUnits, DtmfToneDuration,
    FrontPanelPfFunction, InformationBacklight, KeyLockSelection, Language, LcdBrightness,
    LedControl, LinkedVolumeLevel, MeterType, MicSensitivity, MicrophonePfFunction, OffMenuPfCode,
    PcOutputInterface, PowerOnMessage, RepeaterCallKey, RxEqLevel, RxEqualizer, ScanRestartDelay,
    SingleBandDisplay, SpeedDistanceUnit, SsbHighCut, StoredFrontPanelPfAssignment, StoredTimeZone,
    SystemSettings, TemperatureUnit, TransmitTimeout, TxEqLevel, TxEqualizer, UsbAudioOutputLevel,
    UsbFunction, VoiceAnnounceMode, VoiceGuideSpeed,
};
pub use system::{RADIO_CLOCK_UNAVAILABLE_WIRE, RadioClock, RadioDateTime};
pub use tone::{CtcssCode, DcsCode, ToneCode, ToneMode};
pub use voice::{RepeatInterval, VoiceChannel, VoiceMessage, VoiceMessageName};
pub use weather::{WeatherAutoScan, WeatherSettings};
pub use wireless::RemoteControlCode;

pub mod aprs;
pub mod aprs_icon;
pub mod band;
pub mod bluetooth;
pub mod channel;
pub mod channel_display_name;
pub mod cw;
pub mod dstar;
pub mod dtmf;
pub mod echolink;
pub mod fm;
pub mod frequency;
pub mod gps;
pub mod identity;
pub mod mode;
pub mod radio_params;
pub mod repeater;
pub mod scan;
pub mod settings;
pub mod system;
pub mod tone;
pub mod voice;
pub mod weather;
pub mod wireless;
