//! Rust-owned qualified automation and stale-safe setting execution.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use kenwood_schema::DecodedFieldValue;
use kenwood_thd75::error::Error as RadioError;
use kenwood_thd75::memory::{MCP_D75_MENU_FIELDS, MenuField, PatchSet, menu_field};
use kenwood_thd75::protocol::programming::PAGE_SIZE;
use kenwood_thd75::radio::Radio;
use kenwood_thd75::radio::automation::{
    AutomationAbi, AutomationSession, AutomationSnapshot, FrontPanelKey as RadioFrontPanelKey,
    GuardedKeyError, GuardedKeyOutcomeKind,
};
use kenwood_thd75::radio::kiss_session::KissSession;
use kenwood_thd75::radio::menu::MenuFieldSnapshot;
use kenwood_thd75::radio::programming::{
    McpPage, McpPageExchange, McpPageExchangeError, McpPageExchangeOperationError, WritableMcpPage,
};
use kenwood_thd75::screen::{SCREEN_HEIGHT, SCREEN_WIDTH};
use kenwood_thd75::types::{SerialNumber, TncDataBand as RadioTncDataBand, TncMode, TncState};
use kenwood_transport::{Transport as RadioTransport, TransportError};
use kiss_tnc::KissCommand;
use tokio::sync::{mpsc, oneshot};

use crate::aprs::{
    AprsActivityRecord, AprsActivityStore, AprsConfiguration, AprsKissInterface,
    AprsOperationalSnapshot, AprsSessionConfig, AprsSessionStatus, AprsStartAuthority,
};
use crate::catalog::{SettingChange, SettingValue, build_patch_plan, validate_changes};
use crate::changes::{self, ChangeDecision, ChangeFiles, ChangeKind, ChangeResult, PendingChange};
use crate::dashboard::DashboardSession;
use crate::editor::{MemoryBook, MemoryPreview, MemoryRequest};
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

/// Exact automation ABI record proved when a controller connects.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AutomationAbiRecord {
    /// Firmware automation ABI version. V1.03.AZM reports `3`.
    version: u8,
    /// Firmware feature bitmap. V1.03.AZM reports `0x7F`.
    features: u8,
    /// Largest accepted front-panel key identifier.
    max_key: u8,
    /// Largest accepted input phase.
    max_phase: u8,
    /// Exact validated CAT `AE` serial for the connected TH-D75.
    radio_serial_number: String,
}

impl AutomationAbiRecord {
    /// Return the qualified firmware ABI revision.
    #[must_use]
    pub const fn version(&self) -> u8 {
        self.version
    }
    /// Return the qualified feature bitmap.
    #[must_use]
    pub const fn features(&self) -> u8 {
        self.features
    }
    /// Return the largest supported key identifier.
    #[must_use]
    pub const fn max_key(&self) -> u8 {
        self.max_key
    }
    /// Return the largest supported input phase.
    #[must_use]
    pub const fn max_phase(&self) -> u8 {
        self.max_phase
    }
    /// Borrow the exact CAT identity retained during connection.
    #[must_use]
    pub fn radio_serial_number(&self) -> &str {
        &self.radio_serial_number
    }

    fn qualified(value: AutomationAbi, radio_serial_number: String) -> Self {
        Self {
            version: value.version(),
            features: value.features(),
            max_key: value.max_key(),
            max_phase: value.max_phase(),
            radio_serial_number,
        }
    }
}

/// One of the 25 exact front-panel dispatcher identifiers.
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

/// Stable authenticated LCD frame ready for display by Swift.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RemoteScreenFrame {
    /// One-use host lease. A guarded tap must return this exact value.
    lease_id: ScreenLeaseId,
    /// Screen width in pixels. Always 240.
    width: u32,
    /// Screen height in pixels. Always 180.
    height: u32,
    /// Bytes per row in `rgba8888`. Always 960.
    row_bytes: u32,
    /// Canonical top-down RGB565 little-endian pixels from the firmware.
    rgb565_le: Vec<u8>,
    /// Top-down RGBA8888 pixels for direct app rendering.
    rgba8888: Vec<u8>,
    /// Firmware framebuffer generation.
    generation: u32,
    /// Host-verified reflected IEEE CRC-32 of `rgb565_le`.
    crc32: u32,
    /// Exact cumulative automation command count.
    command_count: u32,
    /// Exact even firmware seqlock value.
    seqlock: u32,
}

impl RemoteScreenFrame {
    /// Return the one-use token matched against the actor's retained snapshot.
    #[must_use]
    pub const fn lease_id(&self) -> ScreenLeaseId {
        self.lease_id
    }
    /// Return the frame width in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }
    /// Return the frame height in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }
    /// Return the RGBA byte stride.
    #[must_use]
    pub const fn row_bytes(&self) -> u32 {
        self.row_bytes
    }
    /// Borrow canonical top-down RGB565 little-endian bytes.
    #[must_use]
    pub fn rgb565_le(&self) -> &[u8] {
        &self.rgb565_le
    }
    /// Borrow top-down RGBA8888 display bytes.
    #[must_use]
    pub fn rgba8888(&self) -> &[u8] {
        &self.rgba8888
    }
    /// Return the authenticated framebuffer generation.
    #[must_use]
    pub const fn generation(&self) -> u32 {
        self.generation
    }
    /// Return the verified RGB565 checksum.
    #[must_use]
    pub const fn crc32(&self) -> u32 {
        self.crc32
    }
    /// Return the firmware's cumulative automation command count.
    #[must_use]
    pub const fn command_count(&self) -> u32 {
        self.command_count
    }
    /// Return the authenticated even seqlock.
    #[must_use]
    pub const fn seqlock(&self) -> u32 {
        self.seqlock
    }
}

/// Semantic outcome of one guarded tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum GuardedTapDisposition {
    /// The framebuffer matched and the press/release pair completed.
    Dispatched,
    /// The framebuffer changed, so firmware dispatched no input.
    ContextChanged,
    /// The complete press/release pair was authenticated after the host deadline.
    DispatchedAfterDeadline,
}

impl GuardedTapDisposition {
    const fn label(self) -> &'static str {
        match self {
            Self::Dispatched => "dispatched",
            Self::ContextChanged => "context changed; no input dispatched",
            Self::DispatchedAfterDeadline => "dispatched and released after deadline",
        }
    }
}

/// Guarded input outcome plus the required post-input screen capture.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GuardedTapResult {
    /// Authenticated input disposition.
    pub disposition: GuardedTapDisposition,
    /// Fresh screen captured after the disposition was authenticated.
    pub screen: RemoteScreenFrame,
}

/// One typed value resolved from a live setting snapshot.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingValueRecord {
    /// Stable catalog identifier.
    pub setting_id: String,
    /// Decoded live value.
    pub value: SettingValue,
}

/// Values read together during one sparse MCP session.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingReadResult {
    /// Opaque optimistic-concurrency snapshot identifier.
    pub snapshot_id: SettingSnapshotId,
    /// Typed values keyed by `setting_id`.
    pub values: Vec<SettingValueRecord>,
}

/// Result for one accepted change after post-exit live verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SettingChangeOutcome {
    /// The desired value differed from the reviewed value and its containing
    /// page was written and verified.
    Applied,
    /// The desired value already matched the reviewed value.
    AlreadyCurrent,
}

/// Per-change result from a completed setting batch.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingChangeResult {
    /// Stable catalog identifier.
    pub setting_id: String,
    /// Whether execution wrote the desired value.
    pub outcome: SettingChangeOutcome,
    /// Verified final typed value.
    pub value: SettingValue,
}

/// Completed stale-safe setting batch.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingApplyReport {
    /// Reviewed snapshot consumed by this batch.
    pub previous_snapshot_id: SettingSnapshotId,
    /// MCP pages actually written and immediately read-back verified.
    pub pages_written: Vec<u16>,
    /// Result for every accepted change in caller order.
    pub changes: Vec<SettingChangeResult>,
    /// Values fetched in a second live MCP session after the write session
    /// exited and CAT was restored, plus their new concurrency token.
    pub refreshed_values: SettingReadResult,
}

/// Radio-side ownership state for a live USB IF-DSP session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum IfDspRadioPhase {
    /// No radio state is reserved for IF capture.
    Inactive,
    /// Band B is in verified Single Band / USB / open-squelch / IF-output mode.
    Active,
    /// The original snapshot is still owned, but IF output is not verified.
    /// Only restoration is safe in this state.
    NeedsRestoration,
}

/// Verified radio facts returned at IF-DSP lifecycle boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct IfDspRadioStatus {
    /// Whether the controller currently owns a saved IF session.
    pub phase: IfDspRadioPhase,
    /// Current Band-B center frequency while active.
    pub band_b_frequency_hz: Option<u32>,
    /// Fixed center of the physical real low-IF stream.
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

/// Completion boundary reached before a setting batch failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SettingApplyPhase {
    /// Schema or operation preflight; no writes have started.
    Preflight,
    /// MCP compare, write, readback or exit; inspect possibly written pages.
    Exchange,
    /// Writes and their immediate verification completed; live refresh failed.
    LiveRefresh,
    /// Live pages were read but could not be decoded.
    LiveDecode,
    /// Live values were decoded and retained but differ from the requested values.
    LiveVerification,
}

