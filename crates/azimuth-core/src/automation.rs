//! The session with the radio: one task that has the connection, and the calls
//! that reach it.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, MutexGuard};

use ax25_codec::Ax25Packet;
use kenwood_schema::DecodedFieldValue;
use kenwood_thd75::error::Error as RadioError;
use kenwood_thd75::memory::{MCP_D75_MENU_FIELDS, MenuField, PatchSet, menu_field};
use kenwood_thd75::protocol::programming::PAGE_SIZE;
use kenwood_thd75::radio::Radio;
use kenwood_thd75::radio::automation::{
    AutomationAbi, AutomationSession, AutomationSnapshot, FrontPanelKey as RadioFrontPanelKey,
    GuardedKeyError, GuardedKeyOutcomeKind,
};
use kenwood_thd75::radio::kiss::KissSession;
use kenwood_thd75::radio::menu::MenuFieldSnapshot;
use kenwood_thd75::radio::programming::{
    McpPage, McpPageExchange, McpPageExchangeError, McpPageExchangeOperationError, McpStop,
    WritableMcpPage,
};
use kenwood_thd75::recovery::RecoveryError;
use kenwood_thd75::screen::{SCREEN_HEIGHT, SCREEN_WIDTH};
use kenwood_thd75::types::{
    FirmwareIdentity, SerialNumber, TncDataBand as RadioTncDataBand, TncMode, TncState,
};
use kenwood_transport::Transport as RadioTransport;
use kiss_link::PacketPort;
use tokio::sync::{mpsc, oneshot, watch};

use crate::aprs::{
    AprsActivityRecord, AprsActivityStore, AprsConfiguration, AprsKissInterface,
    AprsOperationalSnapshot, AprsSessionConfig, AprsSessionStatus, AprsStartAuthority,
};
use crate::catalog::{SettingChange, SettingValue, build_patch_plan, validate_changes};
use crate::changes::{self, ChangeDecision, ChangeFiles, ChangeKind, ChangeResult, PendingChange};
use crate::dashboard::DashboardSession;
use crate::early_end::{EarlyEnd, TransferError};
use crate::editor::{MemoryBook, MemoryPreview, MemoryRequest};
use crate::firmware::{UnsupportedFirmware, read_identity, require_firmware};
use crate::identifiers::{ScreenLeaseId, SettingSnapshotId};
use crate::if_dsp_radio::{
    EngageIfDspError, IF_CENTER_HZ, SavedIfDspRadioState, engage_if_dsp_session,
    restore_if_dsp_radio, restore_if_dsp_session, retune_if_dsp_session,
};
use crate::terminal_mode::{
    AprsCurrentModeRecoveryError, AprsCurrentModeRecoveryResult, DvGatewayCatDisableError,
    DvGatewayCatDisableResult, RecoveryCancellation, disable_dv_gateway_over_cat,
    recover_aprs_current_mode_over_cat,
};
use crate::transport::{ByteTransport, SwiftByteTransport};
use crate::tuning::{VfoAction, VfoReport, VfoRequest, VfoState};

/// What the radio reported when the session began: its serial number, its
/// firmware version, and the automation in the firmware.
///
/// The automation is the part of firmware `1.03.AZM` that sends the screen and
/// presses keys for a program.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AutomationAbiRecord {
    /// Version of the automation. `1.03.AZM` reports 3.
    version: u8,
    /// Bit mask of its functions. `1.03.AZM` reports `0x7F`.
    features: u8,
    /// Highest key number that the radio takes.
    max_key: u8,
    /// Highest key event that the radio takes: 0 press, 1 release, 2 repeat.
    max_phase: u8,
    /// Serial number that the radio gave (CAT `AE`).
    radio_serial_number: String,
    /// Firmware version that the radio gave (CAT `FV`), such as `1.03.AZM`.
    firmware: String,
}

impl AutomationAbiRecord {
    /// Return the version of the automation. `1.03.AZM` reports 3.
    #[must_use]
    pub const fn version(&self) -> u8 {
        self.version
    }
    /// Return the bit mask of its functions. `1.03.AZM` reports `0x7F`.
    #[must_use]
    pub const fn features(&self) -> u8 {
        self.features
    }
    /// Return the highest key number that the radio takes.
    #[must_use]
    pub const fn max_key(&self) -> u8 {
        self.max_key
    }
    /// Return the highest key event that the radio takes: 0 press, 1 release, 2
    /// repeat.
    #[must_use]
    pub const fn max_phase(&self) -> u8 {
        self.max_phase
    }
    /// Return the serial number that the radio gave (CAT `AE`).
    #[must_use]
    pub fn radio_serial_number(&self) -> &str {
        &self.radio_serial_number
    }
    /// Return the firmware version that the radio gave (CAT `FV`), such as
    /// `1.03.AZM`.
    #[must_use]
    pub fn firmware(&self) -> &str {
        &self.firmware
    }

    fn new(automation: AutomationAbi, serial: &SerialNumber, firmware: &FirmwareIdentity) -> Self {
        Self {
            version: automation.version(),
            features: automation.features(),
            max_key: automation.max_key(),
            max_phase: automation.max_phase(),
            radio_serial_number: serial.to_string(),
            firmware: firmware.as_str().to_owned(),
        }
    }
}

/// A key that the firmware can press: one of the radio, or a PF key of a
/// microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FrontPanelKey {
    /// Mode key.
    Mode,
    /// Menu key.
    Menu,
    /// A/B key.
    Ab,
    /// Function key.
    Function,
    /// Monitor key.
    Monitor,
    /// Direction pad up.
    Up,
    /// Direction pad down.
    Down,
    /// Direction pad left.
    Left,
    /// Direction pad right.
    Right,
    /// Enter key.
    Enter,
    /// Mark or keypad 0.
    Mark0,
    /// VFO or keypad 1.
    Vfo1,
    /// Memory recall or keypad 2.
    Mr2,
    /// Call or keypad 3.
    Call3,
    /// Message or keypad 4.
    Msg4,
    /// List or keypad 5.
    List5,
    /// Beacon or keypad 6.
    Beacon6,
    /// Reverse or keypad 7.
    Reverse7,
    /// Tone or keypad 8.
    Tone8,
    /// Front PF1 or keypad 9.
    Pf1_9,
    /// MHz or keypad star.
    MhzStar,
    /// Front PF2 or keypad hash.
    Pf2Hash,
    /// Microphone PF1.
    MicPf1,
    /// Microphone PF2.
    MicPf2,
    /// Microphone PF3.
    MicPf3,
}

impl From<FrontPanelKey> for RadioFrontPanelKey {
    fn from(value: FrontPanelKey) -> Self {
        match value {
            FrontPanelKey::Mode => Self::Mode,
            FrontPanelKey::Menu => Self::Menu,
            FrontPanelKey::Ab => Self::Ab,
            FrontPanelKey::Function => Self::Function,
            FrontPanelKey::Monitor => Self::Monitor,
            FrontPanelKey::Up => Self::Up,
            FrontPanelKey::Down => Self::Down,
            FrontPanelKey::Left => Self::Left,
            FrontPanelKey::Right => Self::Right,
            FrontPanelKey::Enter => Self::Enter,
            FrontPanelKey::Mark0 => Self::Mark0,
            FrontPanelKey::Vfo1 => Self::Vfo1,
            FrontPanelKey::Mr2 => Self::Mr2,
            FrontPanelKey::Call3 => Self::Call3,
            FrontPanelKey::Msg4 => Self::Msg4,
            FrontPanelKey::List5 => Self::List5,
            FrontPanelKey::Beacon6 => Self::Beacon6,
            FrontPanelKey::Reverse7 => Self::Reverse7,
            FrontPanelKey::Tone8 => Self::Tone8,
            FrontPanelKey::Pf1_9 => Self::Pf1_9,
            FrontPanelKey::MhzStar => Self::MhzStar,
            FrontPanelKey::Pf2Hash => Self::Pf2Hash,
            FrontPanelKey::MicPf1 => Self::MicPf1,
            FrontPanelKey::MicPf2 => Self::MicPf2,
            FrontPanelKey::MicPf3 => Self::MicPf3,
        }
    }
}

/// A picture of the radio's screen, 240 by 180 pixels.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RemoteScreenFrame {
    /// Number of the picture, for [`AutomationController::guarded_tap`].
    lease_id: ScreenLeaseId,
    /// Width in pixels, always 240.
    width: u32,
    /// Height in pixels, always 180.
    height: u32,
    /// Bytes in a row of `rgba8888`, always 960.
    row_bytes: u32,
    /// Pixels as the radio sends them: RGB565, low byte first, top row first.
    rgb565_le: Vec<u8>,
    /// The same pixels as RGBA with 8 bits each, opaque, top row first.
    rgba8888: Vec<u8>,
    /// Count of pictures that the firmware has published.
    generation: u32,
    /// CRC-32 (IEEE) of `rgb565_le`, the same as the one that the radio sent.
    crc32: u32,
    /// Count of key and picture commands that the firmware has done.
    command_count: u32,
    /// Counter of the firmware that is even while the picture is whole.
    seqlock: u32,
}

impl RemoteScreenFrame {
    /// Return the number of the picture, for [`AutomationController::guarded_tap`].
    #[must_use]
    pub const fn lease_id(&self) -> ScreenLeaseId {
        self.lease_id
    }
    /// Return the width in pixels, always 240.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }
    /// Return the height in pixels, always 180.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }
    /// Return the bytes in a row of [`Self::rgba8888`], always 960.
    #[must_use]
    pub const fn row_bytes(&self) -> u32 {
        self.row_bytes
    }
    /// Return the pixels as the radio sends them: RGB565, low byte first, top row
    /// first.
    #[must_use]
    pub fn rgb565_le(&self) -> &[u8] {
        &self.rgb565_le
    }
    /// Return the same pixels as RGBA with 8 bits each, opaque, top row first.
    #[must_use]
    pub fn rgba8888(&self) -> &[u8] {
        &self.rgba8888
    }
    /// Return the count of pictures that the firmware has published.
    #[must_use]
    pub const fn generation(&self) -> u32 {
        self.generation
    }
    /// Return the CRC-32 (IEEE) of [`Self::rgb565_le`], the same as the one that
    /// the radio sent.
    #[must_use]
    pub const fn crc32(&self) -> u32 {
        self.crc32
    }
    /// Return the count of key and picture commands that the firmware has done.
    #[must_use]
    pub const fn command_count(&self) -> u32 {
        self.command_count
    }
    /// Return the counter of the firmware that is even while the picture is whole.
    #[must_use]
    pub const fn seqlock(&self) -> u32 {
        self.seqlock
    }
}

/// What became of a key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum GuardedTapDisposition {
    /// The screen was still that of the picture. The key was pressed and released.
    Dispatched,
    /// The screen had changed. No key was pressed.
    ContextChanged,
    /// The key was pressed and released, but later than 1.5 seconds after the call.
    DispatchedAfterDeadline,
}

impl GuardedTapDisposition {
    const fn label(self) -> &'static str {
        match self {
            Self::Dispatched => "the key was pressed",
            Self::ContextChanged => "the screen had changed and no key was pressed",
            Self::DispatchedAfterDeadline => "the key was pressed too late",
        }
    }
}

/// What became of a key press, and the screen after it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GuardedTapResult {
    /// Whether the key was pressed.
    pub disposition: GuardedTapDisposition,
    /// A new picture, taken afterwards.
    pub screen: RemoteScreenFrame,
}

/// A setting and its value in the radio.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingValueRecord {
    /// Identifier of the setting, such as `radio.Beep`.
    pub setting_id: String,
    /// Value as the radio stores it.
    pub value: SettingValue,
}

/// Setting values that were read together.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingReadResult {
    /// Number of the set, for a [`SettingChange`].
    pub snapshot_id: SettingSnapshotId,
    /// One value for each setting that was asked for.
    pub values: Vec<SettingValueRecord>,
}

/// Whether a change was needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SettingChangeOutcome {
    /// The new value was written and read back.
    Applied,
    /// The setting had the wanted value already.
    AlreadyCurrent,
}

/// What became of one change.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingChangeResult {
    /// Identifier of the setting.
    pub setting_id: String,
    /// Whether the change was needed.
    pub outcome: SettingChangeOutcome,
    /// Value that the radio has now.
    pub value: SettingValue,
}

/// What [`AutomationController::apply_setting_changes`] did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingApplyReport {
    /// Number of the set that the changes named. It cannot be used again.
    pub previous_snapshot_id: SettingSnapshotId,
    /// Numbers of the memory pages that were written and read back.
    pub pages_written: Vec<u16>,
    /// One result for each change, in the order of the call.
    pub changes: Vec<SettingChangeResult>,
    /// All settings of the old set, read again after the write, as a new set.
    pub refreshed_values: SettingReadResult,
}

/// Whether the radio is set up for IF-DSP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum IfDspRadioPhase {
    /// The radio has its own settings.
    Inactive,
    /// Band B sends its intermediate frequency (IF) over USB audio.
    Active,
    /// Settings of the radio are still changed and could not be put back. Call
    /// [`AutomationController::restore_if_dsp`] again.
    NeedsRestoration,
}

/// State of the radio for IF-DSP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct IfDspRadioStatus {
    /// Whether the radio is set up.
    pub phase: IfDspRadioPhase,
    /// Receive frequency of Band B in hertz, in the phase `Active` only.
    pub band_b_frequency_hz: Option<u32>,
    /// Where the receive frequency lies in the audio stream: 12,000 Hz.
    pub if_center_hz: u32,
}

impl IfDspRadioStatus {
    const fn inactive() -> Self {
        Self {
            phase: IfDspRadioPhase::Inactive,
            band_b_frequency_hz: None,
            if_center_hz: IF_CENTER_HZ,
        }
    }

    const fn active(frequency_hz: u32) -> Self {
        Self {
            phase: IfDspRadioPhase::Active,
            band_b_frequency_hz: Some(frequency_hz),
            if_center_hz: IF_CENTER_HZ,
        }
    }

    const fn needs_restoration() -> Self {
        Self {
            phase: IfDspRadioPhase::NeedsRestoration,
            band_b_frequency_hz: None,
            if_center_hz: IF_CENTER_HZ,
        }
    }
}

/// How far a write of settings came before it failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SettingApplyPhase {
    /// The check of model and firmware. Nothing was written.
    Preflight,
    /// Comparing, writing or reading back pages, or ending the programming mode.
    Exchange,
    /// Everything was written and read back. Reading the values again failed, or
    /// [`AutomationController::close`] prevented it.
    LiveRefresh,
    /// The values were read again, but could not be decoded.
    LiveDecode,
    /// The values were read again and are not the wanted ones.
    LiveVerification,
}

/// Why a call of [`AutomationController`] failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum AutomationError {
    /// The directory for recovery files is wrong, or the record of an unfinished
    /// change cannot be read, deleted or reversed.
    #[error("Recovery file: {detail}")]
    Journal {
        /// What went wrong.
        detail: String,
    },
    /// The dashboard failed, or it runs and has to be stopped before this call.
    #[error("Live dashboard: {detail}")]
    Dashboard {
        /// What went wrong, or what to do first.
        detail: String,
    },
    /// A memory is wrong, the radio or its memories are not those that were read,
    /// or the transfer failed.
    #[error("Memory operation failed: {detail}")]
    ChannelOperation {
        /// What went wrong. Names the pages that can have been written.
        detail: String,
    },
    /// A frequency is wrong, the radio is not in the state that tuning needs, or
    /// the exchange failed.
    #[error("VFO operation failed: {detail}")]
    VfoOperation {
        /// What went wrong.
        detail: String,
    },
    /// [`AutomationController::connect`] failed: no answer, another model, or a
    /// failed check of the automation.
    #[error("could not start a session with the radio: {detail}")]
    AutomationQualification {
        /// Which check failed.
        detail: String,
    },
    /// [`AutomationController::connect`] failed: Azimuth does not work with the
    /// firmware of the radio.
    #[error(transparent)]
    UnsupportedFirmware {
        /// The firmware.
        firmware: UnsupportedFirmware,
    },
    /// The radio could not be put back or checked after the call. The session has
    /// ended.
    #[error(
        "after {operation}, the radio could not be checked: {detail}{}",
        .completed.then_some("; the call itself succeeded").unwrap_or_default()
    )]
    AutomationRestoration {
        /// What the call did, in words that fit after "after".
        operation: String,
        /// Whether the call itself succeeded. What it wrote is in the radio.
        completed: bool,
        /// What went wrong, then the error of the call itself.
        detail: String,
    },
    /// The session has ended before this call began. Nothing was sent for it.
    /// Connect again.
    #[error("the session has ended; connect again")]
    ControllerClosed,
    /// [`AutomationController::end_early`] ended the call, or
    /// [`AutomationController::close`] did it because the call only read. The radio
    /// has left programming mode.
    #[error("the app ended the transfer early, after {} page writes", .changed_pages.len())]
    EndedEarly {
        /// Numbers of the memory pages that were changed, in the order of the
        /// writes. None is half written.
        changed_pages: Vec<u16>,
    },
    /// This library made a mistake. What became of the call is not known. Close the
    /// session and connect again.
    #[error("internal error: {detail}")]
    Internal {
        /// What went wrong.
        detail: String,
    },
    /// The radio did not send a whole picture.
    #[error("screen capture failed: {detail}")]
    ScreenCapture {
        /// What went wrong.
        detail: String,
    },
    /// There is no picture that can be used for a key press. Take one first.
    #[error("take a new picture of the screen before pressing a key")]
    ScreenLeaseUnavailable,
    /// The numbers for pictures, sets of values or APRS have come to their end.
    /// Connect again.
    #[error("the numbers of this session are used up; close it and connect again")]
    IdentifierExhausted,
    /// The call names an older picture. No key was pressed.
    #[error("picture {received} is not the latest one, which is {expected}; no key was pressed")]
    ScreenLeaseStale {
        /// Number of the latest picture, which can still be used.
        expected: ScreenLeaseId,
        /// Number that the call gave.
        received: ScreenLeaseId,
    },
    /// The exchange for a key press failed. Whether the key was pressed is not
    /// known.
    #[error("key press failed: {detail}")]
    GuardedInput {
        /// What went wrong.
        detail: String,
    },
    /// The key press has an outcome, but the picture after it failed.
    #[error("{disposition}, but the screen could not be read afterwards: {detail}")]
    PostTapCapture {
        /// What became of the key press, in words.
        disposition: String,
        /// Why there is no picture.
        detail: String,
    },
    /// An identifier is unknown or given twice, or values could not be read or
    /// decoded.
    #[error("setting read failed: {detail}")]
    SettingsRead {
        /// What went wrong.
        detail: String,
    },
    /// A change is wrong, or the changes do not fit together. Nothing was sent.
    #[error("the setting changes are not valid: {detail}")]
    InvalidSettingsPlan {
        /// What is wrong with the changes.
        detail: String,
    },
    /// The set of values cannot be used any more. Read the values again.
    #[error("the setting values {snapshot_id} cannot be used any more; read the values again")]
    SettingsSnapshotUnavailable {
        /// Number that the call gave.
        snapshot_id: SettingSnapshotId,
    },
    /// A change expects another value than the set has. Nothing was sent.
    #[error("setting {setting_id} was expected to be {expected}, but it is {actual}")]
    SettingPreconditionFailed {
        /// Identifier of the setting.
        setting_id: String,
        /// Value that the change expects.
        expected: String,
        /// Value in the set, or that the set does not have the setting.
        actual: String,
    },
    /// The radio's memory is not as it was read. Nothing was written. Read the
    /// values again.
    #[error("the settings changed after they were read; nothing was written: {detail}")]
    SettingsSnapshotStale {
        /// Page and byte of the first difference.
        detail: String,
    },
    /// A write of settings failed. `phase` says how far it came.
    #[error("setting apply failed during {phase:?}: {detail}; cleanup: {cleanup_detail:?}")]
    SettingsApply {
        /// How far the write came.
        phase: SettingApplyPhase,
        /// Numbers of the pages that can have been written, in their order.
        possibly_written_pages: Vec<u16>,
        /// What went wrong when the programming mode ended.
        cleanup_detail: Option<String>,
        /// What went wrong first.
        detail: String,
    },
    /// The session has ended, but the connection was not closed.
    #[error("radio shutdown failed: {detail}")]
    Shutdown {
        /// What went wrong.
        detail: String,
    },
    /// APRS runs and has to be stopped before this call.
    #[error(
        "APRS KISS mode is active; stop APRS monitoring before using screen, settings, or front-panel control"
    )]
    AprsModeActive,
    /// The call needs APRS, which does not run.
    #[error("APRS KISS mode is not active")]
    AprsModeInactive,
    /// The radio refuses KISS in its present mode. The session goes on.
    #[error("APRS KISS is unavailable in the current radio mode: {detail}")]
    AprsCurrentModeUnavailable {
        /// The answer of the radio, for a log. Tell a user to change the radio's mode.
        detail: String,
    },
    /// The [`AprsStartAuthority`] does not fit the radio.
    #[error("APRS was not started, because the radio is not as it was read: {detail}")]
    AprsStartAuthority {
        /// What is missing or different.
        detail: String,
    },
    /// A field of [`AprsSessionConfig`] is wrong. Nothing was sent.
    #[error("invalid APRS configuration: {detail}")]
    InvalidAprsConfiguration {
        /// Which field is wrong.
        detail: String,
    },
    /// KISS could not be started or ended, or a packet is wrong. No packet was
    /// sent.
    #[error("APRS operation failed: {detail}")]
    AprsOperation {
        /// What went wrong.
        detail: String,
    },
    /// The connection failed while a packet was written. The radio can have got
    /// all of it, and then it transmits it. The session has ended.
    #[error("the radio can have transmitted the packet: {detail}")]
    AprsTransmissionUncertain {
        /// What went wrong.
        detail: String,
    },
    /// The session has ended, but the radio can still be in KISS mode, where it
    /// takes no commands. On a new connection
    /// [`RadioLinkCheck::run`](crate::RadioLinkCheck::run) ends the mode.
    #[error("KISS mode could not be ended: {detail}")]
    AprsRestoration {
        /// What went wrong.
        detail: String,
    },
    /// IF-DSP runs and has to be ended before this call.
    #[error(
        "IF-DSP mode is active; stop IF-DSP before using APRS, screen, settings, or front-panel control"
    )]
    IfDspModeActive,
    /// The call needs IF-DSP, which is not set up.
    #[error("IF-DSP radio mode is not active")]
    IfDspModeInactive,
    /// The radio refuses IF output in its present mode. All its settings are as
    /// before.
    #[error("IF-DSP is unavailable in the current radio mode: {detail}")]
    IfDspCurrentModeUnavailable {
        /// The answer of the radio, for a log. Tell a user to change the radio's mode.
        detail: String,
    },
    /// IF-DSP could not be set up or tuned. The radio has its own settings again.
    #[error("IF-DSP radio operation failed: {detail}")]
    IfDspOperation {
        /// Which step went wrong.
        detail: String,
    },
    /// Settings of the radio could not be put back. Call
    /// [`AutomationController::restore_if_dsp`] again. From
    /// [`AutomationController::close`] it is final: only a person can put them
    /// back.
    #[error("the radio does not have all its settings again after IF-DSP: {detail}")]
    IfDspRestoration {
        /// Which settings are still changed.
        detail: String,
    },
}

