//! What the program knows, and what keys and messages change in it.

use std::path::{Path, PathBuf};
use std::time::Instant;

use aprs::{AprsData, DirectMessageAddressee, MessageId, MessageText, StationEntry};
use aprs_station::StationEvent;
use ax25_codec::Ax25Address;
use kenwood_thd75::error::ValidationError;
use kenwood_thd75::memory::backup::{ChannelOrder, ChannelQuery};
use kenwood_thd75::memory::{ChannelEntry, MemoryError, MemoryImage};
use kenwood_thd75::types::{
    AfGainLevel, AltitudeRainUnit, AmHighCut, AutoMuteReturnDelay, AutoPowerOff, BacklightControl,
    BacklightTimer, BandMode, BatteryLevel, BatterySaverInterval, BeaconMode, BeatShift,
    CwFilterWidth, CwPitch, DisplayUnits, DtmfPause, DtmfToneDuration, EmrVolume, Frequency,
    FrontPanelPfFunction, GpsSettings, Language, LinkedVolumeLevel, MicSensitivity, NmeaSentences,
    OperatingMode, PcOutputInterface, PowerLevel, RegularChannel, RepeaterCallKey, SMeterReading,
    ScanRestartDelay, ScanResumeMethod, SpeedDistanceUnit, SquelchLevel, SsbHighCut,
    StoredFrontPanelPfAssignment, TemperatureUnit, TncDataBand, TransmitTimeout, VoiceAnnounceMode,
    VoiceGuideSpeed, VoxDelay, VoxGain,
};

use crate::editor::{Action, Prompt, Sheet, Target, scroll};
use crate::help_text;
use crate::settings_edit::SettingsEdit;

/// Most stations in the list. The one that was heard longest ago goes first.
const APRS_STATION_CAPACITY: usize = 256;
/// Most sent messages in the list. The oldest goes first.
const APRS_HISTORY_CAPACITY: usize = 128;
/// Most bytes in a search or an APRS message that is being typed.
const INPUT_CAPACITY: usize = 1024;
/// What to do before a change when the copy of the memory may be wrong.
const READ_AGAIN: &str = "Read the memory again with m, then r.";

/// Where the copy of the radio's memory is kept: `thd75-tui/mcp.bin` in the
/// cache directory of the user, `None` if the system names none.
fn cache_path() -> Option<PathBuf> {
    cache_dir().map(|base| base.join("thd75-tui").join("mcp.bin"))
}

/// The cache directory of the user: `~/Library/Caches` on macOS,
/// `%LOCALAPPDATA%` on Windows, else `$XDG_CACHE_HOME` or `~/.cache`.
fn cache_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Caches"))
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
    }
}

/// A row of the two pages with settings, in the order of the radio's menus.
///
/// A command changes the settings marked CAT. The others stand in the memory
/// of the radio, where one page is written for a change (MCP).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingRow {
    // --- RX ---
    /// Squelch level Band A (CAT: SQ band,level).
    SquelchA,
    /// Squelch level Band B (CAT: SQ band,level).
    SquelchB,
    /// Step size Band A (CAT: SF read/write).
    StepSizeA,
    /// Step size Band B (CAT: SF read/write).
    StepSizeB,
    /// Fine step (CAT: FS read-only, no band parameter).
    FineStep,
    /// Filter width SSB (CAT: SH read-only).
    FilterWidthSsb,
    /// Filter width CW (CAT: SH read-only).
    FilterWidthCw,
    /// Filter width AM (CAT: SH read-only).
    FilterWidthAm,
    /// SSB high-cut filter (MCP only).
    SsbHighCut,
    /// CW filter width (MCP only).
    CwWidth,
    /// AM high-cut filter (MCP only).
    AmHighCut,

    // --- Scan ---
    /// Scan resume mode (MCP only).
    ScanResume,
    /// Digital scan resume (MCP only).
    DigitalScanResume,
    /// Scan restart time (MCP only).
    ScanRestartTime,
    /// Scan restart carrier (MCP only).
    ScanRestartCarrier,

    // --- TX ---
    /// Timeout timer, 0-10 indexing the 0.5-10.0 minute table (MCP only).
    TimeoutTimer,
    /// TX inhibit (MCP only).
    TxInhibit,
    /// Beat shift type, Type 1-8 (MCP only).
    BeatShift,

    // --- VOX ---
    /// VOX enabled (CAT: VX).
    VoxEnabled,
    /// VOX gain 0-9 (CAT: VG).
    VoxGain,
    /// VOX delay ×100ms (CAT: VD).
    VoxDelay,
    /// VOX TX on busy (MCP only).
    VoxTxOnBusy,

    // --- CW ---
    /// CW pitch (MCP only).
    CwPitch,

    // --- DTMF ---
    /// DTMF speed (MCP only).
    DtmfSpeed,
    /// DTMF pause time (MCP only).
    DtmfPauseTime,
    /// DTMF TX hold (MCP only).
    DtmfTxHold,

    // --- Repeater ---
    /// Repeater auto offset (MCP only).
    RepeaterAutoOffset,
    /// Repeater call key function (MCP only).
    RepeaterCallKey,

    // --- Auxiliary ---
    /// Microphone sensitivity (MCP only).
    MicSensitivity,
    /// PF key 1 assignment (MCP only).
    PfKey1,
    /// PF key 2 assignment (MCP only).
    PfKey2,

    // --- Lock ---
    /// Key-lock configuration checkbox (MCP only).
    KeyLock,
    /// Frequency-lock configuration checkbox (MCP only).
    FrequencyLock,
    /// APRS lock: frequency checkbox (MCP only).
    AprsLockFrequency,
    /// APRS lock: PTT checkbox (MCP only).
    AprsLockPtt,
    /// APRS lock: APRS key checkbox (MCP only).
    AprsLockKey,

    // --- Display ---
    /// Backlight control (MCP only).
    BacklightControl,
    /// Backlight timer, 3-60 seconds (MCP only).
    BacklightTimer,
    /// Dual band (CAT: DL).
    DualBand,

    // --- Audio ---
    /// EMR volume level, 1-50 (MCP only).
    EmrVolumeLevel,
    /// Auto mute return time, 1-10 (MCP only).
    AutoMuteReturnTime,
    /// Voice announce mode, Off/Manual/Auto1/Auto2 (MCP only).
    Announce,
    /// Key beep (MCP only).
    KeyBeep,
    /// Beep volume 0-7, 0 = VOL Link (MCP only).
    BeepVolume,
    /// Voice volume 0-7, 0 = VOL Link (MCP only).
    VoiceVolume,
    /// Voice speed (MCP only).
    VoiceSpeed,
    /// Volume lock (MCP only).
    VolumeLock,

    // --- Units ---
    /// Speed/distance unit (MCP only).
    SpeedDistanceUnit,
    /// Altitude/rain unit (MCP only).
    AltitudeRainUnit,
    /// Temperature unit (MCP only).
    TemperatureUnit,

    // --- Bluetooth ---
    /// Bluetooth (CAT: BT).
    Bluetooth,
    /// Bluetooth auto-connect (MCP only).
    BtAutoConnect,

    // --- Interface ---
    /// GPS PC-output interface (MCP only).
    GpsBtInterface,
    /// APRS PC-output interface (MCP only).
    AprsUsbMode,

    // --- System ---
    /// Language (MCP only).
    Language,

    // --- Battery ---
    /// Battery saver interval, Off/0.2-5.0 s (MCP only).
    BatterySaver,
    /// Auto power off, Off/15/30/60 min (MCP only).
    AutoPowerOff,

    // --- CAT-only Radio Controls ---
    /// Power level Band A (CAT: PC).
    PowerA,
    /// Power level Band B (CAT: PC).
    PowerB,
    /// Attenuator Band A (CAT: RA).
    AttenuatorA,
    /// Attenuator Band B (CAT: RA).
    AttenuatorB,
    /// Operating mode Band A (CAT: MD).
    OperatingModeA,
    /// Operating mode Band B (CAT: MD).
    OperatingModeB,
    /// Active band A/B (CAT: BC).
    ActiveBand,
    /// Tuning mode Band A (CAT: VM).
    TuningModeA,
    /// Tuning mode Band B (CAT: VM).
    TuningModeB,
    /// FM Radio on/off (CAT: FR).
    FmRadio,
    /// Packet data rate (CAT: AS).
    PacketDataRate,
    /// Beacon mode (CAT: PT).
    BeaconMode,
    /// GPS enabled (CAT: GP).
    GpsEnabled,
    /// GPS PC output (CAT: GP).
    GpsPcOutput,
    /// Auto-info notifications (CAT: AI).
    AutoInfo,
    /// APRS My Callsign (CAT: CS, read-only in this UI).
    AprsCallsign,
    /// Own callsign of D-STAR in use (CAT: DS).
    DstarSlot,
}

impl SettingRow {
    /// All settings rows in display order.
    pub(crate) const ALL: &[Self] = &[
        // RX
        Self::SquelchA,
        Self::SquelchB,
        Self::StepSizeA,
        Self::StepSizeB,
        Self::FineStep,
        Self::FilterWidthSsb,
        Self::FilterWidthCw,
        Self::FilterWidthAm,
        Self::SsbHighCut,
        Self::CwWidth,
        Self::AmHighCut,
        // Scan
        Self::ScanResume,
        Self::DigitalScanResume,
        Self::ScanRestartTime,
        Self::ScanRestartCarrier,
        // TX
        Self::TimeoutTimer,
        Self::TxInhibit,
        Self::BeatShift,
        // VOX
        Self::VoxEnabled,
        Self::VoxGain,
        Self::VoxDelay,
        Self::VoxTxOnBusy,
        // CW
        Self::CwPitch,
        // DTMF
        Self::DtmfSpeed,
        Self::DtmfPauseTime,
        Self::DtmfTxHold,
        // Repeater
        Self::RepeaterAutoOffset,
        Self::RepeaterCallKey,
        // Auxiliary
        Self::MicSensitivity,
        Self::PfKey1,
        Self::PfKey2,
        // Lock
        Self::KeyLock,
        Self::FrequencyLock,
        Self::AprsLockFrequency,
        Self::AprsLockPtt,
        Self::AprsLockKey,
        // Display
        Self::BacklightControl,
        Self::BacklightTimer,
        Self::DualBand,
        // Audio
        Self::EmrVolumeLevel,
        Self::AutoMuteReturnTime,
        Self::Announce,
        Self::KeyBeep,
        Self::BeepVolume,
        Self::VoiceVolume,
        Self::VoiceSpeed,
        Self::VolumeLock,
        // Units
        Self::SpeedDistanceUnit,
        Self::AltitudeRainUnit,
        Self::TemperatureUnit,
        // Bluetooth
        Self::Bluetooth,
        Self::BtAutoConnect,
        // Interface
        Self::GpsBtInterface,
        Self::AprsUsbMode,
        // System
        Self::Language,
        // Battery
        Self::BatterySaver,
        Self::AutoPowerOff,
        // CAT Radio Controls
        Self::PowerA,
        Self::PowerB,
        Self::AttenuatorA,
        Self::AttenuatorB,
        Self::OperatingModeA,
        Self::OperatingModeB,
        Self::ActiveBand,
        Self::TuningModeA,
        Self::TuningModeB,
        Self::FmRadio,
        Self::PacketDataRate,
        Self::BeaconMode,
        Self::GpsEnabled,
        Self::GpsPcOutput,
        Self::AutoInfo,
        Self::AprsCallsign,
        Self::DstarSlot,
    ];

    /// The name of the setting on the screen.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::SquelchA => "Squelch A",
            Self::SquelchB => "Squelch B",
            Self::StepSizeA => "Step Size A",
            Self::StepSizeB => "Step Size B",
            Self::FineStep => "Fine Step",
            Self::FilterWidthSsb => "Filter Width SSB",
            Self::FilterWidthCw => "Filter Width CW",
            Self::FilterWidthAm => "Filter Width AM",
            Self::SsbHighCut => "SSB High Cut",
            Self::CwWidth => "CW Width",
            Self::AmHighCut => "AM High Cut",
            Self::ScanResume => "Scan Resume",
            Self::DigitalScanResume => "Digital Scan Resume",
            Self::ScanRestartTime => "Scan Restart Time",
            Self::ScanRestartCarrier => "Scan Restart Carrier",
            Self::TimeoutTimer => "Timeout Timer",
            Self::TxInhibit => "TX Inhibit",
            Self::BeatShift => "Beat Shift",
            Self::VoxEnabled => "VOX",
            Self::VoxGain => "VOX Gain",
            Self::VoxDelay => "VOX Delay",
            Self::VoxTxOnBusy => "VOX TX on Busy",
            Self::CwPitch => "CW Pitch",
            Self::DtmfSpeed => "DTMF Speed",
            Self::DtmfPauseTime => "DTMF Pause Time",
            Self::DtmfTxHold => "DTMF TX Hold",
            Self::RepeaterAutoOffset => "Repeater Auto Offset",
            Self::RepeaterCallKey => "Call Key Function",
            Self::MicSensitivity => "Mic Sensitivity",
            Self::PfKey1 => "PF Key 1",
            Self::PfKey2 => "PF Key 2",
            Self::KeyLock => "Key Lock",
            Self::FrequencyLock => "Frequency Lock",
            Self::AprsLockFrequency => "APRS Lock: Frequency",
            Self::AprsLockPtt => "APRS Lock: PTT",
            Self::AprsLockKey => "APRS Lock: APRS Key",
            Self::BacklightControl => "Backlight Control",
            Self::BacklightTimer => "Backlight Timer",
            Self::DualBand => "Dual Band",
            Self::EmrVolumeLevel => "EMR Volume Level",
            Self::AutoMuteReturnTime => "Auto Mute Return",
            Self::Announce => "Announce",
            Self::KeyBeep => "Key Beep",
            Self::BeepVolume => "Beep Volume",
            Self::VoiceVolume => "Voice Volume",
            Self::VoiceSpeed => "Voice Speed",
            Self::VolumeLock => "Volume Lock",
            Self::SpeedDistanceUnit => "Speed/Distance Unit",
            Self::AltitudeRainUnit => "Altitude/Rain Unit",
            Self::TemperatureUnit => "Temperature Unit",
            Self::Bluetooth => "Bluetooth",
            Self::BtAutoConnect => "BT Auto Connect",
            Self::GpsBtInterface => "GPS PC Interface",
            Self::AprsUsbMode => "APRS PC Interface",
            Self::Language => "Language",
            Self::BatterySaver => "Battery Saver",
            Self::AutoPowerOff => "Auto Power Off",
            Self::PowerA => "Power A",
            Self::PowerB => "Power B",
            Self::AttenuatorA => "Attenuator A",
            Self::AttenuatorB => "Attenuator B",
            Self::OperatingModeA => "Mode A",
            Self::OperatingModeB => "Mode B",
            Self::ActiveBand => "Active Band",
            Self::TuningModeA => "VFO/Mem A",
            Self::TuningModeB => "VFO/Mem B",
            Self::FmRadio => "FM Radio",
            Self::PacketDataRate => "Packet Data Rate",
            Self::BeaconMode => "Beacon Mode",
            Self::GpsEnabled => "GPS Enabled",
            Self::GpsPcOutput => "GPS PC Output",
            Self::AutoInfo => "Auto Info",
            Self::AprsCallsign => "APRS My Callsign",
            Self::DstarSlot => "D-STAR Slot",
        }
    }

    /// The heading above this row, `None` within a group.
    pub(crate) const fn section_header(self) -> Option<&'static str> {
        match self {
            Self::SquelchA => Some("── RX ──"),
            Self::ScanResume => Some("── Scan ──"),
            Self::TimeoutTimer => Some("── TX ──"),
            Self::VoxEnabled => Some("── VOX ──"),
            Self::CwPitch => Some("── CW ──"),
            Self::DtmfSpeed => Some("── DTMF ──"),
            Self::RepeaterAutoOffset => Some("── Repeater ──"),
            Self::MicSensitivity => Some("── Auxiliary ──"),
            Self::KeyLock => Some("── Lock ──"),
            Self::BacklightControl => Some("── Display ──"),
            Self::EmrVolumeLevel => Some("── Audio ──"),
            Self::SpeedDistanceUnit => Some("── Units ──"),
            Self::Bluetooth => Some("── Bluetooth ──"),
            Self::GpsBtInterface => Some("── Interface ──"),
            Self::Language => Some("── System ──"),
            Self::BatterySaver => Some("── Battery ──"),
            Self::PowerA => Some("── Radio Controls ──"),
            _ => None,
        }
    }

    /// Whether + and - change this setting, and not Enter.
    pub(crate) const fn is_numeric(self) -> bool {
        matches!(
            self,
            Self::SquelchA
                | Self::SquelchB
                | Self::StepSizeA
                | Self::StepSizeB
                | Self::SsbHighCut
                | Self::CwWidth
                | Self::AmHighCut
                | Self::ScanResume
                | Self::DigitalScanResume
                | Self::ScanRestartTime
                | Self::ScanRestartCarrier
                | Self::TimeoutTimer
                | Self::BeatShift
                | Self::VoxGain
                | Self::VoxDelay
                | Self::CwPitch
                | Self::DtmfSpeed
                | Self::DtmfPauseTime
                | Self::RepeaterCallKey
                | Self::MicSensitivity
                | Self::PfKey1
                | Self::PfKey2
                | Self::BacklightControl
                | Self::BacklightTimer
                | Self::EmrVolumeLevel
                | Self::AutoMuteReturnTime
                | Self::Announce
                | Self::BeepVolume
                | Self::VoiceVolume
                | Self::VoiceSpeed
                | Self::SpeedDistanceUnit
                | Self::AltitudeRainUnit
                | Self::TemperatureUnit
                | Self::GpsBtInterface
                | Self::AprsUsbMode
                | Self::Language
                | Self::BatterySaver
                | Self::AutoPowerOff
                | Self::PowerA
                | Self::PowerB
                | Self::OperatingModeA
                | Self::OperatingModeB
                | Self::ActiveBand
                | Self::TuningModeA
                | Self::TuningModeB
                | Self::PacketDataRate
                | Self::BeaconMode
                | Self::DstarSlot
        )
    }

    /// Where to change a setting that this program only shows.
    const fn changed_elsewhere(self) -> Option<&'static str> {
        match self {
            Self::FineStep | Self::TuningModeA | Self::TuningModeB => {
                Some("change it at the radio")
            }
            Self::FilterWidthSsb | Self::FilterWidthCw | Self::FilterWidthAm => {
                Some("change it on page S or at the radio")
            }
            Self::ActiveBand => Some("change it at the radio or with band in thd75-repl"),
            Self::FmRadio => Some("change it at the radio or with fm in thd75-repl"),
            Self::DstarSlot => Some("change it with slot in thd75-repl"),
            Self::AutoInfo => Some("it stays on while this program runs"),
            Self::AprsCallsign => Some("change it at the radio (Menu 500)"),
            _ => None,
        }
    }

    /// Whether a command changes this setting, without writing to the memory.
    pub(crate) const fn is_cat(self) -> bool {
        matches!(
            self,
            Self::SquelchA
                | Self::SquelchB
                | Self::StepSizeA
                | Self::StepSizeB
                | Self::FineStep
                | Self::FilterWidthSsb
                | Self::FilterWidthCw
                | Self::FilterWidthAm
                | Self::VoxEnabled
                | Self::VoxGain
                | Self::VoxDelay
                | Self::DualBand
                | Self::Bluetooth
                | Self::PowerA
                | Self::PowerB
                | Self::AttenuatorA
                | Self::AttenuatorB
                | Self::OperatingModeA
                | Self::OperatingModeB
                | Self::ActiveBand
                | Self::TuningModeA
                | Self::TuningModeB
                | Self::PacketDataRate
                | Self::BeaconMode
                | Self::GpsEnabled
                | Self::GpsPcOutput
                | Self::AutoInfo
                | Self::AprsCallsign
                | Self::DstarSlot
        )
    }
}