/// Clear errors surfaced across the Swift boundary.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum AutomationError {
    /// A pending change could not be inspected, restored or accepted.
    #[error("Recovery file: {detail}")]
    Journal {
        /// Storage, verification or radio failure.
        detail: String,
    },
    /// A live CAT dashboard request failed or blocked a conflicting operation.
    #[error("Live dashboard: {detail}")]
    Dashboard {
        /// Failure or required action before retrying.
        detail: String,
    },
    /// An invalid memory candidate, changed radio or failed page exchange.
    #[error("Memory operation failed: {detail}")]
    ChannelOperation {
        /// Candidate validation error, channel conflict or transfer details.
        detail: String,
    },
    /// An invalid frequency, incompatible radio state or failed VFO exchange.
    #[error("VFO operation failed: {detail}")]
    VfoOperation {
        /// Validation, readback or radio error.
        detail: String,
    },
    /// USB transport setup or I/O failed.
    #[error("USB transport failed: {detail}")]
    UsbTransport {
        /// Underlying transport detail.
        detail: String,
    },
    /// Exact automation identity, hook, runtime, ABI, or aperture proof failed.
    #[error("automation qualification failed: {detail}")]
    AutomationQualification {
        /// Qualification detail.
        detail: String,
    },
    /// A setting operation completed, but automation control could not be restored.
    #[error("{operation} completed, but automation restoration failed: {detail}")]
    AutomationRestoration {
        /// Operation whose result could not be returned as a healthy controller.
        operation: String,
        /// Restoration detail.
        detail: String,
    },
    /// The controller task is no longer running.
    #[error("radio controller is closed")]
    ControllerClosed,
    /// An internal response channel ended unexpectedly.
    #[error("internal controller response failed: {detail}")]
    Internal {
        /// Internal diagnostic detail.
        detail: String,
    },
    /// Stable authenticated screen capture failed.
    #[error("screen capture failed: {detail}")]
    ScreenCapture {
        /// Capture detail.
        detail: String,
    },
    /// No unused authenticated screen is available for guarded input.
    #[error("guarded input requires a fresh unused screen")]
    ScreenLeaseUnavailable,
    /// Every nonzero controller identifier was consumed; reconnect to start anew.
    #[error("controller identifier space is exhausted; close and reconnect")]
    IdentifierExhausted,
    /// The UI attempted input from an older screen than the controller holds.
    #[error("stale screen lease {received}; current lease is {expected}")]
    ScreenLeaseStale {
        /// Current one-use lease.
        expected: ScreenLeaseId,
        /// Lease supplied by Swift.
        received: ScreenLeaseId,
    },
    /// Firmware-guarded input failed before a complete semantic result.
    #[error("guarded input failed: {detail}")]
    GuardedInput {
        /// Guarded-input detail.
        detail: String,
    },
    /// Input disposition was known, but its mandatory recapture failed.
    #[error("post-tap screen capture failed after {disposition}: {detail}")]
    PostTapCapture {
        /// Authenticated input disposition.
        disposition: String,
        /// Capture detail.
        detail: String,
    },
    /// Live setting resolution failed.
    #[error("setting read failed: {detail}")]
    SettingsRead {
        /// Read or decoding detail.
        detail: String,
    },
    /// A proposed setting batch failed complete preflight validation.
    #[error("invalid setting plan: {detail}")]
    InvalidSettingsPlan {
        /// Plan rejection detail.
        detail: String,
    },
    /// The reviewed page snapshot is absent, already consumed, or superseded.
    #[error("setting snapshot {snapshot_id} is unavailable; read the values again")]
    SettingsSnapshotUnavailable {
        /// Requested snapshot identifier.
        snapshot_id: SettingSnapshotId,
    },
    /// A typed expected value did not match the reviewed snapshot.
    #[error("setting precondition failed for {setting_id}: expected {expected}, reviewed {actual}")]
    SettingPreconditionFailed {
        /// Setting whose typed precondition failed.
        setting_id: String,
        /// Caller-supplied expected value.
        expected: String,
        /// Value decoded from the retained review snapshot.
        actual: String,
    },
    /// Live bytes changed after review; the compare phase performed zero writes.
    #[error("reviewed setting snapshot is stale; no settings were written: {detail}")]
    SettingsSnapshotStale {
        /// First byte mismatch reported by the radio layer.
        detail: String,
    },
    /// Setting execution failed with explicit progress and independent cleanup.
    #[error("setting apply failed during {phase:?}: {detail}; cleanup: {cleanup_detail:?}")]
    SettingsApply {
        /// Last completion boundary reached by this attempt.
        phase: SettingApplyPhase,
        /// Pages whose write may have started, in execution order.
        possibly_written_pages: Vec<u16>,
        /// Independent MCP-exit or CAT-restoration failure, when reported.
        cleanup_detail: Option<String>,
        /// Apply, verification, or cleanup detail.
        detail: String,
    },
    /// Closing the radio transport failed.
    #[error("radio shutdown failed: {detail}")]
    Shutdown {
        /// Shutdown detail.
        detail: String,
    },
    /// A live KISS session prevents CAT automation operations on the same serial link.
    #[error(
        "APRS KISS mode is active; stop APRS monitoring before using screen, settings, or front-panel control"
    )]
    AprsModeActive,
    /// An APRS operation requires an active KISS session.
    #[error("APRS KISS mode is not active")]
    AprsModeInactive,
    /// The radio returned an aligned `N` for the single KISS transition.
    /// CAT and the existing automation attestation remain valid.
    #[error("APRS KISS is unavailable in the current radio mode: {detail}")]
    AprsCurrentModeUnavailable {
        /// Exact CAT diagnostic retained for logs. User-facing status uses a
        /// semantic explanation rather than exposing the `TN` mnemonic.
        detail: String,
    },
    /// The retained setting snapshot or completed recovery result could not
    /// authorize this exact APRS transition.
    #[error("APRS start authority is invalid or stale: {detail}")]
    AprsStartAuthority {
        /// Exact missing, mismatched, or malformed proof detail.
        detail: String,
    },
    /// APRS session configuration failed validation before any mode change.
    #[error("invalid APRS configuration: {detail}")]
    InvalidAprsConfiguration {
        /// Validation detail.
        detail: String,
    },
    /// An APRS session or explicit packet operation failed.
    #[error("APRS operation failed: {detail}")]
    AprsOperation {
        /// Operation detail.
        detail: String,
    },
    /// IF-DSP owns a saved radio state and blocks conflicting CAT operations.
    #[error(
        "IF-DSP mode is active; stop IF-DSP before using APRS, screen, settings, or front-panel control"
    )]
    IfDspModeActive,
    /// An IF-DSP operation requires a prepared radio session.
    #[error("IF-DSP radio mode is not active")]
    IfDspModeInactive,
    /// The radio rejected Band-B control in its current mode, and exact
    /// readbacks proved that no saved IF-DSP value remains dirty.
    #[error("IF-DSP is unavailable in the current radio mode: {detail}")]
    IfDspCurrentModeUnavailable {
        /// Diagnostic command detail for logs; clients should present an
        /// actionable mode-change instruction instead of raw CAT mnemonics.
        detail: String,
    },
    /// IF-DSP radio setup, verification, or retuning failed.
    #[error("IF-DSP radio operation failed: {detail}")]
    IfDspOperation {
        /// Exact failed step and radio detail.
        detail: String,
    },
    /// Best-effort IF-DSP restoration did not reproduce every saved value.
    #[error("IF-DSP radio restoration was incomplete: {detail}")]
    IfDspRestoration {
        /// Saved fields that failed write or readback verification.
        detail: String,
    },
}

/// Rust-owned qualified automation controller.
///
/// All commands are serialized by one actor that owns `Radio` and its
/// borrowing `AutomationSession`. Swift cannot bypass qualification, reuse a
/// screen lease, or interleave MCP writes with guarded input.
#[derive(uniffi::Object)]
pub struct AutomationController {
    files: ChangeFiles,
    commands: mpsc::Sender<ControllerCommand>,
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

impl Drop for AutomationController {
    fn drop(&mut self) {
        drop(
            self.commands
                .try_send(ControllerCommand::Shutdown { reply: None }),
        );
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl AutomationController {
    /// Return the exact ABI proved at connection time.
    #[must_use]
    pub fn abi(self: Arc<Self>) -> AutomationAbiRecord {
        self.abi.clone()
    }

    /// Return current APRS status, incremental activity rows, and heard stations.
    ///
    /// Pass the last observed sequence to receive only newer rows. A `None`
    /// sequence returns the complete retained journal. This is synchronous
    /// because the journal is updated by the controller actor independently of
    /// Swift polling.
    #[must_use]
    pub fn aprs_snapshot(self: Arc<Self>, after_sequence: Option<u64>) -> AprsOperationalSnapshot {
        lock_aprs_store(&self.aprs).snapshot(after_sequence)
    }

    /// Leave qualified automation CAT control and begin continuously draining KISS packets.
    ///
    /// Screen capture, guarded taps, and persistent setting operations are
    /// unavailable until [`Self::stop_aprs`] completes. Starting is RX-only
    /// when `station_callsign` is blank.
    ///
    /// # Errors
    ///
    /// Returns a configuration, radio mode, or transport error. This method
    /// does not transmit an RF data packet.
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
        response.await.map_err(response_lost)?
    }

    /// Send KISS Return and restore qualified automation CAT control.
    ///
    /// This future resolves successfully only after automation has been requalified;
    /// callers never need to reconnect merely to leave APRS mode.
    ///
    /// # Errors
    ///
    /// Returns an APRS-mode or automation-restoration error.
    pub async fn stop_aprs(self: Arc<Self>) -> Result<AprsSessionStatus, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::StopAprs { reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        response.await.map_err(response_lost)?
    }

    /// Send one unacknowledged APRS message packet and journal its exact bytes.
    ///
    /// This is a one-shot packet operation: it does not retry or correlate an
    /// APRS acknowledgement. The UI must describe that distinction and obtain
    /// deliberate RF-transmit confirmation.
    ///
    /// # Errors
    ///
    /// Returns an error when KISS is inactive, source identity is absent, the
    /// message is invalid, or the transport write fails.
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
        response.await.map_err(response_lost)?
    }