/// A session with one radio, from [`Self::connect`] to [`Self::close`].
///
/// One task has the connection and does one call after the other. APRS, IF-DSP
/// and the dashboard each take the radio for themselves: until one of them has
/// ended, the calls for the screen, settings, memories and tuning return an
/// error that names it.
///
/// Settings, memories, tuning, the dashboard and APRS suspend the automation.
/// Such a call checks the firmware again before it returns, and pictures from
/// before it cannot be used any more. If that check fails, the call returns
/// [`AutomationError::AutomationRestoration`] and the session has ended:
/// connect again.
///
/// A call runs to its end once it has begun. Cancelling the Swift task that
/// waits for it does not stop it. Dropping the object ends the session too, but
/// only [`Self::close`] waits for the end and reports errors.
#[derive(uniffi::Object)]
pub struct AutomationController {
    files: ChangeFiles,
    /// The session ends when this is dropped.
    commands: mpsc::Sender<ControllerCommand>,
    /// How the session ended. `None` while it goes on.
    ended: watch::Receiver<Option<Result<(), AutomationError>>>,
    early_end: EarlyEnd,
    abi: AutomationAbiRecord,
    aprs: Arc<Mutex<AprsActivityStore>>,
    dv_gateway_disable_cancellation: Arc<RecoveryCancellation>,
    aprs_current_mode_recovery_cancellation: Arc<RecoveryCancellation>,
}

impl std::fmt::Debug for AutomationController {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let aprs_status = lock_aprs_store(&self.aprs).status();
        formatter
            .debug_struct("AutomationController")
            .field("abi", &self.abi)
            .field("aprs", &aprs_status)
            .finish_non_exhaustive()
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl AutomationController {
    /// Return what the firmware and the radio reported when the session began.
    #[must_use]
    pub fn abi(self: Arc<Self>) -> AutomationAbiRecord {
        self.abi.clone()
    }

    /// Return the state of APRS, the stations heard and the activities behind
    /// `after_sequence`.
    ///
    /// Pass the `latest_sequence` of the last call to get new activities only, or
    /// `None` for all that are kept. Does not wait for the radio.
    #[must_use]
    pub fn aprs_snapshot(self: Arc<Self>, after_sequence: Option<u64>) -> AprsOperationalSnapshot {
        lock_aprs_store(&self.aprs).snapshot(after_sequence)
    }

    /// Put the radio into KISS mode and begin to receive packets.
    ///
    /// Nothing is transmitted. With an empty callsign the session can only receive.
    /// Pictures and settings read before cannot be used any more.
    /// [`Self::stop_aprs`] ends APRS.
    ///
    /// # Errors
    ///
    /// - [`AutomationError::InvalidAprsConfiguration`] for a wrong field, before
    ///   anything is sent.
    /// - [`AutomationError::AprsStartAuthority`] if `authority` does not fit the
    ///   radio.
    /// - [`AutomationError::AprsCurrentModeUnavailable`] if the radio refuses KISS
    ///   and no band in DV or DR mode is the reason, as in DV Gateway mode.
    ///   [`Self::recover_aprs_current_mode`] turns that mode off.
    /// - [`AutomationError::AprsOperation`] if a band is in DV or DR mode, if Menu
    ///   983 names the other interface, or if the change to KISS failed.
    pub async fn start_aprs(
        self: Arc<Self>,
        config: AprsSessionConfig,
        authority: AprsStartAuthority,
    ) -> Result<AprsSessionStatus, AutomationError> {
        let checked = config.validate()?;
        let authority = checked_aprs_start_authority(authority)?;
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::StartAprs {
                config,
                checked,
                authority,
                reply,
            })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// End KISS mode. The other calls can be used again when this one has returned.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::AprsModeInactive`] if APRS does not run. Any
    /// other error ends the session.
    pub async fn stop_aprs(self: Arc<Self>) -> Result<AprsSessionStatus, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::StopAprs { reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// Transmit an APRS message once. Ask the user before this call.
    ///
    /// `text` has at most 67 characters. With a `message_id` of one to five letters
    /// or digits the addressee is asked to acknowledge; the acknowledgement appears
    /// as a received activity. Nothing is sent again. Returns the activity with the
    /// bytes that were sent.
    ///
    /// # Errors
    ///
    /// - Nothing was sent: [`AutomationError::AprsModeInactive`] if APRS does not
    ///   run, and [`AutomationError::AprsOperation`] if the session has no callsign
    ///   or an argument is wrong.
    /// - [`AutomationError::AprsTransmissionUncertain`] if the write failed. The
    ///   radio can have transmitted the packet.
    pub async fn send_aprs_message(
        self: Arc<Self>,
        addressee: String,
        text: String,
        message_id: Option<String>,
    ) -> Result<AprsActivityRecord, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::SendAprsMessage {
                addressee,
                text,
                message_id,
                reply,
            })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// Transmit a position once. Ask the user before this call: the position
    /// becomes public.
    ///
    /// `latitude` and `longitude` are decimal degrees, north and east positive.
    /// `comment` has at most 43 characters. Returns the activity with the bytes
    /// that were sent.
    ///
    /// # Errors
    ///
    /// As [`Self::send_aprs_message`].
    pub async fn send_aprs_position(
        self: Arc<Self>,
        latitude: f64,
        longitude: f64,
        comment: String,
    ) -> Result<AprsActivityRecord, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::SendAprsPosition {
                latitude,
                longitude,
                comment,
                reply,
            })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// Let Band B send its intermediate frequency (IF) over USB audio.
    ///
    /// Keeps the settings that it changes, then selects single band and Band B, USB
    /// mode, an open squelch, steps of 5 kHz and the IF output, and reads each
    /// back. Band B must be in VFO mode. Record the audio only after this call has
    /// returned. Pictures and settings read before cannot be used any more.
    /// [`Self::restore_if_dsp`] puts the radio's settings back.
    ///
    /// # Errors
    ///
    /// - [`AutomationError::IfDspCurrentModeUnavailable`] if the radio refuses the
    ///   IF output in its present mode.
    /// - [`AutomationError::IfDspOperation`] if a step failed. As in the case
    ///   above, the radio has its own settings again.
    /// - [`AutomationError::IfDspRestoration`] if they could not be put back.
    pub async fn prepare_if_dsp(self: Arc<Self>) -> Result<IfDspRadioStatus, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::PrepareIfDsp { reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// Cancel [`Self::disable_dv_gateway`] unless the radio is in programming mode
    /// already.
    ///
    /// The call then finishes and returns its result.
    pub fn cancel_dv_gateway_disable(self: Arc<Self>) {
        self.dv_gateway_disable_cancellation.request();
    }

    /// Turn DV Gateway mode (Menu 650) off, and end the session.
    ///
    /// Checks model, firmware and serial number, and writes only if the mode is on;
    /// the radio then restarts. Connect again afterwards, also after an error. The
    /// session stays open only if `expected_radio_serial_number` is wrong already
    /// in [`Self::abi`], or if APRS, IF-DSP or the dashboard runs.
    ///
    /// # Errors
    ///
    /// Returns a [`DvGatewayCatDisableError`] that says whether the mode was
    /// changed.
    pub async fn disable_dv_gateway(
        self: Arc<Self>,
        expected_radio_serial_number: String,
    ) -> Result<DvGatewayCatDisableResult, DvGatewayCatDisableError> {
        let expected = SerialNumber::try_from(expected_radio_serial_number).map_err(|error| {
            DvGatewayCatDisableError::InvalidExpectedRadioSerial {
                detail: error.to_string(),
            }
        })?;
        let retained =
            SerialNumber::try_from(self.abi.radio_serial_number.clone()).map_err(|error| {
                DvGatewayCatDisableError::ControllerUnavailable {
                    detail: format!("the serial number of the radio is not valid: {error}"),
                }
            })?;
        if expected != retained {
            return Err(DvGatewayCatDisableError::RadioIdentityMismatch {
                expected: expected.to_string(),
                actual: retained.to_string(),
            });
        }

        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::DisableDvGateway {
                expected_radio_serial_number: expected,
                cancellation: Arc::clone(&self.dv_gateway_disable_cancellation),
                reply,
            })
            .await
            .map_err(|_| DvGatewayCatDisableError::ControllerUnavailable {
                detail: "the connection to the radio has ended".to_owned(),
            })?;
        response
            .await
            .map_err(|_| DvGatewayCatDisableError::ControllerUnavailable {
                detail: "the connection to the radio ended meanwhile; look at Menu 650".to_owned(),
            })?
    }

    /// Cancel [`Self::recover_aprs_current_mode`] unless the radio is in
    /// programming mode already.
    ///
    /// The call then finishes and returns its result.
    pub fn cancel_aprs_current_mode_recovery(self: Arc<Self>) {
        self.aprs_current_mode_recovery_cancellation.request();
    }

