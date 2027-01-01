#![doc = include_str!("../README.md")]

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
pub use backup::{BackupChannel, BackupReview, BackupReviewError, inspect_backup};
pub use bluetooth_link::{
    BluetoothByteTransport, BluetoothDeviceDiscovery, BluetoothLinkError, BluetoothLinkTarget,
    BluetoothPairedDevice, discover_paired_bluetooth_devices,
};
pub use catalog::{
    SettingCatalogError, SettingChange, SettingChangeValidation, SettingMenu, SettingOption,
    SettingPlanValidation, SettingPresentation, SettingRecord, SettingStorageTransform,
    SettingTextEncoding, SettingValue, SettingValueKind, SettingWritePolicy, setting_catalog,
    validate_setting_changes,
};
pub use changes::{ChangeDecision, ChangeDetails, ChangeKind, ChangeResult, PendingChange};
pub use dashboard::{DashboardBand, DashboardPosition, DashboardSession, DashboardSnapshot};
pub use editor::{
    DirectoryCorrection, DirectoryDifference, DirectoryFields, DirectoryPlacement, DirectoryRow,
    GroupLabel, GroupLabelDifference, MemoryBatch, MemoryBook, MemoryChoice, MemoryDifference,
    MemoryField, MemoryForm, MemoryMove, MemoryOrder, MemoryPreview, MemorySelection,
    RepeaterDirectory, memory_choices,
};
pub use firmware::UnsupportedFirmware;
pub use identifiers::{IdentifierError, ScreenLeaseId, SettingSnapshotId};
pub use if_dsp::{
    IfDspConfiguration, IfDspError, IfDspFrame, IfDspMode, IfDspProcessor, IfDspSpectrum,
};
pub use link_check::{RadioAnswer, RadioIdentity, RadioLinkCheck, RadioLinkCheckError};
pub use terminal_mode::{
    AprsCurrentModeRecoveryError, AprsCurrentModeRecoveryResult, BluetoothRecoverySelector,
    DvGatewayCatDisableError, DvGatewayCatDisableResult, DvGatewayRecoveryError,
    DvGatewayRecoveryOperation, DvGatewayRecoveryOutcome, DvGatewayUsbRoutingError,
    DvGatewayUsbRoutingOperation, DvGatewayUsbRoutingOutcome, RecoveryOperationFailure,
    validate_bluetooth_recovery_helper,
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
mod early_end;
#[forbid(unsafe_code)]
mod editor;
#[forbid(unsafe_code)]
mod firmware;
#[forbid(unsafe_code)]
mod identifiers;
#[forbid(unsafe_code)]
mod if_dsp;
#[forbid(unsafe_code)]
mod if_dsp_radio;
#[forbid(unsafe_code)]
mod link_check;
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

/// Return the version of this crate, such as `0.1.0`.
#[must_use]
#[uniffi::export]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn the_version_is_that_of_the_package() {
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
    }
}