    /// Send one APRS position packet and journal its exact bytes.
    ///
    /// The UI must obtain deliberate RF-transmit confirmation. No periodic or
    /// `SmartBeaconing` timer is enabled by this operation.
    ///
    /// # Errors
    ///
    /// Returns an error when KISS is inactive, source identity is absent, the
    /// coordinates are invalid, or the transport write fails.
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
        response.await.map_err(response_lost)?
    }

    /// Save every affected radio value, configure Band B for USB IF output,
    /// and verify all readbacks inside the existing attested automation
    /// session.
    ///
    /// Audio capture must not start until this future succeeds. APRS and all
    /// screen/settings/front-panel operations are rejected while the returned
    /// session remains active.
    ///
    /// # Errors
    ///
    /// Returns an IF setup/restoration error, or an explicit APRS/IF ownership
    /// conflict. A partial setup is restored immediately before an error is
    /// returned.
    pub async fn prepare_if_dsp(self: Arc<Self>) -> Result<IfDspRadioStatus, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::PrepareIfDsp { reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        response.await.map_err(response_lost)?
    }

    /// Synchronously request cancellation of DV Gateway disable
    /// before its atomic MCP mutation gate.
    ///
    /// Once the mutation gate has opened, the bounded write, verification,
    /// cleanup, and truthful outcome complete before the async operation
    /// returns.
    pub fn cancel_dv_gateway_disable(self: Arc<Self>) {
        self.dv_gateway_disable_cancellation.request();
    }