/// The settings on page `s`, which a command changes at once.
pub(crate) fn cat_settings() -> Vec<SettingRow> {
    SettingRow::ALL
        .iter()
        .copied()
        .filter(|r| r.is_cat())
        .collect()
}

/// The settings on page `S`, which stand in the memory of the radio.
pub(crate) fn mcp_settings() -> Vec<SettingRow> {
    SettingRow::ALL
        .iter()
        .copied()
        .filter(|r| !r.is_cat())
        .collect()
}

const fn on_off(b: bool) -> &'static str {
    if b { "On" } else { "Off" }
}

/// The value before or after `current` in `values`, or `current` at the end.
/// `None` if `values` does not have it.
fn step_selection<T: Copy + PartialEq>(current: T, delta: i8, values: &[T]) -> Option<T> {
    let index = values.iter().position(|&value| value == current)?;
    let next_index = if delta > 0 {
        index.saturating_add(1).min(values.len().saturating_sub(1))
    } else {
        index.saturating_sub(1)
    };
    values.get(next_index).copied()
}

fn cycle_selection<T: Copy + PartialEq>(current: T, values: &[T]) -> Option<T> {
    let index = values.iter().position(|&value| value == current)?;
    values
        .get(index.saturating_add(1))
        .or_else(|| values.first())
        .copied()
}

/// The PF key function before or after this one in the menu. `None` if the
/// radio holds a number that its menu does not have.
fn next_pf_key(current: StoredFrontPanelPfAssignment, delta: i8) -> Option<FrontPanelPfFunction> {
    let StoredFrontPanelPfAssignment::Official(current) = current else {
        return None;
    };
    step_selection(current, delta, &FrontPanelPfFunction::ALL)
}

fn next_linked_volume(
    current: LinkedVolumeLevel,
    delta: i8,
) -> Result<LinkedVolumeLevel, ValidationError> {
    let next = if delta > 0 {
        current.as_raw().saturating_add(1)
    } else {
        current.as_raw().saturating_sub(1)
    };
    LinkedVolumeLevel::try_from(next).or(Ok(current))
}

/// The part of the screen that gets the keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pane {
    BandA,
    BandB,
    Main,
    Detail,
}

impl Pane {
    pub(crate) const fn next(self) -> Self {
        match self {
            Self::BandA => Self::BandB,
            Self::BandB => Self::Main,
            Self::Main => Self::Detail,
            Self::Detail => Self::BandA,
        }
    }

    pub(crate) const fn prev(self) -> Self {
        match self {
            Self::BandA => Self::Detail,
            Self::BandB => Self::BandA,
            Self::Main => Self::BandB,
            Self::Detail => Self::Main,
        }
    }
}

/// The page below the two bands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MainView {
    /// What the radio reports, the packets and the connection.
    Dashboard,
    Channels,
    /// Settings that a command changes at once.
    SettingsCat,
    /// Settings in the memory of the radio.
    SettingsMcp,
    Aprs,
    Dstar,
    Gps,
    Mcp,
    /// Where to control the FM radio, and what band B does.
    FmRadio,
}

/// What a typed character does on the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InputMode {
    /// It is a key.
    Normal,
    /// It goes into this search for channels.
    Search(String),
}

/// What is known about one band. `None` stands for a value that the radio has
/// not told on this connection.
#[derive(Debug, Clone, Default)]
pub(crate) struct BandState {
    pub frequency: Option<Frequency>,
    pub mode: Option<OperatingMode>,
    /// S meter, read when the squelch opens.
    pub s_meter: Option<SMeterReading>,
    /// The squelch level that is set.
    pub squelch: Option<SquelchLevel>,
    pub power_level: Option<PowerLevel>,
    /// Whether the squelch is open, as the radio reports by itself.
    pub busy: Option<bool>,
    pub attenuator: Option<bool>,
    pub step_size: Option<kenwood_thd75::types::StepSize>,
    /// D-STAR destination (URCALL) in the channel record.
    pub destination: Option<kenwood_thd75::types::DstarCallsign>,
}

/// What is known about the radio, read twice a second.
#[derive(Debug, Clone, Default)]
pub(crate) struct RadioState {
    pub band_a: BandState,
    pub band_b: BandState,
    pub battery_level: Option<BatteryLevel>,
    pub band_mode: Option<BandMode>,
    pub bluetooth: Option<bool>,
    pub vox: Option<bool>,
    pub vox_gain: Option<VoxGain>,
    pub vox_delay: Option<VoxDelay>,
    pub af_gain: Option<AfGainLevel>,
    pub firmware_version: Option<kenwood_thd75::FirmwareIdentity>,
    pub radio_type: String,
    pub gps_settings: Option<GpsSettings>,
    /// GGA and RMC sentences received, also those without a position.
    pub gps_reports: Option<u64>,
    /// The sentences that the radio sends to the computer.
    pub gps_sentences: Option<NmeaSentences>,
    /// Transceiver or only GPS receiver (Menu 403).
    pub gps_mode: Option<kenwood_thd75::types::GpsRadioMode>,
    pub beacon_mode: Option<BeaconMode>,
    /// What the radio says about its TNC.
    pub tnc: Option<kenwood_thd75::types::TncState>,
    pub fine_step: Option<kenwood_thd75::types::FineStep>,
    pub filter_width_ssb: Option<kenwood_thd75::types::FilterWidthIndex>,
    pub filter_width_cw: Option<kenwood_thd75::types::FilterWidthIndex>,
    pub filter_width_am: Option<kenwood_thd75::types::FilterWidthIndex>,
    /// D-STAR gateway mode.
    pub dstar_gateway_mode: Option<kenwood_thd75::types::DvGatewayMode>,
    /// The own callsigns MY1 to MY6 for D-STAR (Menu 610).
    pub dstar_callsigns: [Option<kenwood_thd75::types::DstarCallsignEntry>; 6],
    /// The own callsign that the radio transmits.
    pub dstar_slot: Option<kenwood_thd75::types::DstarSlot>,
    /// The own callsign for APRS (Menu 500).
    pub aprs_callsign: Option<kenwood_thd75::types::AprsCallsign>,
}

/// Whether this program uses the TNC of the radio for APRS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AprsMode {
    /// No: the radio takes commands.
    Inactive,
    /// Yes: the radio is a KISS modem and takes no commands.
    Active,
}

/// The packets of the APRS session, or of the last one. A packet counts once,
/// also when it leads to several events.
#[derive(Debug)]
pub(crate) struct PacketActivity {
    pub band: TncDataBand,
    /// The own callsign.
    pub local: Ax25Address,
    pub received: u64,
    pub latest: Option<(Ax25Address, Instant)>,
}

/// A message that this program sends.
#[derive(Debug, Clone)]
pub(crate) struct AprsMessageStatus {
    /// The station that it is for.
    pub addressee: DirectMessageAddressee,
    /// Its text.
    pub text: MessageText,
    /// Its number, which the station repeats in its answer.
    pub message_id: MessageId,
    /// What has become of it.
    pub state: AprsMessageState,
}

/// What has become of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AprsMessageState {
    /// Not answered yet, perhaps not transmitted yet.
    Pending,
    /// The station acknowledged it.
    Delivered,
    /// The station rejected it.
    Rejected,
    /// Nobody answered the last repetition.
    Expired,
}

/// The copy of the radio's memory, and what the radio does with its memory.
#[derive(Debug)]
pub(crate) enum McpState {
    /// There is no copy.
    Idle,
    /// The memory is being read.
    Reading {
        page: u16,
        total: u16,
        /// The copy that is shown meanwhile.
        cached: Option<MemoryImage>,
    },
    /// There is a copy.
    Loaded {
        image: MemoryImage,
        /// Whether a write failed or the radio differs from the copy, so that
        /// the memory must be read before the next change.
        requires_refresh: bool,
    },
    /// A setting is being written.
    Writing {
        page: u16,
        total: u16,
        /// The copy without the change, which is shown meanwhile.
        image: MemoryImage,
        /// The change, which goes into the copy when it is confirmed.
        edit: Box<SettingsEdit>,
    },
}

/// Everything that can change what the program knows.
#[derive(Debug)]
pub(crate) enum Message {
    GpsFix(Option<kenwood_thd75::radio::live_gps::LiveGpsFix>),
    /// An operation that was confirmed with `Y` has ended.
    Completed {
        action: Box<Action>,
        result: Result<String, String>,
    },
    /// Nothing happened for a moment.
    Tick,
    Key(crossterm::event::KeyEvent),
    RadioUpdate(RadioState),
    /// The radio reported one change by itself.
    Pushed(kenwood_thd75::StateChange, kenwood_thd75::BandState),
    /// Reports of the radio may be missing, so the values of both bands are
    /// unknown until they are read again.
    StreamReset,
    LinkHealth(kenwood_thd75::LinkHealth),
    RadioError(crate::radio_task::RadioFailure),
    /// No port could be opened while the program searches for the radio.
    ConnectionError(std::sync::Arc<crate::radio_task::OpenFailure>),
    /// A line for the user that is not an error.
    Status(String),
    /// What does not change during a connection.
    RadioIdentity {
        firmware_version: Option<kenwood_thd75::FirmwareIdentity>,
        radio_type: String,
    },
    /// The keyboard cannot be read, so the program has to end.
    TerminalFailure(std::io::Error),
    /// A command was not sent to the radio.
    CommandRejected {
        command: crate::event::RadioCommand,
        reason: crate::event::CommandRejection,
    },
    Disconnected,
    /// The same radio answers on this port.
    Reconnected(String),
    McpProgress {
        page: u16,
        total: u16,
    },
    McpReadComplete(Vec<u8>),
    /// This setting was written and read back.
    McpSettingApplied(Box<SettingsEdit>),
    McpError(crate::radio_task::McpFailure),
    /// The radio is a KISS modem on this band, with this callsign.
    AprsStarted {
        band: TncDataBand,
        local: Ax25Address,
    },
    /// The radio takes commands again.
    AprsStopped,
    /// APRS ended, and the radio may not take commands.
    AprsRecoveryFailed(String),
    /// A packet came in, or APRS did something. Behind a packet that can be read
    /// stands what is known about its sender.
    AprsEvent {
        event: Box<StationEvent>,
        sender: Option<Box<StationEntry>>,
    },
    /// This message will be transmitted.
    AprsMessageQueued {
        addressee: DirectMessageAddressee,
        text: MessageText,
        message_id: MessageId,
    },
    Quit,
}

/// What the program knows and shows.
#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent view toggles and connection/quit flags accompany mutually exclusive panel and APRS mode enums."
)]
pub(crate) struct App {
    /// Where the copy of the memory is kept on disk, `None` to keep none.
    pub cache_path: Option<PathBuf>,
    pub connected: bool,
    pub offline: bool,
    pub link_health: Option<kenwood_thd75::LinkHealth>,
    /// How often a lost connection was made again.
    pub replacements: u64,
    /// When all values were read last.
    pub last_poll: Option<Instant>,
    last_age_update: Instant,
    pub port_path: String,
    pub state: RadioState,
    pub focus: Pane,
    pub main_view: MainView,
    pub input_mode: InputMode,
    pub mcp: McpState,
    pub should_quit: bool,
    pub status_message: Option<String>,
    /// First line of the help on the screen, `None` while it is closed.
    pub help: Option<usize>,
    pub channel_list_index: usize,
    /// Selected row of page `s`.
    pub settings_cat_index: usize,
    /// Selected row of page `S`.
    pub settings_mcp_index: usize,
    /// Search for channels, empty to show all.
    pub search_filter: String,
    pub channel_query: ChannelQuery,
    pub comparison: Option<crate::backup::Comparison>,
    /// The band selected last, which gets recalled channels and APRS.
    pub target_band: kenwood_thd75::types::Band,
    /// The way to the radio task, `None` without a radio.
    pub cmd_tx: Option<crate::event::CommandSender>,
    pub aprs_mode: AprsMode,
    pub packet_activity: Option<PacketActivity>,
    /// The stations as the client reported them, the last heard first.
    pub aprs_stations: Vec<StationEntry>,
    /// The sent messages, the oldest first.
    pub aprs_messages: Vec<AprsMessageStatus>,
    /// Selected row of the station list.
    pub aprs_station_index: usize,
    /// The message that is being typed.
    pub aprs_compose: Option<String>,
    /// A prompt or a preview over the whole screen.
    pub sheet: Option<Sheet>,
    pub positions: crate::position::Positions,
    pub show_map: bool,
    pub history_offset: usize,
    /// Whether the FM radio is on. Nothing reads it, so it stays `None`.
    pub fm_radio_on: Option<bool>,
}

