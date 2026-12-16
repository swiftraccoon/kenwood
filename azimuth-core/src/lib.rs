#![doc = include_str!("../README.md")]

//! Swift-facing control core for Azimuth.
//!
//! The crate deliberately contains no platform USB implementation. Swift owns
//! the iPadOS or macOS USB connection and implements [`ByteTransport`]; Rust
//! owns the isolated macOS Bluetooth helper transport plus all TH-D75 framing,
//! exact automation qualification, guarded input, screen authentication, MCP
//! setting validation, host-owned APRS/KISS sessions, and physical IF-DSP
//! processing.

pub use aprs::{
    AprsActivityDirection, AprsActivityKind, AprsActivityRecord, AprsConfiguration,
    AprsKissInterface, AprsOperationalSnapshot, AprsPacketDataRate, AprsSessionConfig,
    AprsSessionPhase, AprsSessionStatus, AprsStartAuthority, AprsStationRecord, TncDataBand,
};
pub use automation::{
    AutomationAbiRecord, AutomationController, AutomationError, FrontPanelKey,
    GuardedTapDisposition, GuardedTapResult, IfDspRadioPhase, IfDspRadioStatus, RemoteScreenFrame,
    SettingApplyPhase, SettingApplyReport, SettingChangeOutcome, SettingChangeResult,
    SettingReadResult, SettingValueRecord,
};
pub use backup::{BackupChannel, BackupKind, BackupReview, BackupReviewError, inspect_backup};
pub use bluetooth_link::{
    BluetoothByteTransport, BluetoothDeviceDiscovery, BluetoothLinkError, BluetoothLinkTarget,
    BluetoothPairedDevice, discover_paired_bluetooth_devices,
};
pub use catalog::{
    SettingCatalogError, SettingChange, SettingChangeValidation, SettingConversionError,
    SettingMenu, SettingOption, SettingPlanValidation, SettingPresentation, SettingRecord,
    SettingStorageTransform, SettingTextEncoding, SettingValue, SettingValueKind,
    SettingWritePolicy, decode_setting_display_value, encode_setting_display_value,
    setting_catalog, validate_setting_changes,
};
pub use changes::{ChangeDecision, ChangeDetails, ChangeKind, ChangeResult, PendingChange};
pub use dashboard::{DashboardBand, DashboardPosition, DashboardSession, DashboardSnapshot};
pub use editor::{
    DirectoryCorrection, DirectoryDifference, DirectoryFields, DirectoryPlacement, DirectoryRow,
    GroupLabel, GroupLabelDifference, MemoryBatch, MemoryBook, MemoryChoice, MemoryDifference,
    MemoryField, MemoryForm, MemoryMove, MemoryOrder, MemoryPreview, MemorySelection,
    RepeaterDirectory, memory_choices,
};
pub use identifiers::{IdentifierError, ScreenLeaseId, SettingSnapshotId};
pub use if_dsp::{
    IfDspConfiguration, IfDspError, IfDspFrame, IfDspMode, IfDspProcessor, IfDspSpectrum,
};
pub use terminal_mode::{
    AprsCurrentModeRecoveryError, AprsCurrentModeRecoveryResult, BluetoothRecoverySelector,
    DvGatewayCatDisableError, DvGatewayCatDisableResult, DvGatewayRecoveryError,
    DvGatewayRecoveryOperation, DvGatewayRecoveryOutcome, DvGatewayUsbRoutingError,
    DvGatewayUsbRoutingOperation, DvGatewayUsbRoutingOutcome, DvGatewayUsbRoutingResult,
    RecoveryOperationFailure, validate_bluetooth_recovery_helper,
};
pub use transport::{ByteTransport, ByteTransportError, RadioConnection};
pub use tuning::{VfoAction, VfoBand, VfoReport};

#[forbid(unsafe_code)]
mod aprs;
#[forbid(unsafe_code)]
mod automation;
#[forbid(unsafe_code)]
mod backup;
#[forbid(unsafe_code)]
mod bluetooth_link;
#[forbid(unsafe_code)]
mod catalog;
#[forbid(unsafe_code)]
mod changes;
#[forbid(unsafe_code)]
mod dashboard;
#[forbid(unsafe_code)]
mod editor;
#[forbid(unsafe_code)]
mod identifiers;
#[forbid(unsafe_code)]
mod if_dsp;
#[forbid(unsafe_code)]
mod if_dsp_radio;
#[cfg(test)]
#[forbid(unsafe_code)]
mod script;
#[forbid(unsafe_code)]
mod terminal_mode;
#[forbid(unsafe_code)]
mod transport;
#[forbid(unsafe_code)]
mod tuning;

uniffi::setup_scaffolding!();

/// Return this core's semantic version.
#[must_use]
#[uniffi::export]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn version_matches_package() {
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
    }
}