    /// Inspect Menu 650 on this already-authenticated CAT actor, set it to Off
    /// only when needed, and terminate actor ownership for an exact reconnect.
    ///
    /// The supplied identity must equal both the actor's retained connection
    /// ABI and a fresh CAT `AE` read immediately before the mutation gate.
    /// Exact model, firmware, and MCP schema are also requalified before that
    /// gate. The operation always consumes this actor's radio transport; the
    /// caller reconnects the same selected endpoint after this result.
    ///
    /// # Errors
    ///
    /// Returns a typed invalid/mismatched identity or unavailable-controller
    /// error before the command is accepted. Once accepted, returns the exact
    /// qualification, cancellation, radio-operation, or uncertain-outcome
    /// failure after the actor has relinquished the transport.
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
                    detail: format!("the retained automation ABI serial is invalid: {error}"),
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
                detail: "the automation command channel is closed".to_owned(),
            })?;
        response
            .await
            .map_err(|_| DvGatewayCatDisableError::ControllerUnavailable {
                detail: "the automation actor ended without returning the Menu 650 outcome"
                    .to_owned(),
            })?
    }

    /// Synchronously cancel APRS current-mode recovery before its atomic MCP
    /// gate.
    pub fn cancel_aprs_current_mode_recovery(self: Arc<Self>) {
        self.aprs_current_mode_recovery_cancellation.request();
    }

    /// Re-read the expected radio serial, the live Menu 983 route, and the
    /// strict Menu 506 TNC band, then set Menu 650 to Off only when needed.
    ///
    /// Menu 983, Menu 506, and Menu 650 are read in the same MCP transaction.
    /// A live route mismatch or invalid Menu 506 value performs zero writes.
    /// Once accepted, this operation consumes the actor's transport so the
    /// caller can reconnect the same exact endpoint and retry the retained
    /// APRS configuration once.
    ///
    /// # Errors
    ///
    /// Returns typed identity, route, qualification, cancellation, operation,
    /// and uncertain-outcome failures.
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
                    detail: format!("the retained automation ABI serial is invalid: {error}"),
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
                detail: "the automation command channel is closed".to_owned(),
            })?;
        response
            .await
            .map_err(|_| AprsCurrentModeRecoveryError::ControllerUnavailable {
                detail: "the automation actor ended without returning the APRS recovery outcome"
                    .to_owned(),
            })?
    }

    /// Return the actor's current IF-DSP reservation without changing the radio.
    ///
    /// This lets a caller reconcile ownership after cancellation or a failed
    /// setup response. `NeedsRestoration` means the saved snapshot is retained
    /// and conflicting radio operations remain blocked.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ControllerClosed`] when the owning actor has
    /// ended, or [`AutomationError::Internal`] if its response channel closes.
    pub async fn if_dsp_status(self: Arc<Self>) -> Result<IfDspRadioStatus, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::IfDspStatus { reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        response.await.map_err(response_lost)
    }

    /// Retune Band B using the hardware-required AF → tune → IF sequence.
    ///
    /// The original pre-session frequency remains in the saved restoration
    /// snapshot. Retuning uses bounded UP/DW steps with a frequency readback
    /// after every step, then independently proves that the IF output was
    /// re-engaged. Any retune failure ends the IF session; an incomplete
    /// restore is retained as `NeedsRestoration`.
    ///
    /// # Errors
    ///
    /// Returns an inactive-session, radio tuning, IF re-engagement, or exact
    /// automation-restoration error.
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
        response.await.map_err(response_lost)?
    }

    /// Stop owning IF mode and attempt to restore every saved radio value.
    ///
    /// A failed field remains represented as `NeedsRestoration` so callers can
    /// retry restoration without mistaking the physical IF output for active.
    /// The saved tuning step is restored before the original frequency is
    /// walked back. Success is returned only after every step passes readback;
    /// the existing attested automation session remains valid without a second
    /// firmware qualification.
    ///
    /// # Errors
    ///
    /// Returns an inactive-session, partial-restoration, or automation
    /// restoration error.
    pub async fn restore_if_dsp(self: Arc<Self>) -> Result<IfDspRadioStatus, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::RestoreIfDsp { reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        response.await.map_err(response_lost)?
    }

    /// Capture a stable authenticated 240x180 LCD frame.
    ///
    /// A successful call invalidates any older screen lease, including one
    /// whose frame bytes remain visible in the app.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::ScreenCapture`] for firmware instability or
    /// strict-protocol failure, or [`AutomationError::ControllerClosed`] when
    /// the owning actor ended.
    pub async fn capture_screen(self: Arc<Self>) -> Result<RemoteScreenFrame, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::Capture { reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        response.await.map_err(response_lost)?
    }

    /// Consume one screen lease for one firmware-guarded key tap.
    ///
    /// The returned result always includes a post-tap recapture. That new
    /// screen has its own one-use lease for a subsequent action.
    ///
    /// # Errors
    ///
    /// Stale or reused leases are rejected before I/O. Transport or protocol
    /// errors poison the exact automation session and close the controller.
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
        response.await.map_err(response_lost)?
    }

    /// Run an exclusive CAT dashboard until [`DashboardSession::stop`].
    ///
    /// Create a fresh session and retain it to read [`DashboardSession::snapshot`].
    /// The actor saves auto information, enabling it only when needed. It
    /// refreshes both bands and radio status at startup and every 15 seconds.
    /// Signal strength follows pushed squelch transitions. No BY or SM timer
    /// runs. Screen leases expire. Competing operations are refused.
    ///
    /// Stopping, cancellation and shutdown let the actor finish any active
    /// command and restore temporary auto information. Await completion before
    /// reusing the controller. Shutdown skips automation requalification.
    ///
    /// # Errors
    ///
    /// Active APRS or IF capture refuses startup. Returns
    /// [`AutomationError::Dashboard`] on a reused session or observation
    /// failure. An unverified restoration closes the connection and reports
    /// [`AutomationError::AutomationRestoration`].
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
        response.await.map_err(response_lost)?
    }

    /// Inspect the authenticated radio's local recovery files without radio I/O.
    ///
    /// # Errors
    ///
    /// Returns a journal error if a file cannot be read and validated.
    pub fn pending_changes(&self) -> Result<Vec<Arc<PendingChange>>, AutomationError> {
        self.files.pending()
    }

    /// Resolve a reviewed journal. Keeping removes only the file. Restoration
    /// checks the radio and current state and can restart the radio. Await
    /// completion before issuing further operations.
    ///
    /// # Errors
    ///
    /// Returns a journal error for a changed file, wrong radio, unsupported
    /// current state or failed recovery. APRS, IF and monitoring block this
    /// command. Loss of automation closes the controller.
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
        response.await.map_err(response_lost)?
    }

    /// Read all regular memories or apply the exact reviewed preview.
    ///
    /// Pass `None` for a sparse read. A preview binds the target serial and
    /// the complete pages to compare before any write. Successful writes
    /// return a book with a reverse preview for explicit rollback. Both
    /// directions read back each changed page. The returned book retains
    /// the original snapshot outside the reviewed slots.
    ///
    /// Wait for completion. Once queued, cancellation may leave changes on
    /// the radio. A programming exit can restart the radio. Settings snapshots
    /// and screen leases expire. No retry or rollback runs automatically.
    ///
    /// # Errors
    ///
    /// Refuses operations while IF capture or APRS owns the session. Returns
    /// [`AutomationError::ChannelOperation`] for a changed serial, transfer
    /// failure or stale page, and [`AutomationError::AutomationRestoration`]
    /// if CAT cannot resume.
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
        response.await.map_err(response_lost)?
    }

    /// Inspect, change or restore the selected VFO and report CAT counters.
    ///
    /// Direct changes journal the selected VFO before a write. The separate
    /// Band B 223 MHz request permits USB programming. Restoration checks the
    /// last changed record and radio identity with [`Radio::restore_direct_tune`].
    /// Requalification invalidates prior screen leases. A change or restore
    /// also retires the settings snapshot. The controller never changes bands
    /// or packet mode to satisfy a request. Pending journals survive closing.
    ///
    /// Cancellation after queueing may leave a change in effect. The actor
    /// completes accepted commands and requalifies automation before replying.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::VfoOperation`] for invalid MHz, a missing or
    /// stale restore point, an incompatible profile or radio failure. Active
    /// IF capture and KISS refuse the command. Requalification errors close
    /// the controller and report [`AutomationError::AutomationRestoration`].
    pub async fn vfo(self: Arc<Self>, action: VfoAction) -> Result<VfoReport, AutomationError> {
        let request = VfoRequest::try_from(action)?;
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::Vfo { request, reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        response.await.map_err(response_lost)?
    }

    /// Resolve authoritative live setting values in one sparse MCP session.
    ///
    /// `None` reads all non-blob settings. `Some(ids)` reads only those
    /// fields, including a blob when explicitly requested. The returned
    /// snapshot token and typed values must be copied into any later
    /// [`SettingChange`].
    ///
    /// # Errors
    ///
    /// Returns an error for unknown identifiers, a non-V1.03 target, MCP I/O,
    /// decoding failure, or failed automation restoration.
    pub async fn read_setting_values(
        self: Arc<Self>,
        setting_ids: Option<Vec<String>>,
    ) -> Result<SettingReadResult, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::ReadSettings { setting_ids, reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        response.await.map_err(response_lost)?
    }

    /// Apply one setting batch against its retained snapshot and expected values.
    ///
    /// Rust reruns complete schema validation, verifies every typed expected
    /// value against its retained snapshot, then enters one MCP session. The
    /// radio layer reads all affected live pages and compares every byte with
    /// the reviewed pages before starting any write. A mismatch returns
    /// [`AutomationError::SettingsSnapshotStale`] with zero writes. Matching
    /// pages are changed and immediately read-back verified. After CAT is
    /// restored, the complete retained snapshot is fetched again in a second
    /// MCP session. The report is returned only when those post-exit live
    /// values match every accepted change.
    ///
    /// # Errors
    ///
    /// Returns a typed preflight, precondition, stale snapshot, MCP apply, or
    /// automation-restoration error. Multi-page radio writes are not physically
    /// atomic; an I/O failure can occur after an earlier page was verified,
    /// and [`AutomationError::SettingsApply`] reports that condition.
    pub async fn apply_setting_changes(
        self: Arc<Self>,
        changes: Vec<SettingChange>,
    ) -> Result<SettingApplyReport, AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::ApplySettings { changes, reply })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        response.await.map_err(response_lost)?
    }

    /// Close the USB connection and stop the controller actor.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::Shutdown`] if the foreign transport cannot
    /// close, or [`AutomationError::ControllerClosed`] if it already ended.
    pub async fn close(self: Arc<Self>) -> Result<(), AutomationError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(ControllerCommand::Shutdown { reply: Some(reply) })
            .await
            .map_err(|_| AutomationError::ControllerClosed)?;
        response.await.map_err(response_lost)?
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl AutomationController {
    /// Connect through Swift's USB byte stream and prove the automation extension.
    ///
    /// Qualification attests a valid CAT serial response, the exact TH-D75 model,
    /// CAT firmware identity `1.03.AZM`, patched hooks, complete V1.03.AZM runtime,
    /// ABI, aperture bounds, and stable metadata. It then runs the missing-snapshot
    /// refusal canary before returning the controller.
    /// Pass an absolute private application support directory for the
    /// serial-specific memory and tuning journals.
    ///
    /// # Errors
    ///
    /// Returns [`AutomationError::AutomationQualification`] or
    /// [`AutomationError::UsbTransport`] without a controller if any proof or I/O
    /// step fails.
    #[uniffi::constructor]
    pub async fn connect(
        transport: Arc<dyn ByteTransport>,
        recovery_directory: String,
    ) -> Result<Arc<Self>, AutomationError> {
        let directory = std::path::PathBuf::from(recovery_directory);
        if !directory.is_absolute() {
            return Err(changes::failure(
                "Use a private application support directory.",
            ));
        }
        let (commands, receiver) = mpsc::channel(8);
        let (ready, readiness) = oneshot::channel();
        let aprs = Arc::new(Mutex::new(AprsActivityStore::default()));
        let adapter = SwiftByteTransport::new(transport);
        std::mem::drop(tokio::spawn(run_controller(
            adapter,
            receiver,
            ready,
            aprs.clone(),
            directory.clone(),
        )));

        let abi = readiness.await.map_err(response_lost)??;
        let serial = SerialNumber::new(abi.radio_serial_number()).map_err(changes::failure)?;
        Ok(Arc::new(Self {
            files: ChangeFiles::new(&directory, &serial),
            commands,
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
    Shutdown {
        reply: Option<oneshot::Sender<Result<(), AutomationError>>>,
    },
}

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
    Shutdown {
        reply: Option<oneshot::Sender<Result<(), AutomationError>>>,
    },
    Fatal,
    SenderClosed,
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
                    "The APRS start caller went away; KISS was stopped and CAT control was restored automatically.",
                );
            }
        }
    }

    fn fail(self, detail: String, aprs: &Mutex<AprsActivityStore>) {
        match self {
            Self::Resolve { reply, result } => {
                let detail = match result {
                    Ok(outcome) => format!("Recovery verified ({outcome:?}). {detail}"),
                    Err(error) => format!("{error}. {detail}"),
                };
                drop(reply.send(Err(AutomationError::AutomationRestoration {
                    operation: "Recovery".to_owned(),
                    detail,
                })));
            }
            Self::Dashboard { reply, result } => {
                let detail = match result {
                    Ok(()) => detail,
                    Err(error) => format!("{error}. {detail}"),
                };
                drop(reply.send(Err(AutomationError::AutomationRestoration {
                    operation: "Live dashboard".to_owned(),
                    detail,
                })));
            }
            Self::Memory { reply, result } => {
                let detail = match result {
                    Ok(_) => format!("Memory transfer verified. {detail}"),
                    Err(error) => format!("{error}. {detail}"),
                };
                drop(reply.send(Err(AutomationError::AutomationRestoration {
                    operation: "Memory request".to_owned(),
                    detail,
                })));
            }
            Self::Vfo { reply, result } => {
                let detail = match result {
                    Ok(_) => detail,
                    Err(error) => format!("{error}. Automation could not resume. {detail}"),
                };
                drop(reply.send(Err(AutomationError::AutomationRestoration {
                    operation: "VFO request".to_owned(),
                    detail,
                })));
            }
            Self::Read { reply, .. } => {
                drop(reply.send(Err(AutomationError::AutomationRestoration {
                    operation: "setting read".to_owned(),
                    detail,
                })));
            }
            Self::Apply { reply, .. } => {
                drop(reply.send(Err(AutomationError::AutomationRestoration {
                    operation: "setting apply".to_owned(),
                    detail,
                })));
            }
            Self::StopAprs { reply } => {
                lock_aprs_store(aprs).mark_failed(format!(
                    "KISS ended, but automation restoration failed: {detail}"
                ));
                drop(reply.send(Err(AutomationError::AutomationRestoration {
                    operation: "APRS stop".to_owned(),
                    detail,
                })));
            }
            Self::FailedAprsStart {
                reply,
                detail: start_detail,
            } => {
                let combined = format!(
                    "{start_detail}; automation cleanup qualification also failed: {detail}"
                );
                lock_aprs_store(aprs).mark_failed(combined.clone());
                drop(reply.send(Err(AutomationError::AutomationRestoration {
                    operation: "APRS start cleanup".to_owned(),
                    detail: combined,
                })));
            }
            Self::AbandonedAprsStart => {
                lock_aprs_store(aprs).mark_failed(format!(
                    "the APRS start caller went away and automation restoration failed: {detail}"
                ));
            }
        }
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
                        "retune failed ({retune_detail}); the original radio state was restored and the IF-DSP session was stopped"
                    ),
                })
            } else {
                active.output_verified = false;
                Err(AutomationError::IfDspRestoration {
                    detail: format!("retune failed ({retune_detail}); {}", report.summary()),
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
                        "expected CAT serial identity is invalid: {error}"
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
            invalid_aprs_start_authority(format!(
                "settings snapshot omitted required field {setting_id}"
            ))
        })?;
    match &value.value {
        SettingValue::Unsigned { value } => Ok(*value),
        other => Err(invalid_aprs_start_authority(format!(
            "settings snapshot decoded {setting_id} as {other:?}, not an unsigned choice"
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
                "settings snapshot {snapshot_id} did not review {required}"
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
            "reviewed Menu 983 route was {route}, not selected endpoint route {expected_kiss_interface:?}"
        )));
    }
    let raw_band = snapshot_unsigned_value(&values, APRS_TNC_DATA_BAND_SETTING_ID)?;
    let raw_band = u8::try_from(raw_band).map_err(|_| {
        invalid_aprs_start_authority(format!(
            "reviewed Menu 506 value {raw_band} does not fit its wire byte"
        ))
    })?;
    RadioTncDataBand::try_from(raw_band).map_err(|error| {
        invalid_aprs_start_authority(format!(
            "reviewed Menu 506 value is not a selectable TNC band: {error}"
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
            "post-reboot CAT serial {actual_serial} does not match recovered radio {expected_serial}"
        )));
    }
    if actual_tnc_state.mode != TncMode::Off {
        return Err(invalid_aprs_start_authority(format!(
            "post-reboot TN mode is {}, not Off",
            actual_tnc_state.mode
        )));
    }
    if actual_tnc_state.data_band != expected_data_band {
        return Err(invalid_aprs_start_authority(format!(
            "post-reboot TN data band {} does not match recovered Menu 506 band {expected_data_band}",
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
                        "post-reboot CAT identity/TNC-state proof failed: {error}"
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

#[derive(Debug)]
struct PendingScreen {
    lease_id: ScreenLeaseId,
    snapshot: AutomationSnapshot,
}

#[expect(
    clippy::too_many_lines,
    reason = "the single owner actor keeps CAT, KISS, and IF session transitions visibly exhaustive"
)]
async fn run_controller(
    transport: SwiftByteTransport,
    mut receiver: mpsc::Receiver<ControllerCommand>,
    ready: oneshot::Sender<Result<AutomationAbiRecord, AutomationError>>,
    aprs: Arc<Mutex<AprsActivityStore>>,
    directory: std::path::PathBuf,
) {
    let mut radio = Radio::new(transport);
    let serial = match verify_radio_serial_identity(&mut radio).await {
        Ok(serial) => serial,
        Err(detail) => {
            drop(ready.send(Err(AutomationError::AutomationQualification { detail })));
            drop(radio.disconnect().await);
            return;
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
        } else {
            Ok(())
        };
        let qualification = match cat_synchronization {
            Ok(()) => qualify_automation(&mut radio).await,
            Err(detail) => Err(detail),
        };
        let mut session = match qualification {
            Ok(session) => session,
            Err(detail) => {
                let mut failure_detail = detail;
                if let Some(active) = if_dsp_session.take() {
                    let report = restore_if_dsp_radio(&mut radio, active.saved).await;
                    if !report.is_exact() {
                        failure_detail = format!(
                            "{failure_detail}; emergency IF-DSP restoration also failed: {}",
                            report.summary()
                        );
                    }
                }
                if let Some(reply) = initial_ready.take() {
                    drop(reply.send(Err(AutomationError::AutomationQualification {
                        detail: failure_detail.clone(),
                    })));
                }
                if let Some(reply) = deferred_reply.take() {
                    reply.fail(failure_detail, &aprs);
                }
                drop(radio.disconnect().await);
                return;
            }
        };

        if let Some(reply) = initial_ready.take() {
            drop(reply.send(Ok(AutomationAbiRecord::qualified(
                session.abi(),
                serial.to_string(),
            ))));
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

        match reason {
            ActorBreak::Dashboard { session, mut reply } => {
                match dashboard_loop(&mut radio, &mut receiver, &session, &mut reply).await {
                    DashboardExit::Resume(result) => {
                        if matches!(result, Err(AutomationError::AutomationRestoration { .. })) {
                            drop(radio.disconnect().await);
                            drop(reply.send(result));
                            return;
                        }
                        let pending = DeferredReply::Dashboard { reply, result };
                        if radio.cat_recovery_required() {
                            pending.fail("Reconnect before using the radio.".to_owned(), &aprs);
                            drop(radio.disconnect().await);
                            return;
                        }
                        deferred_reply = Some(pending);
                    }
                    DashboardExit::Close { shutdown, result } => {
                        let closed =
                            radio
                                .disconnect()
                                .await
                                .map_err(|error| AutomationError::Shutdown {
                                    detail: error.to_string(),
                                });
                        if let Some(shutdown) = shutdown {
                            drop(shutdown.send(result.clone().and(closed)));
                        }
                        drop(reply.send(result));
                        return;
                    }
                }
            }
            ActorBreak::Resolve { change, reply } => {
                let result = change.restore(&mut radio).await;
                if change.kind() == ChangeKind::Tuning {
                    vfo = VfoState::default();
                }
                let pending = DeferredReply::Resolve { reply, result };
                if radio.cat_recovery_required() {
                    pending.fail("Reconnect before continuing.".to_owned(), &aprs);
                    drop(radio.disconnect().await);
                    return;
                }
                deferred_reply = Some(pending);
            }
            ActorBreak::Memory { request, reply } => {
                let result = request.execute(&mut radio, &files.channels).await;
                let pending = DeferredReply::Memory { reply, result };
                if radio.cat_recovery_required() {
                    pending.fail(
                        "Restore the radio connection before continuing.".to_owned(),
                        &aprs,
                    );
                    drop(radio.disconnect().await);
                    return;
                }
                deferred_reply = Some(pending);
            }
            ActorBreak::Vfo { request, reply } => {
                let result = vfo.execute(request, &mut radio, &files.tuning).await;
                let pending = DeferredReply::Vfo { reply, result };
                if radio.cat_recovery_required() {
                    pending.fail("Reconnect before using the radio.".to_owned(), &aprs);
                    drop(radio.disconnect().await);
                    return;
                }
                deferred_reply = Some(pending);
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
                let journal_result = lock_aprs_store(&aprs).begin_start(config);
                let mut kiss = match radio.into_kiss_session() {
                    Ok(kiss) => kiss,
                    Err(failure) => {
                        let (returned_radio, error) = *failure;
                        radio = returned_radio;
                        restore_cat_after_kiss_return = true;
                        let detail = format!("could not enter KISS mode: {error}");
                        deferred_reply = Some(DeferredReply::FailedAprsStart { reply, detail });
                        continue;
                    }
                };

                let configuration_result = match journal_result {
                    Ok(()) => apply_aprs_kiss_config(&mut kiss, &checked)
                        .await
                        .map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                };
                if let Err(error) = configuration_result {
                    let detail = format!("could not apply KISS parameters: {error}");
                    match kiss.exit().await {
                        Ok(returned_radio) => {
                            // The deferred-restore flag below owns the
                            // CAT re-proof on the next loop turn.
                            radio = returned_radio.into_radio_unproven();
                            restore_cat_after_kiss_return = true;
                            deferred_reply = Some(DeferredReply::FailedAprsStart { reply, detail });
                            continue;
                        }
                        Err(failure) => {
                            let (_kiss, exit_error) = *failure;
                            let combined =
                                format!("{detail}; KISS Return also failed: {exit_error}");
                            lock_aprs_store(&aprs).mark_failed(combined.clone());
                            drop(
                                reply
                                    .send(Err(AutomationError::AprsOperation { detail: combined })),
                            );
                            return;
                        }
                    }
                }

                let status = {
                    let mut store = lock_aprs_store(&aprs);
                    store.push_session_note("KISS runtime parameters were applied without transmitting an RF data packet.");
                    store.mark_active();
                    store.status()
                };
                if reply.send(Ok(status)).is_err() {
                    lock_aprs_store(&aprs).mark_restoring();
                    match kiss.exit().await {
                        Ok(returned_radio) => {
                            radio = returned_radio.into_radio_unproven();
                            restore_cat_after_kiss_return = true;
                            deferred_reply = Some(DeferredReply::AbandonedAprsStart);
                            continue;
                        }
                        Err(failure) => {
                            let (_kiss, error) = *failure;
                            lock_aprs_store(&aprs).mark_failed(format!(
                                "the APRS start caller went away and KISS Return failed: {error}"
                            ));
                            return;
                        }
                    }
                }

                match aprs_loop(&mut kiss, &mut receiver, &aprs).await {
                    AprsBreak::Stop { reply } => {
                        lock_aprs_store(&aprs).mark_restoring();
                        match kiss.exit().await {
                            Ok(returned_radio) => {
                                // Deferred restore re-proves CAT next turn.
                                radio = returned_radio.into_radio_unproven();
                                restore_cat_after_kiss_return = true;
                                deferred_reply = Some(DeferredReply::StopAprs { reply });
                            }
                            Err(failure) => {
                                let (_kiss, error) = *failure;
                                let detail = format!("KISS Return failed: {error}");
                                lock_aprs_store(&aprs).mark_failed(detail.clone());
                                drop(reply.send(Err(AutomationError::AprsOperation { detail })));
                                return;
                            }
                        }
                    }
                    AprsBreak::Shutdown { reply } => {
                        lock_aprs_store(&aprs).mark_restoring();
                        let result = match kiss.exit().await {
                            Ok(returned_radio) => {
                                // Shutting down: disconnect, no re-proof.
                                returned_radio
                                    .into_radio_unproven()
                                    .disconnect()
                                    .await
                                    .map_err(|error| AutomationError::Shutdown {
                                        detail: error.to_string(),
                                    })
                            }
                            Err(failure) => {
                                let (_kiss, error) = *failure;
                                Err(AutomationError::Shutdown {
                                    detail: format!("KISS Return failed during shutdown: {error}"),
                                })
                            }
                        };
                        if let Some(reply) = reply {
                            drop(reply.send(result));
                        }
                        return;
                    }
                    AprsBreak::Fatal | AprsBreak::SenderClosed => {
                        drop(kiss.exit().await);
                        return;
                    }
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
                let result = disable_dv_gateway_over_cat(
                    radio,
                    &expected_radio_serial_number,
                    &cancellation,
                )
                .await;
                drop(reply.send(result));
                return;
            }
            ActorBreak::RecoverAprsCurrentMode {
                expected_radio_serial_number,
                expected_kiss_interface,
                cancellation,
                reply,
            } => {
                let result = recover_aprs_current_mode_over_cat(
                    radio,
                    &expected_radio_serial_number,
                    expected_kiss_interface,
                    &cancellation,
                )
                .await;
                drop(reply.send(result));
                return;
            }
            ActorBreak::Shutdown { reply } => {
                let restoration_failure = if let Some(active) = if_dsp_session.take() {
                    let report = restore_if_dsp_radio(&mut radio, active.saved).await;
                    (!report.is_exact()).then(|| report.summary())
                } else {
                    None
                };
                let disconnect_result =
                    radio
                        .disconnect()
                        .await
                        .map_err(|error| AutomationError::Shutdown {
                            detail: error.to_string(),
                        });
                let result = match (restoration_failure, disconnect_result) {
                    (None, result) => result,
                    (Some(detail), Ok(())) => Err(AutomationError::Shutdown {
                        detail: format!("IF-DSP restoration was incomplete: {detail}"),
                    }),
                    (Some(restore), Err(AutomationError::Shutdown { detail })) => {
                        Err(AutomationError::Shutdown {
                            detail: format!(
                                "IF-DSP restoration was incomplete ({restore}); disconnect also failed: {detail}"
                            ),
                        })
                    }
                    (Some(_), Err(error)) => Err(error),
                };
                if let Some(reply) = reply {
                    drop(reply.send(result));
                }
                return;
            }
            ActorBreak::Fatal | ActorBreak::SenderClosed => {
                if let Some(active) = if_dsp_session.take() {
                    drop(restore_if_dsp_radio(&mut radio, active.saved).await);
                }
                drop(radio.disconnect().await);
                return;
            }
        }
    }
}

async fn qualify_automation(
    radio: &mut Radio<SwiftByteTransport>,
) -> Result<AutomationSession<'_, SwiftByteTransport>, String> {
    let mut session = radio
        .qualify_automation()
        .await
        .map_err(|error| error.to_string())?;
    let canary = session
        .verify_missing_snapshot_refusal(RadioFrontPanelKey::Menu)
        .await
        .map_err(|error| error.to_string())?;
    drop(canary);
    Ok(session)
}

async fn verify_radio_serial_identity(
    radio: &mut Radio<SwiftByteTransport>,
) -> Result<SerialNumber, String> {
    radio
        .get_serial_information()
        .await
        .map(|information| information.into_parts().0)
        .map_err(|error| format!("CAT serial identity failed: {error}"))
}

fn is_aligned_tn_current_mode_refusal(error: &RadioError) -> bool {
    matches!(
        error,
        RadioError::NotAvailableInCurrentMode { mnemonic } if mnemonic == "TN"
    )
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

#[expect(
    clippy::too_many_lines,
    reason = "the exhaustive command dispatcher makes mode-conflict replies auditable"
)]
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
                    return ActorBreak::Fatal;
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
                    return ActorBreak::Fatal;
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
                            return ActorBreak::Fatal;
                        }
                        continue;
                    }
                };
                if aprs_start_reply_abandoned(&reply) {
                    continue;
                }
                // Authority is now proved. Revoke both leases synchronously
                // before the sole TN transition can suspend or change the
                // transport protocol.
                invalidate_aprs_start_leases(&mut pending_screen, settings_snapshot);
                match session.transition_to_kiss(data_band).await {
                    Ok(()) => {
                        return ActorBreak::StartAprs {
                            config,
                            checked,
                            reply,
                        };
                    }
                    Err(error) if is_aligned_tn_current_mode_refusal(&error) => {
                        let detail = error.to_string();
                        let mut store = lock_aprs_store(aprs);
                        let recorded = store.record_start_refusal(
                            config,
                            "APRS KISS is unavailable in the radio's current mode. The existing CAT connection remains active.",
                        );
                        drop(store);
                        let error = recorded
                            .err()
                            .unwrap_or(AutomationError::AprsCurrentModeUnavailable { detail });
                        drop(reply.send(Err(error)));
                    }
                    Err(error) if session.is_valid() => {
                        drop(reply.send(Err(AutomationError::AprsOperation {
                            detail: format!("could not enter KISS mode: {error}"),
                        })));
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
                        return ActorBreak::Fatal;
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
                        return ActorBreak::Fatal;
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
                        return ActorBreak::Fatal;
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
                    drop(
                        reply.send(Err(DvGatewayCatDisableError::RadioQualification {
                            detail: "IF-DSP already owns the radio; no setting was changed"
                                .to_owned(),
                        })),
                    );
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
                    drop(
                        reply.send(Err(AprsCurrentModeRecoveryError::RadioQualification {
                            detail: "IF-DSP already owns the radio; no setting was changed"
                                .to_owned(),
                        })),
                    );
                } else {
                    return ActorBreak::RecoverAprsCurrentMode {
                        expected_radio_serial_number,
                        expected_kiss_interface,
                        cancellation,
                        reply,
                    };
                }
            }
            ControllerCommand::Shutdown { reply } => return ActorBreak::Shutdown { reply },
        }
    }
    ActorBreak::SenderClosed
}