impl App {
    /// The copy of the memory, also while the radio reads or writes it.
    pub(crate) const fn confirmed_image(&self) -> Option<&MemoryImage> {
        match &self.mcp {
            McpState::Loaded { image, .. } | McpState::Writing { image, .. } => Some(image),
            McpState::Reading { cached, .. } => cached.as_ref(),
            McpState::Idle => None,
        }
    }

    /// Show the memory in a file, without a radio and without writing.
    pub(crate) fn offline(path: &Path, image: MemoryImage) -> Self {
        let mut app = Self::with_cache_path(path.display().to_string(), None);
        app.offline = true;
        app.main_view = MainView::Channels;
        app.focus = Pane::Main;
        app.mcp = McpState::Loaded {
            image,
            requires_refresh: false,
        };
        app
    }

    /// Never write the copy of the memory over the file of `--compare`, nor
    /// when it is not certain that these are two files.
    pub(crate) fn protect_backup(&mut self, backup: &Path) {
        let Some(cache) = self.cache_path.as_ref() else {
            return;
        };
        let distinct = match cache.canonicalize() {
            Ok(target) => backup.canonicalize().is_ok_and(|path| path != target),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        };
        if !distinct {
            self.cache_path = None;
            self.status_message = Some(
                "The file of --compare may be the stored copy. It is not written in this session."
                    .into(),
            );
        }
    }

    /// Show how the memory differs from `backup`.
    pub(crate) fn compare(&mut self, backup: MemoryImage) {
        self.comparison = Some(crate::backup::Comparison::new(
            backup,
            self.confirmed_image(),
        ));
        self.main_view = MainView::Mcp;
        self.focus = Pane::Main;
    }

    fn refresh_comparison(&mut self) {
        if let Some(mut comparison) = self.comparison.take() {
            comparison.refresh(self.confirmed_image());
            self.comparison = Some(comparison);
        }
    }

    /// The channels of the list: those that match the search, and only
    /// duplicates if they are wanted. The search does not change what counts
    /// as a duplicate.
    pub(crate) fn matching_channels(&self) -> Result<Vec<ChannelEntry>, MemoryError> {
        if let Some(image) = self.confirmed_image() {
            let channels = image.channels();
            let filter = self.search_filter.to_uppercase();
            let mut filtered = channels.search(&self.channel_query)?;
            filtered.retain(|entry| {
                let channel = entry.number();
                filter.is_empty()
                    || entry.name().as_str().to_uppercase().contains(&filter)
                    || channel.to_string().contains(&filter)
                    || format!("{:03}", channel.as_raw()) == filter
                    || entry.programmed().is_some_and(|record| {
                        format!("{:.6}", record.receive_frequency.as_mhz()).starts_with(&filter)
                            || record.mode.to_string().to_uppercase().contains(&filter)
                    })
            });
            Ok(filtered)
        } else {
            Ok(Vec::new())
        }
    }

    pub(crate) fn filtered_channels(&self) -> Result<Vec<RegularChannel>, MemoryError> {
        Ok(self
            .matching_channels()?
            .iter()
            .map(ChannelEntry::number)
            .collect())
    }

    fn used_channel_count(&self) -> usize {
        self.matching_channels()
            .map_or(0, |channels| channels.len())
    }

    /// Begin with the copy of the memory from an earlier session, if there is
    /// one.
    pub(crate) fn new(port_path: String) -> Self {
        Self::with_cache_path(port_path, cache_path().as_deref())
    }

    /// Begin with the copy of the memory in the file `cache`. With `None` no
    /// file is read or written.
    pub(crate) fn with_cache_path(port_path: String, cache: Option<&Path>) -> Self {
        let (mcp, status_message) = match cache.map_or(Ok(None), crate::cache::load) {
            Ok(Some(crate::cache::CachedImage { image, age })) => {
                let msg = age.map_or_else(
                    || "The memory shown is a stored copy.".to_owned(),
                    |age| {
                        let minutes = age.as_secs() / 60;
                        let age = match minutes {
                            0..60 => format!("{minutes} min"),
                            60..1440 => format!("{} h", minutes / 60),
                            _ => format!("{} days", minutes / 1440),
                        };
                        format!("The memory shown was read {age} ago.")
                    },
                );
                (
                    McpState::Loaded {
                        image,
                        requires_refresh: false,
                    },
                    Some(msg),
                )
            }
            Ok(None) => (McpState::Idle, None),
            Err(error) => (
                McpState::Idle,
                Some(format!(
                    "The stored copy of the memory is not used: {error}"
                )),
            ),
        };

        Self {
            cache_path: cache.map(Path::to_path_buf),
            connected: false,
            offline: false,
            link_health: None,
            replacements: 0,
            last_poll: None,
            last_age_update: Instant::now(),
            port_path,
            state: RadioState::default(),
            focus: Pane::BandA,
            main_view: MainView::Dashboard,
            input_mode: InputMode::Normal,
            mcp,
            should_quit: false,
            status_message,
            help: None,
            channel_list_index: 0,
            settings_cat_index: 0,
            settings_mcp_index: 0,
            search_filter: String::new(),
            channel_query: ChannelQuery::default(),
            comparison: None,
            target_band: kenwood_thd75::types::Band::A,
            cmd_tx: None,
            aprs_mode: AprsMode::Inactive,
            packet_activity: None,
            aprs_stations: Vec::new(),
            aprs_messages: Vec::new(),
            aprs_station_index: 0,
            aprs_compose: None,
            sheet: None,
            positions: crate::position::Positions::default(),
            show_map: false,
            history_offset: 0,
            fm_radio_on: None,
        }
    }