    /// Turn DV Gateway mode (Menu 650) off so that APRS can start, and end the
    /// session.
    ///
    /// Call it after [`Self::start_aprs`] returned
    /// [`AutomationError::AprsCurrentModeUnavailable`]. Reads Menu 983 (KISS
    /// interface), Menu 506 (TNC data band) and Menu 650 in one programming
    /// session. Writes nothing if Menu 983 names another interface or Menu 506 has
    /// no valid band. Connect again afterwards and start APRS with
    /// [`AprsStartAuthority::CurrentModeRecovery`]. The session stays open in the
    /// same cases as with [`Self::disable_dv_gateway`].
    ///
    /// # Errors
    ///
    /// Returns an [`AprsCurrentModeRecoveryError`] that says whether the mode was
    /// changed.
    pub async fn recover_aprs_current_mode(
        self: Arc<Self>,
        expected_radio_serial_number: String,
        expected_kiss_interface: AprsKissInterface,
    ) -> Result<AprsCurrentModeRecoveryResult, AprsCurrentModeRecoveryError> {
        let expected = SerialNumber::try_from(expected_radio_serial_number).map_err(|error| {
            AprsCurrentModeRecoveryError::InvalidExpectedRadioSerial {
                detail: error.to_string(),
            }
        })?;
        let retained =
            SerialNumber::try_from(self.abi.radio_serial_number.clone()).map_err(|error| {
                AprsCurrentModeRecoveryError::ControllerUnavailable {
                    detail: format!("the serial number of the radio is not valid: {error}"),
                }
            })?;
        if expected != retained {
            return Err(AprsCurrentModeRecoveryError::RadioIdentityMismatch {
                expected: expected.to_string(),
                actual: retained.to_string(),
            });
        }

        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::RecoverAprsCurrentMode {
                expected_radio_serial_number: expected,
                expected_kiss_interface,
                cancellation: Arc::clone(&self.aprs_current_mode_recovery_cancellation),
                reply,
            })
            .await
            .map_err(|_| AprsCurrentModeRecoveryError::ControllerUnavailable {
                detail: "the connection to the radio has ended".to_owned(),
            })?;
        response
            .await
            .map_err(|_| AprsCurrentModeRecoveryError::ControllerUnavailable {
                detail: "the connection to the radio ended meanwhile; look at Menu 650".to_owned(),
            })?
    }

    /// Return whether the radio is set up for IF-DSP. The radio is not asked.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ControllerClosed`] if the session has ended.
    pub async fn if_dsp_status(self: Arc<Self>) -> Result<IfDspRadioStatus, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::IfDspStatus { reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await
    }

    /// Tune Band B, which sends its IF, to `frequency_hz`.
    ///
    /// The radio steps up or down and each step is read back. Meanwhile the audio
    /// is not the IF. The new frequency must be a whole number of tuning steps, at
    /// most 1,000, away from the present one and from the one before IF-DSP. This
    /// holds for the steps of 5 kHz and for the step size that the radio had
    /// before.
    ///
    /// # Errors
    ///
    /// - [`AutomationError::IfDspModeInactive`] if IF-DSP is not set up.
    /// - [`AutomationError::IfDspOperation`] if a check or a step failed. IF-DSP
    ///   has ended and the radio has its own settings again.
    /// - [`AutomationError::IfDspRestoration`] if they could not be put back.
    pub async fn retune_if_dsp(
        self: Arc<Self>,
        frequency_hz: u32,
    ) -> Result<IfDspRadioStatus, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::RetuneIfDsp {
                frequency_hz,
                reply,
            })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// End IF-DSP, put the radio's settings back and read each of them.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::IfDspModeInactive`] if IF-DSP is not set up, and
    /// [`AutomationError::IfDspRestoration`] if a setting is still changed. The
    /// call can then be repeated.
    pub async fn restore_if_dsp(self: Arc<Self>) -> Result<IfDspRadioStatus, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::RestoreIfDsp { reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// Take a picture of the screen.
    ///
    /// Its number is good for one [`Self::guarded_tap`]. The numbers of earlier
    /// pictures cannot be used any more, also if this call fails.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ScreenCapture`] if the radio did not send a whole
    /// picture. An answer that cannot be understood ends the session.
    pub async fn capture_screen(self: Arc<Self>) -> Result<RemoteScreenFrame, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::Capture { reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// Press and release a key if the screen is still that of picture `lease_id`.
    ///
    /// The radio compares the screen itself, right before it presses the key. The
    /// number is used up, and the result has a new picture. After a pressed key,
    /// read the settings again before you change them.
    ///
    /// # Errors
    ///
    /// - [`AutomationError::ScreenLeaseUnavailable`] if there is no picture, and
    ///   [`AutomationError::ScreenLeaseStale`] if there is a newer one, which stays
    ///   usable. No key was pressed.
    /// - [`AutomationError::GuardedInput`] if the exchange failed. The session has
    ///   ended.
    /// - [`AutomationError::PostTapCapture`] if only the new picture failed.
    pub async fn guarded_tap(
        self: Arc<Self>,
        lease_id: ScreenLeaseId,
        key: FrontPanelKey,
    ) -> Result<GuardedTapResult, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::GuardedTap {
                lease_id,
                key,
                reply,
            })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// Follow the state of both bands until [`DashboardSession::stop`].
    ///
    /// Make a new session for each call and read [`DashboardSession::snapshot`]
    /// while it runs. The call turns the radio's auto information (CAT `AI`) on if
    /// it is off, and puts it back at the end. [`Self::close`] ends the dashboard
    /// too.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::Dashboard`] if `session` was used before or an
    /// exchange failed, and [`AutomationError::AutomationRestoration`] if auto
    /// information could not be put back.
    pub async fn monitor_dashboard(
        self: Arc<Self>,
        session: Arc<DashboardSession>,
    ) -> Result<(), AutomationError> {
        session.claim()?;
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::Dashboard { session, reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// Return the changes that still have a recovery file.
    ///
    /// The file of a change of memories or of the frequency stays until
    /// [`Self::resolve_change`] or an undo removes it, also after a change that
    /// went well. That of a change of settings stays only if the change was
    /// interrupted or failed. All files stay in later sessions. The radio is not
    /// asked.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::Journal`] if a file cannot be read.
    pub fn pending_changes(&self) -> Result<Vec<Arc<PendingChange>>, AutomationError> {
        self.files.pending()
    }

    /// Accept a change, which deletes its recovery file, or reverse it.
    ///
    /// [`ChangeDecision::Restore`] compares the radio with the file, writes the
    /// former state and reads it back. The radio can restart. Read the settings
    /// again afterwards.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::Journal`] if the file is not the reviewed one any
    /// more, the radio is another one or is in neither state of the change, or an
    /// exchange failed. The file then stays.
    pub async fn resolve_change(
        self: Arc<Self>,
        change: Arc<PendingChange>,
        decision: ChangeDecision,
    ) -> Result<ChangeResult, AutomationError> {
        change.verify(self.files.file(change.kind()))?;
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::Resolve {
                change,
                decision,
                reply,
            })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// Read all memories, or write a change of them.
    ///
    /// `None` reads. A preview is written if the memories in the radio are still
    /// those that were read. Each page is read back. The returned book can undo the
    /// change with [`MemoryBook::rollback_preview`]. The radio can restart, and the
    /// settings have to be read again.
    ///
    /// The change has a recovery file from before the first write.
    /// [`Self::resolve_change`] or the undo removes it; until then the next change
    /// is refused.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ChannelOperation`] if the preview belongs to
    /// another radio, the memories in the radio are others or the transfer failed,
    /// and [`AutomationError::Journal`] if a recovery file exists or cannot be
    /// written.
    pub async fn program_memories(
        self: Arc<Self>,
        preview: Option<Arc<MemoryPreview>>,
    ) -> Result<Arc<MemoryBook>, AutomationError> {
        let request = MemoryRequest::checked(self.abi.radio_serial_number(), preview)?;
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::Memory { request, reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// Read, change or restore the frequency of the selected band.
    ///
    /// A change has a recovery file from before the first write.
    /// [`Self::resolve_change`] or a restoring action removes it; until then the
    /// next change is refused. The call does not select a band. After a change,
    /// read the settings again.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::VfoOperation`] if the frequency is wrong, the
    /// radio is not in the state that the action needs, there is nothing to
    /// restore, a recovery file exists or an exchange failed.
    pub async fn vfo(self: Arc<Self>, action: VfoAction) -> Result<VfoReport, AutomationError> {
        let request = VfoRequest::try_from(action)?;
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::Vfo { request, reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// Read settings in one programming session.
    ///
    /// `None` reads all except the start-up picture. The display shows `PROG MCP`
    /// meanwhile, and the radio restarts its USB interface afterwards. The new set
    /// replaces the last one.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::SettingsRead`] if an identifier is unknown or
    /// given twice, or if the exchange failed.
    pub async fn read_setting_values(
        self: Arc<Self>,
        setting_ids: Option<Vec<String>>,
    ) -> Result<SettingReadResult, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::ReadSettings { setting_ids, reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// Write settings, and read them back twice.
    ///
    /// 1. The changes are checked as
    ///    [`validate_setting_changes`](crate::validate_setting_changes) does it,
    ///    and must name the last set that was read and the values in it.
    /// 2. In one programming session, all pages that will change are read and
    ///    compared with that set. Any difference ends the call before the first
    ///    write. The pages are then written, and each is read back.
    /// 3. A second programming session reads all settings of the set again. They
    ///    are the next set. [`Self::close`] prevents this session.
    ///
    /// The change has a recovery file from before its first write until the end of
    /// step 2. If the call fails or the app ends in between, the file stays:
    /// [`Self::pending_changes`] returns the change, and the next one is refused
    /// until [`Self::resolve_change`] has kept or reversed it.
    ///
    /// # Errors
    ///
    /// - Nothing was written: [`AutomationError::InvalidSettingsPlan`],
    ///   [`AutomationError::SettingsSnapshotUnavailable`],
    ///   [`AutomationError::SettingPreconditionFailed`] and
    ///   [`AutomationError::SettingsSnapshotStale`].
    /// - [`AutomationError::SettingsApply`] names the phase and the pages that can
    ///   have been written. A change of several pages can stop between two of them.
    /// - [`AutomationError::Journal`]: an earlier change waits for a decision, or
    ///   the recovery file cannot be saved, and nothing was written. If the file
    ///   could not be deleted after step 2, the text says that the settings were
    ///   written.
    pub async fn apply_setting_changes(
        self: Arc<Self>,
        changes: Vec<SettingChange>,
    ) -> Result<SettingApplyReport, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::ApplySettings { changes, reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        self.answer(response).await?
    }

    /// End the session: finish the calls before this one, leave KISS, put the
    /// settings that IF-DSP changed back and close the connection.
    ///
    /// The app needs no new values any more. A call that only reads settings or
    /// memories ends after the page that is being read, with
    /// [`AutomationError::EndedEarly`]. [`Self::apply_setting_changes`] ends after
    /// its write, with [`AutomationError::SettingsApply`] in the phase
    /// [`SettingApplyPhase::LiveRefresh`].
    ///
    /// If the session had ended by itself, or another call ends it, this tells how
    /// it ended.
    ///
    /// # Errors
    ///
    /// - [`AutomationError::IfDspRestoration`] if the radio does not have its own
    ///   settings again.
    /// - [`AutomationError::AprsRestoration`] if it can still be in KISS mode.
    /// - [`AutomationError::Shutdown`] if only the connection was not closed.
    pub async fn close(self: Arc<Self>) -> Result<(), AutomationError> {
        self.early_end.reading.request();
        // This fails only if the session has ended.
        drop(self.commands.send(ControllerCommand::Shutdown).await);
        let mut ended = self.ended.clone();
        let result = ended.wait_for(Option::is_some).await;
        result
            .ok()
            .and_then(|ended| ended.clone())
            .unwrap_or(Err(AutomationError::ControllerClosed))
    }

    /// Let the radio leave programming mode as soon as possible, because the app
    /// has to end now.
    ///
    /// A call that reads or writes the memory of the radio ends after the page that
    /// runs, with [`AutomationError::EndedEarly`]. What it has written stays, and
    /// the change then has its recovery file. No other transfer begins in this
    /// session.
    ///
    /// This returns at once. The page and the end of programming mode take a
    /// fraction of a second. The call that ran returns about five seconds later,
    /// when the radio takes commands again. [`Self::close`] ends the session.
    pub fn end_early(self: Arc<Self>) {
        self.early_end.reading.request();
        self.early_end.writing.request();
    }
}

impl AutomationController {
    /// Wait for the answer to a command.
    ///
    /// The task of the session answers every command that it has begun, unless it
    /// panics. So if the session ends without an answer, the command was still
    /// waiting.
    async fn answer<T>(&self, response: oneshot::Receiver<T>) -> Result<T, AutomationError> {
        if let Ok(answer) = response.await {
            return Ok(answer);
        }
        let mut ended = self.ended.clone();
        let ended_in_order = ended.wait_for(Option::is_some).await.is_ok();
        Err(if ended_in_order {
            AutomationError::ControllerClosed
        } else {
            session_failed()
        })
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl AutomationController {
    /// Connect to a radio and check that its firmware is `1.03.AZM`.
    ///
    /// Reads model, firmware and serial number, compares the code of the
    /// automation in the radio's memory, and checks that the radio refuses a key
    /// without a picture.
    ///
    /// `recovery_directory` is the absolute path of a directory for this app only,
    /// such as one in its application support directory. The recovery files are
    /// kept there, by serial number.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::UnsupportedFirmware`] for another firmware,
    /// [`AutomationError::AutomationQualification`] if the radio does not answer or
    /// another check fails, and [`AutomationError::Journal`] if the path is not
    /// absolute.
    #[uniffi::constructor]
    pub async fn connect(
        transport: Arc<dyn ByteTransport>,
        recovery_directory: String,
    ) -> Result<Arc<Self>, AutomationError> {
        let directory = std::path::PathBuf::from(recovery_directory);
        if !directory.is_absolute() {
            return Err(changes::failure(
                "The directory for recovery files needs an absolute path.",
            ));
        }
        let (commands, receiver) = mpsc::channel(8);
        let (ready, readiness) = oneshot::channel();
        let (end, ended) = watch::channel(None);
        let early_end = EarlyEnd::default();
        let aprs = Arc::new(Mutex::new(AprsActivityStore::default()));
        let session = run_controller(
            SwiftByteTransport::new(transport),
            receiver,
            early_end.clone(),
            ready,
            aprs.clone(),
            directory.clone(),
        );
        std::mem::drop(tokio::spawn(async move {
            let result = session.await;
            drop(end.send(Some(result)));
        }));

        let abi = readiness.await.map_err(|_| session_failed())??;
        let serial = SerialNumber::new(abi.radio_serial_number()).map_err(changes::failure)?;
        Ok(Arc::new(Self {
            files: ChangeFiles::new(&directory, &serial),
            commands,
            ended,
            early_end,
            abi,
            aprs,
            dv_gateway_disable_cancellation: Arc::new(RecoveryCancellation::default()),
            aprs_current_mode_recovery_cancellation: Arc::new(RecoveryCancellation::default()),
        }))
    }
}

#[derive(Debug)]
enum ControllerCommand {
    Resolve {
        change: Arc<PendingChange>,
        decision: ChangeDecision,
        reply: oneshot::Sender<Result<ChangeResult, AutomationError>>,
    },
    Dashboard {
        session: Arc<DashboardSession>,
        reply: oneshot::Sender<Result<(), AutomationError>>,
    },
    Memory {
        request: MemoryRequest,
        reply: oneshot::Sender<Result<Arc<MemoryBook>, AutomationError>>,
    },
    Vfo {
        request: VfoRequest,
        reply: oneshot::Sender<Result<VfoReport, AutomationError>>,
    },
    Capture {
        reply: oneshot::Sender<Result<RemoteScreenFrame, AutomationError>>,
    },
    GuardedTap {
        lease_id: ScreenLeaseId,
        key: FrontPanelKey,
        reply: oneshot::Sender<Result<GuardedTapResult, AutomationError>>,
    },
    ReadSettings {
        setting_ids: Option<Vec<String>>,
        reply: oneshot::Sender<Result<SettingReadResult, AutomationError>>,
    },
    ApplySettings {
        changes: Vec<SettingChange>,
        reply: oneshot::Sender<Result<SettingApplyReport, AutomationError>>,
    },
    StartAprs {
        config: AprsSessionConfig,
        checked: AprsConfiguration,
        authority: CheckedAprsStartAuthority,
        reply: oneshot::Sender<Result<AprsSessionStatus, AutomationError>>,
    },
    StopAprs {
        reply: oneshot::Sender<Result<AprsSessionStatus, AutomationError>>,
    },
    SendAprsMessage {
        addressee: String,
        text: String,
        message_id: Option<String>,
        reply: oneshot::Sender<Result<AprsActivityRecord, AutomationError>>,
    },
    SendAprsPosition {
        latitude: f64,
        longitude: f64,
        comment: String,
        reply: oneshot::Sender<Result<AprsActivityRecord, AutomationError>>,
    },
    PrepareIfDsp {
        reply: oneshot::Sender<Result<IfDspRadioStatus, AutomationError>>,
    },
    IfDspStatus {
        reply: oneshot::Sender<IfDspRadioStatus>,
    },
    RetuneIfDsp {
        frequency_hz: u32,
        reply: oneshot::Sender<Result<IfDspRadioStatus, AutomationError>>,
    },
    RestoreIfDsp {
        reply: oneshot::Sender<Result<IfDspRadioStatus, AutomationError>>,
    },
    DisableDvGateway {
        expected_radio_serial_number: SerialNumber,
        cancellation: Arc<RecoveryCancellation>,
        reply: oneshot::Sender<Result<DvGatewayCatDisableResult, DvGatewayCatDisableError>>,
    },
    RecoverAprsCurrentMode {
        expected_radio_serial_number: SerialNumber,
        expected_kiss_interface: AprsKissInterface,
        cancellation: Arc<RecoveryCancellation>,
        reply: oneshot::Sender<Result<AprsCurrentModeRecoveryResult, AprsCurrentModeRecoveryError>>,
    },
    Shutdown,
}

/// What `run_controller` has to do without the automation.
#[derive(Debug)]
enum ActorBreak {
    Resolve {
        change: Arc<PendingChange>,
        reply: oneshot::Sender<Result<ChangeResult, AutomationError>>,
    },
    Dashboard {
        session: Arc<DashboardSession>,
        reply: oneshot::Sender<Result<(), AutomationError>>,
    },
    Memory {
        request: MemoryRequest,
        reply: oneshot::Sender<Result<Arc<MemoryBook>, AutomationError>>,
    },
    Vfo {
        request: VfoRequest,
        reply: oneshot::Sender<Result<VfoReport, AutomationError>>,
    },
    ReadSettings {
        setting_ids: Option<Vec<String>>,
        reply: oneshot::Sender<Result<SettingReadResult, AutomationError>>,
    },
    ApplySettings {
        changes: Vec<SettingChange>,
        reply: oneshot::Sender<Result<SettingApplyReport, AutomationError>>,
    },
    StartAprs {
        config: AprsSessionConfig,
        checked: AprsConfiguration,
        reply: oneshot::Sender<Result<AprsSessionStatus, AutomationError>>,
    },
    FailedAprsTransition {
        config: AprsSessionConfig,
        reply: oneshot::Sender<Result<AprsSessionStatus, AutomationError>>,
        detail: String,
    },
    DisableDvGateway {
        expected_radio_serial_number: SerialNumber,
        cancellation: Arc<RecoveryCancellation>,
        reply: oneshot::Sender<Result<DvGatewayCatDisableResult, DvGatewayCatDisableError>>,
    },
    RecoverAprsCurrentMode {
        expected_radio_serial_number: SerialNumber,
        expected_kiss_interface: AprsKissInterface,
        cancellation: Arc<RecoveryCancellation>,
        reply: oneshot::Sender<Result<AprsCurrentModeRecoveryResult, AprsCurrentModeRecoveryError>>,
    },
    /// `close` was called, the controller was dropped, or an exchange was broken
    /// off.
    End,
}

impl ActorBreak {
    /// Return what ends the transfer of this call early.
    fn stop(&self, early_end: &EarlyEnd) -> McpStop {
        let only_reads = match self {
            Self::ReadSettings { .. } => true,
            Self::Memory { request, .. } => request.only_reads(),
            _ => false,
        };
        if only_reads {
            early_end.reading.clone()
        } else {
            early_end.writing.clone()
        }
    }
}

#[derive(Debug)]
enum DeferredReply {
    Resolve {
        reply: oneshot::Sender<Result<ChangeResult, AutomationError>>,
        result: Result<ChangeResult, AutomationError>,
    },
    Dashboard {
        reply: oneshot::Sender<Result<(), AutomationError>>,
        result: Result<(), AutomationError>,
    },
    Memory {
        reply: oneshot::Sender<Result<Arc<MemoryBook>, AutomationError>>,
        result: Result<Arc<MemoryBook>, AutomationError>,
    },
    Vfo {
        reply: oneshot::Sender<Result<VfoReport, AutomationError>>,
        result: Result<VfoReport, AutomationError>,
    },
    Read {
        reply: oneshot::Sender<Result<SettingReadResult, AutomationError>>,
        result: SettingReadResult,
    },
    Apply {
        reply: oneshot::Sender<Result<SettingApplyReport, AutomationError>>,
        result: SettingApplyReport,
    },
    StopAprs {
        reply: oneshot::Sender<Result<AprsSessionStatus, AutomationError>>,
    },
    FailedAprsStart {
        reply: oneshot::Sender<Result<AprsSessionStatus, AutomationError>>,
        detail: String,
    },
    AbandonedAprsStart,
}

impl DeferredReply {
    fn complete(self, aprs: &Mutex<AprsActivityStore>) {
        match self {
            Self::Resolve { reply, result } => drop(reply.send(result)),
            Self::Dashboard { reply, result } => drop(reply.send(result)),
            Self::Memory { reply, result } => drop(reply.send(result)),
            Self::Vfo { reply, result } => drop(reply.send(result)),
            Self::Read { reply, result } => {
                drop(reply.send(Ok(result)));
            }
            Self::Apply { reply, result } => {
                drop(reply.send(Ok(result)));
            }
            Self::StopAprs { reply } => {
                let status = {
                    let mut store = lock_aprs_store(aprs);
                    store.mark_inactive();
                    store.status()
                };
                drop(reply.send(Ok(status)));
            }
            Self::FailedAprsStart { reply, detail } => {
                lock_aprs_store(aprs).mark_start_failed_after_restoration(&detail);
                drop(reply.send(Err(AutomationError::AprsOperation { detail })));
            }
            Self::AbandonedAprsStart => {
                let mut store = lock_aprs_store(aprs);
                store.mark_inactive();
                store.push_session_note(
                    "The call that started APRS was cancelled. The radio takes commands again.",
                );
            }
        }
    }

    /// Report that the radio could not be checked after the call. `detail` says
    /// why.
    fn fail(self, detail: &str, aprs: &Mutex<AprsActivityStore>) {
        match self {
            Self::Resolve { reply, result } => {
                drop(reply.send(Err(not_checked_after("the recovery", result, detail))));
            }
            Self::Dashboard { reply, result } => {
                drop(reply.send(Err(not_checked_after("the dashboard", result, detail))));
            }
            Self::Memory { reply, result } => {
                let error = not_checked_after("the transfer of the memories", result, detail);
                drop(reply.send(Err(error)));
            }
            Self::Vfo { reply, result } => {
                drop(reply.send(Err(not_checked_after("the VFO request", result, detail))));
            }
            // The values that were read are lost.
            Self::Read { reply, .. } => {
                drop(reply.send(Err(not_checked("reading the settings", detail.to_owned()))));
            }
            Self::Apply { reply, result } => {
                let error = not_checked_after("changing the settings", Ok(result), detail);
                drop(reply.send(Err(error)));
            }
            Self::StopAprs { reply } => {
                lock_aprs_store(aprs).mark_failed(format!(
                    "the radio could not be checked after KISS: {detail}"
                ));
                drop(reply.send(Err(not_checked("the end of APRS", detail.to_owned()))));
            }
            Self::FailedAprsStart {
                reply,
                detail: start_detail,
            } => {
                let combined = format!("{start_detail}; the check of the radio failed: {detail}");
                lock_aprs_store(aprs).mark_failed(combined.clone());
                drop(reply.send(Err(not_checked("the failed start of APRS", combined))));
            }
            Self::AbandonedAprsStart => {
                lock_aprs_store(aprs).mark_failed(format!(
                    "the call that started APRS was cancelled, and the radio could not be checked after KISS: {detail}"
                ));
            }
        }
    }
}

/// Why a radio that has to be recovered first is not checked after a call.
const EXCHANGE_BROKEN_OFF: &str = "an exchange with the radio was broken off";

/// Return the error of a call that failed, or whose result is lost, and after
/// which the radio could not be checked.
///
/// `operation` fits after "after".
pub(crate) fn not_checked(operation: &str, detail: String) -> AutomationError {
    AutomationError::AutomationRestoration {
        operation: operation.to_owned(),
        completed: false,
        detail,
    }
}

/// Return the error of a call that ended with `result`. `detail` says why the
/// radio could not be checked after it.
fn not_checked_after<T>(
    operation: &str,
    result: Result<T, AutomationError>,
    detail: &str,
) -> AutomationError {
    match result {
        Ok(_) => AutomationError::AutomationRestoration {
            operation: operation.to_owned(),
            completed: true,
            detail: detail.to_owned(),
        },
        Err(error) => not_checked(operation, format!("{detail}; before that: {error}")),
    }
}

#[derive(Debug, Clone)]
struct ActiveIfDspSession {
    saved: SavedIfDspRadioState,
    current_frequency_hz: u32,
    output_verified: bool,
}

impl ActiveIfDspSession {
    const fn status(&self) -> IfDspRadioStatus {
        if self.output_verified {
            IfDspRadioStatus::active(self.current_frequency_hz)
        } else {
            IfDspRadioStatus::needs_restoration()
        }
    }
}

async fn prepare_if_dsp_in_session(
    session: &mut AutomationSession<'_, SwiftByteTransport>,
    active_session: &mut Option<ActiveIfDspSession>,
) -> Result<IfDspRadioStatus, AutomationError> {
    match engage_if_dsp_session(session).await {
        Ok(saved) => {
            let active = ActiveIfDspSession {
                current_frequency_hz: saved.band_b_frequency_hz(),
                saved,
                output_verified: true,
            };
            let status = active.status();
            *active_session = Some(active);
            Ok(status)
        }
        Err(EngageIfDspError::Clean(detail)) => Err(AutomationError::IfDspOperation { detail }),
        Err(EngageIfDspError::CurrentModeUnavailable(detail)) => {
            Err(AutomationError::IfDspCurrentModeUnavailable { detail })
        }
        Err(EngageIfDspError::Dirty { detail, saved }) => {
            *active_session = Some(ActiveIfDspSession {
                current_frequency_hz: saved.band_b_frequency_hz(),
                saved,
                output_verified: false,
            });
            Err(AutomationError::IfDspRestoration { detail })
        }
    }
}

async fn retune_if_dsp_in_session(
    session: &mut AutomationSession<'_, SwiftByteTransport>,
    active_session: &mut Option<ActiveIfDspSession>,
    frequency_hz: u32,
) -> Result<IfDspRadioStatus, AutomationError> {
    let Some(active) = active_session.as_mut() else {
        return Err(AutomationError::IfDspModeInactive);
    };
    match retune_if_dsp_session(session, &active.saved, frequency_hz).await {
        Ok(()) => {
            active.current_frequency_hz = frequency_hz;
            active.output_verified = true;
            Ok(active.status())
        }
        Err(retune_detail) => {
            let report = restore_if_dsp_session(session, active.saved.clone()).await;
            if report.is_exact() {
                *active_session = None;
                Err(AutomationError::IfDspOperation {
                    detail: format!(
                        "{retune_detail}; IF-DSP has ended, and the radio has all its settings again"
                    ),
                })
            } else {
                active.output_verified = false;
                Err(AutomationError::IfDspRestoration {
                    detail: format!("{retune_detail}; {}", report.summary()),
                })
            }
        }
    }
}

async fn restore_if_dsp_in_session(
    session: &mut AutomationSession<'_, SwiftByteTransport>,
    active_session: &mut Option<ActiveIfDspSession>,
) -> Result<IfDspRadioStatus, AutomationError> {
    let Some(active) = active_session.as_mut() else {
        return Err(AutomationError::IfDspModeInactive);
    };
    let report = restore_if_dsp_session(session, active.saved.clone()).await;
    if report.is_exact() {
        *active_session = None;
        Ok(IfDspRadioStatus::inactive())
    } else {
        active.output_verified = false;
        Err(AutomationError::IfDspRestoration {
            detail: report.summary(),
        })
    }
}

#[derive(Debug, Clone)]
struct SettingsSnapshot {
    id: SettingSnapshotId,
    pages: BTreeMap<u16, [u8; PAGE_SIZE]>,
    field_ids: Vec<String>,
}

const APRS_KISS_INTERFACE_SETTING_ID: &str = "radio.KissModeInterface";
const APRS_TNC_DATA_BAND_SETTING_ID: &str = "aprs.TncDataBand";

/// What the user reads if the radio answers `TN` with `N`.
const KISS_REFUSED_DETAIL: &str = "the radio refuses KISS in its present mode";

fn invalid_aprs_start_authority(detail: impl Into<String>) -> AutomationError {
    AutomationError::AprsStartAuthority {
        detail: detail.into(),
    }
}

#[derive(Debug)]
enum CheckedAprsStartAuthority {
    SettingsSnapshot {
        snapshot_id: SettingSnapshotId,
        expected_kiss_interface: AprsKissInterface,
    },
    CurrentModeRecovery {
        expected_serial: SerialNumber,
        expected_data_band: RadioTncDataBand,
    },
}

fn checked_aprs_start_authority(
    authority: AprsStartAuthority,
) -> Result<CheckedAprsStartAuthority, AutomationError> {
    match authority {
        AprsStartAuthority::SettingsSnapshot {
            snapshot_id,
            expected_kiss_interface,
        } => Ok(CheckedAprsStartAuthority::SettingsSnapshot {
            snapshot_id,
            expected_kiss_interface,
        }),
        AprsStartAuthority::CurrentModeRecovery {
            expected_radio_serial_number,
            expected_data_band,
        } => {
            let expected_serial =
                SerialNumber::try_from(expected_radio_serial_number).map_err(|error| {
                    invalid_aprs_start_authority(format!(
                        "the given serial number is not valid: {error}"
                    ))
                })?;
            Ok(CheckedAprsStartAuthority::CurrentModeRecovery {
                expected_serial,
                expected_data_band: expected_data_band.into(),
            })
        }
    }
}

fn snapshot_unsigned_value(
    values: &[SettingValueRecord],
    setting_id: &str,
) -> Result<u64, AutomationError> {
    let value = values
        .iter()
        .find(|record| record.setting_id == setting_id)
        .ok_or_else(|| {
            invalid_aprs_start_authority(format!("setting {setting_id} was not read"))
        })?;
    match &value.value {
        SettingValue::Unsigned { value } => Ok(*value),
        other => Err(invalid_aprs_start_authority(format!(
            "setting {setting_id} was read as {other:?} and not as a number"
        ))),
    }
}

fn resolve_settings_snapshot_aprs_authority(
    retained_snapshot: Option<&SettingsSnapshot>,
    snapshot_id: SettingSnapshotId,
    expected_kiss_interface: AprsKissInterface,
) -> Result<RadioTncDataBand, AutomationError> {
    let snapshot =
        retained_snapshot.ok_or(AutomationError::SettingsSnapshotUnavailable { snapshot_id })?;
    if snapshot.id != snapshot_id {
        return Err(AutomationError::SettingsSnapshotUnavailable { snapshot_id });
    }
    for required in [
        APRS_KISS_INTERFACE_SETTING_ID,
        APRS_TNC_DATA_BAND_SETTING_ID,
    ] {
        if !snapshot.field_ids.iter().any(|field| field == required) {
            return Err(invalid_aprs_start_authority(format!(
                "setting {required} is not among the values {snapshot_id}"
            )));
        }
    }
    let required_ids = vec![
        APRS_KISS_INTERFACE_SETTING_ID.to_owned(),
        APRS_TNC_DATA_BAND_SETTING_ID.to_owned(),
    ];
    let values = decode_values(&required_ids, &snapshot.pages)?;
    let route = snapshot_unsigned_value(&values, APRS_KISS_INTERFACE_SETTING_ID)?;
    if route != u64::from(expected_kiss_interface.as_raw()) {
        return Err(invalid_aprs_start_authority(format!(
            "Menu 983 was read as {route}, which is not {expected_kiss_interface:?}"
        )));
    }
    let raw_band = snapshot_unsigned_value(&values, APRS_TNC_DATA_BAND_SETTING_ID)?;
    let raw_band = u8::try_from(raw_band).map_err(|_| {
        invalid_aprs_start_authority(format!(
            "Menu 506 was read as {raw_band}, which is not a band"
        ))
    })?;
    RadioTncDataBand::try_from(raw_band).map_err(|error| {
        invalid_aprs_start_authority(format!(
            "Menu 506 was read as a value that is not a band: {error}"
        ))
    })
}

fn validate_current_mode_recovery_authority(
    expected_serial: &SerialNumber,
    expected_data_band: RadioTncDataBand,
    actual_serial: &SerialNumber,
    actual_tnc_state: TncState,
) -> Result<RadioTncDataBand, AutomationError> {
    if actual_serial != expected_serial {
        return Err(invalid_aprs_start_authority(format!(
            "the radio has serial number {actual_serial}, not {expected_serial}"
        )));
    }
    if actual_tnc_state.mode != TncMode::Off {
        return Err(invalid_aprs_start_authority(format!(
            "the mode of the TNC is {}, not Off",
            actual_tnc_state.mode
        )));
    }
    if actual_tnc_state.data_band != expected_data_band {
        return Err(invalid_aprs_start_authority(format!(
            "the data band of the TNC is {}, not {expected_data_band}",
            actual_tnc_state.data_band
        )));
    }
    Ok(actual_tnc_state.data_band)
}

async fn resolve_aprs_start_authority<T: RadioTransport>(
    session: &mut AutomationSession<'_, T>,
    retained_snapshot: Option<&SettingsSnapshot>,
    authority: CheckedAprsStartAuthority,
) -> Result<RadioTncDataBand, AutomationError> {
    match authority {
        CheckedAprsStartAuthority::SettingsSnapshot {
            snapshot_id,
            expected_kiss_interface,
        } => resolve_settings_snapshot_aprs_authority(
            retained_snapshot,
            snapshot_id,
            expected_kiss_interface,
        ),
        CheckedAprsStartAuthority::CurrentModeRecovery {
            expected_serial,
            expected_data_band,
        } => {
            let (actual_serial, actual_tnc_state) =
                session.aprs_recovery_state().await.map_err(|error| {
                    invalid_aprs_start_authority(format!(
                        "could not read the serial number and the state of the TNC: {error}"
                    ))
                })?;
            validate_current_mode_recovery_authority(
                &expected_serial,
                expected_data_band,
                &actual_serial,
                actual_tnc_state,
            )
        }
    }
}

/// The picture that the next key belongs to. `S` stands for it in a test.
#[derive(Debug)]
struct PendingScreen<S = AutomationSnapshot> {
    lease_id: ScreenLeaseId,
    snapshot: S,
}

/// Take the picture with the number `lease_id`. Another number leaves it there.
fn take_screen<S>(
    pending: &mut Option<PendingScreen<S>>,
    lease_id: ScreenLeaseId,
) -> Result<S, AutomationError> {
    let screen = pending
        .take()
        .ok_or(AutomationError::ScreenLeaseUnavailable)?;
    if screen.lease_id == lease_id {
        return Ok(screen.snapshot);
    }
    let expected = screen.lease_id;
    *pending = Some(screen);
    Err(AutomationError::ScreenLeaseStale {
        expected,
        received: lease_id,
    })
}

/// Run a session, and return how it ended, as [`AutomationController::close`]
/// tells it.
#[expect(
    clippy::too_many_lines,
    reason = "one task owns the radio and changes between CAT, KISS and the IF session"
)]
async fn run_controller(
    transport: SwiftByteTransport,
    mut receiver: mpsc::Receiver<ControllerCommand>,
    early_end: EarlyEnd,
    ready: oneshot::Sender<Result<AutomationAbiRecord, AutomationError>>,
    aprs: Arc<Mutex<AprsActivityStore>>,
    directory: std::path::PathBuf,
) -> Result<(), AutomationError> {
    let mut radio = Radio::new(transport);
    let (serial, firmware) = match accept_radio(&mut radio).await {
        Ok(identity) => identity,
        Err(error) => {
            // The app uses its connection again as soon as it has the answer.
            let ended = end_session(radio, None).await;
            drop(ready.send(Err(error)));
            return ended;
        }
    };
    let files = ChangeFiles::new(&directory, &serial);
    let mut initial_ready = Some(ready);
    let mut vfo = VfoState::default();
    let mut deferred_reply: Option<DeferredReply> = None;
    let mut settings_snapshot: Option<SettingsSnapshot> = None;
    let mut if_dsp_session: Option<ActiveIfDspSession> = None;
    let mut restore_cat_after_kiss_return = false;
    let mut next_screen_lease = 1_u64;
    let mut next_settings_snapshot = 1_u64;

    loop {
        let cat_synchronization = if restore_cat_after_kiss_return {
            restore_cat_after_kiss_return = false;
            radio
                .restore_cat_after_mode_exit()
                .await
                .map_err(|error| error.to_string())
        } else if radio.cat_recovery_required() {
            Err(EXCHANGE_BROKEN_OFF.to_owned())
        } else {
            Ok(())
        };
        let qualification = match cat_synchronization {
            Ok(()) => open_automation_session(&mut radio).await,
            Err(detail) => Err(detail),
        };
        let mut session = match qualification {
            Ok(session) => session,
            Err(detail) => {
                if let Some(reply) = deferred_reply.take() {
                    reply.fail(&detail, &aprs);
                }
                let ended = end_session(radio, if_dsp_session).await;
                if let Some(ready) = initial_ready.take() {
                    drop(ready.send(Err(AutomationError::AutomationQualification { detail })));
                }
                return ended;
            }
        };

        if let Some(reply) = initial_ready.take() {
            let abi = AutomationAbiRecord::new(session.abi(), &serial, &firmware);
            drop(reply.send(Ok(abi)));
        }
        if let Some(reply) = deferred_reply.take() {
            reply.complete(&aprs);
        }

        let reason = automation_loop(
            &mut session,
            &mut receiver,
            &mut next_screen_lease,
            &mut settings_snapshot,
            &mut if_dsp_session,
            &aprs,
        )
        .await;
        radio.set_mcp_stop(reason.stop(&early_end));

        match reason {
            ActorBreak::Dashboard { session, mut reply } => {
                let run = dashboard_loop(&mut radio, &mut receiver, &session, &mut reply).await;
                match run {
                    DashboardExit::Resume(result)
                        if !matches!(
                            result,
                            Err(AutomationError::AutomationRestoration { .. })
                        ) =>
                    {
                        deferred_reply = Some(DeferredReply::Dashboard { reply, result });
                    }
                    DashboardExit::Resume(result) | DashboardExit::End(result) => {
                        let ended = end_session(radio, None).await;
                        drop(reply.send(result));
                        return ended;
                    }
                }
            }
            ActorBreak::Resolve { change, reply } => {
                let result = change.restore(&mut radio).await;
                if change.kind() == ChangeKind::Tuning {
                    vfo = VfoState::default();
                }
                deferred_reply = Some(DeferredReply::Resolve { reply, result });
            }
            ActorBreak::Memory { request, reply } => {
                let result = request.execute(&mut radio, &files.channels).await;
                deferred_reply = Some(DeferredReply::Memory { reply, result });
            }
            ActorBreak::Vfo { request, reply } => {
                let result = vfo.execute(request, &mut radio, &files.tuning).await;
                deferred_reply = Some(DeferredReply::Vfo { reply, result });
            }
            ActorBreak::ReadSettings { setting_ids, reply } => {
                match read_settings(
                    &mut radio,
                    setting_ids.as_deref(),
                    &mut next_settings_snapshot,
                )
                .await
                {
                    Ok((result, snapshot)) => {
                        settings_snapshot = Some(snapshot);
                        deferred_reply = Some(DeferredReply::Read { reply, result });
                    }
                    Err(error) => drop(reply.send(Err(error))),
                }
            }
            ActorBreak::ApplySettings { changes, reply } => {
                match apply_settings(
                    &mut radio,
                    &mut settings_snapshot,
                    &mut next_settings_snapshot,
                    &changes,
                    &files,
                    &early_end.reading,
                )
                .await
                {
                    Ok(result) => {
                        deferred_reply = Some(DeferredReply::Apply { reply, result });
                    }
                    Err(error) => drop(reply.send(Err(error))),
                }
            }
            ActorBreak::StartAprs {
                config,
                checked,
                reply,
            } => {
                settings_snapshot = None;
                let started = lock_aprs_store(&aprs).begin_start(config);
                let kiss = match radio.into_kiss_session() {
                    Ok(kiss) => kiss,
                    Err(failed) => {
                        let (returned_radio, error) = failed.into_parts();
                        radio = returned_radio;
                        restore_cat_after_kiss_return = true;
                        let detail = format!("could not enter KISS mode: {error}");
                        deferred_reply = Some(DeferredReply::FailedAprsStart { reply, detail });
                        continue;
                    }
                };

                match run_aprs(kiss, started, &checked, reply, &mut receiver, &aprs).await {
                    // The next turn of the loop checks the firmware.
                    ControlFlow::Continue((returned_radio, pending)) => {
                        radio = returned_radio;
                        deferred_reply = Some(pending);
                    }
                    ControlFlow::Break(ended) => return ended,
                }
            }
            ActorBreak::FailedAprsTransition {
                config,
                reply,
                detail,
            } => {
                settings_snapshot = None;
                let journal_result = lock_aprs_store(&aprs).begin_start(config);
                if let Err(error) = journal_result {
                    lock_aprs_store(&aprs).mark_failed(error.to_string());
                }
                restore_cat_after_kiss_return = true;
                deferred_reply = Some(DeferredReply::FailedAprsStart { reply, detail });
            }
            ActorBreak::DisableDvGateway {
                expected_radio_serial_number,
                cancellation,
                reply,
            } => {
                // This closes the connection, and its result tells how the radio was
                // left.
                let result = disable_dv_gateway_over_cat(
                    radio,
                    &expected_radio_serial_number,
                    &cancellation,
                )
                .await;
                drop(reply.send(result));
                return Ok(());
            }
            ActorBreak::RecoverAprsCurrentMode {
                expected_radio_serial_number,
                expected_kiss_interface,
                cancellation,
                reply,
            } => {
                // As above.
                let result = recover_aprs_current_mode_over_cat(
                    radio,
                    &expected_radio_serial_number,
                    expected_kiss_interface,
                    &cancellation,
                )
                .await;
                drop(reply.send(result));
                return Ok(());
            }
            ActorBreak::End => return end_session(radio, if_dsp_session).await,
        }
    }
}

/// End a session outside of KISS mode: put the settings that IF-DSP changed
/// back, and close the connection.
async fn end_session<T: RadioTransport>(
    mut radio: Radio<T>,
    if_dsp: Option<ActiveIfDspSession>,
) -> Result<(), AutomationError> {
    let still_changed = match if_dsp {
        Some(active) => put_settings_back(&mut radio, active.saved).await.err(),
        None => None,
    };
    let closed = radio.disconnect().await;
    match (still_changed, closed) {
        (None, closed) => closed.map_err(|error| AutomationError::Shutdown {
            detail: format!("the connection was not closed: {error}"),
        }),
        (Some(detail), Ok(())) => Err(AutomationError::IfDspRestoration { detail }),
        (Some(detail), Err(error)) => Err(AutomationError::IfDspRestoration {
            detail: format!("{detail}; the connection was not closed either: {error}"),
        }),
    }
}

/// Put the settings that IF-DSP changed back. The error says which are left.
///
/// After an exchange without a complete answer the library sends no command
/// until the radio was found again. So this looks for it first, and tries a
/// second time if an answer is lost here.
async fn put_settings_back<T: RadioTransport>(
    radio: &mut Radio<T>,
    saved: SavedIfDspRadioState,
) -> Result<(), String> {
    let mut left = "none of them was put back".to_owned();
    for _attempt in 0..2 {
        if radio.cat_recovery_required()
            && let Err(error) = radio.recover_cat().await
        {
            return Err(format!("{left}; the radio did not answer again: {error}"));
        }
        let report = restore_if_dsp_radio(radio, saved.clone()).await;
        if report.is_exact() {
            return Ok(());
        }
        left = report.summary();
        if !radio.cat_recovery_required() {
            break;
        }
    }
    Err(left)
}

async fn open_automation_session(
    radio: &mut Radio<SwiftByteTransport>,
) -> Result<AutomationSession<'_, SwiftByteTransport>, String> {
    let mut session = radio
        .open_automation_session()
        .await
        .map_err(|error| error.to_string())?;
    let canary = session
        .verify_missing_snapshot_refusal(RadioFrontPanelKey::Menu)
        .await
        .map_err(|error| error.to_string())?;
    drop(canary);
    Ok(session)
}

/// Ask the radio which one it is, and refuse it if Azimuth does not work with
/// its firmware.
async fn accept_radio<T: RadioTransport>(
    radio: &mut Radio<T>,
) -> Result<(SerialNumber, FirmwareIdentity), AutomationError> {
    let (serial, firmware) = read_identity(radio)
        .await
        .map_err(|detail| AutomationError::AutomationQualification { detail })?;
    require_firmware(&firmware)
        .map_err(|firmware| AutomationError::UnsupportedFirmware { firmware })?;
    Ok((serial, firmware))
}

fn is_aligned_tn_current_mode_refusal(error: &RadioError) -> bool {
    matches!(
        error,
        RadioError::NotAvailableInCurrentMode { mnemonic } if mnemonic == "TN"
    )
}

/// Record that KISS mode did not begin although the radio takes commands, and
/// return the error for the caller.
fn refuse_aprs_start(
    aprs: &Mutex<AprsActivityStore>,
    config: AprsSessionConfig,
    error: &RadioError,
) -> AutomationError {
    let detail = error.to_string();
    let (shown, returned) = if is_aligned_tn_current_mode_refusal(error) {
        let returned = AutomationError::AprsCurrentModeUnavailable { detail };
        (KISS_REFUSED_DETAIL.to_owned(), returned)
    } else {
        let returned = AutomationError::AprsOperation {
            detail: format!("could not enter KISS mode: {detail}"),
        };
        (detail, returned)
    };
    let recorded = lock_aprs_store(aprs).record_start_refusal(config, &shown);
    recorded.err().unwrap_or(returned)
}

fn invalidate_aprs_start_leases(
    pending_screen: &mut Option<PendingScreen>,
    settings_snapshot: &mut Option<SettingsSnapshot>,
) {
    *pending_screen = None;
    *settings_snapshot = None;
}

fn aprs_start_reply_abandoned(
    reply: &oneshot::Sender<Result<AprsSessionStatus, AutomationError>>,
) -> bool {
    reply.is_closed()
}

#[expect(clippy::too_many_lines, reason = "one arm for each command")]
async fn automation_loop(
    session: &mut AutomationSession<'_, SwiftByteTransport>,
    receiver: &mut mpsc::Receiver<ControllerCommand>,
    next_screen_lease: &mut u64,
    settings_snapshot: &mut Option<SettingsSnapshot>,
    if_dsp_session: &mut Option<ActiveIfDspSession>,
    aprs: &Mutex<AprsActivityStore>,
) -> ActorBreak {
    let mut pending_screen: Option<PendingScreen> = None;
    while let Some(command) = receiver.recv().await {
        let if_dsp_active = if_dsp_session.is_some();
        match command {
            ControllerCommand::Resolve {
                change,
                decision,
                reply,
            } => {
                if if_dsp_active {
                    drop(reply.send(Err(AutomationError::IfDspModeActive)));
                } else if !reply.is_closed() {
                    if decision == ChangeDecision::Keep {
                        drop(reply.send(change.discard()));
                    } else {
                        *settings_snapshot = None;
                        return ActorBreak::Resolve { change, reply };
                    }
                }
            }
            ControllerCommand::Dashboard { session, reply } => {
                if if_dsp_active {
                    drop(reply.send(Err(AutomationError::IfDspModeActive)));
                } else if !reply.is_closed() {
                    return ActorBreak::Dashboard { session, reply };
                }
            }
            ControllerCommand::Memory { request, reply } => {
                if if_dsp_active {
                    drop(reply.send(Err(AutomationError::IfDspModeActive)));
                    continue;
                }
                if reply.is_closed() {
                    continue;
                }
                *settings_snapshot = None;
                return ActorBreak::Memory { request, reply };
            }
            ControllerCommand::Vfo { request, reply } => {
                if if_dsp_active {
                    drop(reply.send(Err(AutomationError::IfDspModeActive)));
                    continue;
                }
                if !matches!(request, VfoRequest::Read) {
                    *settings_snapshot = None;
                }
                return ActorBreak::Vfo { request, reply };
            }
            ControllerCommand::Capture { reply } => {
                if if_dsp_active {
                    drop(reply.send(Err(AutomationError::IfDspModeActive)));
                    continue;
                }
                pending_screen = None;
                let result = capture_screen(session, next_screen_lease)
                    .await
                    .map(|pending| {
                        let record = remote_screen(&pending.snapshot, pending.lease_id);
                        pending_screen = Some(pending);
                        record
                    });
                let valid = session.is_valid();
                drop(reply.send(result));
                if !valid {
                    return ActorBreak::End;
                }
            }
            ControllerCommand::GuardedTap {
                lease_id,
                key,
                reply,
            } => {
                if if_dsp_active {
                    drop(reply.send(Err(AutomationError::IfDspModeActive)));
                    continue;
                }
                let result = guarded_tap(
                    session,
                    &mut pending_screen,
                    settings_snapshot,
                    next_screen_lease,
                    lease_id,
                    key,
                )
                .await;
                let valid = session.is_valid();
                drop(reply.send(result));
                if !valid {
                    return ActorBreak::End;
                }
            }
            ControllerCommand::ReadSettings { setting_ids, reply } => {
                if if_dsp_active {
                    drop(reply.send(Err(AutomationError::IfDspModeActive)));
                    continue;
                }
                return ActorBreak::ReadSettings { setting_ids, reply };
            }
            ControllerCommand::ApplySettings { changes, reply } => {
                if if_dsp_active {
                    drop(reply.send(Err(AutomationError::IfDspModeActive)));
                    continue;
                }
                return ActorBreak::ApplySettings { changes, reply };
            }
            ControllerCommand::StartAprs {
                config,
                checked,
                authority,
                reply,
            } => {
                if if_dsp_active {
                    drop(reply.send(Err(AutomationError::IfDspModeActive)));
                    continue;
                }
                if aprs_start_reply_abandoned(&reply) {
                    continue;
                }
                let journal_ready = lock_aprs_store(aprs).ensure_can_start();
                if let Err(error) = journal_ready {
                    drop(reply.send(Err(error)));
                    continue;
                }
                let data_band = match resolve_aprs_start_authority(
                    session,
                    settings_snapshot.as_ref(),
                    authority,
                )
                .await
                {
                    Ok(data_band) => data_band,
                    Err(error) => {
                        drop(reply.send(Err(error)));
                        if !session.is_valid() {
                            return ActorBreak::End;
                        }
                        continue;
                    }
                };
                if aprs_start_reply_abandoned(&reply) {
                    continue;
                }
                // Before the first `await` of the change to KISS: a picture or a
                // settings snapshot of before must not be used after it.
                invalidate_aprs_start_leases(&mut pending_screen, settings_snapshot);
                match session.transition_to_kiss(data_band).await {
                    Ok(()) => {
                        return ActorBreak::StartAprs {
                            config,
                            checked,
                            reply,
                        };
                    }
                    Err(error) if session.is_valid() => {
                        drop(reply.send(Err(refuse_aprs_start(aprs, config, &error))));
                    }
                    Err(error) => {
                        return ActorBreak::FailedAprsTransition {
                            config,
                            reply,
                            detail: format!("could not enter KISS mode: {error}"),
                        };
                    }
                }
            }
            ControllerCommand::StopAprs { reply } => {
                drop(reply.send(Err(AutomationError::AprsModeInactive)));
            }
            ControllerCommand::SendAprsMessage { reply, .. }
            | ControllerCommand::SendAprsPosition { reply, .. } => {
                drop(reply.send(Err(AutomationError::AprsModeInactive)));
            }
            ControllerCommand::PrepareIfDsp { reply } => {
                if if_dsp_active {
                    drop(reply.send(Err(AutomationError::IfDspModeActive)));
                } else {
                    pending_screen = None;
                    *settings_snapshot = None;
                    let result = prepare_if_dsp_in_session(session, if_dsp_session).await;
                    let undelivered = reply.send(result).is_err();
                    if undelivered && if_dsp_session.is_some() {
                        drop(restore_if_dsp_in_session(session, if_dsp_session).await);
                    }
                    if !session.is_valid() {
                        return ActorBreak::End;
                    }
                }
            }
            ControllerCommand::IfDspStatus { reply } => {
                let status = if_dsp_session
                    .as_ref()
                    .map_or_else(IfDspRadioStatus::inactive, ActiveIfDspSession::status);
                let _send_result = reply.send(status);
            }
            ControllerCommand::RetuneIfDsp {
                frequency_hz,
                reply,
            } => {
                if if_dsp_active {
                    pending_screen = None;
                    let result =
                        retune_if_dsp_in_session(session, if_dsp_session, frequency_hz).await;
                    drop(reply.send(result));
                    if !session.is_valid() {
                        return ActorBreak::End;
                    }
                } else {
                    drop(reply.send(Err(AutomationError::IfDspModeInactive)));
                }
            }
            ControllerCommand::RestoreIfDsp { reply } => {
                if if_dsp_active {
                    pending_screen = None;
                    let result = restore_if_dsp_in_session(session, if_dsp_session).await;
                    drop(reply.send(result));
                    if !session.is_valid() {
                        return ActorBreak::End;
                    }
                } else {
                    drop(reply.send(Err(AutomationError::IfDspModeInactive)));
                }
            }
            ControllerCommand::DisableDvGateway {
                expected_radio_serial_number,
                cancellation,
                reply,
            } => {
                if if_dsp_active {
                    drop(reply.send(Err(DvGatewayCatDisableError::RadioBusy {
                        detail: "IF-DSP is running".to_owned(),
                    })));
                } else {
                    return ActorBreak::DisableDvGateway {
                        expected_radio_serial_number,
                        cancellation,
                        reply,
                    };
                }
            }
            ControllerCommand::RecoverAprsCurrentMode {
                expected_radio_serial_number,
                expected_kiss_interface,
                cancellation,
                reply,
            } => {
                if if_dsp_active {
                    drop(reply.send(Err(AprsCurrentModeRecoveryError::RadioBusy {
                        detail: "IF-DSP is running".to_owned(),
                    })));
                } else {
                    return ActorBreak::RecoverAprsCurrentMode {
                        expected_radio_serial_number,
                        expected_kiss_interface,
                        cancellation,
                        reply,
                    };
                }
            }
            ControllerCommand::Shutdown => break,
        }
    }
    ActorBreak::End
}

/// How the dashboard ended, and what the session does next.
#[derive(Debug)]
enum DashboardExit {
    Resume(Result<(), AutomationError>),
    /// The session ends too.
    End(Result<(), AutomationError>),
}

/// Run the dashboard until it ends, and refuse all other commands meanwhile.
///
/// It is stopped and awaited, never dropped: a command that was sent needs its
/// answer.
async fn dashboard_loop<T: RadioTransport>(
    radio: &mut Radio<T>,
    receiver: &mut mpsc::Receiver<ControllerCommand>,
    session: &DashboardSession,
    reply: &mut oneshot::Sender<Result<(), AutomationError>>,
) -> DashboardExit {
    let run = session.run(radio);
    tokio::pin!(run);
    loop {
        let command = tokio::select! {
            result = &mut run => return DashboardExit::Resume(result),
            () = reply.closed() => {
                session.stop();
                return DashboardExit::Resume(run.await);
            }
            // Without a controller nobody can call `close`.
            command = receiver.recv() => command.unwrap_or(ControllerCommand::Shutdown),
        };
        let error = AutomationError::Dashboard {
            detail: "Stop the live dashboard before using other radio controls.".to_owned(),
        };
        let detail = "the dashboard is running".to_owned();
        match command {
            ControllerCommand::Shutdown => {
                session.stop();
                return DashboardExit::End(run.await);
            }
            ControllerCommand::Dashboard { reply, .. } => drop(reply.send(Err(error))),
            ControllerCommand::Resolve { reply, .. } => drop(reply.send(Err(error))),
            ControllerCommand::Capture { reply } => drop(reply.send(Err(error))),
            ControllerCommand::GuardedTap { reply, .. } => drop(reply.send(Err(error))),
            ControllerCommand::Memory { reply, .. } => drop(reply.send(Err(error))),
            ControllerCommand::Vfo { reply, .. } => drop(reply.send(Err(error))),
            ControllerCommand::ReadSettings { reply, .. } => drop(reply.send(Err(error))),
            ControllerCommand::ApplySettings { reply, .. } => drop(reply.send(Err(error))),
            ControllerCommand::StartAprs { reply, .. } | ControllerCommand::StopAprs { reply } => {
                drop(reply.send(Err(error)));
            }
            ControllerCommand::SendAprsMessage { reply, .. }
            | ControllerCommand::SendAprsPosition { reply, .. } => drop(reply.send(Err(error))),
            ControllerCommand::PrepareIfDsp { reply }
            | ControllerCommand::RetuneIfDsp { reply, .. }
            | ControllerCommand::RestoreIfDsp { reply } => drop(reply.send(Err(error))),
            ControllerCommand::IfDspStatus { reply } => {
                let _sent = reply.send(IfDspRadioStatus::inactive());
            }
            ControllerCommand::DisableDvGateway { reply, .. } => {
                drop(reply.send(Err(DvGatewayCatDisableError::RadioBusy { detail })));
            }
            ControllerCommand::RecoverAprsCurrentMode { reply, .. } => {
                drop(reply.send(Err(AprsCurrentModeRecoveryError::RadioBusy { detail })));
            }
        }
    }
}

/// Why APRS ends.
#[derive(Debug)]
enum AprsBreak {
    Stop {
        reply: oneshot::Sender<Result<AprsSessionStatus, AutomationError>>,
    },
    /// The session ends too: `close` was called, the controller was dropped, or
    /// the connection has failed.
    End,
}

/// Set up the TNC, run APRS until a command or a failure ends it, and leave
/// KISS mode. `started` is the result of opening the journal, `reply` waits for
/// the start.
///
/// Go on with the radio, ready for commands, and the answer that waits for the
/// check of its firmware. Or break with the end of the session.
async fn run_aprs<T: RadioTransport + 'static>(
    mut kiss: KissSession<T>,
    started: Result<(), AutomationError>,
    config: &AprsConfiguration,
    reply: oneshot::Sender<Result<AprsSessionStatus, AutomationError>>,
    receiver: &mut mpsc::Receiver<ControllerCommand>,
    aprs: &Mutex<AprsActivityStore>,
) -> ControlFlow<Result<(), AutomationError>, (Radio<T>, DeferredReply)> {
    let configured = match started {
        Ok(()) => kiss
            .configure(config.modem())
            .await
            .map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    };
    let pending = if let Err(error) = configured {
        let detail = format!("could not apply KISS parameters: {error}");
        Some(DeferredReply::FailedAprsStart { reply, detail })
    } else {
        let status = {
            let mut store = lock_aprs_store(aprs);
            store.push_session_note("The KISS parameters are set. Nothing was transmitted.");
            store.mark_active();
            store.status()
        };
        if reply.send(Ok(status)).is_err() {
            Some(DeferredReply::AbandonedAprsStart)
        } else {
            match aprs_loop(&mut kiss, receiver, aprs).await {
                AprsBreak::Stop { reply } => Some(DeferredReply::StopAprs { reply }),
                AprsBreak::End => None,
            }
        }
    };
    if pending.is_some() {
        lock_aprs_store(aprs).mark_restoring();
    }

    let (radio, left) = leave_kiss(kiss).await;
    let problem = match (left, pending) {
        (Ok(()), Some(pending)) => return ControlFlow::Continue((radio, pending)),
        (Ok(()), None) => None,
        (Err(error), pending) => {
            if let Some(pending) = pending {
                pending.fail(&error.to_string(), aprs);
            }
            Some(AutomationError::AprsRestoration {
                detail: error.to_string(),
            })
        }
    };
    let closed = end_session(radio, None).await;
    ControlFlow::Break(problem.map_or(closed, Err))
}

/// End KISS mode. If the connection has failed, open it again for that.
async fn leave_kiss<T: RadioTransport + 'static>(
    kiss: KissSession<T>,
) -> (Radio<T>, Result<(), RadioError>) {
    match kiss.exit().await {
        Ok(radio) => (radio, Ok(())),
        Err(failed) => {
            let (mut radio, error) = failed.into_parts();
            // Only then the library has not done so itself.
            let left = if matches!(error, RadioError::Kiss(_)) {
                radio.recover_cat().await
            } else {
                Err(error)
            };
            (radio, left)
        }
    }
}

async fn aprs_loop<P>(
    kiss: &mut P,
    receiver: &mut mpsc::Receiver<ControllerCommand>,
    activity_store: &Mutex<AprsActivityStore>,
) -> AprsBreak
where
    P: PacketPort,
    P::Error: std::fmt::Display,
{
    loop {
        tokio::select! {
            biased;
            command = receiver.recv() => {
                // Without a controller nobody can call `close`.
                match command.unwrap_or(ControllerCommand::Shutdown) {
                    ControllerCommand::StopAprs { reply } => return AprsBreak::Stop { reply },
                    ControllerCommand::Shutdown => {
                        lock_aprs_store(activity_store).mark_restoring();
                        return AprsBreak::End;
                    }
                    ControllerCommand::StartAprs { reply, .. } => {
                        drop(reply.send(Err(AutomationError::AprsModeActive)));
                    }
                    ControllerCommand::Capture { reply } => {
                        drop(reply.send(Err(AutomationError::AprsModeActive)));
                    }
                    ControllerCommand::GuardedTap { reply, .. } => {
                        drop(reply.send(Err(AutomationError::AprsModeActive)));
                    }
                    ControllerCommand::Dashboard { reply, .. } => {
                        drop(reply.send(Err(AutomationError::AprsModeActive)));
                    }
                    ControllerCommand::Resolve { reply, .. } => {
                        drop(reply.send(Err(AutomationError::AprsModeActive)));
                    }
                    ControllerCommand::Memory { reply, .. } => {
                        drop(reply.send(Err(AutomationError::AprsModeActive)));
                    }
                    ControllerCommand::Vfo { reply, .. } => {
                        drop(reply.send(Err(AutomationError::AprsModeActive)));
                    }
                    ControllerCommand::ReadSettings { reply, .. } => {
                        drop(reply.send(Err(AutomationError::AprsModeActive)));
                    }
                    ControllerCommand::ApplySettings { reply, .. } => {
                        drop(reply.send(Err(AutomationError::AprsModeActive)));
                    }
                    ControllerCommand::PrepareIfDsp { reply }
                    | ControllerCommand::RetuneIfDsp { reply, .. }
                    | ControllerCommand::RestoreIfDsp { reply } => {
                        drop(reply.send(Err(AutomationError::AprsModeActive)));
                    }
                    ControllerCommand::IfDspStatus { reply } => {
                        let _send_result = reply.send(IfDspRadioStatus::inactive());
                    }
                    ControllerCommand::DisableDvGateway { reply, .. } => {
                        drop(reply.send(Err(DvGatewayCatDisableError::RadioBusy {
                            detail: "APRS is running".to_owned(),
                        })));
                    }
                    ControllerCommand::RecoverAprsCurrentMode { reply, .. } => {
                        drop(reply.send(Err(AprsCurrentModeRecoveryError::RadioBusy {
                            detail: "APRS is running".to_owned(),
                        })));
                    }
                    ControllerCommand::SendAprsMessage {
                        addressee,
                        text,
                        message_id,
                        reply,
                    } => {
                        let packet = lock_aprs_store(activity_store).build_message(
                            &addressee,
                            &text,
                            message_id.as_deref(),
                        );
                        let sent = transmit_aprs(kiss, activity_store, "message", packet).await;
                        drop(reply.send(sent));
                    }
                    ControllerCommand::SendAprsPosition {
                        latitude,
                        longitude,
                        comment,
                        reply,
                    } => {
                        let packet = lock_aprs_store(activity_store)
                            .build_position(latitude, longitude, &comment);
                        let sent = transmit_aprs(kiss, activity_store, "position", packet).await;
                        drop(reply.send(sent));
                    }
                }
            }
            heard = kiss.receive() => {
                match heard {
                    Ok(heard) => {
                        drop(lock_aprs_store(activity_store).push_received(heard));
                    }
                    Err(error) => {
                        lock_aprs_store(activity_store).mark_failed(format!(
                            "KISS receive failed: {error}"
                        ));
                        return AprsBreak::End;
                    }
                }
            }
        }
    }
}

/// Send `packet` and put the transmission or its failure into the store.
async fn transmit_aprs<P>(
    kiss: &mut P,
    activity_store: &Mutex<AprsActivityStore>,
    kind: &str,
    packet: Result<Ax25Packet, AutomationError>,
) -> Result<AprsActivityRecord, AutomationError>
where
    P: PacketPort,
    P::Error: std::fmt::Display,
{
    let packet = packet?;
    let record_failure = |error: P::Error| {
        let detail = format!("{kind} transmit failed: {error}");
        lock_aprs_store(activity_store).push_operation_error(detail.clone());
        detail
    };
    // This fails only if the connection has failed before.
    kiss.queue_packet(&packet)
        .map_err(|error| AutomationError::AprsOperation {
            detail: record_failure(error),
        })?;
    kiss.flush()
        .await
        .map_err(|error| AutomationError::AprsTransmissionUncertain {
            detail: record_failure(error),
        })?;
    Ok(lock_aprs_store(activity_store).push_transmitted(&packet))
}

fn lock_aprs_store(store: &Mutex<AprsActivityStore>) -> MutexGuard<'_, AprsActivityStore> {
    match store.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

async fn capture_screen(
    session: &mut AutomationSession<'_, SwiftByteTransport>,
    next_screen_lease: &mut u64,
) -> Result<PendingScreen, AutomationError> {
    let lease_id = ScreenLeaseId::from_nonzero(take_identifier(next_screen_lease)?);
    let snapshot =
        session
            .capture_screen()
            .await
            .map_err(|error| AutomationError::ScreenCapture {
                detail: error.to_string(),
            })?;
    Ok(PendingScreen { lease_id, snapshot })
}

async fn guarded_tap(
    session: &mut AutomationSession<'_, SwiftByteTransport>,
    pending_screen: &mut Option<PendingScreen>,
    settings_snapshot: &mut Option<SettingsSnapshot>,
    next_screen_lease: &mut u64,
    lease_id: ScreenLeaseId,
    key: FrontPanelKey,
) -> Result<GuardedTapResult, AutomationError> {
    let snapshot = take_screen(pending_screen, lease_id)?;
    let outcome = session
        .guarded_tap_key(&snapshot, key.into())
        .await
        .map_err(map_guarded_error)?;
    let disposition = match outcome.kind() {
        GuardedKeyOutcomeKind::Dispatched => GuardedTapDisposition::Dispatched,
        GuardedKeyOutcomeKind::ContextChanged => GuardedTapDisposition::ContextChanged,
        GuardedKeyOutcomeKind::DeadlineExpired => GuardedTapDisposition::DispatchedAfterDeadline,
    };
    if matches!(
        disposition,
        GuardedTapDisposition::Dispatched | GuardedTapDisposition::DispatchedAfterDeadline
    ) {
        // The key can have changed any setting. Before the first `await` of the
        // new picture, so that a failure there keeps no old snapshot.
        *settings_snapshot = None;
    }

    let post = capture_screen(session, next_screen_lease)
        .await
        .map_err(|error| AutomationError::PostTapCapture {
            disposition: disposition.label().to_owned(),
            detail: error.to_string(),
        })?;
    let screen = remote_screen(&post.snapshot, post.lease_id);
    *pending_screen = Some(post);
    Ok(GuardedTapResult {
        disposition,
        screen,
    })
}

fn remote_screen(snapshot: &AutomationSnapshot, lease_id: ScreenLeaseId) -> RemoteScreenFrame {
    RemoteScreenFrame {
        lease_id,
        width: u32::try_from(SCREEN_WIDTH).unwrap_or(240),
        height: u32::try_from(SCREEN_HEIGHT).unwrap_or(180),
        row_bytes: u32::try_from(SCREEN_WIDTH * 4).unwrap_or(960),
        rgb565_le: snapshot.frame().rgb565_le().to_vec(),
        rgba8888: render_rgba8888(snapshot.frame()),
        generation: snapshot.metadata().generation(),
        crc32: snapshot.metadata().crc32(),
        command_count: snapshot.metadata().command_count(),
        seqlock: snapshot.metadata().seqlock(),
    }
}

/// Convert the picture to four bytes per pixel, from the top row down.
fn render_rgba8888(frame: &kenwood_thd75::screen::ScreenFrame) -> Vec<u8> {
    let rgb888 = frame.to_rgb888();
    let mut output = Vec::with_capacity(SCREEN_WIDTH * SCREEN_HEIGHT * 4);
    for pixel in rgb888.as_chunks::<3>().0 {
        output.extend_from_slice(pixel);
        output.push(u8::MAX);
    }
    output
}

async fn read_settings<T: RadioTransport>(
    radio: &mut Radio<T>,
    requested_ids: Option<&[String]>,
    next_snapshot_id: &mut u64,
) -> Result<(SettingReadResult, SettingsSnapshot), AutomationError> {
    let snapshot_id = SettingSnapshotId::from_nonzero(take_identifier(next_snapshot_id)?);
    ensure_settings_target(radio, false).await?;
    let fields = select_fields(requested_ids)?;
    let pages = pages_for_fields(&fields)?;
    let live_pages = radio.read_memory_pages(&pages).await.map_err(|error| {
        error
            .ended_early()
            .unwrap_or_else(|| AutomationError::SettingsRead {
                detail: error.to_string(),
            })
    })?;
    let page_map: BTreeMap<u16, [u8; PAGE_SIZE]> = live_pages
        .into_iter()
        .map(|(page, data)| (page.as_raw(), data))
        .collect();
    let field_ids: Vec<String> = fields
        .iter()
        .map(|field| field.descriptor.name.to_owned())
        .collect();
    let values = decode_values(&field_ids, &page_map)?;
    let result = SettingReadResult {
        snapshot_id,
        values,
    };
    let snapshot = SettingsSnapshot {
        id: snapshot_id,
        pages: page_map,
        field_ids,
    };
    Ok((result, snapshot))
}

async fn apply_settings<T: RadioTransport>(
    radio: &mut Radio<T>,
    cached_snapshot: &mut Option<SettingsSnapshot>,
    next_snapshot_id: &mut u64,
    changes: &[SettingChange],
    files: &ChangeFiles,
    reading: &McpStop,
) -> Result<SettingApplyReport, AutomationError> {
    let journal = files.file(ChangeKind::Settings);
    if *next_snapshot_id == 0 {
        return Err(AutomationError::IdentifierExhausted);
    }
    let validation = validate_changes(changes);
    if !validation.accepted {
        return Err(AutomationError::InvalidSettingsPlan {
            detail: validation
                .batch_error
                .unwrap_or_else(|| "at least one change is not valid".to_owned()),
        });
    }
    let (patches, fields) = build_patch_plan(changes)
        .map_err(|detail| AutomationError::InvalidSettingsPlan { detail })?;
    let snapshot_id = changes
        .first()
        .map(|change| change.snapshot_id)
        .ok_or_else(|| AutomationError::InvalidSettingsPlan {
            detail: "there is no change".to_owned(),
        })?;
    let snapshot = cached_snapshot
        .as_ref()
        .ok_or(AutomationError::SettingsSnapshotUnavailable { snapshot_id })?;
    if snapshot.id != snapshot_id {
        return Err(AutomationError::SettingsSnapshotUnavailable { snapshot_id });
    }

    verify_setting_preconditions(changes, &fields, snapshot, &patches)?;
    // The set can still be used if the earlier change is accepted.
    if journal.inspect().map_err(changes::failure)?.is_some() {
        return Err(changes::failure(RecoveryError::Pending));
    }
    ensure_settings_target(radio, true).await?;

    let consumed = cached_snapshot
        .take()
        .ok_or(AutomationError::SettingsSnapshotUnavailable { snapshot_id })?;
    let replacements = replacement_pages(&consumed.pages, &patches)?;
    let exchanges: Vec<McpPageExchange> =
        patches
            .pages()
            .map(|page| {
                let raw_page = page.as_raw();
                let expected = consumed
                    .pages
                    .get(&raw_page)
                    .copied()
                    .ok_or(AutomationError::SettingsSnapshotUnavailable { snapshot_id })?;
                let replacement = replacements.get(&raw_page).copied().ok_or_else(|| {
                    AutomationError::Internal {
                        detail: format!("page 0x{raw_page:04X} to write is missing"),
                    }
                })?;
                Ok(McpPageExchange::new(page, expected, replacement))
            })
            .collect::<Result<_, AutomationError>>()?;

    let pages_written: Vec<u16> = radio
        .compare_exchange_memory_pages_journaled(&exchanges, journal)
        .await
        .map_err(|error| match error {
            RecoveryError::Pages(error) => map_exchange_error(&error),
            error => changes::failure(error),
        })?
        .into_iter()
        .map(WritableMcpPage::as_raw)
        .collect();
    // Every page was read back, so nothing is left to undo. A change that wrote
    // nothing has no file.
    if !pages_written.is_empty() {
        journal
            .discard()
            .map_err(|error| changes::failure(format!("the settings were written, but {error}")))?;
    }

    // From here on this only reads.
    radio.set_mcp_stop(reading.clone());
    let (refreshed_values, refreshed_snapshot) =
        refresh_settings_after_apply(radio, consumed, next_snapshot_id, &pages_written).await?;
    let verified_changes =
        verify_refreshed_changes(changes, &refreshed_values.values, &pages_written);
    *cached_snapshot = Some(refreshed_snapshot);
    let change_results = verified_changes?;

    Ok(SettingApplyReport {
        previous_snapshot_id: snapshot_id,
        pages_written,
        changes: change_results,
        refreshed_values,
    })
}

async fn refresh_settings_after_apply<T: RadioTransport>(
    radio: &mut Radio<T>,
    consumed: SettingsSnapshot,
    next_snapshot_id: &mut u64,
    pages_written: &[u16],
) -> Result<(SettingReadResult, SettingsSnapshot), AutomationError> {
    let refresh_pages = consumed
        .pages
        .keys()
        .copied()
        .map(|page| {
            McpPage::new(page).map_err(|error| AutomationError::SettingsApply {
                phase: SettingApplyPhase::LiveRefresh,
                possibly_written_pages: pages_written.to_vec(),
                cleanup_detail: None,
                detail: format!("page 0x{page:04X} cannot be read again: {error}"),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let refreshed_pages = radio
        .read_memory_pages(&refresh_pages)
        .await
        .map_err(|error| map_refresh_error(&error, pages_written))?
        .into_iter()
        .map(|(page, data)| (page.as_raw(), data))
        .collect::<BTreeMap<_, _>>();
    let refreshed_records =
        decode_values(&consumed.field_ids, &refreshed_pages).map_err(|error| {
            AutomationError::SettingsApply {
                phase: SettingApplyPhase::LiveDecode,
                possibly_written_pages: pages_written.to_vec(),
                cleanup_detail: None,
                detail: format!("the values could not be decoded: {error}"),
            }
        })?;
    let refreshed_snapshot_id = SettingSnapshotId::from_nonzero(take_identifier(next_snapshot_id)?);
    let refreshed_values = SettingReadResult {
        snapshot_id: refreshed_snapshot_id,
        values: refreshed_records,
    };
    let refreshed_snapshot = SettingsSnapshot {
        id: refreshed_snapshot_id,
        pages: refreshed_pages,
        field_ids: consumed.field_ids,
    };
    Ok((refreshed_values, refreshed_snapshot))
}

fn verify_refreshed_changes(
    changes: &[SettingChange],
    refreshed: &[SettingValueRecord],
    pages_written: &[u16],
) -> Result<Vec<SettingChangeResult>, AutomationError> {
    let live_values: BTreeMap<&str, &SettingValue> = refreshed
        .iter()
        .map(|record| (record.setting_id.as_str(), &record.value))
        .collect();
    changes
        .iter()
        .map(|change| {
            let actual = live_values.get(change.setting_id.as_str()).ok_or_else(|| {
                AutomationError::SettingsApply {
                    phase: SettingApplyPhase::LiveVerification,
                    possibly_written_pages: pages_written.to_vec(),
                    cleanup_detail: None,
                    detail: format!(
                        "the settings were written, but {} was not read again",
                        change.setting_id
                    ),
                }
            })?;
            if *actual != &change.desired_value {
                return Err(AutomationError::SettingsApply {
                    phase: SettingApplyPhase::LiveVerification,
                    possibly_written_pages: pages_written.to_vec(),
                    cleanup_detail: None,
                    detail: format!(
                        "{} was read again as {actual:?}, not as {:?}; pages {pages_written:?} were written",
                        change.setting_id, change.desired_value
                    ),
                });
            }
            Ok(SettingChangeResult {
                setting_id: change.setting_id.clone(),
                outcome: if change.expected_value == change.desired_value {
                    SettingChangeOutcome::AlreadyCurrent
                } else {
                    SettingChangeOutcome::Applied
                },
                value: (*actual).clone(),
            })
        })
        .collect()
}

fn verify_setting_preconditions(
    changes: &[SettingChange],
    fields: &[&MenuField],
    snapshot: &SettingsSnapshot,
    patches: &PatchSet,
) -> Result<(), AutomationError> {
    let reviewed_ids: BTreeSet<&str> = snapshot.field_ids.iter().map(String::as_str).collect();
    for change in changes {
        if !reviewed_ids.contains(change.setting_id.as_str()) {
            return Err(AutomationError::SettingPreconditionFailed {
                setting_id: change.setting_id.clone(),
                expected: format!("{:?}", change.expected_value),
                actual: format!("not among the values {}", snapshot.id),
            });
        }
    }
    let field_ids = fields
        .iter()
        .map(|field| field.descriptor.name.to_owned())
        .collect::<Vec<_>>();
    let reviewed_values = decode_values(&field_ids, &snapshot.pages)?;
    for (change, reviewed) in changes.iter().zip(&reviewed_values) {
        if change.expected_value != reviewed.value {
            return Err(AutomationError::SettingPreconditionFailed {
                setting_id: change.setting_id.clone(),
                expected: format!("{:?}", change.expected_value),
                actual: format!("{:?}", reviewed.value),
            });
        }
    }
    if patches
        .pages()
        .any(|page| !snapshot.pages.contains_key(&page.as_raw()))
    {
        return Err(AutomationError::SettingsSnapshotUnavailable {
            snapshot_id: snapshot.id,
        });
    }
    Ok(())
}

async fn ensure_settings_target<T: RadioTransport>(
    radio: &mut Radio<T>,
    applying: bool,
) -> Result<(), AutomationError> {
    radio
        .verify_mcp_schema_target()
        .await
        .map_err(|error| settings_operation_error(applying, error.to_string()))
}

fn settings_operation_error(applying: bool, detail: String) -> AutomationError {
    if applying {
        AutomationError::SettingsApply {
            phase: SettingApplyPhase::Preflight,
            possibly_written_pages: Vec::new(),
            cleanup_detail: None,
            detail,
        }
    } else {
        AutomationError::SettingsRead { detail }
    }
}

fn select_fields(
    requested_ids: Option<&[String]>,
) -> Result<Vec<&'static MenuField>, AutomationError> {
    let fields: Vec<&'static MenuField> = match requested_ids {
        None => MCP_D75_MENU_FIELDS
            .iter()
            .filter(|field| !field.is_blob)
            .collect(),
        Some(ids) => ids
            .iter()
            .map(|identifier| {
                menu_field(identifier).ok_or_else(|| AutomationError::SettingsRead {
                    detail: format!("unknown setting identifier {identifier}"),
                })
            })
            .collect::<Result<_, _>>()?,
    };
    let mut unique = BTreeSet::new();
    for field in &fields {
        if !unique.insert(field.descriptor.name) {
            return Err(AutomationError::SettingsRead {
                detail: format!(
                    "setting identifier {} was requested more than once",
                    field.descriptor.name
                ),
            });
        }
    }
    Ok(fields)
}

fn pages_for_fields(fields: &[&MenuField]) -> Result<Vec<McpPage>, AutomationError> {
    let mut pages = BTreeSet::new();
    for field in fields {
        pages.extend(
            field
                .descriptor
                .pages()
                .map_err(|error| AutomationError::SettingsRead {
                    detail: error.to_string(),
                })?,
        );
    }
    Ok(pages.into_iter().collect())
}

fn decode_values(
    field_ids: &[String],
    pages: &BTreeMap<u16, [u8; PAGE_SIZE]>,
) -> Result<Vec<SettingValueRecord>, AutomationError> {
    let snapshot_pages = pages
        .iter()
        .map(|(&page, data)| {
            McpPage::new(page)
                .map(|page| (page, *data))
                .map_err(|error| AutomationError::SettingsRead {
                    detail: error.to_string(),
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let snapshot = MenuFieldSnapshot::from_pages(snapshot_pages).map_err(|error| {
        AutomationError::SettingsRead {
            detail: error.to_string(),
        }
    })?;
    field_ids
        .iter()
        .map(|identifier| {
            let field = menu_field(identifier).ok_or_else(|| AutomationError::SettingsRead {
                detail: format!("unknown setting identifier {identifier} in the values"),
            })?;
            let value =
                snapshot
                    .stored_value(field)
                    .map_err(|error| AutomationError::SettingsRead {
                        detail: error.to_string(),
                    })?;
            Ok(SettingValueRecord {
                setting_id: field.descriptor.name.to_owned(),
                value: setting_value(value),
            })
        })
        .collect()
}

fn setting_value(value: DecodedFieldValue) -> SettingValue {
    match value {
        DecodedFieldValue::Unsigned(value) => SettingValue::Unsigned { value },
        DecodedFieldValue::Signed(value) => SettingValue::Signed { value },
        DecodedFieldValue::Bool(value) => SettingValue::Boolean { value },
        DecodedFieldValue::Text(value) => SettingValue::Text { value },
        DecodedFieldValue::Bytes(value) => SettingValue::Bytes { value },
    }
}

fn replacement_pages(
    expected: &BTreeMap<u16, [u8; PAGE_SIZE]>,
    patches: &PatchSet,
) -> Result<BTreeMap<u16, [u8; PAGE_SIZE]>, AutomationError> {
    let mut replacements = BTreeMap::new();
    for page in patches.pages() {
        let raw_page = page.as_raw();
        let mut replacement =
            expected
                .get(&raw_page)
                .copied()
                .ok_or_else(|| AutomationError::Internal {
                    detail: format!("page 0x{raw_page:04X} as it was read is missing"),
                })?;
        let patch = patches
            .page(page)
            .ok_or_else(|| AutomationError::Internal {
                detail: format!("the change of page 0x{raw_page:04X} is missing"),
            })?;
        patch.apply_to_page(&mut replacement);
        let _previous = replacements.insert(raw_page, replacement);
    }
    Ok(replacements)
}

fn map_refresh_error(error: &RadioError, pages_written: &[u16]) -> AutomationError {
    let cleanup_detail = match error {
        RadioError::NoCatAfterMcp { cause: cleanup }
        | RadioError::McpOperationAndCleanupFailed { cleanup, .. } => Some(cleanup.to_string()),
        _ => None,
    };
    AutomationError::SettingsApply {
        phase: SettingApplyPhase::LiveRefresh,
        possibly_written_pages: pages_written.to_vec(),
        cleanup_detail,
        detail: error.to_string(),
    }
}

fn map_exchange_error(error: &McpPageExchangeError) -> AutomationError {
    if let Some(ended) = error.ended_early() {
        return ended;
    }
    if matches!(
        &error,
        McpPageExchangeError::Operation { operation, .. }
            if matches!(operation.as_ref(), McpPageExchangeOperationError::CompareMismatch { .. })
    ) {
        return AutomationError::SettingsSnapshotStale {
            detail: error.to_string(),
        };
    }
    let cleanup_detail = match error {
        McpPageExchangeError::Cleanup { cleanup, .. }
        | McpPageExchangeError::OperationAndCleanup { cleanup, .. } => Some(cleanup.to_string()),
        _ => None,
    };
    AutomationError::SettingsApply {
        phase: SettingApplyPhase::Exchange,
        possibly_written_pages: error
            .possibly_written_pages()
            .iter()
            .map(|page| page.as_raw())
            .collect(),
        cleanup_detail,
        detail: error.to_string(),
    }
}

fn map_guarded_error(error: GuardedKeyError) -> AutomationError {
    match error {
        GuardedKeyError::SnapshotUnavailable | GuardedKeyError::SnapshotExpired { .. } => {
            AutomationError::ScreenLeaseUnavailable
        }
        other => AutomationError::GuardedInput {
            detail: other.to_string(),
        },
    }
}

/// The task of a session has panicked.
fn session_failed() -> AutomationError {
    AutomationError::Internal {
        detail: "the connection to the radio ended before the answer came".to_owned(),
    }
}

const fn take_identifier(next: &mut u64) -> Result<NonZeroU64, AutomationError> {
    let current = *next;
    let Some(identifier) = NonZeroU64::new(current) else {
        return Err(AutomationError::IdentifierExhausted);
    };
    *next = if current == u64::MAX { 0 } else { current + 1 };
    Ok(identifier)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aprs::{AprsActivityDirection, AprsActivityKind, AprsSessionPhase};
    use crate::if_dsp_radio::engage_if_dsp_radio;
    use crate::if_dsp_radio::tests::{queue_engage_script, queue_restore_script};
    use crate::script::{EndsAt, Script, ScriptedConnection, SharedScript};
    use kenwood_thd75::protocol::programming;
    use kenwood_thd75::screen::{SCREEN_BYTES, ScreenFrame};
    use kenwood_thd75::types::{Band, TncDataBand};
    use kenwood_transport::{MockTransport, TransportError};
    use std::time::Duration;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The byte at both ends of a KISS frame.
    const FEND: u8 = 0xC0;

    /// The byte that begins an escape in a KISS frame.
    const FESC: u8 = 0xDB;

    #[test]
    fn a_failed_second_read_names_the_written_pages_and_the_cleanup() {
        let failure = RadioError::McpOperationAndCleanupFailed {
            operation: Box::new(RadioError::McpInterrupted),
            cleanup: Box::new(RadioError::MemoryReadUnfinished),
        };
        let mapped = map_refresh_error(&failure, &[0x10, 0x11]);
        assert!(
            matches!(mapped, AutomationError::SettingsApply {
                phase: SettingApplyPhase::LiveRefresh,
                possibly_written_pages, cleanup_detail: Some(cleanup), detail,
            } if possibly_written_pages == [0x10, 0x11]
                && cleanup == RadioError::MemoryReadUnfinished.to_string()
                && detail == failure.to_string()),
            "the written pages or the failed cleanup are missing"
        );
    }

    #[test]
    fn a_failed_write_names_the_written_pages_and_the_cleanup() -> TestResult {
        let page = WritableMcpPage::new(0x10)?;
        let failure = McpPageExchangeError::OperationAndCleanup {
            possibly_written_pages: vec![page],
            operation: Box::new(McpPageExchangeOperationError::Write {
                page,
                source: Box::new(RadioError::McpInterrupted),
            }),
            cleanup: Box::new(RadioError::MemoryReadUnfinished),
        };
        let mapped = map_exchange_error(&failure);
        assert!(
            matches!(mapped, AutomationError::SettingsApply {
            phase: SettingApplyPhase::Exchange,
            possibly_written_pages, cleanup_detail: Some(cleanup), detail,
        } if possibly_written_pages == [0x10] && !cleanup.is_empty() && detail == failure.to_string()),
            "write or cleanup outcome was flattened"
        );
        Ok(())
    }

    /// What a radio with the automation reports.
    fn reported() -> Result<AutomationAbiRecord, Box<dyn std::error::Error>> {
        Ok(AutomationAbiRecord::new(
            AutomationAbi::SUPPORTED,
            &SerialNumber::new("SYN00001")?,
            &FirmwareIdentity::new("1.03.AZM")?,
        ))
    }

    #[tokio::test]
    async fn a_session_keeps_what_the_radio_says_about_itself() -> TestResult {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03.AZM\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        let (serial, firmware) = accept_radio(&mut Radio::new(mock)).await?;
        let abi = AutomationAbiRecord::new(AutomationAbi::SUPPORTED, &serial, &firmware);
        assert_eq!(abi, reported()?);
        assert_eq!(abi.radio_serial_number(), "SYN00001");
        assert_eq!(abi.firmware(), "1.03.AZM");
        Ok(())
    }

    #[tokio::test]
    async fn no_session_begins_with_another_firmware_or_without_an_answer() -> TestResult {
        let unsupported = |version: &str| AutomationError::UnsupportedFirmware {
            firmware: UnsupportedFirmware {
                actual: version.to_owned(),
                required: "1.03.AZM".to_owned(),
            },
        };
        for (firmware, expected) in [
            ("FV 1.03\r", Some(unsupported("1.03"))),
            ("FV 1.03.000\r", Some(unsupported("1.03.000"))),
            ("FV 1.04\r", Some(unsupported("1.04"))),
            ("?\r", None),
        ] {
            let mut script = MockTransport::new();
            script.expect(b"ID\r", b"ID TH-D75\r");
            script.expect(b"FV\r", firmware.as_bytes());
            script.expect(b"AE\r", b"AE SYN00001,K01\r");
            let connection = ScriptedConnection::new(script);
            let directory = std::env::temp_dir().display().to_string();

            let error = AutomationController::connect(connection.clone(), directory)
                .await
                .err()
                .ok_or("a session began")?;

            let mut questions = vec![b"ID\r".to_vec(), b"FV\r".to_vec(), b"AE\r".to_vec()];
            if let Some(expected) = expected {
                assert_eq!(error, expected, "after {firmware:?}");
            } else {
                assert!(
                    matches!(&error, AutomationError::AutomationQualification { detail }
                        if detail.contains("firmware version")),
                    "after {firmware:?}: {error:?}"
                );
                questions.truncate(2);
            }
            assert_eq!(connection.sent().await, questions, "after {firmware:?}");
            assert!(connection.touched(), "it is still open after {firmware:?}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn the_dashboard_refuses_other_calls_and_puts_ai_back_at_the_end() -> TestResult {
        for close in [false, true] {
            let mut mock = crate::dashboard::tests::until_stopped();
            let session = DashboardSession::new();
            let (mut reply, result) = oneshot::channel();
            let mut waiting = Some(result);
            let (commands, mut receiver) = mpsc::channel(1);
            let mut radio = Radio::new(crate::script::Script(&mut mock));
            let control = async {
                while session.snapshot().is_none() {
                    tokio::task::yield_now().await;
                }
                let (reply, capture) = oneshot::channel();
                commands.send(ControllerCommand::Capture { reply }).await?;
                assert!(matches!(
                    capture.await?,
                    Err(AutomationError::Dashboard { .. })
                ));
                if close {
                    commands.send(ControllerCommand::Shutdown).await?;
                } else {
                    drop(waiting.take());
                }
                Ok::<(), Box<dyn std::error::Error>>(())
            };
            let (exit, requests) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(
                    dashboard_loop(&mut radio, &mut receiver, &session, &mut reply),
                    control
                )
            })
            .await?;
            requests?;
            assert!(matches!(
                (close, exit),
                (true, DashboardExit::End(Ok(()))) | (false, DashboardExit::Resume(Ok(())))
            ));
            mock.assert_complete();
        }
        Ok(())
    }

    /// The calls that a session gets.
    type Calls = mpsc::Receiver<ControllerCommand>;

    /// Where a session leaves its result.
    type End = watch::Sender<Option<Result<(), AutomationError>>>;

    /// Return a controller for a session that the test plays.
    fn controller() -> Result<(Arc<AutomationController>, Calls, End), Box<dyn std::error::Error>> {
        let (commands, receiver) = mpsc::channel(8);
        let (end, ended) = watch::channel(None);
        let controller = Arc::new(AutomationController {
            commands,
            ended,
            early_end: EarlyEnd::default(),
            files: ChangeFiles::new(&std::env::temp_dir(), &SerialNumber::new("SYN00001")?),
            abi: reported()?,
            aprs: Arc::new(Mutex::new(AprsActivityStore::default())),
            dv_gateway_disable_cancellation: Arc::new(RecoveryCancellation::default()),
            aprs_current_mode_recovery_cancellation: Arc::new(RecoveryCancellation::default()),
        });
        Ok((controller, receiver, end))
    }

    #[tokio::test(start_paused = true)]
    async fn every_close_waits_for_the_end_and_tells_how_it_was() -> TestResult {
        let left = AutomationError::IfDspRestoration {
            detail: "not put back: squelch level of Band B".to_owned(),
        };
        let (controller, mut receiver, end) = controller()?;
        let session = async {
            let command = receiver.recv().await;
            assert!(
                matches!(command, Some(ControllerCommand::Shutdown)),
                "{command:?}"
            );
            // It puts the settings back.
            tokio::time::sleep(Duration::from_secs(9)).await;
            drop(receiver);
            end.send(Some(Err(left.clone())))
        };
        let begin = tokio::time::Instant::now();
        let closes = async {
            let both = tokio::join!(controller.clone().close(), controller.clone().close());
            (both, begin.elapsed())
        };
        let (((first, second), waited), sent) =
            tokio::time::timeout(Duration::from_secs(60), async {
                tokio::join!(closes, session)
            })
            .await?;
        sent?;
        assert_eq!(waited, Duration::from_secs(9), "the session has ended");
        assert_eq!(first, Err(left.clone()), "the first call");
        assert_eq!(second, Err(left.clone()), "a call while it ends");
        assert_eq!(controller.close().await, Err(left), "a call afterwards");
        Ok(())
    }

    #[tokio::test]
    async fn close_ends_only_reads_early_and_end_early_ends_every_transfer() -> TestResult {
        let reads = [
            ActorBreak::ReadSettings {
                setting_ids: None,
                reply: oneshot::channel().0,
            },
            ActorBreak::Memory {
                request: MemoryRequest::checked("SYN00001", None)?,
                reply: oneshot::channel().0,
            },
        ];
        let writes = [
            ActorBreak::ApplySettings {
                changes: Vec::new(),
                reply: oneshot::channel().0,
            },
            ActorBreak::Vfo {
                request: VfoRequest::Restore,
                reply: oneshot::channel().0,
            },
        ];
        // Which reads and which writes are told to end early.
        let told = |controller: &AutomationController| {
            [&reads, &writes].map(|calls| {
                calls
                    .each_ref()
                    .map(|call| call.stop(&controller.early_end).is_requested())
            })
        };

        let (closing, receiver, end) = controller()?;
        assert_eq!(told(&closing), [[false; 2], [false; 2]], "before");
        drop(receiver);
        end.send(Some(Ok(())))?;
        closing.clone().close().await?;
        assert_eq!(told(&closing), [[true; 2], [false; 2]], "`close`");

        let (without_time, _receiver, _end) = controller()?;
        without_time.clone().end_early();
        assert_eq!(told(&without_time), [[true; 2], [true; 2]], "`end_early`");
        Ok(())
    }

    /// The user has to know whether a call that got no answer can have changed the
    /// radio.
    #[tokio::test(start_paused = true)]
    async fn a_call_without_an_answer_tells_whether_it_began() -> TestResult {
        for ends_in_order in [true, false] {
            let (controller, receiver, end) = controller()?;
            let call = controller.clone().apply_setting_changes(Vec::new());
            let session = async move {
                while receiver.is_empty() {
                    tokio::task::yield_now().await;
                }
                // The call still waits when the session ends.
                drop(receiver);
                tokio::time::sleep(Duration::from_secs(9)).await;
                if ends_in_order {
                    end.send(Some(Ok(())))
                } else {
                    drop(end);
                    Ok(())
                }
            };
            let (result, sent) = tokio::time::timeout(Duration::from_secs(60), async {
                tokio::join!(call, session)
            })
            .await?;
            sent?;
            match result {
                Err(AutomationError::ControllerClosed) if ends_in_order => {}
                Err(AutomationError::Internal { .. }) if !ends_in_order => {}
                other => return Err(format!("{ends_in_order}: {other:?}").into()),
            }
            let later = controller.if_dsp_status().await;
            assert_eq!(
                later,
                Err(AutomationError::ControllerClosed),
                "a later call"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_session_ends_when_its_controller_is_dropped() -> TestResult {
        let (controller, mut receiver, _end) = controller()?;
        drop(controller);
        assert!(receiver.recv().await.is_none(), "a way to call it is left");
        Ok(())
    }

    #[tokio::test]
    async fn an_error_afterwards_keeps_the_error_of_the_tuning() -> TestResult {
        let (controller, mut receiver, _end) = controller()?;
        let operation = controller.clone().vfo(VfoAction::Restore);
        tokio::pin!(operation);
        let command = tokio::select! {
            command = receiver.recv() => command,
            result = &mut operation => return Err(format!("early VFO reply {result:?}").into()),
        };
        let Some(ControllerCommand::Vfo {
            request: VfoRequest::Restore,
            reply,
        }) = command
        else {
            return Err("expected a restore request".into());
        };
        let deferred = DeferredReply::Vfo {
            reply,
            result: Err(AutomationError::VfoOperation {
                detail: "Readback mismatch".to_owned(),
            }),
        };
        deferred.fail("no answer", &controller.aprs);
        assert_eq!(
            operation.await.err(),
            Some(AutomationError::AutomationRestoration {
                operation: "the VFO request".to_owned(),
                completed: false,
                detail: "no answer; before that: VFO operation failed: Readback mismatch"
                    .to_owned(),
            })
        );
        Ok(())
    }

    #[test]
    fn a_call_that_succeeded_says_so_if_the_radio_cannot_be_checked() -> TestResult {
        let aprs = Mutex::new(AprsActivityStore::default());
        let (reply, mut response) = oneshot::channel();
        let deferred = DeferredReply::Resolve {
            reply,
            result: Ok(ChangeResult::Restored),
        };
        deferred.fail("no answer", &aprs);
        let error = response.try_recv()?.err().ok_or("no error")?;
        assert_eq!(
            error,
            AutomationError::AutomationRestoration {
                operation: "the recovery".to_owned(),
                completed: true,
                detail: "no answer".to_owned(),
            }
        );
        assert_eq!(
            error.to_string(),
            "after the recovery, the radio could not be checked: no answer; the call itself succeeded"
        );
        Ok(())
    }

    #[tokio::test]
    async fn wrong_aprs_arguments_are_refused_before_the_session_gets_them() -> TestResult {
        let (controller, mut receiver, _end) = controller()?;
        let invalid = AprsSessionConfig {
            tx_delay_10ms: 121,
            ..Default::default()
        };
        let authority = AprsStartAuthority::SettingsSnapshot {
            snapshot_id: SettingSnapshotId::new(1)?,
            expected_kiss_interface: AprsKissInterface::Usb,
        };
        let result = tokio::select! {
            result = controller.clone().start_aprs(invalid, authority) => result,
            queued = receiver.recv() => {
                assert!(queued.is_none(), "invalid configuration entered the actor queue: {queued:?}");
                Err(AutomationError::ControllerClosed)
            }
        };
        assert!(
            matches!(
                result,
                Err(AutomationError::InvalidAprsConfiguration { .. })
            ),
            "{result:?}"
        );
        assert!(
            matches!(receiver.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
            "invalid configuration entered the actor queue"
        );
        let authority = AprsStartAuthority::CurrentModeRecovery {
            expected_radio_serial_number: "invalid".to_owned(),
            expected_data_band: crate::aprs::TncDataBand::A,
        };
        let result = tokio::select! {
            result = controller.clone().start_aprs(AprsSessionConfig::default(), authority) => result,
            queued = receiver.recv() => {
                assert!(queued.is_none(), "invalid identity entered the actor queue: {queued:?}");
                Err(AutomationError::ControllerClosed)
            }
        };
        assert!(
            matches!(result, Err(AutomationError::AprsStartAuthority { .. })),
            "{result:?}"
        );
        assert!(
            matches!(receiver.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
            "invalid identity entered the actor queue"
        );
        Ok(())
    }

    fn mcp_read_response(page: u16, data: &[u8; PAGE_SIZE]) -> Vec<u8> {
        let [high, low] = page.to_be_bytes();
        let mut response = vec![b'W', high, low, 0, 0];
        response.extend_from_slice(data);
        response
    }

    fn expect_mcp_page_read(transport: &mut MockTransport, page: McpPage, data: &[u8; PAGE_SIZE]) {
        let command = programming::build_read_command(page);
        transport.expect(&command, mcp_read_response(page.as_raw(), data));
        transport.expect(&[programming::ACK], &[programming::ACK]);
    }

    fn expect_mcp_exit(transport: &mut MockTransport) {
        transport.expect(&[programming::EXIT], &[programming::ACK]);
        transport.expect_reopen(Ok(()));
        transport.expect(b"ID\r", b"ID TH-D75\r");
    }

    /// The end of a session of a radio whose serial number was read before.
    fn expect_mcp_exit_of_known_radio(transport: &mut MockTransport) {
        expect_mcp_exit(transport);
        transport.expect(b"AE\r", b"AE SYN00001,K01\r");
    }

    /// What a recovery file, or the way back with one, begins with.
    fn expect_identity(transport: &mut MockTransport) {
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"FV\r", b"FV 1.03.AZM\r");
        transport.expect(b"AE\r", b"AE SYN00001,K01\r");
    }

    /// What is asked before settings are written.
    fn expect_settings_target(transport: &mut MockTransport) {
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"FV\r", b"FV 1.03.AZM\r");
        expect_identity(transport);
    }

    /// Keeps the changes that wait for a decision, as a session does it, and tells
    /// what they wrote.
    fn keep_pending(files: &ChangeFiles) -> Result<Vec<ChangeKind>, AutomationError> {
        let pending = files.pending()?;
        for change in &pending {
            change.verify(files.file(change.kind()))?;
            let _kept = change.discard()?;
        }
        Ok(pending.iter().map(|change| change.kind()).collect())
    }

    fn expect_mcp_page_exchange(
        transport: &mut MockTransport,
        page: McpPage,
        expected: &[u8; PAGE_SIZE],
        replacement: &[u8; PAGE_SIZE],
    ) -> TestResult {
        transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        expect_mcp_page_read(transport, page, expected);
        let write =
            programming::build_write_command(WritableMcpPage::new(page.as_raw())?, replacement);
        transport.expect(&write, &[programming::ACK]);
        expect_mcp_page_read(transport, page, replacement);
        expect_mcp_exit_of_known_radio(transport);
        Ok(())
    }

    #[test]
    fn a_picture_is_converted_from_the_top_row_down() -> TestResult {
        let mut raw = vec![0_u8; SCREEN_BYTES];
        raw.get_mut(..6)
            .ok_or("RGB565 pixel prefix")?
            .copy_from_slice(&[0x00, 0xf8, 0xe0, 0x07, 0x1f, 0x00]);
        let frame = ScreenFrame::from_rgb565_le(raw)?;
        let rgba = render_rgba8888(&frame);
        assert_eq!(SCREEN_WIDTH, 240);
        assert_eq!(SCREEN_HEIGHT, 180);
        assert_eq!(rgba.len(), 240 * 180 * 4);
        assert_eq!(
            rgba.get(..12),
            Some([248, 0, 0, 255, 0, 252, 0, 255, 0, 0, 248, 255].as_slice())
        );
        assert_eq!(
            rgba.get(960..964),
            Some([0, 0, 0, 255].as_slice()),
            "the second row did not remain top-down"
        );
        Ok(())
    }

    #[test]
    fn a_field_over_several_pages_reads_all_of_them() -> TestResult {
        let field = menu_field("radio.PoweronBitmap").ok_or("bitmap field missing")?;
        let pages = pages_for_fields(&[field])?;

        assert_eq!(pages.len(), 338, "86,400 bytes span 338 MCP pages");
        Ok(())
    }

    #[test]
    fn a_stored_value_that_the_menu_does_not_offer_is_read() -> TestResult {
        let mut page = [0_u8; PAGE_SIZE];
        page[0x7A] = 31;
        let pages = BTreeMap::from([(0x10, page)]);
        let identifiers = vec!["radio.Pf1PfKey".to_owned()];

        let records = decode_values(&identifiers, &pages)?;

        assert_eq!(records.len(), 1);
        let record = records.first().ok_or("decoded PF1 record missing")?;
        assert_eq!(
            record.value,
            SettingValue::Unsigned { value: 31 },
            "hardware-stored Screen Capture must not make the complete settings read fail"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_setting_that_the_radio_did_not_keep_is_an_error() -> TestResult {
        let page = McpPage::new(0x10)?;
        let before = [0_u8; PAGE_SIZE];
        let mut requested = before;
        *requested
            .get_mut(0x71)
            .ok_or("beep byte missing from MCP page")? = 1;

        let mut transport = MockTransport::new();
        expect_settings_target(&mut transport);
        expect_mcp_page_exchange(&mut transport, page, &before, &requested)?;

        // The second session finds the old value.
        transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        expect_mcp_page_read(&mut transport, page, &before);
        expect_mcp_exit_of_known_radio(&mut transport);

        let mut radio = Radio::new(transport);
        let mut cached_snapshot = Some(SettingsSnapshot {
            id: SettingSnapshotId::new(41)?,
            pages: BTreeMap::from([(page.as_raw(), before)]),
            field_ids: vec!["radio.Beep".to_owned()],
        });
        let mut next_snapshot_id = 42;
        let changes = [SettingChange {
            setting_id: "radio.Beep".to_owned(),
            snapshot_id: SettingSnapshotId::new(41)?,
            expected_value: SettingValue::Boolean { value: false },
            desired_value: SettingValue::Boolean { value: true },
        }];
        let files = ChangeFiles::for_test();

        let result = apply_settings(
            &mut radio,
            &mut cached_snapshot,
            &mut next_snapshot_id,
            &changes,
            &files,
            &McpStop::default(),
        )
        .await;

        assert!(
            matches!(
                &result,
                Err(AutomationError::SettingsApply { phase: SettingApplyPhase::LiveVerification, possibly_written_pages, detail, .. })
                    if detail.contains("was read again as")
                        && detail.contains("radio.Beep")
                        && possibly_written_pages == &[0x10]
            ),
            "a value that changed back is not reported as written: {result:?}"
        );
        let refreshed = cached_snapshot
            .as_ref()
            .ok_or("actual post-exit snapshot was not retained")?;
        assert_eq!(refreshed.id.get(), 42);
        let live = decode_values(&refreshed.field_ids, &refreshed.pages)?;
        assert_eq!(
            live.first().map(|record| &record.value),
            Some(&SettingValue::Boolean { value: false }),
            "the retained snapshot must contain the radio's actual value"
        );
        assert!(keep_pending(&files)?.is_empty(), "the write was complete");
        Ok(())
    }

    #[test]
    fn a_setting_that_was_not_read_is_refused() -> TestResult {
        let page = McpPage::new(0x10)?;
        let snapshot = SettingsSnapshot {
            id: SettingSnapshotId::new(71)?,
            pages: BTreeMap::from([(page.as_raw(), [0_u8; PAGE_SIZE])]),
            field_ids: vec!["radio.Beep".to_owned()],
        };
        let changes = [SettingChange {
            setting_id: "radio.BeepVolume".to_owned(),
            snapshot_id: SettingSnapshotId::new(71)?,
            expected_value: SettingValue::Unsigned { value: 0 },
            desired_value: SettingValue::Unsigned { value: 1 },
        }];
        let (patches, fields) = build_patch_plan(&changes).map_err(std::io::Error::other)?;

        let result = verify_setting_preconditions(&changes, &fields, &snapshot, &patches);

        assert!(
            matches!(
                result,
                Err(AutomationError::SettingPreconditionFailed {
                    setting_id,
                    actual,
                    ..
                }) if setting_id == "radio.BeepVolume"
                    && actual.contains("not among the values 71")
            ),
            "a setting on a page that was read is refused if it was not asked for itself"
        );
        Ok(())
    }

    #[tokio::test]
    async fn the_second_read_is_returned_and_kept() -> TestResult {
        let page = McpPage::new(0x10)?;
        let before = [0_u8; PAGE_SIZE];
        let mut requested = before;
        *requested
            .get_mut(0x71)
            .ok_or("beep byte missing from MCP page")? = 1;
        let mut post_exit = requested;
        *post_exit
            .get_mut(0x72)
            .ok_or("beep-volume byte missing from MCP page")? = 3;

        let mut transport = MockTransport::new();
        expect_settings_target(&mut transport);
        expect_mcp_page_exchange(&mut transport, page, &before, &requested)?;
        transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        expect_mcp_page_read(&mut transport, page, &post_exit);
        expect_mcp_exit_of_known_radio(&mut transport);

        let field_ids = vec!["radio.Beep".to_owned(), "radio.BeepVolume".to_owned()];
        let mut radio = Radio::new(transport);
        let mut cached_snapshot = Some(SettingsSnapshot {
            id: SettingSnapshotId::new(51)?,
            pages: BTreeMap::from([(page.as_raw(), before)]),
            field_ids: field_ids.clone(),
        });
        let mut next_snapshot_id = 52;
        let changes = [SettingChange {
            setting_id: "radio.Beep".to_owned(),
            snapshot_id: SettingSnapshotId::new(51)?,
            expected_value: SettingValue::Boolean { value: false },
            desired_value: SettingValue::Boolean { value: true },
        }];
        let files = ChangeFiles::for_test();

        let report = apply_settings(
            &mut radio,
            &mut cached_snapshot,
            &mut next_snapshot_id,
            &changes,
            &files,
            &McpStop::default(),
        )
        .await?;

        assert!(
            keep_pending(&files)?.is_empty(),
            "a change that went well needs no decision"
        );
        assert_eq!(report.pages_written, [page.as_raw()]);
        assert_eq!(
            report.changes.first().map(|result| &result.value),
            Some(&SettingValue::Boolean { value: true })
        );
        assert_eq!(report.refreshed_values.snapshot_id.get(), 52);
        assert_eq!(
            report
                .refreshed_values
                .values
                .iter()
                .find(|record| record.setting_id == "radio.BeepVolume")
                .map(|record| &record.value),
            Some(&SettingValue::Unsigned { value: 3 }),
            "an untouched value changed after exit and must come from the second live read"
        );

        let cached = cached_snapshot
            .as_ref()
            .ok_or("post-exit live snapshot was not cached")?;
        assert_eq!(cached.id.get(), 52);
        let cached_values = decode_values(&field_ids, &cached.pages)?;
        assert_eq!(cached_values, report.refreshed_values.values);
        Ok(())
    }

    #[tokio::test]
    async fn a_failed_second_read_is_an_error() -> TestResult {
        let page = McpPage::new(0x10)?;
        let before = [0_u8; PAGE_SIZE];
        let mut requested = before;
        *requested
            .get_mut(0x71)
            .ok_or("beep byte missing from MCP page")? = 1;

        let mut transport = MockTransport::new();
        expect_settings_target(&mut transport);
        expect_mcp_page_exchange(&mut transport, page, &before, &requested)?;
        transport.expect(
            programming::ENTER_PROGRAMMING,
            b"invalid programming response",
        );
        expect_mcp_exit(&mut transport);

        let mut radio = Radio::new(transport);
        let mut cached_snapshot = Some(SettingsSnapshot {
            id: SettingSnapshotId::new(61)?,
            pages: BTreeMap::from([(page.as_raw(), before)]),
            field_ids: vec!["radio.Beep".to_owned()],
        });
        let mut next_snapshot_id = 62;
        let changes = [SettingChange {
            setting_id: "radio.Beep".to_owned(),
            snapshot_id: SettingSnapshotId::new(61)?,
            expected_value: SettingValue::Boolean { value: false },
            desired_value: SettingValue::Boolean { value: true },
        }];
        let files = ChangeFiles::for_test();

        let result = apply_settings(
            &mut radio,
            &mut cached_snapshot,
            &mut next_snapshot_id,
            &changes,
            &files,
            &McpStop::default(),
        )
        .await;

        assert!(
            matches!(
                &result,
                Err(AutomationError::SettingsApply { phase: SettingApplyPhase::LiveRefresh, possibly_written_pages, .. })
                    if possibly_written_pages == &[0x10]
            ),
            "a failed post-write refresh must retain the write outcome: {result:?}"
        );
        assert!(
            cached_snapshot.is_none(),
            "a failed live refresh must not retain synthesized replacement bytes"
        );
        assert_eq!(next_snapshot_id, 62);
        assert!(keep_pending(&files)?.is_empty(), "the write was complete");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_that_closes_reads_no_settings_after_a_write() -> TestResult {
        let page = McpPage::new(0x10)?;
        let before = [0_u8; PAGE_SIZE];
        let mut requested = before;
        *requested
            .get_mut(0x71)
            .ok_or("beep byte missing from MCP page")? = 1;
        let mut mock = MockTransport::new();
        expect_settings_target(&mut mock);
        // One programming session, and no byte after it.
        expect_mcp_page_exchange(&mut mock, page, &before, &requested)?;
        let mut cached_snapshot = Some(SettingsSnapshot {
            id: SettingSnapshotId::new(81)?,
            pages: BTreeMap::from([(page.as_raw(), before)]),
            field_ids: vec!["radio.Beep".to_owned()],
        });
        let changes = [SettingChange {
            setting_id: "radio.Beep".to_owned(),
            snapshot_id: SettingSnapshotId::new(81)?,
            expected_value: SettingValue::Boolean { value: false },
            desired_value: SettingValue::Boolean { value: true },
        }];

        let reading = McpStop::default();
        reading.request();
        let files = ChangeFiles::for_test();

        let result = apply_settings(
            &mut Radio::new(Script(&mut mock)),
            &mut cached_snapshot,
            &mut 82,
            &changes,
            &files,
            &reading,
        )
        .await;

        assert_eq!(
            result.err(),
            Some(AutomationError::SettingsApply {
                phase: SettingApplyPhase::LiveRefresh,
                possibly_written_pages: vec![0x10],
                cleanup_detail: None,
                detail: RadioError::McpEndedEarly.to_string(),
            }),
            "the radio has the new value"
        );
        mock.assert_complete();
        assert!(keep_pending(&files)?.is_empty(), "the write was complete");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_of_settings_that_ends_early_names_its_pages() -> TestResult {
        let (first, second) = (McpPage::new(0x10)?, McpPage::new(0x12)?);
        let before = [0_u8; PAGE_SIZE];
        let mut beep = before;
        beep[0x71] = 1;
        let compare = programming::build_read_command(second).to_vec();
        let write = programming::build_write_command(WritableMcpPage::new(0x10)?, &beep);
        for (command, changed_pages) in [(&compare, vec![]), (&write, vec![0x10])] {
            let mut mock = MockTransport::new();
            expect_settings_target(&mut mock);
            mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
            expect_mcp_page_read(&mut mock, first, &before);
            expect_mcp_page_read(&mut mock, second, &before);
            if !changed_pages.is_empty() {
                mock.expect(&write, &[programming::ACK]);
                expect_mcp_page_read(&mut mock, first, &beep);
            }
            expect_mcp_exit_of_known_radio(&mut mock);
            let snapshot_id = SettingSnapshotId::new(91)?;
            let mut cached_snapshot = Some(SettingsSnapshot {
                id: snapshot_id,
                pages: BTreeMap::from([(0x10, before), (0x12, before)]),
                field_ids: vec!["radio.Beep".to_owned(), "aprs.TncDataBand".to_owned()],
            });
            let changes = [
                SettingChange {
                    setting_id: "radio.Beep".to_owned(),
                    snapshot_id,
                    expected_value: SettingValue::Boolean { value: false },
                    desired_value: SettingValue::Boolean { value: true },
                },
                SettingChange {
                    setting_id: "aprs.TncDataBand".to_owned(),
                    snapshot_id,
                    expected_value: SettingValue::Unsigned { value: 0 },
                    desired_value: SettingValue::Unsigned { value: 1 },
                },
            ];

            let files = ChangeFiles::for_test();

            let result = apply_settings(
                &mut EndsAt::radio(Script(&mut mock), command),
                &mut cached_snapshot,
                &mut 92,
                &changes,
                &files,
                &McpStop::default(),
            )
            .await;

            let to_decide: &[ChangeKind] = if changed_pages.is_empty() {
                &[]
            } else {
                &[ChangeKind::Settings]
            };
            assert_eq!(
                result.err(),
                Some(AutomationError::EndedEarly { changed_pages })
            );
            mock.assert_complete();
            assert_eq!(keep_pending(&files)?, to_decide);
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_undecided_change_of_settings_refuses_the_next_one() -> TestResult {
        let page = McpPage::new(0x10)?;
        let before = [0_u8; PAGE_SIZE];
        let mut beep = before;
        beep[0x71] = 1;
        let mut mock = MockTransport::new();
        expect_settings_target(&mut mock);
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        expect_mcp_page_read(&mut mock, page, &before);
        let write = programming::build_write_command(WritableMcpPage::new(0x10)?, &beep);
        mock.expect(&write, &[programming::ACK]);
        // What was written is not what is read.
        expect_mcp_page_read(&mut mock, page, &before);
        expect_mcp_exit_of_known_radio(&mut mock);
        // Nothing is sent for the next change. The rest takes the first one back.
        expect_identity(&mut mock);
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        expect_mcp_page_read(&mut mock, page, &beep);
        expect_mcp_exit_of_known_radio(&mut mock);
        expect_identity(&mut mock);
        expect_mcp_page_exchange(&mut mock, page, &beep, &before)?;
        let mut radio = Radio::new(Script(&mut mock));
        let files = ChangeFiles::for_test();

        let mut ends = Vec::new();
        for number in [111, 121] {
            let snapshot_id = SettingSnapshotId::new(number)?;
            let mut cached_snapshot = Some(SettingsSnapshot {
                id: snapshot_id,
                pages: BTreeMap::from([(0x10, before)]),
                field_ids: vec!["radio.Beep".to_owned()],
            });
            let changes = [SettingChange {
                setting_id: "radio.Beep".to_owned(),
                snapshot_id,
                expected_value: SettingValue::Boolean { value: false },
                desired_value: SettingValue::Boolean { value: true },
            }];
            let result = apply_settings(
                &mut radio,
                &mut cached_snapshot,
                &mut (number + 1),
                &changes,
                &files,
                &McpStop::default(),
            )
            .await;
            ends.push((result.err(), cached_snapshot.is_some()));
        }

        assert!(
            matches!(
                ends.as_slice(),
                [
                    (Some(AutomationError::SettingsApply {
                        phase: SettingApplyPhase::Exchange,
                        possibly_written_pages,
                        ..
                    }), false),
                    (Some(AutomationError::Journal { .. }), true),
                ] if possibly_written_pages == &[0x10]
            ),
            "{ends:?}"
        );
        let pending = files.pending()?;
        let change = pending.first().ok_or("no change is pending")?;
        assert_eq!(change.kind(), ChangeKind::Settings);
        assert_eq!(change.restore(&mut radio).await?, ChangeResult::Restored);
        assert!(files.pending()?.is_empty(), "the file is still there");
        drop(radio);
        mock.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_of_settings_ends_early_after_its_page() -> TestResult {
        let page = McpPage::new(0x10)?;
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03.AZM\r");
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        expect_mcp_page_read(&mut mock, page, &[0; PAGE_SIZE]);
        expect_mcp_exit(&mut mock);
        let command = programming::build_read_command(page);
        let two_pages = ["radio.Beep".to_owned(), "aprs.TncDataBand".to_owned()];

        let result = read_settings(
            &mut EndsAt::radio(Script(&mut mock), &command),
            Some(&two_pages),
            &mut 101,
        )
        .await;

        assert!(
            matches!(&result, Err(AutomationError::EndedEarly { changed_pages })
                if changed_pages.is_empty()),
            "{:?}",
            result.err()
        );
        mock.assert_complete();
        Ok(())
    }

    #[test]
    fn no_number_is_given_twice() -> Result<(), AutomationError> {
        let mut next = u64::MAX;
        assert_eq!(take_identifier(&mut next)?.get(), u64::MAX);
        assert!(matches!(
            take_identifier(&mut next),
            Err(AutomationError::IdentifierExhausted)
        ));
        assert_eq!(next, 0);
        Ok(())
    }

    #[test]
    fn only_n_as_answer_to_tn_means_that_the_mode_refuses_kiss() {
        assert!(is_aligned_tn_current_mode_refusal(
            &RadioError::NotAvailableInCurrentMode {
                mnemonic: "TN".to_owned(),
            }
        ));
        assert!(!is_aligned_tn_current_mode_refusal(
            &RadioError::NotAvailableInCurrentMode {
                mnemonic: "BC".to_owned(),
            }
        ));
        assert!(!is_aligned_tn_current_mode_refusal(
            &RadioError::CommandRejected {
                mnemonic: "TN".to_owned(),
            }
        ));
    }

    fn aprs_authority_snapshot(
        id: u64,
        route: u8,
        raw_band: u8,
        field_ids: Vec<String>,
    ) -> Result<SettingsSnapshot, Box<dyn std::error::Error>> {
        let mut interface_page = [0_u8; PAGE_SIZE];
        *interface_page
            .get_mut(0x90)
            .ok_or("Menu 983 byte is outside MCP page")? = route;
        let mut data_band_page = [0_u8; PAGE_SIZE];
        *data_band_page
            .get_mut(0x0B)
            .ok_or("Menu 506 byte is outside MCP page")? = raw_band;
        Ok(SettingsSnapshot {
            id: SettingSnapshotId::new(id)?,
            pages: BTreeMap::from([(0x10, interface_page), (0x12, data_band_page)]),
            field_ids,
        })
    }

    fn complete_aprs_authority_fields() -> Vec<String> {
        vec![
            APRS_KISS_INTERFACE_SETTING_ID.to_owned(),
            APRS_TNC_DATA_BAND_SETTING_ID.to_owned(),
        ]
    }

    #[test]
    fn aprs_starts_only_with_the_settings_that_were_read() -> TestResult {
        for (raw_band, expected) in [(0_u8, RadioTncDataBand::A), (1_u8, RadioTncDataBand::B)] {
            let snapshot =
                aprs_authority_snapshot(77, 1, raw_band, complete_aprs_authority_fields())?;
            assert!(matches!(
                resolve_settings_snapshot_aprs_authority(Some(&snapshot), SettingSnapshotId::new(77)?, AprsKissInterface::Bluetooth),
                Ok(actual) if actual == expected
            ));
        }

        let valid = aprs_authority_snapshot(77, 1, 0, complete_aprs_authority_fields())?;
        assert!(matches!(
            resolve_settings_snapshot_aprs_authority(None, SettingSnapshotId::new(77)?, AprsKissInterface::Bluetooth),
            Err(AutomationError::SettingsSnapshotUnavailable { snapshot_id }) if snapshot_id.get() == 77
        ));
        assert!(matches!(
            resolve_settings_snapshot_aprs_authority(Some(&valid), SettingSnapshotId::new(78)?, AprsKissInterface::Bluetooth),
            Err(AutomationError::SettingsSnapshotUnavailable { snapshot_id }) if snapshot_id.get() == 78
        ));

        for missing_fields in [
            vec![APRS_KISS_INTERFACE_SETTING_ID.to_owned()],
            vec![APRS_TNC_DATA_BAND_SETTING_ID.to_owned()],
        ] {
            let snapshot = aprs_authority_snapshot(77, 1, 0, missing_fields)?;
            assert!(matches!(
                resolve_settings_snapshot_aprs_authority(
                    Some(&snapshot),
                    SettingSnapshotId::new(77)?,
                    AprsKissInterface::Bluetooth
                ),
                Err(AutomationError::AprsStartAuthority { .. })
            ));
        }

        assert!(matches!(
            resolve_settings_snapshot_aprs_authority(Some(&valid), SettingSnapshotId::new(77)?, AprsKissInterface::Usb),
            Err(AutomationError::AprsStartAuthority { detail })
                if detail.contains("Menu 983")
        ));

        for invalid_band in [2_u8, 3_u8] {
            let snapshot =
                aprs_authority_snapshot(77, 1, invalid_band, complete_aprs_authority_fields())?;
            assert!(matches!(
                resolve_settings_snapshot_aprs_authority(Some(&snapshot), SettingSnapshotId::new(77)?, AprsKissInterface::Bluetooth),
                Err(AutomationError::AprsStartAuthority { detail })
                    if detail.contains("Menu 506")
            ));
        }
        Ok(())
    }

    #[test]
    fn after_a_recovery_aprs_starts_only_with_the_same_radio_and_band() -> TestResult {
        let expected_serial = SerialNumber::new("SYN00001")?;
        let other_serial = SerialNumber::new("SYN00002")?;
        let off_a = TncState {
            mode: TncMode::Off,
            data_band: RadioTncDataBand::A,
        };

        assert!(matches!(
            validate_current_mode_recovery_authority(
                &expected_serial,
                RadioTncDataBand::A,
                &expected_serial,
                off_a,
            ),
            Ok(RadioTncDataBand::A)
        ));
        assert!(matches!(
            validate_current_mode_recovery_authority(
                &expected_serial,
                RadioTncDataBand::A,
                &other_serial,
                off_a,
            ),
            Err(AutomationError::AprsStartAuthority { detail })
                if detail.contains("serial")
        ));
        assert!(matches!(
            validate_current_mode_recovery_authority(
                &expected_serial,
                RadioTncDataBand::A,
                &expected_serial,
                TncState {
                    mode: TncMode::Aprs,
                    data_band: RadioTncDataBand::A,
                },
            ),
            Err(AutomationError::AprsStartAuthority { detail })
                if detail.contains("not Off")
        ));
        assert!(matches!(
            validate_current_mode_recovery_authority(
                &expected_serial,
                RadioTncDataBand::B,
                &expected_serial,
                off_a,
            ),
            Err(AutomationError::AprsStartAuthority { detail })
                if detail.contains("data band")
        ));
        Ok(())
    }

    /// End a session in which IF-DSP runs, perhaps after an answer was lost.
    /// `after` is what the radio gets then. Return the result, and how often the
    /// connection was closed.
    async fn end_of_if_dsp(
        answer_lost: bool,
        after: impl FnOnce(&mut MockTransport),
    ) -> Result<(Result<(), AutomationError>, usize), Box<dyn std::error::Error>> {
        let mut script = MockTransport::new();
        queue_engage_script(&mut script);
        if answer_lost {
            script.expect(b"BC\r", b"");
        }
        after(&mut script);
        let connection = SharedScript::new(script);
        let mut radio = Radio::new(connection.clone());
        let saved = engage_if_dsp_radio(&mut radio)
            .await
            .map_err(|error| format!("{error:?}"))?;
        if answer_lost {
            let answer = radio.get_band().await;
            assert!(
                answer.is_err() && radio.cat_recovery_required(),
                "{answer:?}"
            );
        }
        let active = ActiveIfDspSession {
            current_frequency_hz: saved.band_b_frequency_hz(),
            saved,
            output_verified: true,
        };
        let limit = Duration::from_secs(600);
        let ended = tokio::time::timeout(limit, end_session(radio, Some(active))).await?;
        Ok((ended, connection.finish().await))
    }

    #[tokio::test(start_paused = true)]
    async fn the_end_of_a_session_puts_the_settings_back() -> TestResult {
        let (ended, closes) = end_of_if_dsp(false, |script| {
            queue_restore_script(script, 2);
        })
        .await?;
        assert_eq!((ended, closes), (Ok(()), 1), "the radio answers");

        let (ended, closes) = end_of_if_dsp(true, |script| {
            script.expect(b"ID\r", b"ID TH-D75\r");
            queue_restore_script(script, 2);
        })
        .await?;
        assert_eq!((ended, closes), (Ok(()), 1), "after a lost answer");

        let (ended, closes) = end_of_if_dsp(false, |script| {
            script.expect(b"IO 0\r", b"");
            script.expect(b"ID\r", b"ID TH-D75\r");
            queue_restore_script(script, 2);
        })
        .await?;
        assert_eq!((ended, closes), (Ok(()), 1), "an answer is lost meanwhile");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_end_of_a_session_tells_which_settings_are_left() -> TestResult {
        let (ended, closes) = end_of_if_dsp(false, |script| {
            queue_restore_script(script, 0);
        })
        .await?;
        assert!(
            matches!(&ended, Err(AutomationError::IfDspRestoration { detail })
                if detail.contains("squelch level of Band B") && !detail.contains("frequency")),
            "only the squelch is left: {ended:?}"
        );
        assert_eq!(closes, 1, "the connection is closed all the same");

        let (ended, closes) = end_of_if_dsp(true, |script| {
            script.expect(b"ID\r", b"N\r");
            expect_kiss_end(script);
            script.expect(b"ID\r", b"N\r");
            script.expect_reopen(Err(TransportError::NotFound));
        })
        .await?;
        assert!(
            matches!(&ended, Err(AutomationError::IfDspRestoration { detail })
                if detail.starts_with("none of them was put back")),
            "the radio has gone: {ended:?}"
        );
        assert_eq!(closes, 2, "before it was opened again, and at the end");
        Ok(())
    }

    #[tokio::test]
    async fn the_end_of_a_session_closes_the_connection() -> TestResult {
        // The radio gets nothing.
        let connection = SharedScript::new(MockTransport::new());
        end_session(Radio::new(connection.clone()), None).await?;
        assert_eq!(connection.finish().await, 1, "closed connections");

        let ended = end_session(Radio::new(connection.stuck()), None).await;
        assert!(
            matches!(&ended, Err(AutomationError::Shutdown { detail })
                if detail.starts_with("the connection was not closed: ")),
            "{ended:?}"
        );
        Ok(())
    }

    #[test]
    fn a_key_needs_the_latest_picture_and_uses_it_up() -> TestResult {
        let (old, latest) = (ScreenLeaseId::new(7)?, ScreenLeaseId::new(8)?);
        let mut pending = Some(PendingScreen {
            lease_id: latest,
            snapshot: "the latest picture",
        });
        assert_eq!(
            take_screen(&mut pending, old),
            Err(AutomationError::ScreenLeaseStale {
                expected: latest,
                received: old,
            }),
            "an older picture"
        );
        assert_eq!(
            take_screen(&mut pending, latest),
            Ok("the latest picture"),
            "it stays usable"
        );
        assert_eq!(
            take_screen(&mut pending, latest),
            Err(AutomationError::ScreenLeaseUnavailable),
            "only one key"
        );
        Ok(())
    }

    #[test]
    fn a_caller_that_has_gone_is_noticed() {
        let (reply, response) = oneshot::channel::<Result<AprsSessionStatus, AutomationError>>();
        assert!(!aprs_start_reply_abandoned(&reply));
        drop(response);
        assert!(aprs_start_reply_abandoned(&reply));
    }

    #[test]
    fn a_start_of_aprs_drops_the_settings_that_were_read() -> TestResult {
        let mut pending_screen = None;
        let mut settings_snapshot = Some(SettingsSnapshot {
            id: SettingSnapshotId::new(73)?,
            pages: BTreeMap::new(),
            field_ids: vec!["radio.KissModeInterface".to_owned()],
        });

        invalidate_aprs_start_leases(&mut pending_screen, &mut settings_snapshot);

        assert!(pending_screen.is_none());
        assert!(
            settings_snapshot.is_none(),
            "even aligned TN=N must consume the core-side reviewed settings lease"
        );
        Ok(())
    }

    /// The app offers to turn DV Gateway mode off after the first of these errors,
    /// which would not help for the others.
    #[test]
    fn a_start_that_the_radio_refuses_says_what_is_wrong() {
        let refusals = [
            (
                RadioError::NotAvailableInCurrentMode {
                    mnemonic: "TN".to_owned(),
                },
                true,
                KISS_REFUSED_DETAIL,
            ),
            (
                RadioError::KissNeedsFm { band: Band::A },
                false,
                "KISS mode needs FM, and band A is in DV or DR mode",
            ),
            (RadioError::KissOnOtherPort, false, "Menu 983"),
        ];
        for (refusal, other_mode, shown) in refusals {
            let store = Mutex::new(AprsActivityStore::default());
            let error = refuse_aprs_start(&store, AprsSessionConfig::default(), &refusal);
            match error {
                AutomationError::AprsCurrentModeUnavailable { .. } => {
                    assert!(other_mode, "{refusal}: {error}");
                }
                AutomationError::AprsOperation { ref detail } => {
                    assert!(!other_mode && detail.contains(shown), "{refusal}: {error}");
                }
                _ => unreachable!("{refusal}: {error}"),
            }
            let status = lock_aprs_store(&store).status();
            assert_eq!(status.phase, AprsSessionPhase::Inactive, "{refusal}");
            assert!(
                status
                    .last_error
                    .is_some_and(|detail| detail.contains(shown)),
                "{refusal}"
            );
        }
    }

    #[test]
    fn a_refused_start_is_told_in_plain_words() -> TestResult {
        let store = Mutex::new(AprsActivityStore::default());
        lock_aprs_store(&store)
            .record_start_refusal(AprsSessionConfig::default(), KISS_REFUSED_DETAIL)?;

        let snapshot = lock_aprs_store(&store).snapshot(None);
        assert_eq!(
            snapshot.status.phase,
            crate::aprs::AprsSessionPhase::Inactive
        );
        assert_eq!(
            snapshot.status.last_error.as_deref(),
            Some(KISS_REFUSED_DETAIL)
        );
        assert_eq!(snapshot.status.started_at_unix_ms, None);
        assert!(
            !snapshot
                .activities
                .iter()
                .any(|record| record.summary.contains("Switching the radio to KISS")),
            "a refused start does not say that the radio went to KISS"
        );
        assert!(
            !snapshot
                .activities
                .iter()
                .any(|record| record.summary.contains("TN")),
            "the texts for a user name no command of the radio"
        );
        Ok(())
    }

    /// The last value of the default configuration.
    const LAST_KISS_VALUE: [u8; 4] = [FEND, 6, 0, FEND];

    /// Expect the start of KISS mode on Band A and the values of the default
    /// configuration. `heard` is what the radio receives after that.
    fn expect_kiss_setup(transport: &mut MockTransport, heard: &[u8]) {
        expect_kiss_setup_without_last(transport);
        transport.expect(&LAST_KISS_VALUE, heard);
    }

    /// As [`expect_kiss_setup`], without [`LAST_KISS_VALUE`].
    fn expect_kiss_setup_without_last(transport: &mut MockTransport) {
        transport.expect(b"TN\r", b"TN 0,0\r");
        transport.expect(b"TN 2,0\r", b"TN 2,0\r");
        expect_kiss_end(transport);
        transport.expect(b"TN 2,0\r", b"TN 2,0\r");
        for (command, value) in [(1, 50), (2, 128), (3, 10), (4, 3), (5, 0)] {
            transport.expect(&[FEND, command, value, FEND], b"");
        }
    }

    /// Expect the end of KISS mode, and the question whether the radio takes
    /// commands.
    fn expect_kiss_end(transport: &mut MockTransport) {
        transport.expect(&[FEND, 0xFF, FEND], b"");
        transport.expect(b"TN\r", b"TN 0,0\r");
    }

    /// Expect a radio that does not answer a command in KISS mode, but gets out
    /// of it.
    fn expect_recovery_from_kiss(transport: &mut MockTransport) {
        transport.expect(b"ID\r", b"");
        expect_kiss_end(transport);
        transport.expect(b"ID\r", b"ID TH-D75\r");
    }

    /// How [`run_aprs`] went on a radio with a script.
    #[derive(Debug)]
    struct ScriptedAprs<O> {
        ended: ControlFlow<Result<(), AutomationError>, (Radio<SharedScript>, DeferredReply)>,
        /// The answer to the start.
        start: Result<AprsSessionStatus, AutomationError>,
        /// What `commands` returned.
        commanded: O,
        /// How often the connection was closed.
        closes: usize,
    }

    /// Run APRS on a radio that gets exactly this script. `commands` gets the way
    /// to the session when it waits for packets. If that is dropped, the session
    /// ends.
    async fn run_scripted_aprs<F, O>(
        script: MockTransport,
        store: &Mutex<AprsActivityStore>,
        config: AprsSessionConfig,
        commands: impl FnOnce(mpsc::Sender<ControllerCommand>) -> F,
    ) -> Result<ScriptedAprs<O>, Box<dyn std::error::Error>>
    where
        F: Future<Output = O>,
    {
        let checked = config.validate()?;
        let started = lock_aprs_store(store).begin_start(config);
        let connection = SharedScript::new(script);
        let radio = Radio::new(connection.clone());
        let kiss = radio.enter_kiss(TncDataBand::A).await?;
        let (reply, start) = oneshot::channel();
        let (sender, mut receiver) = mpsc::channel(1);
        let (ended, commanded) = tokio::time::timeout(Duration::from_secs(600), async {
            tokio::join!(
                run_aprs(kiss, started, &checked, reply, &mut receiver, store),
                async {
                    // The clock is paused, so this is over when the session waits.
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    commands(sender).await
                }
            )
        })
        .await?;
        Ok(ScriptedAprs {
            ended,
            start: start.await?,
            commanded,
            closes: connection.finish().await,
        })
    }

    /// Stop APRS, and return where the answer arrives.
    async fn stop_aprs(
        commands: mpsc::Sender<ControllerCommand>,
    ) -> Result<
        oneshot::Receiver<Result<AprsSessionStatus, AutomationError>>,
        Box<dyn std::error::Error>,
    > {
        let (reply, stopped) = oneshot::channel();
        commands.send(ControllerCommand::StopAprs { reply }).await?;
        Ok(stopped)
    }

    #[tokio::test(start_paused = true)]
    async fn the_end_of_a_session_ends_kiss_mode_before_the_connection() -> TestResult {
        for dropped in [false, true] {
            let mut script = MockTransport::new();
            expect_kiss_setup(&mut script, b"");
            expect_kiss_end(&mut script);
            let store = Mutex::new(AprsActivityStore::default());
            let run = run_scripted_aprs(
                script,
                &store,
                AprsSessionConfig::default(),
                async |commands| {
                    if dropped {
                        drop(commands);
                        return Ok(());
                    }
                    commands.send(ControllerCommand::Shutdown).await
                },
            )
            .await?;
            run.commanded?;
            assert_eq!(run.start?.phase, AprsSessionPhase::Active, "{dropped}");
            assert!(
                matches!(run.ended, ControlFlow::Break(Ok(()))),
                "controller dropped: {dropped}: {:?}",
                run.ended
            );
            assert_eq!(run.closes, 1, "controller dropped: {dropped}");
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn kiss_mode_is_ended_also_after_the_connection_has_failed() -> TestResult {
        let mut script = MockTransport::new();
        expect_kiss_setup_without_last(&mut script);
        script.expect_eof(&LAST_KISS_VALUE);
        expect_recovery_from_kiss(&mut script);
        let store = Mutex::new(AprsActivityStore::default());
        let config = AprsSessionConfig::default();
        // The controller stays, so that only the connection ends the session.
        let run = run_scripted_aprs(script, &store, config, async |commands| commands).await?;
        assert_eq!(run.start?.phase, AprsSessionPhase::Active, "the start");
        assert!(
            matches!(run.ended, ControlFlow::Break(Ok(()))),
            "KISS mode is off: {:?}",
            run.ended
        );
        assert_eq!(run.closes, 1, "closed connections");
        let status = lock_aprs_store(&store).status();
        assert_eq!(status.phase, AprsSessionPhase::Failed, "the state");
        assert!(
            status
                .last_error
                .as_ref()
                .is_some_and(|error| error.starts_with("KISS receive failed")),
            "the reason is shown: {status:?}"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_succeeds_although_its_first_write_fails() -> TestResult {
        let mut script = MockTransport::new();
        expect_kiss_setup(&mut script, b"");
        // The end of KISS mode is another write than this, so it fails.
        script.expect(b"-", b"");
        expect_recovery_from_kiss(&mut script);
        let store = Mutex::new(AprsActivityStore::default());
        let run =
            run_scripted_aprs(script, &store, AprsSessionConfig::default(), stop_aprs).await?;
        assert_eq!(run.start?.phase, AprsSessionPhase::Active, "the start");
        let ControlFlow::Continue((radio, pending)) = run.ended else {
            return Err(format!("the session has ended: {:?}", run.ended).into());
        };
        assert!(!radio.cat_recovery_required(), "it takes commands");
        assert_eq!(run.closes, 0, "closed connections");
        pending.complete(&store);
        assert_eq!(
            run.commanded?.await??.phase,
            AprsSessionPhase::Inactive,
            "the stop"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn aprs_goes_on_after_a_damaged_frame_until_it_is_stopped() -> TestResult {
        let packet = Ax25Packet::from_text(b"N0CALL-7>APRS:>on the air")?;
        // An escape that does not exist, one byte that is no packet, and a packet.
        let mut heard = vec![FEND, 0, FESC, 0, FEND, FEND, 0, 1, FEND, FEND, 0];
        heard.extend_from_slice(&packet.to_bytes());
        heard.push(FEND);
        let mut script = MockTransport::new();
        expect_kiss_setup(&mut script, &heard);
        expect_kiss_end(&mut script);

        let store = Mutex::new(AprsActivityStore::default());
        let run =
            run_scripted_aprs(script, &store, AprsSessionConfig::default(), stop_aprs).await?;
        assert_eq!(run.start?.phase, AprsSessionPhase::Active, "the start");
        let received = lock_aprs_store(&store).snapshot(None);
        let kinds: Vec<_> = received
            .activities
            .iter()
            .filter(|row| row.direction == AprsActivityDirection::Rx)
            .map(|row| row.kind)
            .collect();
        assert_eq!(
            kinds,
            [
                AprsActivityKind::DecodeError,
                AprsActivityKind::DecodeError,
                AprsActivityKind::Status
            ],
            "one row for each frame, in order"
        );

        let ControlFlow::Continue((radio, pending)) = run.ended else {
            return Err(format!("the session has ended: {:?}", run.ended).into());
        };
        assert!(!radio.cat_recovery_required(), "it takes commands");
        assert_eq!(
            received.status.phase,
            AprsSessionPhase::Restoring,
            "the check of the firmware is left"
        );
        pending.complete(&store);
        assert_eq!(
            run.commanded?.await??.phase,
            AprsSessionPhase::Inactive,
            "the stop"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_fails_ends_aprs_and_the_session() -> TestResult {
        let mut script = MockTransport::new();
        expect_kiss_setup(&mut script, b"");
        // The connection fails while the packet is written: it is not scripted.
        let store = Mutex::new(AprsActivityStore::default());
        let config = AprsSessionConfig {
            station_callsign: "N0CALL".to_owned(),
            ..AprsSessionConfig::default()
        };
        let run = run_scripted_aprs(script, &store, config, async |commands| {
            let (reply, sent) = oneshot::channel();
            let command = ControllerCommand::SendAprsMessage {
                addressee: "W1AW".to_owned(),
                text: "hello".to_owned(),
                message_id: None,
                reply,
            };
            // The controller stays, so that only the connection ends the session.
            commands.send(command).await.map(|()| (commands, sent))
        })
        .await?;
        assert_eq!(run.start?.phase, AprsSessionPhase::Active, "the start");
        assert!(
            matches!(
                &run.ended,
                ControlFlow::Break(Err(AutomationError::AprsRestoration { .. }))
            ),
            "{:?}",
            run.ended
        );
        let (_controller, sent) = run.commanded?;
        let sent = sent.await?;
        assert!(
            matches!(&sent, Err(AutomationError::AprsTransmissionUncertain { detail })
                if detail.starts_with("message transmit failed")),
            "the radio can have got the packet: {sent:?}"
        );
        let snapshot = lock_aprs_store(&store).snapshot(None);
        assert_eq!(snapshot.status.phase, AprsSessionPhase::Failed, "the state");
        assert_eq!(snapshot.status.transmitted_packets, 0, "sent packets");
        assert!(
            snapshot
                .status
                .last_error
                .is_some_and(|error| error.starts_with("KISS receive failed")),
            "the reason is shown"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_tells_that_the_radio_did_not_come_back() -> TestResult {
        let mut script = MockTransport::new();
        expect_kiss_setup(&mut script, b"");
        // The end of KISS mode is not scripted: the connection fails there, and
        // another time after it was opened again.
        let store = Mutex::new(AprsActivityStore::default());
        let run =
            run_scripted_aprs(script, &store, AprsSessionConfig::default(), stop_aprs).await?;
        assert_eq!(run.start?.phase, AprsSessionPhase::Active, "the start");
        assert!(
            matches!(
                &run.ended,
                ControlFlow::Break(Err(AutomationError::AprsRestoration { .. }))
            ),
            "{:?}",
            run.ended
        );
        let stopped = run.commanded?.await?;
        assert!(
            matches!(&stopped, Err(AutomationError::AutomationRestoration { operation, .. })
                if operation == "the end of APRS"),
            "{stopped:?}"
        );
        let status = lock_aprs_store(&store).status();
        assert_eq!(status.phase, AprsSessionPhase::Failed, "the state");
        Ok(())
    }

    #[test]
    fn stop_aprs_returns_after_the_firmware_was_checked_again() -> TestResult {
        let store = Mutex::new(AprsActivityStore::default());
        {
            let mut journal = lock_aprs_store(&store);
            journal.begin_start(AprsSessionConfig::default())?;
            journal.mark_active();
            journal.mark_restoring();
        }
        let (reply, mut response) = oneshot::channel();
        let deferred = DeferredReply::StopAprs { reply };

        assert!(matches!(
            response.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert_eq!(
            lock_aprs_store(&store).status().phase,
            crate::aprs::AprsSessionPhase::Restoring
        );

        // `run_controller` calls this after `open_automation_session`.
        deferred.complete(&store);
        let status = response.try_recv()??;
        assert_eq!(status.phase, crate::aprs::AprsSessionPhase::Inactive);
        assert_eq!(lock_aprs_store(&store).status(), status);
        Ok(())
    }

    #[test]
    fn stop_aprs_fails_if_the_firmware_check_fails() -> TestResult {
        let store = Mutex::new(AprsActivityStore::default());
        {
            let mut journal = lock_aprs_store(&store);
            journal.begin_start(AprsSessionConfig::default())?;
            journal.mark_active();
            journal.mark_restoring();
        }
        let (reply, mut response) = oneshot::channel();
        DeferredReply::StopAprs { reply }.fail("canary rejected", &store);

        let Err(error) = response.try_recv()? else {
            return Err("restoration unexpectedly succeeded".into());
        };
        assert_eq!(
            error,
            AutomationError::AutomationRestoration {
                operation: "the end of APRS".to_owned(),
                completed: false,
                detail: "canary rejected".to_owned(),
            }
        );
        let status = lock_aprs_store(&store).status();
        assert_eq!(status.phase, crate::aprs::AprsSessionPhase::Failed);
        assert!(
            status
                .last_error
                .is_some_and(|detail| detail.contains("could not be checked after KISS"))
        );
        Ok(())
    }

    #[test]
    fn a_failed_start_returns_after_the_firmware_was_checked_again() -> TestResult {
        let store = Mutex::new(AprsActivityStore::default());
        lock_aprs_store(&store).begin_start(AprsSessionConfig::default())?;
        let (reply, mut response) = oneshot::channel();
        let deferred = DeferredReply::FailedAprsStart {
            reply,
            detail: "KISS parameters were rejected".to_owned(),
        };

        assert!(matches!(
            response.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        deferred.complete(&store);
        let Err(error) = response.try_recv()? else {
            return Err("failed APRS start unexpectedly succeeded".into());
        };
        assert_eq!(
            error,
            AutomationError::AprsOperation {
                detail: "KISS parameters were rejected".to_owned(),
            }
        );
        let status = lock_aprs_store(&store).status();
        assert_eq!(status.phase, crate::aprs::AprsSessionPhase::Inactive);
        assert_eq!(
            status.last_error.as_deref(),
            Some("KISS parameters were rejected")
        );
        Ok(())
    }

    #[test]
    fn every_key_has_a_code_of_its_own() {
        let keys = [
            FrontPanelKey::Mode,
            FrontPanelKey::Menu,
            FrontPanelKey::Ab,
            FrontPanelKey::Function,
            FrontPanelKey::Monitor,
            FrontPanelKey::Up,
            FrontPanelKey::Down,
            FrontPanelKey::Left,
            FrontPanelKey::Right,
            FrontPanelKey::Enter,
            FrontPanelKey::Mark0,
            FrontPanelKey::Vfo1,
            FrontPanelKey::Mr2,
            FrontPanelKey::Call3,
            FrontPanelKey::Msg4,
            FrontPanelKey::List5,
            FrontPanelKey::Beacon6,
            FrontPanelKey::Reverse7,
            FrontPanelKey::Tone8,
            FrontPanelKey::Pf1_9,
            FrontPanelKey::MhzStar,
            FrontPanelKey::Pf2Hash,
            FrontPanelKey::MicPf1,
            FrontPanelKey::MicPf2,
            FrontPanelKey::MicPf3,
        ];
        let raw: BTreeSet<u8> = keys
            .into_iter()
            .map(|key| RadioFrontPanelKey::from(key).as_raw())
            .collect();

        assert_eq!(raw.len(), 25, "all dispatcher keys must remain distinct");
        assert_eq!(raw.first(), Some(&0));
        assert_eq!(raw.last(), Some(&24));
    }
}