enum DashboardExit {
    Resume(Result<(), AutomationError>),
    Close {
        shutdown: Option<oneshot::Sender<Result<(), AutomationError>>>,
        result: Result<(), AutomationError>,
    },
}

/// Keep the dashboard future alive through cancellation and shutdown. A
/// cancelled idle read is safe, but an in-flight command must finish.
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
            command = receiver.recv() => command,
        };
        let Some(command) = command else {
            session.stop();
            return DashboardExit::Close {
                shutdown: None,
                result: run.await,
            };
        };
        let detail = "Stop the live dashboard before using other radio controls.".to_owned();
        let error = AutomationError::Dashboard {
            detail: detail.clone(),
        };
        match command {
            ControllerCommand::Shutdown { reply: shutdown } => {
                session.stop();
                return DashboardExit::Close {
                    shutdown,
                    result: run.await,
                };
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
                drop(reply.send(Err(DvGatewayCatDisableError::RadioQualification { detail })));
            }
            ControllerCommand::RecoverAprsCurrentMode { reply, .. } => drop(reply.send(Err(
                AprsCurrentModeRecoveryError::RadioQualification { detail },
            ))),
        }
    }
}

#[derive(Debug)]
enum AprsBreak {
    Stop {
        reply: oneshot::Sender<Result<AprsSessionStatus, AutomationError>>,
    },
    Shutdown {
        reply: Option<oneshot::Sender<Result<(), AutomationError>>>,
    },
    Fatal,
    SenderClosed,
}