    /// Take in a message. Returns whether the screen must be drawn again.
    #[expect(
        clippy::too_many_lines,
        reason = "The reducer matches every worker/input message and makes each resulting state transition explicit in one table."
    )]
    pub(crate) fn update(&mut self, msg: Message) -> bool {
        match msg {
            Message::Tick => self.refresh_ages(Instant::now()),
            Message::Quit => {
                self.should_quit = true;
                true
            }
            Message::Key(key) => self.handle_key(key),
            Message::GpsFix(fix) => {
                self.positions.observe(fix);
                true
            }
            Message::Completed { action, result } => {
                self.finish_review(*action, result);
                true
            }
            Message::Pushed(change, snapshot) => {
                self.apply_push(change, snapshot);
                true
            }
            Message::StreamReset => {
                for band in [&mut self.state.band_a, &mut self.state.band_b] {
                    band.busy = None;
                    band.s_meter = None;
                    band.frequency = None;
                    band.mode = None;
                    band.squelch = None;
                }
                true
            }
            Message::LinkHealth(health) => {
                self.link_health = Some(health);
                true
            }
            Message::RadioUpdate(state) => {
                self.replace_observations(state);
                self.last_poll = Some(Instant::now());
                self.connected = true;
                true
            }
            Message::RadioError(err) => {
                self.status_message = Some(err.to_string());
                true
            }
            Message::ConnectionError(error) => {
                self.status_message = Some(error.to_string());
                true
            }
            Message::Status(status) => {
                self.status_message = Some(status);
                true
            }
            Message::RadioIdentity {
                firmware_version,
                radio_type,
            } => {
                self.state.firmware_version = firmware_version;
                self.state.radio_type = radio_type;
                true
            }
            Message::TerminalFailure(error) => {
                self.status_message = Some(format!("The keyboard cannot be read: {error}"));
                self.should_quit = true;
                true
            }
            Message::CommandRejected { command, reason } => {
                if matches!(command, crate::event::RadioCommand::Reviewed(_)) {
                    self.sheet = Some(Sheet::explain(reason));
                } else if let crate::event::RadioCommand::ApplySetting(rejected) = command {
                    let previous = std::mem::replace(&mut self.mcp, McpState::Idle);
                    self.mcp = match previous {
                        McpState::Writing { image, edit, .. } if edit == rejected => {
                            McpState::Loaded {
                                image,
                                requires_refresh: false,
                            }
                        }
                        other => other,
                    };
                } else if matches!(command, crate::event::RadioCommand::ReadMemory) {
                    let previous = std::mem::replace(&mut self.mcp, McpState::Idle);
                    self.mcp = match previous {
                        McpState::Reading {
                            cached: Some(image),
                            ..
                        } => McpState::Loaded {
                            image,
                            requires_refresh: true,
                        },
                        other => other,
                    };
                }
                self.status_message = Some(format!("Not sent: {reason}"));
                true
            }
            Message::Disconnected => {
                self.clear_connection();
                self.status_message =
                    Some("The connection is lost. Searching for the radio.".into());
                true
            }
            Message::Reconnected(path) => {
                self.connected = true;
                self.port_path = path;
                self.replacements = self.replacements.saturating_add(1);
                self.link_health = None;
                self.status_message = Some("Connected again.".into());
                true
            }
            Message::McpProgress { page, total } => {
                if let McpState::Writing {
                    page: current_page,
                    total: current_total,
                    ..
                } = &mut self.mcp
                {
                    *current_page = page;
                    *current_total = total;
                } else if let McpState::Reading {
                    page: current_page,
                    total: current_total,
                    ..
                } = &mut self.mcp
                {
                    *current_page = page;
                    *current_total = total;
                }
                true
            }
            Message::McpReadComplete(data) => {
                match MemoryImage::from_raw(data) {
                    Ok(image) => {
                        let cache = self.cache_image(&image);
                        self.mcp = McpState::Loaded {
                            image,
                            requires_refresh: false,
                        };
                        self.status_message = Some(format!("Memory read. {cache}"));
                        self.channel_list_index = 0;
                        self.refresh_comparison();
                    }
                    Err(e) => {
                        let previous = std::mem::replace(&mut self.mcp, McpState::Idle);
                        if let McpState::Reading {
                            cached: Some(image),
                            ..
                        } = previous
                        {
                            self.mcp = McpState::Loaded {
                                image,
                                requires_refresh: true,
                            };
                        }
                        self.status_message = Some(format!("The memory cannot be shown: {e}"));
                    }
                }
                true
            }
            Message::McpSettingApplied(completed) => {
                let previous = std::mem::replace(&mut self.mcp, McpState::Idle);
                match previous {
                    McpState::Writing {
                        mut image, edit, ..
                    } if edit == completed => match edit.commit(&mut image) {
                        Ok(()) => {
                            let cache = self.cache_image(&image);
                            self.mcp = McpState::Loaded {
                                image,
                                requires_refresh: false,
                            };
                            self.status_message =
                                Some(format!("Setting written and read back. {cache}"));
                            self.refresh_comparison();
                        }
                        Err(error) => {
                            self.mcp = McpState::Loaded {
                                image,
                                requires_refresh: true,
                            };
                            self.status_message =
                                Some(format!("Setting written, but {error}. {READ_AGAIN}"));
                        }
                    },
                    other => {
                        self.mcp = other;
                        self.status_message =
                            Some(format!("Another setting was written. {READ_AGAIN}"));
                    }
                }
                true
            }
            Message::McpError(err) => {
                // The copy stays on the screen, but it must be read again
                // before the next change.
                let previous = std::mem::replace(&mut self.mcp, McpState::Idle);
                self.mcp = match previous {
                    McpState::Writing { image, .. }
                    | McpState::Reading {
                        cached: Some(image),
                        ..
                    } => McpState::Loaded {
                        image,
                        requires_refresh: true,
                    },
                    loaded @ McpState::Loaded { .. } => loaded,
                    _ => McpState::Idle,
                };
                self.status_message = Some(err.to_string());
                true
            }
            Message::AprsStarted { band, local } => {
                self.replace_observations(RadioState::default());
                self.last_poll = None;
                self.aprs_mode = AprsMode::Active;
                self.packet_activity = Some(PacketActivity {
                    band,
                    local,
                    received: 0,
                    latest: None,
                });
                self.status_message = Some("APRS is active. a ends it.".into());
                true
            }
            Message::AprsStopped => {
                self.positions.observe(None);
                self.sheet = None;
                self.aprs_mode = AprsMode::Inactive;
                self.status_message = Some("APRS has ended.".into());
                true
            }
            Message::AprsRecoveryFailed(error) => {
                self.clear_connection();
                self.status_message = Some(format!(
                    "APRS is not active, and the radio may not take commands: {error}."
                ));
                true
            }
            Message::AprsEvent { event, sender } => {
                let is_active = self.aprs_mode == AprsMode::Active;
                if is_active {
                    self.handle_aprs_event(*event, sender);
                }
                is_active
            }
            Message::AprsMessageQueued {
                addressee,
                text,
                message_id,
            } => {
                if self.aprs_messages.len() >= APRS_HISTORY_CAPACITY {
                    let _oldest = self.aprs_messages.remove(0);
                }
                self.aprs_messages.push(AprsMessageStatus {
                    addressee,
                    text,
                    message_id,
                    state: AprsMessageState::Pending,
                });
                true
            }
        }
    }

    fn finish_review(&mut self, action: Action, result: Result<String, String>) {
        let verified = result.is_ok();
        let mut lines = vec![match result {
            Ok(message) => message,
            Err(error) => format!("It failed: {error}"),
        }];
        if action.changes_memory() {
            if let McpState::Loaded {
                image,
                requires_refresh,
            } = &mut self.mcp
            {
                *requires_refresh = true;
                if verified && let Action::Channels(plan) = action {
                    let mut updated = image.clone();
                    match plan.apply_to_image(&mut updated) {
                        Ok(()) => {
                            *image = updated;
                            *requires_refresh = false;
                        }
                        Err(error) => lines.push(format!("The copy was not changed: {error}")),
                    }
                }
            }
            match &self.mcp {
                McpState::Loaded {
                    image,
                    requires_refresh: false,
                } => {
                    lines.push(self.cache_image(image));
                    self.channel_list_index = 0;
                    self.refresh_comparison();
                }
                _ => lines.push(READ_AGAIN.to_owned()),
            }
        }
        self.sheet = Some(Sheet::report(lines));
    }

    fn replace_observations(&mut self, mut state: RadioState) {
        state.firmware_version = self.state.firmware_version.take();
        state.radio_type = std::mem::take(&mut self.state.radio_type);
        self.state = state;
    }

    fn clear_connection(&mut self) {
        self.positions.observe(None);
        if !matches!(self.sheet, Some(Sheet::Review { action: None, .. })) {
            self.sheet = None;
        }
        self.connected = false;
        self.aprs_mode = AprsMode::Inactive;
        self.last_poll = None;
        self.link_health = None;
        self.state = RadioState::default();
    }

    /// Whether an age on the screen must be drawn again, once per second.
    fn refresh_ages(&mut self, now: Instant) -> bool {
        let visible = match self.main_view {
            MainView::Dashboard => {
                self.last_poll.is_some()
                    || self
                        .packet_activity
                        .as_ref()
                        .is_some_and(|activity| activity.latest.is_some())
            }
            MainView::Aprs | MainView::Gps => true,
            _ => false,
        };
        if visible
            && now
                .saturating_duration_since(self.last_age_update)
                .as_secs()
                > 0
        {
            self.last_age_update = now;
            return true;
        }
        false
    }

    /// Take over only the value that changed: the others may be newer here.
    const fn apply_push(
        &mut self,
        change: kenwood_thd75::StateChange,
        snapshot: kenwood_thd75::BandState,
    ) {
        use kenwood_thd75::StateChange;
        match change {
            StateChange::Frequency { band } => self.band_mut(band).frequency = snapshot.frequency,
            StateChange::Mode { band } => self.band_mut(band).mode = snapshot.mode,
            StateChange::Squelch { band } => self.band_mut(band).squelch = snapshot.squelch,
            StateChange::BecameBusy { band }
            | StateChange::BecameIdle { band }
            | StateChange::SMeter { band } => {
                let state = self.band_mut(band);
                state.busy = snapshot.busy;
                state.s_meter = snapshot.s_meter;
            }
            _ => {}
        }
    }

    const fn band_mut(&mut self, band: kenwood_thd75::types::Band) -> &mut BandState {
        match band {
            kenwood_thd75::types::Band::A => &mut self.state.band_a,
            kenwood_thd75::types::Band::B => &mut self.state.band_b,
        }
    }

    #[expect(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "Keyboard dispatch shares global quit handling across input modes, panes and panel-specific operations."
    )]
    fn handle_key(&mut self, key: crossterm::event::KeyEvent) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers};

        // Ctrl-C ends the program from anywhere.
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return true;
        }

        if let Some(sheet) = self.sheet.take() {
            self.sheet = sheet.key(self, key.code);
            return true;
        }
        if let Some(offset) = self.help {
            self.help = match key.code {
                KeyCode::Esc | KeyCode::Char('?' | 'q') => None,
                code => Some(scroll(offset, code, help_text::lines(self.offline).len())),
            };
            return true;
        }

        // A search is being typed.
        if let InputMode::Search(ref mut buf) = self.input_mode {
            match key.code {
                KeyCode::Esc => {
                    self.search_filter.clear();
                    self.input_mode = InputMode::Normal;
                    self.channel_list_index = 0;
                }
                KeyCode::Enter => {
                    self.input_mode = InputMode::Normal;
                }
                KeyCode::Backspace => {
                    let _ = buf.pop();
                    self.search_filter = buf.clone();
                    self.channel_list_index = 0;
                }
                KeyCode::Char(c) => {
                    if buf.len().saturating_add(c.len_utf8()) <= INPUT_CAPACITY {
                        buf.push(c);
                    }
                    self.search_filter = buf.clone();
                    self.channel_list_index = 0;
                }
                _ => {}
            }
            return true;
        }

        // An APRS message is being typed.
        if let Some(ref mut buf) = self.aprs_compose {
            match key.code {
                KeyCode::Esc => {
                    self.aprs_compose = None;
                }
                KeyCode::Enter => {
                    let text = buf.clone();
                    self.aprs_compose = None;
                    if !text.is_empty()
                        && let Some(station) = self.aprs_stations.get(self.aprs_station_index)
                    {
                        let callsign = station.address().to_string();
                        let addressee = match DirectMessageAddressee::new(&callsign) {
                            Ok(addressee) => addressee,
                            Err(error) => {
                                self.status_message =
                                    Some(format!("Cannot message {callsign}: {error}"));
                                return true;
                            }
                        };
                        let text = match MessageText::new(&text) {
                            Ok(text) => text,
                            Err(error) => {
                                self.status_message =
                                    Some(format!("This cannot be an APRS message: {error}"));
                                return true;
                            }
                        };
                        let label = format!("Message to {addressee}");
                        self.queue_radio_command(
                            crate::event::RadioCommand::SendAprsMessage { addressee, text },
                            &label,
                        );
                    }
                }
                KeyCode::Backspace => {
                    let _ = buf.pop();
                }
                KeyCode::Char(c) if buf.len().saturating_add(c.len_utf8()) <= INPUT_CAPACITY => {
                    buf.push(c);
                }
                _ => {}
            }
            return true;
        }

        if self.offline
            && !matches!(
                key.code,
                KeyCode::Char(
                    'q' | '?' | 'c' | 'S' | 'm' | '/' | 'o' | 'x' | 'g' | 'G' | 'j' | 'k'
                ) | KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::Esc
            )
        {
            self.status_message = Some("This key needs a radio. ? shows the others.".into());
            return true;
        }

        match key.code {
            KeyCode::Char('q') => {
                self.should_quit = true;
                true
            }
            KeyCode::Char('?') => {
                self.help = Some(self.help_line());
                true
            }
            KeyCode::Tab => {
                self.focus = self.focus.next();
                if self.focus == Pane::BandA {
                    self.target_band = kenwood_thd75::types::Band::A;
                }
                if self.focus == Pane::BandB {
                    self.target_band = kenwood_thd75::types::Band::B;
                }
                true
            }
            KeyCode::BackTab => {
                self.focus = self.focus.prev();
                if self.focus == Pane::BandA {
                    self.target_band = kenwood_thd75::types::Band::A;
                }
                if self.focus == Pane::BandB {
                    self.target_band = kenwood_thd75::types::Band::B;
                }
                true
            }
            KeyCode::Char('1') => {
                self.focus = Pane::BandA;
                self.target_band = kenwood_thd75::types::Band::A;
                true
            }
            KeyCode::Char('2') => {
                self.focus = Pane::BandB;
                self.target_band = kenwood_thd75::types::Band::B;
                true
            }
            KeyCode::Char('3') => {
                self.focus = Pane::Main;
                true
            }
            KeyCode::Char('4') => {
                self.focus = Pane::Detail;
                true
            }
            KeyCode::Char('h') => {
                self.main_view = MainView::Dashboard;
                self.focus = Pane::Main;
                true
            }
            KeyCode::Char('c') => {
                self.main_view = MainView::Channels;
                self.focus = Pane::Main;
                true
            }
            KeyCode::Char('s') => {
                self.main_view = MainView::SettingsCat;
                self.focus = Pane::Main;
                true
            }
            KeyCode::Char('S') => {
                self.main_view = MainView::SettingsMcp;
                self.focus = Pane::Main;
                true
            }
            KeyCode::Char('e') if self.main_view == MainView::Channels => {
                let prefix = self
                    .filtered_channels()
                    .ok()
                    .and_then(|slots| slots.get(self.channel_list_index).copied())
                    .map_or_else(|| "create ".to_owned(), |number| format!("edit {number} "));
                self.sheet = Some(Sheet::input(Prompt::Channels, prefix));
                true
            }
            KeyCode::Char(':') => {
                self.sheet = Some(Sheet::input(Prompt::Channels, String::new()));
                true
            }
            KeyCode::Char('f') if matches!(self.focus, Pane::BandA | Pane::BandB) => {
                use kenwood_thd75::types::Band;
                let band = if self.focus == Pane::BandA {
                    Band::A
                } else {
                    Band::B
                };
                self.sheet = Some(Sheet::input(Prompt::Frequency(band), String::new()));
                true
            }
            KeyCode::Char('R') => {
                self.sheet = Some(
                    crate::journal::review(Target::Tune, false).unwrap_or_else(Sheet::explain),
                );
                true
            }
            KeyCode::Char('z') if matches!(self.main_view, MainView::Gps | MainView::Aprs) => {
                self.show_map = !self.show_map;
                self.history_offset = 0;
                self.focus = Pane::Main;
                true
            }
            KeyCode::PageDown | KeyCode::PageUp
                if self.show_map && matches!(self.main_view, MainView::Gps | MainView::Aprs) =>
            {
                let count = if self.main_view == MainView::Gps {
                    self.positions.local.len()
                } else {
                    self.positions.stations.len()
                };
                self.history_offset = if key.code == KeyCode::PageDown {
                    self.history_offset
                        .saturating_add(1)
                        .min(count.saturating_sub(1))
                } else {
                    self.history_offset.saturating_sub(1)
                };
                true
            }
            KeyCode::Char('F') => {
                self.main_view = MainView::FmRadio;
                self.focus = Pane::Main;
                true
            }
            KeyCode::Char('a') => {
                if self.main_view == MainView::Aprs && self.focus == Pane::Main {
                    self.toggle_aprs_mode();
                } else {
                    self.main_view = MainView::Aprs;
                    self.focus = Pane::Main;
                }
                true
            }
            KeyCode::Char('d') => {
                self.main_view = MainView::Dstar;
                self.focus = Pane::Main;
                true
            }
            KeyCode::Char('p') if self.main_view == MainView::Gps && self.focus == Pane::Main => {
                self.toggle_gps_pc_output();
                true
            }
            KeyCode::Char('m') => {
                self.main_view = MainView::Mcp;
                self.focus = Pane::Main;
                true
            }
            KeyCode::Char('o' | 'x')
                if self.focus == Pane::Main && self.main_view == MainView::Channels =>
            {
                if key.code == KeyCode::Char('o') {
                    self.channel_query.order = match self.channel_query.order {
                        ChannelOrder::Number => ChannelOrder::Frequency,
                        ChannelOrder::Frequency => ChannelOrder::Name,
                        ChannelOrder::Name => ChannelOrder::Group,
                        ChannelOrder::Group => ChannelOrder::Number,
                    };
                } else {
                    self.channel_query.duplicates_only = !self.channel_query.duplicates_only;
                }
                self.channel_list_index = 0;
                true
            }
            KeyCode::Char('/')
                if self.focus == Pane::Main && self.main_view == MainView::Channels =>
            {
                self.input_mode = InputMode::Search(self.search_filter.clone());
                true
            }
            KeyCode::Char('g') if self.focus == Pane::Main => {
                if self.main_view == MainView::Gps {
                    self.toggle_gps();
                } else if self.main_view == MainView::Channels {
                    self.channel_list_index = 0;
                } else if !self.offline {
                    self.main_view = MainView::Gps;
                }
                true
            }
            KeyCode::Char('g') => {
                self.main_view = MainView::Gps;
                self.focus = Pane::Main;
                true
            }
            KeyCode::Char('G') if self.focus == Pane::Main => {
                self.channel_list_index = self.used_channel_count().saturating_sub(1);
                true
            }
            KeyCode::Char('j' | 'k') | KeyCode::Up | KeyCode::Down
                if self.show_map && matches!(self.main_view, MainView::Gps | MainView::Aprs) =>
            {
                self.aprs_station_index = if matches!(key.code, KeyCode::Char('j') | KeyCode::Down)
                {
                    self.aprs_station_index
                        .saturating_add(1)
                        .min(self.aprs_stations.len().saturating_sub(1))
                } else {
                    self.aprs_station_index.saturating_sub(1)
                };
                true
            }
            KeyCode::Char('j') | KeyCode::Down => {
                match self.focus {
                    Pane::Main => match self.main_view {
                        MainView::Channels => {
                            let max = self.used_channel_count().saturating_sub(1);
                            self.channel_list_index =
                                self.channel_list_index.saturating_add(1).min(max);
                        }
                        MainView::SettingsCat => {
                            let max = cat_settings().len().saturating_sub(1);
                            self.settings_cat_index =
                                self.settings_cat_index.saturating_add(1).min(max);
                        }
                        MainView::SettingsMcp => {
                            let max = mcp_settings().len().saturating_sub(1);
                            self.settings_mcp_index =
                                self.settings_mcp_index.saturating_add(1).min(max);
                        }
                        MainView::Aprs => {
                            let max = self.aprs_stations.len().saturating_sub(1);
                            self.aprs_station_index =
                                self.aprs_station_index.saturating_add(1).min(max);
                        }
                        MainView::Mcp => {
                            if let Some(diff) = &mut self.comparison {
                                diff.selected = diff
                                    .selected
                                    .saturating_add(1)
                                    .min(diff.rows.len().saturating_sub(1));
                            }
                        }
                        MainView::Dashboard
                        | MainView::Dstar
                        | MainView::Gps
                        | MainView::FmRadio => {}
                    },
                    Pane::BandA => {
                        self.queue_radio_command(
                            crate::event::RadioCommand::FreqDown(kenwood_thd75::types::Band::A),
                            "Band A frequency step down",
                        );
                    }
                    Pane::BandB => {
                        self.queue_radio_command(
                            crate::event::RadioCommand::FreqDown(kenwood_thd75::types::Band::B),
                            "Band B frequency step down",
                        );
                    }
                    Pane::Detail => {}
                }
                true
            }
            KeyCode::Char('k') | KeyCode::Up => {
                match self.focus {
                    Pane::Main => match self.main_view {
                        MainView::Channels => {
                            self.channel_list_index = self.channel_list_index.saturating_sub(1);
                        }
                        MainView::SettingsCat => {
                            self.settings_cat_index = self.settings_cat_index.saturating_sub(1);
                        }
                        MainView::SettingsMcp => {
                            self.settings_mcp_index = self.settings_mcp_index.saturating_sub(1);
                        }
                        MainView::Aprs => {
                            self.aprs_station_index = self.aprs_station_index.saturating_sub(1);
                        }
                        MainView::Mcp => {
                            if let Some(diff) = &mut self.comparison {
                                diff.selected = diff.selected.saturating_sub(1);
                            }
                        }
                        MainView::Dashboard
                        | MainView::Dstar
                        | MainView::Gps
                        | MainView::FmRadio => {}
                    },
                    Pane::BandA => {
                        self.queue_radio_command(
                            crate::event::RadioCommand::FreqUp(kenwood_thd75::types::Band::A),
                            "Band A frequency step up",
                        );
                    }
                    Pane::BandB => {
                        self.queue_radio_command(
                            crate::event::RadioCommand::FreqUp(kenwood_thd75::types::Band::B),
                            "Band B frequency step up",
                        );
                    }
                    Pane::Detail => {}
                }
                true
            }
            KeyCode::Enter if self.focus == Pane::Main && self.main_view == MainView::Channels => {
                match self.filtered_channels() {
                    Ok(used) => {
                        if let Some(&channel) = used.get(self.channel_list_index) {
                            self.queue_radio_command(
                                crate::event::RadioCommand::TuneChannel {
                                    band: self.target_band,
                                    channel,
                                },
                                &format!("Band {} channel {channel} recall", self.target_band),
                            );
                        }
                    }
                    Err(error) => {
                        self.status_message = Some(format!("The channels cannot be read: {error}"));
                    }
                }
                true
            }
            KeyCode::Enter
                if self.focus == Pane::Main
                    && matches!(
                        self.main_view,
                        MainView::SettingsCat | MainView::SettingsMcp
                    ) =>
            {
                self.toggle_setting();
                true
            }
            KeyCode::Char('+' | '=')
                if self.focus == Pane::Main
                    && matches!(
                        self.main_view,
                        MainView::SettingsCat | MainView::SettingsMcp
                    ) =>
            {
                self.adjust_setting(1);
                true
            }
            KeyCode::Char('-')
                if self.focus == Pane::Main
                    && matches!(
                        self.main_view,
                        MainView::SettingsCat | MainView::SettingsMcp
                    ) =>
            {
                self.adjust_setting(-1);
                true
            }
            KeyCode::Char('p') if matches!(self.focus, Pane::BandA | Pane::BandB) => {
                let band = if self.focus == Pane::BandA {
                    kenwood_thd75::types::Band::A
                } else {
                    kenwood_thd75::types::Band::B
                };
                let current = if self.focus == Pane::BandA {
                    &self.state.band_a.power_level
                } else {
                    &self.state.band_b.power_level
                };
                let Some(current) = self.observed(*current) else {
                    return true;
                };
                let next = match current {
                    PowerLevel::High => PowerLevel::Medium,
                    PowerLevel::Medium => PowerLevel::Low,
                    PowerLevel::Low => PowerLevel::ExtraLow,
                    PowerLevel::ExtraLow => PowerLevel::High,
                };
                self.queue_radio_command(
                    crate::event::RadioCommand::SetPower { band, level: next },
                    &format!("Band {band} power change to {next}"),
                );
                true
            }
            KeyCode::Char('t') if matches!(self.focus, Pane::BandA | Pane::BandB) => {
                let (band, cur) = if self.focus == Pane::BandA {
                    (kenwood_thd75::types::Band::A, self.state.band_a.attenuator)
                } else {
                    (kenwood_thd75::types::Band::B, self.state.band_b.attenuator)
                };
                let Some(cur) = self.observed(cur) else {
                    return true;
                };
                self.queue_radio_command(
                    crate::event::RadioCommand::SetAttenuator {
                        band,
                        enabled: !cur,
                    },
                    &format!("Band {band} attenuator change to {}", on_off(!cur)),
                );
                true
            }
            KeyCode::Char('[') if matches!(self.focus, Pane::BandA | Pane::BandB) => {
                let (band, cur) = if self.focus == Pane::BandA {
                    (kenwood_thd75::types::Band::A, self.state.band_a.squelch)
                } else {
                    (kenwood_thd75::types::Band::B, self.state.band_b.squelch)
                };
                let Some(cur) = self.observed(cur) else {
                    return true;
                };
                let next = cur.as_raw().saturating_sub(1);
                if let Ok(level) = SquelchLevel::new(next) {
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetSquelch { band, level },
                        &format!("Band {band} squelch change to {next}"),
                    );
                }
                true
            }
            KeyCode::Char(']') if matches!(self.focus, Pane::BandA | Pane::BandB) => {
                let (band, cur) = if self.focus == Pane::BandA {
                    (kenwood_thd75::types::Band::A, self.state.band_a.squelch)
                } else {
                    (kenwood_thd75::types::Band::B, self.state.band_b.squelch)
                };
                let Some(cur) = self.observed(cur) else {
                    return true;
                };
                let next = cur.as_raw().saturating_add(1).min(SquelchLevel::MAX);
                if let Ok(level) = SquelchLevel::new(next) {
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetSquelch { band, level },
                        &format!("Band {band} squelch change to {next}"),
                    );
                }
                true
            }
            KeyCode::Esc => {
                if !self.search_filter.is_empty() {
                    self.search_filter.clear();
                    self.channel_list_index = 0;
                    return true;
                }
                false
            }
            KeyCode::Char('M')
                if self.main_view == MainView::Aprs
                    && !self.show_map
                    && self.focus == Pane::Main
                    && self.aprs_mode == AprsMode::Active
                    && !self.aprs_stations.is_empty() =>
            {
                self.aprs_compose = Some(String::new());
                true
            }
            KeyCode::Char('b')
                if self.main_view == MainView::Aprs
                    && self.focus == Pane::Main
                    && self.aprs_mode == AprsMode::Active =>
            {
                self.sheet =
                    Some(crate::position::Beacon::preview(self).unwrap_or_else(Sheet::explain));
                true
            }
            KeyCode::Char('r') if self.main_view == MainView::Mcp => {
                if matches!(self.mcp, McpState::Idle | McpState::Loaded { .. })
                    && let Some(tx) = &self.cmd_tx
                    && tx.send(crate::event::RadioCommand::ReadMemory).is_ok()
                {
                    let previous = std::mem::replace(&mut self.mcp, McpState::Idle);
                    let cached = match previous {
                        McpState::Loaded { image, .. } => Some(image),
                        _ => None,
                    };
                    self.mcp = McpState::Reading {
                        page: 0,
                        total: kenwood_thd75::protocol::programming::TOTAL_PAGES,
                        cached,
                    };
                    self.status_message = Some("The memory will be read.".into());
                }
                true
            }
            _ => false,
        }
    }

    /// The line of the help about what is on the screen.
    fn help_line(&self) -> usize {
        let section = match self.main_view {
            _ if self.offline => return 0,
            // The program starts there with band A selected.
            MainView::Dashboard | MainView::FmRadio => return 0,
            _ if matches!(self.focus, Pane::BandA | Pane::BandB) => help_text::BANDS,
            MainView::Aprs | MainView::Gps if self.show_map => help_text::MAP,
            MainView::Channels => help_text::CHANNELS,
            MainView::SettingsCat | MainView::SettingsMcp => help_text::SETTINGS,
            MainView::Aprs => help_text::APRS,
            MainView::Dstar => help_text::DSTAR,
            MainView::Gps => help_text::GPS,
            MainView::Mcp => help_text::MEMORY,
        };
        help_text::line_of(section, self.offline)
    }

    /// Store the copy of the memory on disk and say what came of it.
    fn cache_image(&self, image: &MemoryImage) -> String {
        self.cache_path.as_ref().map_or_else(
            || "It is not stored on this computer.".to_owned(),
            |path| match crate::cache::save(path, image) {
                Ok(()) => "The copy on this computer is new.".to_owned(),
                Err(error) => format!("It could not be stored on this computer: {error}"),
            },
        )
    }

    /// A change by one step needs the value that the radio has now.
    fn observed<T>(&mut self, value: Option<T>) -> Option<T> {
        if value.is_none() {
            self.status_message =
                Some("The radio has not told the present value. Nothing was changed.".into());
        }
        value
    }

    /// Hand a command to the radio task. Whether the radio did it comes later.
    fn queue_radio_command(&mut self, command: crate::event::RadioCommand, label: &str) {
        self.status_message = Some(self.cmd_tx.as_ref().map_or_else(
            || format!("{label}: not sent (no connection)"),
            |sender| match sender.send(command) {
                Ok(()) => format!("{label}: waiting for the radio"),
                Err(error) => format!("{label}: not sent ({error})"),
            },
        ));
    }

    /// What must happen before a setting in the memory can be changed.
    const fn memory_hint(&self) -> &'static str {
        match self.mcp {
            McpState::Reading { .. } | McpState::Writing { .. } => {
                "wait until the radio has finished with its memory"
            }
            _ => "read the memory first with m, then r",
        }
    }

    /// Hand a change of the memory to the radio task.
    fn queue_setting_edit(&mut self, edit: SettingsEdit, label: &str) {
        if !matches!(
            self.mcp,
            McpState::Loaded {
                requires_refresh: false,
                ..
            }
        ) {
            self.status_message = Some(format!("{label}: {}", self.memory_hint()));
            return;
        }
        let Some(sender) = &self.cmd_tx else {
            self.status_message = Some(format!("{label}: not sent (no connection)"));
            return;
        };
        let edit = Box::new(edit);
        if let Err(error) = sender.send(crate::event::RadioCommand::ApplySetting(edit.clone())) {
            self.status_message = Some(format!("{label}: not sent ({error})"));
            return;
        }
        let previous = std::mem::replace(&mut self.mcp, McpState::Idle);
        if let McpState::Loaded { image, .. } = previous {
            self.mcp = McpState::Writing {
                image,
                edit,
                page: 0,
                total: 1,
            };
            self.status_message = Some(format!("{label}: waiting for the radio"));
        } else {
            self.mcp = previous;
        }
    }

    /// Say where to change a setting that this program only shows. Returns
    /// whether this is one.
    fn explain_elsewhere(&mut self, row: SettingRow) -> bool {
        let Some(place) = row.changed_elsewhere() else {
            return false;
        };
        self.status_message = Some(format!("{}: {place}", row.label()));
        true
    }

    /// Turn the selected setting on or off, or say that + and - change it.
    #[expect(
        clippy::too_many_lines,
        reason = "The dispatch follows the settings table and shares selection, staged-write and validation feedback across rows."
    )]
    fn toggle_setting(&mut self) {
        let (rows, idx) = if self.main_view == MainView::SettingsCat {
            (cat_settings(), self.settings_cat_index)
        } else {
            (mcp_settings(), self.settings_mcp_index)
        };
        let Some(&row) = rows.get(idx) else {
            return;
        };
        if self.explain_elsewhere(row) {
            return;
        }

        if self.cmd_tx.is_some() {
            match row {
                SettingRow::DualBand => {
                    let Some(current) = self.observed(self.state.band_mode) else {
                        return;
                    };
                    let next = match current {
                        BandMode::Dual => BandMode::Single,
                        BandMode::Single => BandMode::Dual,
                    };
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetBandMode(next),
                        &format!("Band mode → {next}"),
                    );
                    return;
                }
                SettingRow::Bluetooth => {
                    let Some(current) = self.observed(self.state.bluetooth) else {
                        return;
                    };
                    let next = !current;
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetBluetooth(next),
                        &format!("Bluetooth → {}", on_off(next)),
                    );
                    return;
                }
                SettingRow::VoxEnabled => {
                    let Some(current) = self.observed(self.state.vox) else {
                        return;
                    };
                    let next = !current;
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetVox(next),
                        &format!("VOX → {}", on_off(next)),
                    );
                    return;
                }
                SettingRow::AttenuatorA => {
                    let Some(current) = self.observed(self.state.band_a.attenuator) else {
                        return;
                    };
                    let next = !current;
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetAttenuator {
                            band: kenwood_thd75::types::Band::A,
                            enabled: next,
                        },
                        &format!("Atten A → {}", on_off(next)),
                    );
                    return;
                }
                SettingRow::AttenuatorB => {
                    let Some(current) = self.observed(self.state.band_b.attenuator) else {
                        return;
                    };
                    let next = !current;
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetAttenuator {
                            band: kenwood_thd75::types::Band::B,
                            enabled: next,
                        },
                        &format!("Atten B → {}", on_off(next)),
                    );
                    return;
                }
                SettingRow::GpsEnabled => {
                    let Some(current) = self.observed(self.state.gps_settings) else {
                        return;
                    };
                    let next = !current.enabled();
                    let settings = current.with_enabled(next);
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetGpsSettings(settings),
                        &format!("GPS → {}", on_off(next)),
                    );
                    return;
                }
                SettingRow::GpsPcOutput => {
                    let Some(current) = self.observed(self.state.gps_settings) else {
                        return;
                    };
                    let next = !current.pc_output();
                    let settings = current.with_pc_output(next);
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetGpsSettings(settings),
                        &format!("GPS PC output → {}", on_off(next)),
                    );
                    return;
                }
                _ => {}
            }
        }

        if row.is_numeric() {
            self.status_message = Some(format!("{}: change it with + and -", row.label()));
            return;
        }

        if self.cmd_tx.is_none() {
            return;
        }

        let McpState::Loaded {
            ref image,
            requires_refresh: false,
        } = self.mcp
        else {
            self.status_message = Some(format!("{}: {}", row.label(), self.memory_hint()));
            return;
        };

        macro_rules! toggle_bool {
            ($getter:ident, $setter:ident, $label:expr) => {{
                match image.settings().$getter() {
                    Ok(current) => {
                        let new_val = !current;
                        match SettingsEdit::stage(image, |writer| writer.$setter(new_val)) {
                            Ok(Some(edit)) => {
                                self.queue_setting_edit(
                                    edit,
                                    &format!("{} → {}", $label, on_off(new_val)),
                                );
                            }
                            Ok(None) => {
                                self.status_message =
                                    Some(format!("{}: nothing to change", $label));
                            }
                            Err(error) => {
                                self.status_message = Some(format!("{}: {error}", $label));
                            }
                        }
                    }
                    Err(error) => {
                        self.status_message = Some(format!("{}: {error}", $label));
                    }
                }
            }};
        }

        match row {
            SettingRow::TxInhibit => toggle_bool!(tx_inhibit, set_tx_inhibit, "TX Inhibit"),
            SettingRow::VoxTxOnBusy => {
                toggle_bool!(vox_tx_on_busy, set_vox_tx_on_busy, "VOX TX Busy");
            }
            SettingRow::DtmfTxHold => {
                toggle_bool!(dtmf_tx_hold, set_dtmf_tx_hold, "DTMF TX Hold");
            }
            SettingRow::RepeaterAutoOffset => {
                toggle_bool!(
                    repeater_auto_offset,
                    set_repeater_auto_offset,
                    "Rpt Auto Offset"
                );
            }
            SettingRow::KeyLock => toggle_bool!(key_lock, set_key_lock, "Key Lock"),
            SettingRow::FrequencyLock => {
                toggle_bool!(frequency_lock, set_frequency_lock, "Freq Lock");
            }
            SettingRow::AprsLockFrequency => {
                toggle_bool!(
                    aprs_lock_frequency,
                    set_aprs_lock_frequency,
                    "APRS Lock Freq"
                );
            }
            SettingRow::AprsLockPtt => {
                toggle_bool!(aprs_lock_ptt, set_aprs_lock_ptt, "APRS Lock PTT");
            }
            SettingRow::AprsLockKey => {
                toggle_bool!(aprs_lock_key, set_aprs_lock_key, "APRS Lock Key");
            }
            SettingRow::KeyBeep => toggle_bool!(key_beep, set_key_beep, "Key Beep"),
            SettingRow::VolumeLock => toggle_bool!(volume_lock, set_volume_lock, "Vol Lock"),
            SettingRow::BtAutoConnect => {
                toggle_bool!(bt_auto_connect, set_bt_auto_connect, "BT Auto Connect");
            }
            _ => {
                self.status_message = Some(format!("{}: change it with + and -", row.label()));
            }
        }
    }

    /// Set the selected setting to the next value (`delta` 1) or to the
    /// previous one (`delta` -1).
    #[expect(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "The settings-row dispatch shares checked stepping and staged-write feedback across the model's distinct setting domains."
    )]
    fn adjust_setting(&mut self, delta: i8) {
        let (rows, idx) = if self.main_view == MainView::SettingsCat {
            (cat_settings(), self.settings_cat_index)
        } else {
            (mcp_settings(), self.settings_mcp_index)
        };
        let Some(&row) = rows.get(idx) else {
            return;
        };
        if self.explain_elsewhere(row) {
            return;
        }

        if self.cmd_tx.is_some() {
            match row {
                SettingRow::SquelchA => {
                    let Some(current) = self.observed(self.state.band_a.squelch) else {
                        return;
                    };
                    let cur = current.as_raw();
                    let next = if delta > 0 {
                        cur.saturating_add(1).min(SquelchLevel::MAX)
                    } else {
                        cur.saturating_sub(1)
                    };
                    if let Ok(level) = SquelchLevel::new(next) {
                        self.queue_radio_command(
                            crate::event::RadioCommand::SetSquelch {
                                band: kenwood_thd75::types::Band::A,
                                level,
                            },
                            &format!("Squelch A → {next}"),
                        );
                    }
                    return;
                }
                SettingRow::SquelchB => {
                    let Some(current) = self.observed(self.state.band_b.squelch) else {
                        return;
                    };
                    let cur = current.as_raw();
                    let next = if delta > 0 {
                        cur.saturating_add(1).min(SquelchLevel::MAX)
                    } else {
                        cur.saturating_sub(1)
                    };
                    if let Ok(level) = SquelchLevel::new(next) {
                        self.queue_radio_command(
                            crate::event::RadioCommand::SetSquelch {
                                band: kenwood_thd75::types::Band::B,
                                level,
                            },
                            &format!("Squelch B → {next}"),
                        );
                    }
                    return;
                }
                SettingRow::VoxGain => {
                    let Some(current) = self.observed(self.state.vox_gain) else {
                        return;
                    };
                    let cur = current.as_raw();
                    let next = if delta > 0 {
                        cur.saturating_add(1).min(VoxGain::MAX)
                    } else {
                        cur.saturating_sub(1)
                    };
                    if let Ok(gain) = VoxGain::new(next) {
                        self.queue_radio_command(
                            crate::event::RadioCommand::SetVoxGain(gain),
                            &format!("VOX gain → {next}"),
                        );
                    }
                    return;
                }
                SettingRow::VoxDelay => {
                    let Some(current) = self.observed(self.state.vox_delay) else {
                        return;
                    };
                    let cur = current.as_raw();
                    let next = if delta > 0 {
                        cur.saturating_add(1).min(VoxDelay::MAX)
                    } else {
                        cur.saturating_sub(1)
                    };
                    if let Ok(delay) = VoxDelay::new(next) {
                        self.queue_radio_command(
                            crate::event::RadioCommand::SetVoxDelay(delay),
                            &format!("VOX delay → {next}"),
                        );
                    }
                    return;
                }
                SettingRow::StepSizeA => {
                    use kenwood_thd75::types::StepSize;
                    let Some(current) = self.observed(self.state.band_a.step_size) else {
                        return;
                    };
                    let Some(next) = step_selection(current, delta, &StepSize::ALL) else {
                        return;
                    };
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetStepSize {
                            band: kenwood_thd75::types::Band::A,
                            step: next,
                        },
                        &format!("Step A → {next}"),
                    );
                    return;
                }
                SettingRow::StepSizeB => {
                    use kenwood_thd75::types::StepSize;
                    let Some(current) = self.observed(self.state.band_b.step_size) else {
                        return;
                    };
                    let Some(next) = step_selection(current, delta, &StepSize::ALL) else {
                        return;
                    };
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetStepSize {
                            band: kenwood_thd75::types::Band::B,
                            step: next,
                        },
                        &format!("Step B → {next}"),
                    );
                    return;
                }
                SettingRow::PowerA => {
                    let Some(current) = self.observed(self.state.band_a.power_level) else {
                        return;
                    };
                    let Some(next) = cycle_selection(current, &PowerLevel::ALL) else {
                        return;
                    };
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetPower {
                            band: kenwood_thd75::types::Band::A,
                            level: next,
                        },
                        &format!("Power A → {next}"),
                    );
                    return;
                }
                SettingRow::PowerB => {
                    let Some(current) = self.observed(self.state.band_b.power_level) else {
                        return;
                    };
                    let Some(next) = cycle_selection(current, &PowerLevel::ALL) else {
                        return;
                    };
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetPower {
                            band: kenwood_thd75::types::Band::B,
                            level: next,
                        },
                        &format!("Power B → {next}"),
                    );
                    return;
                }
                SettingRow::OperatingModeA => {
                    use kenwood_thd75::types::OperatingMode;
                    let Some(current) = self.observed(self.state.band_a.mode) else {
                        return;
                    };
                    let Some(next) = cycle_selection(current, &OperatingMode::ALL) else {
                        return;
                    };
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetOperatingMode {
                            band: kenwood_thd75::types::Band::A,
                            mode: next,
                        },
                        &format!("Mode A → {next}"),
                    );
                    return;
                }
                SettingRow::OperatingModeB => {
                    use kenwood_thd75::types::OperatingMode;
                    let Some(current) = self.observed(self.state.band_b.mode) else {
                        return;
                    };
                    let Some(next) = cycle_selection(current, &OperatingMode::ALL) else {
                        return;
                    };
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetOperatingMode {
                            band: kenwood_thd75::types::Band::B,
                            mode: next,
                        },
                        &format!("Mode B → {next}"),
                    );
                    return;
                }
                SettingRow::PacketDataRate => {
                    let data_rate = if delta > 0 {
                        kenwood_thd75::types::PacketDataRate::Bps9600
                    } else {
                        kenwood_thd75::types::PacketDataRate::Bps1200
                    };
                    self.queue_radio_command(
                        crate::event::RadioCommand::SetPacketDataRate(data_rate),
                        &format!("Packet data rate → {data_rate}"),
                    );
                    return;
                }
                SettingRow::BeaconMode => {
                    let Some(current) = self.observed(self.state.beacon_mode) else {
                        return;
                    };
                    let cur = u8::from(current);
                    let next = if delta > 0 {
                        cur.saturating_add(1)
                    } else {
                        cur.saturating_sub(1)
                    };
                    if let Ok(mode) = BeaconMode::try_from(next) {
                        self.queue_radio_command(
                            crate::event::RadioCommand::SetBeaconMode(mode),
                            &format!("Beacon mode → {mode}"),
                        );
                    }
                    return;
                }
                _ if row.is_cat() => {
                    self.status_message = Some(format!("{}: press Enter", row.label()));
                    return;
                }
                _ => {}
            }
        }

        if self.cmd_tx.is_none() {
            return;
        }

        let McpState::Loaded {
            ref image,
            requires_refresh: false,
        } = self.mcp
        else {
            self.status_message = Some(format!("{}: {}", row.label(), self.memory_hint()));
            return;
        };

        /// Write the value that `$step` gives, unless it gives none.
        macro_rules! adjust_typed {
            ($getter:ident, $setter:ident, $step:expr, $label:expr, $display:expr) => {{
                match image.settings().$getter() {
                    Ok(current) => match ($step)(current, delta) {
                        Some(next) => {
                            let display = ($display)(next);
                            match SettingsEdit::stage(image, |writer| writer.$setter(next)) {
                                Ok(Some(edit)) => {
                                    self.queue_setting_edit(
                                        edit,
                                        &format!("{} → {}", $label, display),
                                    );
                                }
                                Ok(None) => {
                                    self.status_message =
                                        Some(format!("{} unchanged ({display})", $label));
                                }
                                Err(error) => {
                                    self.status_message = Some(format!("{}: {error}", $label));
                                }
                            }
                        }
                        None => {
                            self.status_message = Some(format!(
                                "{}: the radio holds a value that its menu does not have",
                                $label
                            ));
                        }
                    },
                    Err(error) => {
                        self.status_message = Some(format!("{}: {error}", $label));
                    }
                }
            }};
        }

        /// Write the value that `$step` gives, unless it gives an error.
        macro_rules! adjust_validated_typed {
            ($getter:ident, $setter:ident, $step:expr, $label:expr, $display:expr) => {{
                match image.settings().$getter() {
                    Ok(current) => match ($step)(current, delta) {
                        Ok(next) => {
                            let display = ($display)(next);
                            match SettingsEdit::stage(image, |writer| writer.$setter(next)) {
                                Ok(Some(edit)) => {
                                    self.queue_setting_edit(
                                        edit,
                                        &format!("{} → {}", $label, display),
                                    );
                                }
                                Ok(None) => {
                                    self.status_message =
                                        Some(format!("{} unchanged ({display})", $label));
                                }
                                Err(error) => {
                                    self.status_message = Some(format!("{}: {error}", $label));
                                }
                            }
                        }
                        Err(error) => {
                            self.status_message = Some(format!("{}: {error}", $label));
                        }
                    },
                    Err(error) => {
                        self.status_message = Some(format!("{}: {error}", $label));
                    }
                }
            }};
        }

        match row {
            SettingRow::SsbHighCut => {
                adjust_typed!(
                    ssb_high_cut,
                    set_ssb_high_cut,
                    |current: SsbHighCut, direction| step_selection(
                        current,
                        direction,
                        &SsbHighCut::ALL,
                    ),
                    "SSB High Cut",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::CwWidth => {
                adjust_typed!(
                    cw_width,
                    set_cw_width,
                    |current: CwFilterWidth, direction| step_selection(
                        current,
                        direction,
                        &CwFilterWidth::ALL,
                    ),
                    "CW Width",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::AmHighCut => {
                adjust_typed!(
                    am_high_cut,
                    set_am_high_cut,
                    |current: AmHighCut, direction| step_selection(
                        current,
                        direction,
                        &AmHighCut::ALL,
                    ),
                    "AM High Cut",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::ScanResume => {
                adjust_typed!(
                    scan_resume,
                    set_scan_resume,
                    |current, direction| step_selection(current, direction, &ScanResumeMethod::ALL,),
                    "Scan Resume",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::DigitalScanResume => {
                adjust_typed!(
                    digital_scan_resume,
                    set_digital_scan_resume,
                    |current, direction| step_selection(current, direction, &ScanResumeMethod::ALL,),
                    "Dig Scan Resume",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::ScanRestartTime => {
                adjust_validated_typed!(
                    scan_restart_time,
                    set_scan_restart_time,
                    |current: ScanRestartDelay, direction| {
                        let seconds = if direction > 0 {
                            current.as_seconds().saturating_add(1)
                        } else {
                            current.as_seconds().saturating_sub(1)
                        };
                        ScanRestartDelay::new(seconds).or(Ok::<_, ValidationError>(current))
                    },
                    "Scan Restart Time",
                    |value: ScanRestartDelay| format!("{} s", value.as_seconds())
                );
            }
            SettingRow::ScanRestartCarrier => {
                adjust_validated_typed!(
                    scan_restart_carrier,
                    set_scan_restart_carrier,
                    |current: ScanRestartDelay, direction| {
                        let seconds = if direction > 0 {
                            current.as_seconds().saturating_add(1)
                        } else {
                            current.as_seconds().saturating_sub(1)
                        };
                        ScanRestartDelay::new(seconds).or(Ok::<_, ValidationError>(current))
                    },
                    "Scan Restart Carrier",
                    |value: ScanRestartDelay| format!("{} s", value.as_seconds())
                );
            }
            SettingRow::TimeoutTimer => {
                adjust_typed!(
                    timeout_timer,
                    set_timeout_timer,
                    |current, direction| step_selection(current, direction, &TransmitTimeout::ALL,),
                    "Timeout Timer",
                    |value: TransmitTimeout| format!("{} s", value.as_seconds())
                );
            }
            SettingRow::BeatShift => {
                adjust_typed!(
                    beat_shift,
                    set_beat_shift,
                    |current, direction| step_selection(current, direction, &BeatShift::ALL,),
                    "Beat Shift",
                    |value: BeatShift| format!("Type {}", u8::from(value) + 1)
                );
            }
            SettingRow::CwPitch => {
                adjust_typed!(
                    cw_pitch,
                    set_cw_pitch,
                    |current: CwPitch, direction| {
                        let hertz = if direction > 0 {
                            current
                                .as_hz()
                                .saturating_add(CwPitch::STEP_HZ)
                                .min(CwPitch::MAX_HZ)
                        } else {
                            current
                                .as_hz()
                                .saturating_sub(CwPitch::STEP_HZ)
                                .max(CwPitch::MIN_HZ)
                        };
                        match CwPitch::new(hertz) {
                            Ok(pitch) => Some(pitch),
                            Err(error) => {
                                tracing::error!(
                                    %error,
                                    hertz,
                                    "clamped CW pitch violated the typed menu domain"
                                );
                                None
                            }
                        }
                    },
                    "CW Pitch",
                    |value: CwPitch| format!("{} Hz", value.as_hz())
                );
            }
            SettingRow::DtmfSpeed => {
                adjust_typed!(
                    dtmf_speed,
                    set_dtmf_speed,
                    |current, direction| step_selection(current, direction, &DtmfToneDuration::ALL,),
                    "DTMF Speed",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::DtmfPauseTime => {
                adjust_typed!(
                    dtmf_pause_time,
                    set_dtmf_pause_time,
                    |current, direction| step_selection(current, direction, &DtmfPause::ALL,),
                    "DTMF Pause",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::RepeaterCallKey => {
                adjust_typed!(
                    repeater_call_key,
                    set_repeater_call_key,
                    |current, direction| step_selection(current, direction, &RepeaterCallKey::ALL,),
                    "Call Key",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::MicSensitivity => {
                adjust_typed!(
                    mic_sensitivity,
                    set_mic_sensitivity,
                    |current, direction| step_selection(current, direction, &MicSensitivity::ALL,),
                    "Mic Sens",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::PfKey1 => {
                adjust_typed!(
                    pf_key1,
                    set_pf_key1,
                    next_pf_key,
                    "PF Key 1",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::PfKey2 => {
                adjust_typed!(
                    pf_key2,
                    set_pf_key2,
                    next_pf_key,
                    "PF Key 2",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::BacklightControl => {
                adjust_typed!(
                    backlight_control,
                    set_backlight_control,
                    |current, direction| step_selection(current, direction, &BacklightControl::ALL,),
                    "Backlight Ctrl",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::BacklightTimer => {
                adjust_validated_typed!(
                    backlight_timer,
                    set_backlight_timer,
                    |current: BacklightTimer, direction| {
                        let seconds = if direction > 0 {
                            current.as_seconds().saturating_add(1)
                        } else {
                            current.as_seconds().saturating_sub(1)
                        };
                        BacklightTimer::new(seconds).or(Ok::<_, ValidationError>(current))
                    },
                    "Backlight Timer",
                    |value: BacklightTimer| format!("{} s", value.as_seconds())
                );
            }
            SettingRow::EmrVolumeLevel => {
                adjust_validated_typed!(
                    emr_volume_level,
                    set_emr_volume_level,
                    |current: EmrVolume, direction| {
                        let level = if direction > 0 {
                            current.as_raw().saturating_add(1).min(EmrVolume::MAX)
                        } else {
                            current.as_raw().saturating_sub(1).max(EmrVolume::MIN)
                        };
                        EmrVolume::new(level)
                    },
                    "EMR Vol",
                    |value: EmrVolume| format!("Level {}", value.as_raw())
                );
            }
            SettingRow::AutoMuteReturnTime => {
                adjust_validated_typed!(
                    auto_mute_return_time,
                    set_auto_mute_return_time,
                    |current: AutoMuteReturnDelay, direction| {
                        let seconds = if direction > 0 {
                            current.as_seconds().saturating_add(1)
                        } else {
                            current.as_seconds().saturating_sub(1)
                        };
                        AutoMuteReturnDelay::new(seconds).or(Ok::<_, ValidationError>(current))
                    },
                    "Auto Mute",
                    |value: AutoMuteReturnDelay| format!("{} s", value.as_seconds())
                );
            }
            SettingRow::Announce => {
                adjust_typed!(
                    announce,
                    set_announce,
                    |current, direction| step_selection(
                        current,
                        direction,
                        &VoiceAnnounceMode::ALL,
                    ),
                    "Announce",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::BeepVolume => {
                adjust_validated_typed!(
                    beep_volume,
                    set_beep_volume,
                    next_linked_volume,
                    "Beep Vol",
                    |value: LinkedVolumeLevel| value
                        .fixed_level()
                        .map_or_else(|| "VOL Link".to_owned(), |level| format!("Level {level}"),)
                );
            }
            SettingRow::VoiceVolume => {
                adjust_validated_typed!(
                    voice_volume,
                    set_voice_volume,
                    next_linked_volume,
                    "Voice Vol",
                    |value: LinkedVolumeLevel| value
                        .fixed_level()
                        .map_or_else(|| "VOL Link".to_owned(), |level| format!("Level {level}"),)
                );
            }
            SettingRow::VoiceSpeed => {
                adjust_typed!(
                    voice_speed,
                    set_voice_speed,
                    |current, direction| step_selection(current, direction, &VoiceGuideSpeed::ALL,),
                    "Voice Speed",
                    |value: VoiceGuideSpeed| format!("Speed {}", u8::from(value) + 1)
                );
            }
            SettingRow::SpeedDistanceUnit => {
                adjust_typed!(
                    display_units,
                    set_speed_distance_unit,
                    |current: DisplayUnits, direction| step_selection(
                        current.speed_distance,
                        direction,
                        &SpeedDistanceUnit::ALL,
                    ),
                    "Speed Unit",
                    |value| match value {
                        SpeedDistanceUnit::MilesPerHour => "mph".to_owned(),
                        SpeedDistanceUnit::KilometersPerHour => "km/h".to_owned(),
                        SpeedDistanceUnit::Knots => "knots".to_owned(),
                    }
                );
            }
            SettingRow::AltitudeRainUnit => {
                adjust_typed!(
                    display_units,
                    set_altitude_rain_unit,
                    |current: DisplayUnits, direction| step_selection(
                        current.altitude_rain,
                        direction,
                        &AltitudeRainUnit::ALL,
                    ),
                    "Alt Unit",
                    |value| match value {
                        AltitudeRainUnit::FeetInch => "ft/in".to_owned(),
                        AltitudeRainUnit::MetersMm => "m/mm".to_owned(),
                    }
                );
            }
            SettingRow::TemperatureUnit => {
                adjust_typed!(
                    display_units,
                    set_temperature_unit,
                    |current: DisplayUnits, direction| step_selection(
                        current.temperature,
                        direction,
                        &TemperatureUnit::ALL,
                    ),
                    "Temp Unit",
                    |value| match value {
                        TemperatureUnit::Fahrenheit => "°F".to_owned(),
                        TemperatureUnit::Celsius => "°C".to_owned(),
                    }
                );
            }
            SettingRow::GpsBtInterface => {
                adjust_typed!(
                    gps_pc_output_interface,
                    set_gps_pc_output_interface,
                    |current, direction| step_selection(
                        current,
                        direction,
                        &PcOutputInterface::ALL,
                    ),
                    "GPS PC Interface",
                    |value| match value {
                        PcOutputInterface::Usb => "USB".to_owned(),
                        PcOutputInterface::Bluetooth => "Bluetooth".to_owned(),
                    }
                );
            }
            SettingRow::AprsUsbMode => {
                adjust_typed!(
                    aprs_pc_output_interface,
                    set_aprs_pc_output_interface,
                    |current, direction| step_selection(
                        current,
                        direction,
                        &PcOutputInterface::ALL,
                    ),
                    "APRS PC Interface",
                    |value| match value {
                        PcOutputInterface::Usb => "USB".to_owned(),
                        PcOutputInterface::Bluetooth => "Bluetooth".to_owned(),
                    }
                );
            }
            SettingRow::Language => {
                adjust_typed!(
                    language,
                    set_language,
                    |current, direction| step_selection(current, direction, &Language::ALL,),
                    "Language",
                    |value| match value {
                        Language::English => "English".to_owned(),
                        Language::Japanese => "Japanese".to_owned(),
                    }
                );
            }
            SettingRow::BatterySaver => {
                adjust_typed!(
                    battery_saver,
                    set_battery_saver,
                    |current, direction| step_selection(
                        current,
                        direction,
                        &BatterySaverInterval::ALL,
                    ),
                    "Battery Saver",
                    |value| format!("{value:?}")
                );
            }
            SettingRow::AutoPowerOff => {
                adjust_typed!(
                    auto_power_off,
                    set_auto_power_off,
                    |current, direction| step_selection(current, direction, &AutoPowerOff::ALL,),
                    "Auto PwrOff",
                    |value| match value {
                        AutoPowerOff::Off => "Off".to_owned(),
                        AutoPowerOff::Min15 => "15 min".to_owned(),
                        AutoPowerOff::Min30 => "30 min".to_owned(),
                        AutoPowerOff::Min60 => "60 min".to_owned(),
                    }
                );
            }
            _ => {
                self.status_message = Some(format!("{}: press Enter", row.label()));
            }
        }
    }

    /// Take over what the station reports, and what is known about the sender
    /// of a packet.
    fn handle_aprs_event(&mut self, event: StationEvent, sender: Option<Box<StationEntry>>) {
        match event {
            StationEvent::PacketReceived { packet, data } => {
                let source = packet.header.source;
                if let Some(station) = sender {
                    self.update_station(*station);
                }
                match data {
                    Ok(AprsData::Position(report)) => {
                        self.positions.record(source.clone(), report.position());
                    }
                    Ok(AprsData::PositionlessWeather(_)) => {
                        self.status_message = Some(format!("Weather report from {source}"));
                    }
                    // A message to this station is an event of its own. No page
                    // shows the others.
                    _ => {}
                }
                if let Some(activity) = &mut self.packet_activity {
                    activity.received = activity.received.saturating_add(1);
                    activity.latest = Some((source, Instant::now()));
                }
            }
            StationEvent::NoPacket(other) => {
                self.status_message = Some(format!("APRS goes on, but {other}"));
            }
            StationEvent::MessageReceived { from, message } => {
                self.status_message = Some(format!(
                    "APRS message from {from} to {}: {}",
                    message.addressee(),
                    message.text()
                ));
            }
            StationEvent::MessageDelivered(id) => {
                self.finish_message(&id, AprsMessageState::Delivered, "delivered");
            }
            StationEvent::MessageRejected(id) => {
                self.finish_message(&id, AprsMessageState::Rejected, "rejected");
            }
            StationEvent::MessageGivenUp(id) => {
                self.finish_message(&id, AprsMessageState::Expired, "expired");
            }
            // The list shows the message as waiting until it is answered.
            StationEvent::MessageSent { .. }
            // This program relays nothing and answers no questions.
            | StationEvent::PacketRelayed(_)
            | StationEvent::DigipeaterFull(_)
            | StationEvent::QueryAnswered { .. } => {}
        }
    }

    /// Show what has become of a message of this program.
    fn finish_message(&mut self, id: &MessageId, state: AprsMessageState, word: &str) {
        if let Some(message) = self
            .aprs_messages
            .iter_mut()
            .find(|message| message.message_id == *id)
        {
            message.state = state;
        }
        self.status_message = Some(format!("Message {id} {word}"));
    }

    /// Replace what is known about a station.
    fn update_station(&mut self, station: StationEntry) {
        self.aprs_stations
            .retain(|known| known.address() != station.address());
        self.aprs_stations.push(station);
        self.sort_aprs_stations();
    }

    /// Put the station that was heard last first, and drop the oldest ones.
    fn sort_aprs_stations(&mut self) {
        self.aprs_stations
            .sort_by_key(|station| std::cmp::Reverse(station.last_heard()));
        self.aprs_stations.truncate(APRS_STATION_CAPACITY);
        self.aprs_station_index = self
            .aprs_station_index
            .min(self.aprs_stations.len().saturating_sub(1));
    }

    fn toggle_gps(&mut self) {
        let Some(current) = self.observed(self.state.gps_settings) else {
            return;
        };
        let next = !current.enabled();
        let settings = current.with_enabled(next);
        self.queue_radio_command(
            crate::event::RadioCommand::SetGpsSettings(settings),
            &format!("GPS → {}", on_off(next)),
        );
    }

    fn toggle_gps_pc_output(&mut self) {
        let Some(current) = self.observed(self.state.gps_settings) else {
            return;
        };
        let next = !current.pc_output();
        let settings = current.with_pc_output(next);
        self.queue_radio_command(
            crate::event::RadioCommand::SetGpsSettings(settings),
            &format!("GPS PC output → {}", on_off(next)),
        );
    }

    fn toggle_aprs_mode(&mut self) {
        match self.aprs_mode {
            AprsMode::Inactive => {
                // The radio's own callsign is the only one that may transmit.
                let Some(callsign) = self.state.aprs_callsign.as_ref() else {
                    self.status_message = Some(
                        "APRS needs your callsign in the radio (Menu 500). Set it there.".into(),
                    );
                    return;
                };

                let source = callsign.address().clone();
                let band = match self.target_band {
                    kenwood_thd75::types::Band::A => TncDataBand::A,
                    kenwood_thd75::types::Band::B => TncDataBand::B,
                };
                self.queue_radio_command(
                    crate::event::RadioCommand::EnterAprs { band, source },
                    &format!("APRS on {band}"),
                );
            }
            AprsMode::Active => {
                self.queue_radio_command(crate::event::RadioCommand::ExitAprs, "End of APRS");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use aprs::{
        AprsData, DirectMessageAddressee, MessageId, MessageText, StationEntry, StationList,
    };
    use ax25_codec::{Ax25Address, DigipeaterPath};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use kenwood_thd75::types::{
        FrontPanelPfFunction, GpsSettings, LinkedVolumeLevel, StoredFrontPanelPfAssignment,
        TncDataBand,
    };
    use tokio::sync::mpsc::Receiver;

    use super::{
        App, AprsMode, InputMode, MainView, McpState, MemoryImage, Message, Pane, RadioState,
        SettingRow, cat_settings, next_linked_volume, next_pf_key,
    };
    use crate::event::{RadioCommand, command_channel};
    use crate::settings_edit::SettingsEdit;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn opening_the_dstar_page_sends_nothing() {
        let (mut app, mut commands) = command_app();
        for _ in 0..2 {
            press(&mut app, KeyCode::Char('d'));
        }
        assert_eq!(app.main_view, MainView::Dstar, "the page is open");
        assert!(commands.try_recv().is_err(), "the page queued a command");
    }

    #[test]
    fn linked_volume_steps_across_link_and_fixed_levels_and_saturates() -> TestResult {
        let level_1 = LinkedVolumeLevel::fixed(1)?;
        let level_7 = LinkedVolumeLevel::fixed(7)?;

        assert_eq!(
            next_linked_volume(LinkedVolumeLevel::VOLUME_LINK, 1)?,
            level_1
        );
        assert_eq!(
            next_linked_volume(level_1, -1)?,
            LinkedVolumeLevel::VOLUME_LINK
        );
        assert_eq!(next_linked_volume(level_7, 1)?, level_7);
        assert_eq!(
            next_linked_volume(LinkedVolumeLevel::VOLUME_LINK, -1)?,
            LinkedVolumeLevel::VOLUME_LINK
        );
        Ok(())
    }

    #[test]
    fn pf_key_step_refuses_to_invent_an_assignment_for_off_menu_bytes() {
        for raw in [31, 0xFF] {
            assert_eq!(
                next_pf_key(StoredFrontPanelPfAssignment::from(raw), 1),
                None
            );
            assert_eq!(
                next_pf_key(StoredFrontPanelPfAssignment::from(raw), -1),
                None
            );
        }

        assert_eq!(
            next_pf_key(
                StoredFrontPanelPfAssignment::Official(FrontPanelPfFunction::VoiceMessage4),
                1,
            ),
            Some(FrontPanelPfFunction::VoiceGuidance)
        );
    }

    fn mcp_failure() -> crate::radio_task::McpFailure {
        crate::radio_task::McpFailure::Read(std::sync::Arc::new(
            kenwood_thd75::Error::CatRecoveryRequired,
        ))
    }

    /// Failed reads and uncertain writes retain the last confirmed image.
    #[test]
    fn mcp_error_preserves_a_loaded_image() -> TestResult {
        let mut app = App::with_cache_path(String::new(), None);
        let raw = vec![0u8; 500_480];
        assert!(app.update(Message::McpReadComplete(raw)));
        assert!(
            matches!(app.mcp, McpState::Loaded { .. }),
            "precondition: the image is loaded"
        );

        assert!(app.update(Message::McpError(mcp_failure())));
        assert!(
            matches!(app.mcp, McpState::Loaded { .. }),
            "a failed MCP write must not destroy the cached image"
        );

        let image = MemoryImage::from_raw(vec![0; 500_480])?;
        let edit = Box::new(
            SettingsEdit::stage(&image, |writer| writer.set_key_beep(true))?
                .ok_or("missing edit")?,
        );
        app.mcp = McpState::Writing {
            page: 12,
            total: 100,
            image,
            edit,
        };
        assert!(app.update(Message::McpError(mcp_failure())));
        assert!(
            matches!(
                app.mcp,
                McpState::Loaded {
                    requires_refresh: true,
                    ..
                }
            ),
            "a real in-flight write failure must restore the retained image"
        );

        // An error without a retained image leaves the browser idle.
        let mut fresh = App::with_cache_path(String::new(), None);
        assert!(fresh.update(Message::McpError(mcp_failure())));
        assert!(
            matches!(fresh.mcp, McpState::Idle),
            "without a loaded image, an MCP error resets to Idle"
        );
        Ok(())
    }

    #[test]
    fn mcp_write_completion_restores_loaded_state_without_reconnect() -> TestResult {
        let mut app = App::with_cache_path(String::new(), None);
        app.connected = true;
        let image = MemoryImage::from_raw(vec![0; 500_480])?;
        let edit = Box::new(
            SettingsEdit::stage(&image, |writer| writer.set_key_beep(true))?
                .ok_or("missing edit")?,
        );
        app.mcp = McpState::Writing {
            page: 100,
            total: 100,
            image,
            edit: edit.clone(),
        };

        assert!(app.update(Message::McpSettingApplied(edit)));
        let McpState::Loaded {
            ref image,
            requires_refresh,
        } = app.mcp
        else {
            return Err("completed write must restore the loaded image".into());
        };
        assert!(!requires_refresh, "verified write needs no refresh");
        assert!(image.settings().key_beep()?);
        assert!(app.connected, "successful MCP recovery must stay connected");
        assert_eq!(
            app.status_message.as_deref(),
            Some("Setting written and read back. It is not stored on this computer.")
        );
        Ok(())
    }

    #[test]
    fn failed_replacement_read_retains_confirmed_snapshot() -> TestResult {
        let (mut app, mut commands) = command_app();
        assert!(app.update(Message::McpReadComplete(vec![0x5A; 500_480])));
        app.main_view = MainView::Mcp;
        press(&mut app, KeyCode::Char('r'));
        assert!(matches!(commands.try_recv()?, RadioCommand::ReadMemory));
        assert!(app.update(Message::McpReadComplete(vec![0; 3])));
        let McpState::Loaded {
            image,
            requires_refresh,
        } = app.mcp
        else {
            return Err("failed read lost confirmed image".into());
        };
        assert!(requires_refresh);
        assert_eq!(image.as_raw().first(), Some(&0x5A));
        Ok(())
    }

    /// A poll that carries empty static fields must not erase what the
    /// radio reported once at connect. Firmware version and radio type
    /// are read a single time; the periodic poll leaves them blank, so
    /// a naive `self.state = state` blanks the header on every tick.
    #[test]
    fn radio_update_preserves_only_connect_metadata_and_clears_unavailable_observations()
    -> TestResult {
        let mut app = App::with_cache_path(String::new(), None);
        assert!(app.update(Message::RadioIdentity {
            firmware_version: Some(kenwood_thd75::FirmwareIdentity::new("1.03")?),
            radio_type: "TH-D75A".to_owned()
        }));
        let initial = RadioState {
            dstar_slot: Some(kenwood_thd75::types::DstarSlot::new(1)?),
            ..RadioState::default()
        };
        assert!(app.update(Message::RadioUpdate(initial)));

        // A routine poll: no firmware, no radio type, no D-STAR fields.
        assert!(app.update(Message::RadioUpdate(RadioState::default())));

        assert_eq!(
            app.state.firmware_version,
            Some(kenwood_thd75::FirmwareIdentity::new("1.03")?),
            "firmware version must survive a poll that omits it"
        );
        assert_eq!(
            app.state.radio_type, "TH-D75A",
            "radio type must survive a poll that omits it"
        );
        assert!(
            app.state.dstar_slot.is_none(),
            "a failed read kept the old slot"
        );
        assert!(app.connected, "a RadioUpdate marks the link connected");
        Ok(())
    }

    /// A poll that DOES carry a value must overwrite the old one:
    /// the preservation above must not become a write-once latch.
    #[test]
    fn radio_update_overwrites_fields_the_poll_provides() -> TestResult {
        let mut app = App::with_cache_path(String::new(), None);
        for slot in [1, 2] {
            let slot = Some(kenwood_thd75::types::DstarSlot::new(slot)?);
            assert!(app.update(Message::RadioUpdate(RadioState {
                dstar_slot: slot,
                ..RadioState::default()
            })));
            assert_eq!(app.state.dstar_slot, slot, "the poll has a new slot");
        }
        Ok(())
    }

    fn command_app() -> (App, Receiver<RadioCommand>) {
        let (feedback, _feedback_rx) = tokio::sync::mpsc::unbounded_channel();
        let (tx, rx) = command_channel(feedback);
        let mut app = App::with_cache_path(String::new(), None);
        app.cmd_tx = Some(tx);
        (app, rx)
    }

    #[test]
    fn a_key_says_whether_its_command_reached_the_radio_task() -> TestResult {
        let (mut app, mut commands) = command_app();
        app.focus = Pane::BandA;
        press(&mut app, KeyCode::Char('k'));
        assert!(matches!(commands.try_recv()?, RadioCommand::FreqUp(_)));
        assert_eq!(
            app.status_message.as_deref(),
            Some("Band A frequency step up: waiting for the radio")
        );

        drop(commands);
        press(&mut app, KeyCode::Char('k'));
        let rejected = app
            .status_message
            .as_deref()
            .ok_or("missing rejection status")?;
        assert!(rejected.contains("not sent"), "{rejected}");
        assert!(rejected.contains("closed"), "{rejected}");

        app.cmd_tx = None;
        press(&mut app, KeyCode::Char('k'));
        let unavailable = app
            .status_message
            .as_deref()
            .ok_or("missing unavailable status")?;
        assert!(unavailable.contains("not sent"), "{unavailable}");
        assert!(unavailable.contains("no connection"), "{unavailable}");
        Ok(())
    }

    #[test]
    fn full_or_rejected_setting_queue_never_commits_the_candidate() -> TestResult {
        let (mut app, mut commands) = command_app();
        let image =
            MemoryImage::from_raw(vec![0; kenwood_thd75::protocol::programming::TOTAL_SIZE])?;
        let edit = SettingsEdit::stage(&image, |writer| writer.set_key_beep(true))?
            .ok_or("missing edit")?;
        app.mcp = McpState::Loaded {
            image,
            requires_refresh: false,
        };
        let sender = app.cmd_tx.as_ref().ok_or("missing command sender")?.clone();
        while sender
            .send(RadioCommand::FreqUp(kenwood_thd75::types::Band::A))
            .is_ok()
        {}
        app.queue_setting_edit(edit.clone(), "Key beep");
        let McpState::Loaded { ref image, .. } = app.mcp else {
            return Err("rejected queue changed MCP state".into());
        };
        assert!(
            !image.settings().key_beep()?,
            "unaccepted write changed displayed value"
        );
        while commands.try_recv().is_ok() {}
        app.queue_setting_edit(edit, "Key beep");
        assert!(
            !app.confirmed_image()
                .ok_or("pending write hid confirmed image")?
                .settings()
                .key_beep()?,
            "pending write changed displayed snapshot"
        );
        let RadioCommand::ApplySetting(pending) = commands.try_recv()? else {
            return Err("missing setting command".into());
        };
        assert!(app.update(Message::CommandRejected {
            command: RadioCommand::ApplySetting(pending),
            reason: crate::event::CommandRejection::AprsActive
        }));
        let McpState::Loaded {
            ref image,
            requires_refresh,
        } = app.mcp
        else {
            return Err("worker rejection lost MCP image".into());
        };
        assert!(!requires_refresh);
        assert!(
            !image.settings().key_beep()?,
            "worker rejection committed a candidate"
        );
        Ok(())
    }

    #[test]
    fn missing_observations_and_blind_image_shortcut_never_queue_writes() -> TestResult {
        let (mut app, mut commands) = command_app();
        for pane in [Pane::BandA, Pane::BandB] {
            app.focus = pane;
            for key in ['p', 't', '[', ']'] {
                press(&mut app, KeyCode::Char(key));
            }
        }
        app.main_view = MainView::SettingsCat;
        for target in [
            SettingRow::Bluetooth,
            SettingRow::VoxEnabled,
            SettingRow::AttenuatorA,
            SettingRow::AttenuatorB,
            SettingRow::DualBand,
        ] {
            app.settings_cat_index = cat_settings()
                .iter()
                .position(|row| *row == target)
                .ok_or("missing CAT row")?;
            app.toggle_setting();
        }
        app.main_view = MainView::Mcp;
        press(&mut app, KeyCode::Char('w'));
        app.main_view = MainView::Aprs;
        app.focus = Pane::Main;
        app.aprs_mode = AprsMode::Active;
        press(&mut app, KeyCode::Char('b'));
        assert!(
            commands.try_recv().is_err(),
            "unavailable state or unsupported shortcut queued radio I/O"
        );
        Ok(())
    }

    #[test]
    fn aprs_display_history_and_station_rows_stay_bounded() -> TestResult {
        let mut app = App::with_cache_path(String::new(), None);
        for index in 0..=super::APRS_HISTORY_CAPACITY {
            assert!(app.update(Message::AprsMessageQueued {
                addressee: DirectMessageAddressee::new("W1AW")?,
                text: MessageText::new("fixture")?,
                message_id: MessageId::new(&index.to_string())?,
            }));
        }
        assert_eq!(app.aprs_messages.len(), 128);
        assert_eq!(
            app.aprs_messages
                .first()
                .map(|message| message.message_id.as_str()),
            Some("1")
        );
        let now = std::time::Instant::now();
        for index in 0..=super::APRS_STATION_CAPACITY {
            let heard_at = now
                .checked_add(std::time::Duration::from_millis(u64::try_from(index)?))
                .ok_or("fixture clock overflow")?;
            app.update_station(heard(&format!("W{index}"), heard_at)?);
        }
        assert_eq!(app.aprs_stations.len(), 256);
        assert!(
            !app.aprs_stations
                .iter()
                .any(|station| station.address().callsign == "W0"),
            "oldest station was retained over a newer observation"
        );
        Ok(())
    }

    /// `McpProgress` must not mistake a write for a read: while a write
    /// is in flight, progress ticks stay `Writing` (the UI otherwise
    /// reports "Reading page N/M" during a write).
    #[test]
    fn mcp_progress_does_not_downgrade_a_write_to_a_read() -> TestResult {
        let mut app = App::with_cache_path(String::new(), None);
        let image = MemoryImage::from_raw(vec![0; 500_480])?;
        let edit = Box::new(
            SettingsEdit::stage(&image, |writer| writer.set_key_beep(true))?
                .ok_or("missing edit")?,
        );
        app.mcp = McpState::Writing {
            page: 0,
            total: 100,
            image,
            edit,
        };

        assert!(app.update(Message::McpProgress {
            page: 5,
            total: 100,
        }));
        assert!(
            matches!(app.mcp, McpState::Writing { page: 5, .. }),
            "progress during a write must stay Writing, got {:?}",
            app.mcp
        );

        let mut reader = App::with_cache_path(String::new(), None);
        reader.mcp = McpState::Reading {
            page: 0,
            total: 100,
            cached: None,
        };
        assert!(reader.update(Message::McpProgress {
            page: 3,
            total: 100,
        }));
        assert!(
            matches!(reader.mcp, McpState::Reading { page: 3, .. }),
            "progress with no write in flight is a read, got {:?}",
            reader.mcp
        );
        Ok(())
    }

    /// Connection-state messages drive the `connected` flag both ways.
    #[test]
    fn disconnect_and_reconnect_toggle_the_connected_flag() {
        let mut app = App::with_cache_path(String::new(), None);
        assert!(app.update(Message::RadioUpdate(RadioState::default())));
        assert!(app.connected);

        assert!(app.update(Message::Disconnected));
        assert!(!app.connected, "Disconnected clears the connected flag");

        assert!(app.update(Message::Reconnected("replacement".into())));
        assert!(app.connected, "Reconnected sets it again");
    }

    #[test]
    fn mode_recovery_failures_never_claim_that_cat_polling_resumed() -> TestResult {
        let mut app = App::with_cache_path(String::new(), None);
        app.connected = true;
        assert!(app.update(Message::AprsStarted {
            band: TncDataBand::A,
            local: Ax25Address::new("N0CALL", 9)?,
        }));
        assert!(app.update(Message::AprsRecoveryFailed("identity proof failed".into())));
        assert_eq!(app.aprs_mode, AprsMode::Inactive);
        assert!(!app.connected);
        let aprs_status = app.status_message.as_deref().unwrap_or_default();
        assert!(
            aprs_status.contains("the radio may not take commands"),
            "{aprs_status}"
        );
        Ok(())
    }

    /// A station that sent one status report.
    fn heard(
        callsign: &str,
        at: std::time::Instant,
    ) -> Result<StationEntry, Box<dyn std::error::Error>> {
        let address = Ax25Address::new(callsign, 0)?;
        let mut stations = StationList::new(std::num::NonZeroUsize::MIN, std::time::Duration::MAX);
        let station = stations.update(
            &address,
            &AprsData::from_bytes(b">On the air")?,
            &DigipeaterPath::empty(),
            at,
        );
        Ok(station.clone())
    }

    fn aprs_compose_app() -> Result<(App, Receiver<RadioCommand>), Box<dyn std::error::Error>> {
        let (mut app, rx) = command_app();
        app.aprs_compose = Some(String::new());
        app.update_station(heard("W1AW", std::time::Instant::now())?);
        Ok((app, rx))
    }

    #[test]
    fn aprs_compose_emits_validated_message_values() -> TestResult {
        let (mut app, mut rx) = aprs_compose_app()?;
        type_str(&mut app, "Hello");
        press(&mut app, KeyCode::Enter);

        match rx.try_recv()? {
            RadioCommand::SendAprsMessage { addressee, text } => {
                assert_eq!(addressee.as_str(), "W1AW");
                assert_eq!(text.as_str(), "Hello");
                Ok(())
            }
            other => Err(format!("expected SendAprsMessage, got {other:?}").into()),
        }
    }

    #[test]
    fn aprs_compose_rejects_unrepresentable_text_before_radio_task() -> TestResult {
        let (mut app, mut rx) = aprs_compose_app()?;
        type_str(&mut app, "reserved | telemetry delimiter");
        press(&mut app, KeyCode::Enter);

        assert!(
            rx.try_recv().is_err(),
            "invalid text emitted a radio command"
        );
        let status = app.status_message.ok_or("expected validation status")?;
        assert!(status.contains("cannot be an APRS message"), "{status}");
        Ok(())
    }

    #[test]
    fn vox_delay_adjust_clamps_to_the_lib_maximum_and_reports_only_sent_values() -> TestResult {
        use kenwood_thd75::types::VoxDelay;

        let (mut app, mut rx) = command_app();
        app.main_view = MainView::SettingsCat;
        app.settings_cat_index = cat_settings()
            .iter()
            .position(|row| matches!(row, SettingRow::VoxDelay))
            .ok_or("VOX delay row missing from the CAT settings table")?;
        app.state.vox_delay = Some(VoxDelay::MS_3000);

        app.adjust_setting(1);

        let sent = rx.try_recv()?;
        assert!(
            matches!(sent, RadioCommand::SetVoxDelay(delay) if delay.as_raw() == VoxDelay::MAX),
            "stepping past the top must clamp to the radio's maximum: {sent:?}"
        );
        let message = app.status_message.clone().ok_or("missing status message")?;
        assert!(
            message.contains(&VoxDelay::MAX.to_string()),
            "the status line must report the value actually sent: {message}"
        );
        Ok(())
    }

    fn app_with_gps_settings(settings: GpsSettings) -> (App, Receiver<RadioCommand>) {
        let (mut app, rx) = command_app();
        app.state.gps_settings = Some(settings);
        (app, rx)
    }

    fn assert_gps_settings(rx: &mut Receiver<RadioCommand>, expected: GpsSettings) -> TestResult {
        match rx.try_recv()? {
            RadioCommand::SetGpsSettings(actual) => {
                assert_eq!(actual, expected);
                Ok(())
            }
            other => Err(format!("expected SetGpsSettings, got {other:?}").into()),
        }
    }

    #[test]
    fn gps_shortcuts_preserve_the_other_settings_field() -> TestResult {
        let (mut gps_app, mut gps_rx) =
            app_with_gps_settings(GpsSettings::new().with_pc_output(true));
        gps_app.toggle_gps();
        assert_gps_settings(
            &mut gps_rx,
            GpsSettings::new().with_enabled(true).with_pc_output(true),
        )?;

        let (mut output_app, mut output_rx) =
            app_with_gps_settings(GpsSettings::new().with_enabled(true));
        output_app.toggle_gps_pc_output();
        assert_gps_settings(
            &mut output_rx,
            GpsSettings::new().with_enabled(true).with_pc_output(true),
        )
    }

    #[test]
    fn gps_settings_rows_preserve_the_other_settings_field() -> TestResult {
        let gps_rows = cat_settings();
        let gps_enabled_index = gps_rows
            .iter()
            .position(|row| *row == SettingRow::GpsEnabled)
            .ok_or("GPS enabled row missing")?;
        let gps_output_index = gps_rows
            .iter()
            .position(|row| *row == SettingRow::GpsPcOutput)
            .ok_or("GPS PC output row missing")?;

        let (mut gps_app, mut gps_rx) =
            app_with_gps_settings(GpsSettings::new().with_pc_output(true));
        gps_app.main_view = MainView::SettingsCat;
        gps_app.settings_cat_index = gps_enabled_index;
        gps_app.toggle_setting();
        assert_gps_settings(
            &mut gps_rx,
            GpsSettings::new().with_enabled(true).with_pc_output(true),
        )?;

        let (mut output_app, mut output_rx) =
            app_with_gps_settings(GpsSettings::new().with_enabled(true));
        output_app.main_view = MainView::SettingsCat;
        output_app.settings_cat_index = gps_output_index;
        output_app.toggle_setting();
        assert_gps_settings(
            &mut output_rx,
            GpsSettings::new().with_enabled(true).with_pc_output(true),
        )
    }

    #[test]
    fn gps_toggles_refuse_when_current_settings_are_unavailable() -> TestResult {
        let (mut app, mut rx) = command_app();

        app.toggle_gps();
        assert!(
            rx.try_recv().is_err(),
            "unknown GPS state must not emit a write"
        );
        assert_eq!(
            app.status_message.as_deref(),
            Some("The radio has not told the present value. Nothing was changed.")
        );

        app.toggle_gps_pc_output();
        assert!(
            rx.try_recv().is_err(),
            "unknown PC-output state must not emit a write"
        );

        app.main_view = MainView::SettingsCat;
        let rows = cat_settings();
        for target in [SettingRow::GpsEnabled, SettingRow::GpsPcOutput] {
            app.settings_cat_index = rows
                .iter()
                .position(|row| *row == target)
                .ok_or("GPS settings row missing")?;
            app.toggle_setting();
            assert!(
                rx.try_recv().is_err(),
                "unknown GPS settings state must not emit a write"
            );
        }
        Ok(())
    }

    fn press(app: &mut App, code: KeyCode) {
        let _render = app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn band_panes_offer_frequency_preview_without_dispatch() {
        let (mut app, mut rx) = command_app();

        for pane in [Pane::BandA, Pane::BandB] {
            app.focus = pane;
            press(&mut app, KeyCode::Char('f'));
            assert_eq!(
                app.input_mode,
                InputMode::Normal,
                "search should remain closed on {pane:?}"
            );
            assert!(
                matches!(app.sheet, Some(super::Sheet::Input { .. })),
                "no tuner on {pane:?}"
            );
            press(&mut app, KeyCode::Esc);
            assert!(
                rx.try_recv().is_err(),
                "lowercase f must not send a radio command on {pane:?}"
            );
        }
    }

    #[test]
    fn aprs_mode_refuses_to_invent_a_station_identity() {
        let (mut app, mut rx) = command_app();

        app.toggle_aprs_mode();

        assert!(
            rx.try_recv().is_err(),
            "a missing radio callsign must not start a transmitting APRS session"
        );
        assert_eq!(
            app.status_message.as_deref(),
            Some("APRS needs your callsign in the radio (Menu 500). Set it there.")
        );
    }

    #[test]
    fn aprs_mode_uses_the_live_radio_callsign() -> TestResult {
        let (mut app, mut rx) = command_app();
        app.state.aprs_callsign = Some(kenwood_thd75::types::AprsCallsign::new("N0CALL-9")?);
        app.target_band = kenwood_thd75::types::Band::B;

        app.toggle_aprs_mode();

        match rx.try_recv()? {
            RadioCommand::EnterAprs { band, source } => {
                assert_eq!(source.to_string(), "N0CALL-9", "callsign of the radio");
                assert_eq!(band, TncDataBand::B, "the band selected last");
                assert_eq!(
                    app.status_message.as_deref(),
                    Some("APRS on Band B: waiting for the radio")
                );
                Ok(())
            }
            other => Err(format!("expected EnterAprs, got {other:?}").into()),
        }
    }

    fn type_str(app: &mut App, s: &str) {
        for c in s.chars() {
            press(app, KeyCode::Char(c));
        }
    }
}