async fn apply_aprs_kiss_config(
    kiss: &mut KissSession<SwiftByteTransport>,
    config: &AprsConfiguration,
) -> Result<(), RadioError> {
    kiss.set_receive_timeout(Duration::from_millis(250));
    kiss.set_tx_delay(config.tx_delay()).await?;
    kiss.set_persistence(config.persistence()).await?;
    kiss.set_slot_time(config.slot_time()).await?;
    kiss.set_tx_tail(config.tx_tail()).await?;
    kiss.set_duplex(config.duplex()).await?;
    kiss.set_hardware_data_rate(config.data_rate()).await?;
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "the KISS owner loop keeps every controller command response explicit"
)]
async fn aprs_loop(
    kiss: &mut KissSession<SwiftByteTransport>,
    receiver: &mut mpsc::Receiver<ControllerCommand>,
    activity_store: &Mutex<AprsActivityStore>,
) -> AprsBreak {
    loop {
        tokio::select! {
            biased;
            command = receiver.recv() => {
                let Some(command) = command else {
                    return AprsBreak::SenderClosed;
                };
                match command {
                    ControllerCommand::StopAprs { reply } => return AprsBreak::Stop { reply },
                    ControllerCommand::Shutdown { reply } => {
                        return AprsBreak::Shutdown { reply };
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
                        drop(reply.send(Err(DvGatewayCatDisableError::RadioQualification {
                            detail: "APRS owns the radio; no setting was changed".to_owned(),
                        })));
                    }
                    ControllerCommand::RecoverAprsCurrentMode { reply, .. } => {
                        drop(reply.send(Err(
                            AprsCurrentModeRecoveryError::RadioQualification {
                                detail: "APRS already owns the radio; no setting was changed"
                                    .to_owned(),
                            },
                        )));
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
                        match packet {
                            Ok(packet) => {
                                let raw_ax25 = packet.to_bytes();
                                match kiss.send_data(&raw_ax25).await {
                                    Ok(()) => {
                                        let record = lock_aprs_store(activity_store)
                                            .push_transmitted(&packet);
                                        drop(reply.send(Ok(record)));
                                    }
                                    Err(error) => {
                                        let detail = format!("message transmit failed: {error}");
                                        lock_aprs_store(activity_store)
                                            .push_operation_error(detail.clone());
                                        drop(reply.send(Err(AutomationError::AprsOperation {
                                            detail,
                                        })));
                                    }
                                }
                            }
                            Err(error) => drop(reply.send(Err(error))),
                        }
                    }
                    ControllerCommand::SendAprsPosition {
                        latitude,
                        longitude,
                        comment,
                        reply,
                    } => {
                        let packet = lock_aprs_store(activity_store)
                            .build_position(latitude, longitude, &comment);
                        match packet {
                            Ok(packet) => {
                                let raw_ax25 = packet.to_bytes();
                                match kiss.send_data(&raw_ax25).await {
                                    Ok(()) => {
                                        let record = lock_aprs_store(activity_store)
                                            .push_transmitted(&packet);
                                        drop(reply.send(Ok(record)));
                                    }
                                    Err(error) => {
                                        let detail = format!("position transmit failed: {error}");
                                        lock_aprs_store(activity_store)
                                            .push_operation_error(detail.clone());
                                        drop(reply.send(Err(AutomationError::AprsOperation {
                                            detail,
                                        })));
                                    }
                                }
                            }
                            Err(error) => drop(reply.send(Err(error))),
                        }
                    }
                }
            }
            incoming_frame = kiss.receive_frame() => {
                match incoming_frame {
                    Ok(frame) if frame.command == KissCommand::Data => {
                        drop(lock_aprs_store(activity_store).push_received_ax25(frame.data));
                    }
                    Ok(frame) => {
                        lock_aprs_store(activity_store).push_kiss_control(
                            &format!("{:?}", frame.command),
                            &frame.data,
                        );
                    }
                    Err(RadioError::Timeout(_)) => {}
                    Err(RadioError::Transport(TransportError::Read(error)))
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(error) => {
                        lock_aprs_store(activity_store).mark_failed(format!(
                            "KISS receive failed: {error}"
                        ));
                        return AprsBreak::Fatal;
                    }
                }
            }
        }
    }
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
    let Some(pending) = pending_screen.take() else {
        return Err(AutomationError::ScreenLeaseUnavailable);
    };
    if pending.lease_id != lease_id {
        let expected = pending.lease_id;
        *pending_screen = Some(pending);
        return Err(AutomationError::ScreenLeaseStale {
            expected,
            received: lease_id,
        });
    }

    let outcome = session
        .guarded_tap_key(&pending.snapshot, key.into())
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
        // The physical key may have changed any persistent setting. Revoke
        // the MCP snapshot before the post-dispatch capture can suspend or
        // fail, so it can never authorize a later APRS transition.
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

/// Render each checked RGB565 pixel as opaque RGBA in top-down row order.
fn render_rgba8888(frame: &kenwood_thd75::screen::ScreenFrame) -> Vec<u8> {
    let rgb888 = frame.to_rgb888();
    let mut output = Vec::with_capacity(SCREEN_WIDTH * SCREEN_HEIGHT * 4);
    for pixel in rgb888.as_chunks::<3>().0 {
        output.extend_from_slice(pixel);
        output.push(u8::MAX);
    }
    output
}

async fn read_settings(
    radio: &mut Radio<SwiftByteTransport>,
    requested_ids: Option<&[String]>,
    next_snapshot_id: &mut u64,
) -> Result<(SettingReadResult, SettingsSnapshot), AutomationError> {
    let snapshot_id = SettingSnapshotId::from_nonzero(take_identifier(next_snapshot_id)?);
    ensure_settings_target(radio, false).await?;
    let fields = select_fields(requested_ids)?;
    let pages = pages_for_fields(&fields)?;
    let live_pages = radio
        .read_sparse_memory_pages(&pages)
        .await
        .map_err(|error| AutomationError::SettingsRead {
            detail: error.to_string(),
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
) -> Result<SettingApplyReport, AutomationError> {
    if *next_snapshot_id == 0 {
        return Err(AutomationError::IdentifierExhausted);
    }
    let validation = validate_changes(changes);
    if !validation.accepted {
        return Err(AutomationError::InvalidSettingsPlan {
            detail: validation
                .batch_error
                .unwrap_or_else(|| "setting plan validation failed".to_owned()),
        });
    }
    let (patches, fields) = build_patch_plan(changes)
        .map_err(|detail| AutomationError::InvalidSettingsPlan { detail })?;
    let snapshot_id = changes
        .first()
        .map(|change| change.snapshot_id)
        .ok_or_else(|| AutomationError::InvalidSettingsPlan {
            detail: "a setting plan must contain at least one change".to_owned(),
        })?;
    let snapshot = cached_snapshot
        .as_ref()
        .ok_or(AutomationError::SettingsSnapshotUnavailable { snapshot_id })?;
    if snapshot.id != snapshot_id {
        return Err(AutomationError::SettingsSnapshotUnavailable { snapshot_id });
    }

    verify_setting_preconditions(changes, &fields, snapshot, &patches)?;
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
                        detail: format!("replacement for MCP page 0x{raw_page:04X} is missing"),
                    }
                })?;
                Ok(McpPageExchange::new(page, expected, replacement))
            })
            .collect::<Result<_, AutomationError>>()?;

    let pages_written: Vec<u16> = radio
        .compare_exchange_memory_pages(&exchanges)
        .await
        .map_err(|error| map_exchange_error(&error))?
        .into_iter()
        .map(WritableMcpPage::as_raw)
        .collect();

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
                detail: format!(
                    "settings were applied, but cached MCP page 0x{page:04X} could not be selected for live refresh: {error}"
                ),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let refreshed_pages = radio
        .read_sparse_memory_pages(&refresh_pages)
        .await
        .map_err(|error| map_refresh_error(&error, pages_written))?
        .into_iter()
        .map(|(page, data)| (page.as_raw(), data))
        .collect::<BTreeMap<_, _>>();
    let refreshed_records = decode_values(&consumed.field_ids, &refreshed_pages).map_err(|error| {
        AutomationError::SettingsApply {
            phase: SettingApplyPhase::LiveDecode,
            possibly_written_pages: pages_written.to_vec(),
            cleanup_detail: None,
            detail: format!(
                "settings were applied and live pages were refreshed, but their stored values could not be decoded: {error}"
            ),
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
                        "post-exit live refresh omitted requested setting {}",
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
                        "post-exit live read-back for {} was {actual:?}, not the requested value {:?}; pages {pages_written:?} were written and the cached snapshot now reflects the radio",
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
                actual: format!(
                    "setting was not included in reviewed snapshot {}",
                    snapshot.id
                ),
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
                detail: format!("unknown cached setting identifier {identifier}"),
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
                    detail: format!("reviewed MCP page 0x{raw_page:04X} is missing"),
                })?;
        let patch = patches
            .page(page)
            .ok_or_else(|| AutomationError::Internal {
                detail: format!("patch for MCP page 0x{raw_page:04X} is missing"),
            })?;
        patch.apply_to_page(&mut replacement);
        let _previous = replacements.insert(raw_page, replacement);
    }
    Ok(replacements)
}

fn map_refresh_error(error: &RadioError, pages_written: &[u16]) -> AutomationError {
    let cleanup_detail = match error {
        RadioError::McpCleanupNotProved { cleanup }
        | RadioError::McpOperationAndCleanupFailed { cleanup, .. } => Some(cleanup.to_string()),
        _ => None,
    };
    AutomationError::SettingsApply {
        phase: SettingApplyPhase::LiveRefresh,
        possibly_written_pages: pages_written.to_vec(),
        cleanup_detail,
        detail: format!(
            "settings were applied and verified on pages {pages_written:?}, but the post-exit live refresh failed: {error}; reconnect and read the radio before making another change"
        ),
    }
}

fn map_exchange_error(error: &McpPageExchangeError) -> AutomationError {
    if matches!(
        &error,
        McpPageExchangeError::Operation { operation, .. }
            if matches!(operation.as_ref(), McpPageExchangeOperationError::CompareMismatch { .. })
    ) {
        return AutomationError::SettingsSnapshotStale {
            detail: error.to_string(),
        };
    }
    let possibly_written = error.possibly_written_pages();
    let detail = if possibly_written.is_empty() {
        error.to_string()
    } else {
        format!("{error}; writes may have started for pages {possibly_written:?}")
    };
    let cleanup_detail = match error {
        McpPageExchangeError::Cleanup { cleanup, .. }
        | McpPageExchangeError::OperationAndCleanup { cleanup, .. } => Some(cleanup.to_string()),
        _ => None,
    };
    AutomationError::SettingsApply {
        phase: SettingApplyPhase::Exchange,
        possibly_written_pages: possibly_written.iter().map(|page| page.as_raw()).collect(),
        cleanup_detail,
        detail,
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

fn response_lost(_error: oneshot::error::RecvError) -> AutomationError {
    AutomationError::Internal {
        detail: "controller ended before returning the requested result".to_owned(),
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
    use kenwood_thd75::protocol::programming;
    use kenwood_thd75::screen::{SCREEN_BYTES, ScreenFrame};
    use kenwood_thd75::types::{RadioModel, TncDataBand};
    use kenwood_transport::MockTransport;
    use kiss_tnc::FEND;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn setting_refresh_retains_write_progress_and_independent_cleanup() {
        let failure = RadioError::McpOperationAndCleanupFailed {
            operation: Box::new(RadioError::McpInterrupted),
            cleanup: Box::new(RadioError::MemoryReadStreamPoisoned),
        };
        let mapped = map_refresh_error(&failure, &[0x10, 0x11]);
        assert!(
            matches!(mapped, AutomationError::SettingsApply {
                phase: SettingApplyPhase::LiveRefresh,
                possibly_written_pages, cleanup_detail: Some(cleanup), detail,
            } if possibly_written_pages == [0x10, 0x11]
                && cleanup == RadioError::MemoryReadStreamPoisoned.to_string()
                && detail.contains("post-exit live refresh failed")),
            "post-write progress or independent refresh cleanup was lost"
        );
    }

    #[test]
    fn setting_failure_retains_write_progress_and_independent_cleanup() -> TestResult {
        let page = WritableMcpPage::new(0x10)?;
        let failure = McpPageExchangeError::OperationAndCleanup {
            possibly_written_pages: vec![page],
            operation: Box::new(McpPageExchangeOperationError::Write {
                page,
                source: Box::new(RadioError::McpInterrupted),
            }),
            cleanup: Box::new(RadioError::MemoryReadStreamPoisoned),
        };
        let mapped = map_exchange_error(&failure);
        assert!(
            matches!(mapped, AutomationError::SettingsApply {
            phase: SettingApplyPhase::Exchange,
            possibly_written_pages, cleanup_detail: Some(cleanup), detail,
        } if possibly_written_pages == [0x10] && !cleanup.is_empty() && detail.contains("verified write")),
            "write or cleanup outcome was flattened"
        );
        Ok(())
    }

    #[tokio::test]
    async fn dashboard_rejects_capture_and_restores_ai_on_cancel_or_shutdown() -> TestResult {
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
                    commands
                        .send(ControllerCommand::Shutdown { reply: None })
                        .await?;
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
                (true, DashboardExit::Close { result: Ok(()), .. })
                    | (false, DashboardExit::Resume(Ok(())))
            ));
            mock.assert_complete();
        }
        Ok(())
    }

    #[tokio::test]
    async fn vfo_restoration_failure_preserves_the_operation_error() -> TestResult {
        let (commands, mut receiver) = mpsc::channel(1);
        let controller = Arc::new(AutomationController {
            commands,
            files: ChangeFiles::new(&std::env::temp_dir(), &SerialNumber::new("SYN00001")?),
            abi: AutomationAbiRecord::qualified(AutomationAbi::SUPPORTED, "SYN00001".to_owned()),
            aprs: Arc::new(Mutex::new(AprsActivityStore::default())),
            dv_gateway_disable_cancellation: Arc::new(RecoveryCancellation::default()),
            aprs_current_mode_recovery_cancellation: Arc::new(RecoveryCancellation::default()),
        });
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
        deferred.fail("No CAT response".to_owned(), &controller.aprs);
        let result = operation.await;
        assert!(
            matches!(&result, Err(AutomationError::AutomationRestoration { detail, .. })
                if detail.contains("Readback mismatch") && detail.contains("No CAT response")),
            "{result:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn invalid_aprs_candidates_are_rejected_before_entering_the_actor_queue() -> TestResult {
        let (commands, mut receiver) = mpsc::channel(8);
        let controller = Arc::new(AutomationController {
            commands,
            files: ChangeFiles::new(&std::env::temp_dir(), &SerialNumber::new("C3C10368")?),
            abi: AutomationAbiRecord::qualified(AutomationAbi::SUPPORTED, "C3C10368".to_owned()),
            aprs: Arc::new(Mutex::new(AprsActivityStore::default())),
            dv_gateway_disable_cancellation: Arc::new(RecoveryCancellation::default()),
            aprs_current_mode_recovery_cancellation: Arc::new(RecoveryCancellation::default()),
        });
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

    fn expect_cat_recovery_preamble(transport: &mut MockTransport) {
        transport.expect(b"\r", b"");
        transport.expect(b"\r", b"");
        transport.expect(&[0x03], b"");
        transport.expect(&[FEND, 0xFF, FEND], b"");
        transport.expect(b"\rTC 1\r", b"");
        transport.expect(b"TN 0,0\r", b"");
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
        expect_mcp_exit(transport);
        Ok(())
    }

    #[test]
    fn screen_rendering_preserves_top_down_pixels_and_opaque_alpha() -> TestResult {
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
    fn setting_pages_include_cross_page_fields() -> TestResult {
        let field = menu_field("radio.PoweronBitmap").ok_or("bitmap field missing")?;
        let pages = pages_for_fields(&[field])?;

        assert_eq!(pages.len(), 338, "86,400 bytes span 338 MCP pages");
        Ok(())
    }

    #[test]
    fn setting_snapshot_decode_preserves_off_menu_pf_assignment() -> TestResult {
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
    async fn setting_apply_refuses_post_exit_live_readback_mismatch() -> TestResult {
        let page = McpPage::new(0x10)?;
        let before = [0_u8; PAGE_SIZE];
        let mut requested = before;
        *requested
            .get_mut(0x71)
            .ok_or("beep byte missing from MCP page")? = 1;

        let mut transport = MockTransport::new();
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"FV\r", b"FV 1.03.AZM\r");
        expect_mcp_page_exchange(&mut transport, page, &before, &requested)?;

        // The immediate in-session verification above succeeds, but the
        // second session observes that the radio did not retain the change.
        transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        expect_mcp_page_read(&mut transport, page, &before);
        expect_mcp_exit(&mut transport);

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

        let result = apply_settings(
            &mut radio,
            &mut cached_snapshot,
            &mut next_snapshot_id,
            &changes,
        )
        .await;

        assert!(
            matches!(
                &result,
                Err(AutomationError::SettingsApply { phase: SettingApplyPhase::LiveVerification, possibly_written_pages, detail, .. })
                    if detail.contains("post-exit live read-back")
                        && detail.contains("radio.Beep")
                        && possibly_written_pages == &[0x10]
            ),
            "a reverted post-exit value must not be reported as verified: {result:?}"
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
        Ok(())
    }

    #[test]
    fn setting_apply_rejects_an_unreviewed_field_from_a_cached_page() -> TestResult {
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
                    && actual.contains("not included in reviewed snapshot 71")
            ),
            "sharing a cached page must not authorize an unreviewed field"
        );
        Ok(())
    }

    #[tokio::test]
    async fn setting_apply_reports_and_caches_second_live_mcp_snapshot() -> TestResult {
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
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"FV\r", b"FV 1.03.AZM\r");
        expect_mcp_page_exchange(&mut transport, page, &before, &requested)?;
        transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        expect_mcp_page_read(&mut transport, page, &post_exit);
        expect_mcp_exit(&mut transport);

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

        let report = apply_settings(
            &mut radio,
            &mut cached_snapshot,
            &mut next_snapshot_id,
            &changes,
        )
        .await?;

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
    async fn setting_apply_surfaces_failed_post_exit_refresh() -> TestResult {
        let page = McpPage::new(0x10)?;
        let before = [0_u8; PAGE_SIZE];
        let mut requested = before;
        *requested
            .get_mut(0x71)
            .ok_or("beep byte missing from MCP page")? = 1;

        let mut transport = MockTransport::new();
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"FV\r", b"FV 1.03.AZM\r");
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

        let result = apply_settings(
            &mut radio,
            &mut cached_snapshot,
            &mut next_snapshot_id,
            &changes,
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
        Ok(())
    }

    #[test]
    fn identifiers_fail_on_exhaustion_without_reusing_a_lease() -> Result<(), AutomationError> {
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
    fn only_aligned_tn_not_available_is_aprs_current_mode_refusal() {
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
    fn settings_snapshot_aprs_authority_is_exact_and_fail_closed() -> TestResult {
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
    fn current_mode_recovery_authority_requires_exact_ae_off_mode_and_band() -> TestResult {
        let expected_serial = SerialNumber::new("C3C10368")?;
        let other_serial = SerialNumber::new("C5310165")?;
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

    #[test]
    fn abandoned_start_reply_is_detected_before_authority_consumption() {
        let (reply, response) = oneshot::channel::<Result<AprsSessionStatus, AutomationError>>();
        assert!(!aprs_start_reply_abandoned(&reply));
        drop(response);
        assert!(aprs_start_reply_abandoned(&reply));
    }

    #[test]
    fn proved_aprs_start_revokes_core_settings_write_authority_before_tn() -> TestResult {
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

    #[test]
    fn refused_aprs_status_is_semantic_and_does_not_leak_tn() -> TestResult {
        let store = Mutex::new(AprsActivityStore::default());
        let public_detail = "APRS KISS is unavailable in the radio's current mode. The existing CAT connection remains active.";
        {
            let mut journal = lock_aprs_store(&store);
            journal.record_start_refusal(AprsSessionConfig::default(), public_detail)?;
        }

        let snapshot = lock_aprs_store(&store).snapshot(None);
        assert_eq!(
            snapshot.status.phase,
            crate::aprs::AprsSessionPhase::Inactive
        );
        assert_eq!(snapshot.status.last_error.as_deref(), Some(public_detail));
        assert_eq!(snapshot.status.started_at_unix_ms, None);
        assert!(
            !snapshot.activities.iter().any(|record| record
                .summary
                .contains("screen and settings control are paused")),
            "a semantic refusal must not claim CAT ownership moved to KISS"
        );
        assert!(
            !snapshot
                .activities
                .iter()
                .any(|record| record.summary.contains("TN")),
            "the Swift-installed core snapshot must not expose raw CAT mnemonics"
        );
        Ok(())
    }

    #[tokio::test]
    async fn kiss_return_is_synchronized_before_strict_automation_qualification() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect(b"TN 2,0\r", b"TN 2,0\r");
        transport.expect(&[FEND, 0xFF, FEND], &[]);
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.pend_when_empty();

        let radio = Radio::new(transport);
        let kiss = radio
            .enter_kiss(TncDataBand::A)
            .await
            .map_err(|failure| failure.1)?;
        // Take the unproven hatch deliberately: the point of this test
        // is that the radio itself stays fail-closed until restored.
        let mut radio = kiss
            .exit()
            .await
            .map_err(|failure| failure.1)?
            .into_radio_unproven();

        let direct_qualification = radio.qualify_automation().await;
        assert!(
            matches!(direct_qualification, Err(RadioError::CatRecoveryRequired)),
            "KISS exit must keep the strict qualifier fail-closed: {direct_qualification:?}"
        );

        radio.restore_cat_after_mode_exit().await?;
        assert_eq!(radio.identify().await?.model, RadioModel::ThD75);
        Ok(())
    }

    #[tokio::test]
    async fn kiss_return_cat_synchronization_reopens_after_bad_identity() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect(b"TN 2,0\r", b"TN 2,0\r");
        transport.expect(&[FEND, 0xFF, FEND], &[]);
        transport.expect(b"ID\r", b"ID OTHER\r");
        expect_cat_recovery_preamble(&mut transport);
        transport.expect(b"ID\r", b"ID OTHER\r");
        transport.expect_reopen(Ok(()));
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.pend_when_empty();

        let radio = Radio::new(transport);
        let kiss = radio
            .enter_kiss(TncDataBand::A)
            .await
            .map_err(|failure| failure.1)?;
        let desynced = kiss.exit().await.map_err(|failure| failure.1)?;
        let mut radio = match desynced.restore().await {
            Ok(radio) => radio,
            Err(failure) => return Err(failure.1.into()),
        };
        assert_eq!(radio.identify().await?.model, RadioModel::ThD75);
        Ok(())
    }

    #[test]
    fn aprs_stop_reply_is_released_only_after_automation_restoration_completes() -> TestResult {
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

        // `run_controller` invokes this only after `qualify_automation` returns a
        // proven automation session.
        deferred.complete(&store);
        let status = response.try_recv()??;
        assert_eq!(status.phase, crate::aprs::AprsSessionPhase::Inactive);
        assert_eq!(lock_aprs_store(&store).status(), status);
        Ok(())
    }

    #[test]
    fn failed_automation_restoration_never_reports_aprs_as_stopped_cleanly() -> TestResult {
        let store = Mutex::new(AprsActivityStore::default());
        {
            let mut journal = lock_aprs_store(&store);
            journal.begin_start(AprsSessionConfig::default())?;
            journal.mark_active();
            journal.mark_restoring();
        }
        let (reply, mut response) = oneshot::channel();
        DeferredReply::StopAprs { reply }.fail("canary rejected".to_owned(), &store);

        let Err(error) = response.try_recv()? else {
            return Err("restoration unexpectedly succeeded".into());
        };
        assert_eq!(
            error,
            AutomationError::AutomationRestoration {
                operation: "APRS stop".to_owned(),
                detail: "canary rejected".to_owned(),
            }
        );
        let status = lock_aprs_store(&store).status();
        assert_eq!(status.phase, crate::aprs::AprsSessionPhase::Failed);
        assert!(
            status
                .last_error
                .is_some_and(|detail| { detail.contains("automation restoration failed") })
        );
        Ok(())
    }

    #[test]
    fn failed_aprs_start_reports_inactive_only_after_automation_cleanup() -> TestResult {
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
    fn all_front_panel_keys_map_to_exact_distinct_raw_ids() {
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
