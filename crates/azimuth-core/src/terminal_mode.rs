//! DV Gateway mode (Menu 650), in which one interface of the radio speaks MMDVM
//! instead of CAT.
//!
//! The radio can be reached on its other interface meanwhile. If USB speaks
//! MMDVM, [`DvGatewayRecoveryOperation`] turns the mode off over Bluetooth. If
//! Bluetooth does, [`DvGatewayUsbRoutingOperation`] moves the mode to USB.
//!
//! In Rust, wait for the end of a `run`: dropping it can leave the radio in
//! programming mode.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, Ordering},
};

#[cfg(target_os = "macos")]
use kenwood_thd75::transport::BluetoothTransport;
use kenwood_thd75::{
    Radio,
    error::Error as RadioError,
    radio::programming::{DetachedMcpPageUpdate, DetachedMcpPageUpdateError},
    types::{PcOutputInterface, SerialNumber},
};
#[cfg(target_os = "macos")]
use kenwood_transport::bluetooth::{self, BluetoothOpenCancellation, PairedBluetoothDevice};
use kenwood_transport::{Transport, TransportError};

use crate::aprs::{AprsKissInterface, TncDataBand};
use crate::firmware::{UnsupportedFirmware, read_identity, require_firmware};
use crate::transport::{ByteTransport, SwiftByteTransport};

#[cfg(target_os = "macos")]
const BLUETOOTH_HELPER_EXECUTABLE: &str = "AzimuthBluetoothHelper";

/// Time for the search for a serial number among the paired devices.
#[cfg(target_os = "macos")]
const BLUETOOTH_DEVICE_PROBE_WINDOW: std::time::Duration = std::time::Duration::from_secs(100);

/// Time that must be left to begin with another device: 22 s to open it, 0.8 s
/// and up to 5 s to end packet mode, 5 s for the answer, and closing.
#[cfg(target_os = "macos")]
const BLUETOOTH_DEVICE_PROBE_RESERVE: std::time::Duration = std::time::Duration::from_secs(60);

/// Devices that a search asks at most.
#[cfg(target_os = "macos")]
const MAX_BLUETOOTH_DEVICE_PROBES: usize = 8;

#[cfg(target_os = "macos")]
fn bluetooth_device_probe_fits(remaining: std::time::Duration) -> bool {
    remaining >= BLUETOOTH_DEVICE_PROBE_RESERVE
}

/// Lets one task at a time list the paired devices or test the helper.
///
/// It is not held by an open connection: a list then fails and does not wait.
#[cfg(target_os = "macos")]
static BLUETOOTH_HELPER_ENUMERATION_GATE: tokio::sync::Mutex<()> =
    tokio::sync::Mutex::const_new(());

/// Lets one task at a time search for a serial number.
///
/// It is not held by an open connection: a search then fails and does not wait.
#[cfg(target_os = "macos")]
static BLUETOOTH_DEVICE_QUALIFICATION_GATE: tokio::sync::Mutex<()> =
    tokio::sync::Mutex::const_new(());

const CANCELLATION_REQUESTED: u8 = 1 << 0;
const MCP_OPERATION_STARTED: u8 = 1 << 1;

pub(crate) fn is_exact_bluetooth_address(address: &str) -> bool {
    let bytes = address.as_bytes();
    if bytes.len() != 17 {
        return false;
    }
    let mut separator = None;
    for (index, byte) in bytes.iter().copied().enumerate() {
        if index % 3 == 2 {
            if byte != b'-' && byte != b':' {
                return false;
            }
            if let Some(expected) = separator {
                if byte != expected {
                    return false;
                }
            } else {
                separator = Some(byte);
            }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

pub(crate) fn canonicalize_bluetooth_address(address: &str) -> Option<String> {
    if !is_exact_bluetooth_address(address) {
        return None;
    }
    Some(
        address
            .bytes()
            .map(|byte| match byte {
                b':' | b'-' => '-',
                hexadecimal => char::from(hexadecimal.to_ascii_uppercase()),
            })
            .collect(),
    )
}

#[derive(Debug, Default)]
pub(crate) struct RecoveryCancellation {
    state: AtomicU8,
    notification: tokio::sync::Notify,
    #[cfg(target_os = "macos")]
    bluetooth_open: BluetoothOpenCancellation,
}

impl RecoveryCancellation {
    pub(crate) fn request(&self) {
        #[cfg(target_os = "macos")]
        self.bluetooth_open.cancel();
        let previous = self
            .state
            .fetch_or(CANCELLATION_REQUESTED, Ordering::AcqRel);
        if previous & CANCELLATION_REQUESTED == 0 {
            // `notify_one` also reaches a waiter that registers later.
            self.notification.notify_one();
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn bluetooth_open_cancellation(&self) -> BluetoothOpenCancellation {
        self.bluetooth_open.clone()
    }

    pub(crate) fn check(&self) -> Result<(), DvGatewayRecoveryError> {
        if self.state.load(Ordering::Acquire) & CANCELLATION_REQUESTED == 0 {
            Ok(())
        } else {
            Err(DvGatewayRecoveryError::Cancelled)
        }
    }

    fn begin_mcp_operation(&self) -> Result<(), DvGatewayRecoveryError> {
        let mut state = self.state.load(Ordering::Acquire);
        loop {
            if state & CANCELLATION_REQUESTED != 0 {
                return Err(DvGatewayRecoveryError::Cancelled);
            }
            match self.state.compare_exchange_weak(
                state,
                state | MCP_OPERATION_STARTED,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(()),
                Err(actual) => state = actual,
            }
        }
    }

    pub(crate) async fn cancelled(&self) {
        if self.state.load(Ordering::Acquire) & CANCELLATION_REQUESTED != 0 {
            return;
        }
        self.notification.notified().await;
    }
}

/// Lets an object run once.
#[derive(Debug, Default)]
pub(crate) struct RunOnce(AtomicBool);

impl RunOnce {
    /// Return true at the first call only.
    pub(crate) fn begin(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }
}

#[cfg(target_os = "macos")]
enum BluetoothDeviceProbe {
    Unavailable,
    Identified(SerialNumber),
    IdentityFailed(String),
}

/// Return the text of `error` with all its causes.
pub(crate) fn transport_error_detail(error: &TransportError) -> String {
    use std::error::Error as _;

    let mut detail = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        detail.push_str(": ");
        detail.push_str(&cause.to_string());
        source = cause.source();
    }
    detail
}

#[cfg(target_os = "macos")]
pub(crate) fn bundled_bluetooth_helper_executable()
-> Result<std::path::PathBuf, DvGatewayRecoveryError> {
    let host =
        std::env::current_exe().map_err(|error| DvGatewayRecoveryError::BluetoothUnavailable {
            detail: format!("could not locate the signed Azimuth executable: {error}"),
        })?;
    let directory = host
        .parent()
        .ok_or_else(|| DvGatewayRecoveryError::BluetoothUnavailable {
            detail: format!(
                "the Azimuth executable has no parent directory: {}",
                host.display()
            ),
        })?;
    let helper = directory.join(BLUETOOTH_HELPER_EXECUTABLE);
    if !helper.is_file() {
        return Err(DvGatewayRecoveryError::BluetoothUnavailable {
            detail: format!(
                "the signed Bluetooth helper is missing from {}",
                helper.display()
            ),
        });
    }
    Ok(helper)
}

#[cfg(target_os = "macos")]
fn map_helper_task_failure(error: &tokio::task::JoinError) -> DvGatewayRecoveryError {
    DvGatewayRecoveryError::BluetoothUnavailable {
        detail: format!("Bluetooth helper task failed: {error}"),
    }
}

#[cfg(any(target_os = "macos", test))]
fn map_transport_failure(error: &TransportError) -> DvGatewayRecoveryError {
    match error {
        TransportError::BluetoothOpenInterrupted => DvGatewayRecoveryError::Cancelled,
        _other => DvGatewayRecoveryError::BluetoothUnavailable {
            detail: transport_error_detail(error),
        },
    }
}

/// Decide after an attempt to open a paired device: `Ok(None)` to try the next
/// one, an error to end the search.
#[cfg(any(target_os = "macos", test))]
fn fixed_channel_open_result<T>(
    result: Result<T, TransportError>,
) -> Result<Option<T>, DvGatewayRecoveryError> {
    use kenwood_transport::error::BluetoothOpenStage;

    match result {
        Ok(transport) => Ok(Some(transport)),
        Err(
            TransportError::NotFound
            | TransportError::BluetoothOpen {
                stage:
                    BluetoothOpenStage::ContextAllocation
                    | BluetoothOpenStage::SdpStart
                    | BluetoothOpenStage::ConnectDeadline
                    | BluetoothOpenStage::SdpCompletion
                    | BluetoothOpenStage::SdpDeadline
                    | BluetoothOpenStage::RfcommStart
                    | BluetoothOpenStage::RfcommCompletion
                    | BluetoothOpenStage::RfcommDeadline
                    | BluetoothOpenStage::RfcommEndpoint,
            },
        ) => Ok(None),
        Err(error) => Err(map_transport_failure(&error)),
    }
}

/// Check that the app's Bluetooth helper starts and answers.
///
/// On a Mac, Bluetooth goes through the program `AzimuthBluetoothHelper` beside
/// the app's own executable. This call uses neither Bluetooth nor a radio.
///
/// # Errors
///
/// Returns [`DvGatewayRecoveryError::UnsupportedPlatform`] on other systems,
/// and [`DvGatewayRecoveryError::BluetoothUnavailable`] if the helper is
/// missing, does not start or gives a wrong answer.
#[uniffi::export(async_runtime = "tokio")]
pub async fn validate_bluetooth_recovery_helper() -> Result<(), DvGatewayRecoveryError> {
    #[cfg(target_os = "macos")]
    {
        let helper_executable = bundled_bluetooth_helper_executable()?;
        let validation_guard = BLUETOOTH_HELPER_ENUMERATION_GATE.lock().await;
        tokio::task::spawn_blocking(move || {
            // Held until the helper has ended, also if nobody waits any more.
            let _validation_guard = validation_guard;
            bluetooth::BluetoothTransport::validate_helper_launch_with_executable(helper_executable)
        })
        .await
        .map_err(|error| map_helper_task_failure(&error))?
        .map_err(|error| map_transport_failure(&error))
    }

    #[cfg(not(target_os = "macos"))]
    {
        Err(DvGatewayRecoveryError::UnsupportedPlatform)
    }
}

#[cfg(target_os = "macos")]
pub(crate) async fn enumerate_paired_bluetooth_devices(
    helper_executable: std::path::PathBuf,
) -> Result<Vec<PairedBluetoothDevice>, DvGatewayRecoveryError> {
    let enumeration_guard = BLUETOOTH_HELPER_ENUMERATION_GATE.lock().await;
    enumerate_paired_bluetooth_devices_with_guard(
        helper_executable,
        enumeration_guard,
        BluetoothOpenCancellation::default(),
    )
    .await
}

#[cfg(target_os = "macos")]
async fn enumerate_paired_bluetooth_devices_with_guard(
    helper_executable: std::path::PathBuf,
    enumeration_guard: tokio::sync::MutexGuard<'static, ()>,
    open_cancellation: BluetoothOpenCancellation,
) -> Result<Vec<PairedBluetoothDevice>, DvGatewayRecoveryError> {
    tokio::task::spawn_blocking(move || {
        // Held until the helper has ended, also if nobody waits any more.
        let _enumeration_guard = enumeration_guard;
        bluetooth::BluetoothTransport::paired_devices_with_helper_executable_cancellable(
            helper_executable,
            &open_cancellation,
        )
    })
    .await
    .map_err(|error| map_helper_task_failure(&error))?
    .map_err(|error| map_transport_failure(&error))
}

#[cfg(target_os = "macos")]
async fn enumerate_paired_bluetooth_devices_cancellable(
    helper_executable: std::path::PathBuf,
    cancellation: &RecoveryCancellation,
) -> Result<Vec<PairedBluetoothDevice>, DvGatewayRecoveryError> {
    let result = enumerate_paired_bluetooth_devices_with_guard(
        helper_executable,
        acquire_bluetooth_helper_enumeration_gate(cancellation).await?,
        cancellation.bluetooth_open_cancellation(),
    )
    .await;
    cancellation.check()?;
    result
}

#[cfg(target_os = "macos")]
async fn acquire_bluetooth_helper_enumeration_gate(
    cancellation: &RecoveryCancellation,
) -> Result<tokio::sync::MutexGuard<'static, ()>, DvGatewayRecoveryError> {
    cancellation.check()?;
    let guard = tokio::select! {
        biased;
        () = cancellation.cancelled() => return Err(DvGatewayRecoveryError::Cancelled),
        guard = BLUETOOTH_HELPER_ENUMERATION_GATE.lock() => guard,
    };
    cancellation.check().map(|()| guard)
}

#[cfg(target_os = "macos")]
async fn open_exact_bluetooth_device(
    device: PairedBluetoothDevice,
    helper_executable: std::path::PathBuf,
    cancellation: &RecoveryCancellation,
) -> Result<Option<BluetoothTransport>, DvGatewayRecoveryError> {
    let open_cancellation = cancellation.bluetooth_open_cancellation();
    let task_result = tokio::task::spawn_blocking(move || {
        BluetoothTransport::open_paired_device_with_helper_executable_cancellable(
            &device,
            helper_executable,
            &open_cancellation,
        )
    })
    .await;
    cancellation.check()?;
    let result = task_result.map_err(|error| map_helper_task_failure(&error))?;
    fixed_channel_open_result(result)
}

#[cfg(target_os = "macos")]
async fn probe_exact_bluetooth_device(
    device: PairedBluetoothDevice,
    helper_executable: std::path::PathBuf,
    cancellation: &RecoveryCancellation,
) -> Result<Option<BluetoothTransport>, DvGatewayRecoveryError> {
    let open_cancellation = cancellation.bluetooth_open_cancellation();
    let task_result = tokio::task::spawn_blocking(move || {
        BluetoothTransport::probe_paired_device_with_helper_executable_cancellable(
            &device,
            helper_executable,
            &open_cancellation,
        )
    })
    .await;
    cancellation.check()?;
    let result = task_result.map_err(|error| map_helper_task_failure(&error))?;
    fixed_channel_open_result(result)
}

#[cfg(target_os = "macos")]
async fn probe_bluetooth_device_identity(
    device: &PairedBluetoothDevice,
    helper_executable: &std::path::Path,
    cancellation: &RecoveryCancellation,
) -> Result<BluetoothDeviceProbe, DvGatewayRecoveryError> {
    let opened =
        probe_exact_bluetooth_device(device.clone(), helper_executable.to_owned(), cancellation)
            .await?;
    let Some(transport) = opened else {
        return Ok(BluetoothDeviceProbe::Unavailable);
    };

    let connection = Radio::connect_with_tnc_exit(transport);
    tokio::pin!(connection);
    let connected = tokio::select! {
        biased;
        () = cancellation.cancelled() => None,
        result = &mut connection => Some(result),
    };
    let Some(connected) = connected else {
        return Err(DvGatewayRecoveryError::Cancelled);
    };
    let mut radio = match connected {
        Ok(radio) => radio,
        Err(error) => return Ok(BluetoothDeviceProbe::IdentityFailed(error.to_string())),
    };
    let identity = query_bluetooth_device_identity(&mut radio, cancellation).await;
    drop(radio.disconnect().await);
    identity
}

#[cfg(target_os = "macos")]
async fn query_bluetooth_device_identity<T: Transport>(
    radio: &mut Radio<T>,
    cancellation: &RecoveryCancellation,
) -> Result<BluetoothDeviceProbe, DvGatewayRecoveryError> {
    let model_identity = {
        let query = radio.identify();
        tokio::pin!(query);
        tokio::select! {
            biased;
            () = cancellation.cancelled() => None,
            result = &mut query => Some(result),
        }
    };
    let Some(model_identity) = model_identity else {
        return Err(DvGatewayRecoveryError::Cancelled);
    };
    if let Err(error) = model_identity {
        return Ok(BluetoothDeviceProbe::IdentityFailed(match error {
            RadioError::OtherModel { .. } => error.to_string(),
            other => format!("could not read the model: {other}"),
        }));
    }
    let identity = {
        let query = radio.get_serial_information();
        tokio::pin!(query);
        tokio::select! {
            biased;
            () = cancellation.cancelled() => None,
            result = &mut query => Some(result),
        }
    };
    let Some(identity) = identity else {
        return Err(DvGatewayRecoveryError::Cancelled);
    };
    cancellation.check()?;
    Ok(match identity {
        Ok(information) => BluetoothDeviceProbe::Identified(information.into_parts().0),
        Err(error) => BluetoothDeviceProbe::IdentityFailed(format!(
            "could not read the serial number: {error}"
        )),
    })
}

#[cfg(target_os = "macos")]
async fn acquire_bluetooth_device_qualification_gate(
    cancellation: &RecoveryCancellation,
) -> Result<tokio::sync::MutexGuard<'static, ()>, DvGatewayRecoveryError> {
    cancellation.check()?;
    let guard = tokio::select! {
        biased;
        () = cancellation.cancelled() => return Err(DvGatewayRecoveryError::Cancelled),
        guard = BLUETOOTH_DEVICE_QUALIFICATION_GATE.lock() => guard,
    };
    cancellation.check().map(|()| guard)
}

#[cfg(target_os = "macos")]
async fn select_matching_bluetooth_device(
    devices: &[PairedBluetoothDevice],
    expected: &SerialNumber,
    helper_executable: &std::path::Path,
    cancellation: &RecoveryCancellation,
) -> Result<PairedBluetoothDevice, DvGatewayRecoveryError> {
    cancellation.check()?;
    if devices.is_empty() {
        return Err(DvGatewayRecoveryError::BluetoothUnavailable {
            detail: "no Bluetooth device is paired; pair the TH-D75 and try again".to_owned(),
        });
    }
    let _qualification_guard = acquire_bluetooth_device_qualification_gate(cancellation).await?;
    let deadline = std::time::Instant::now() + BLUETOOTH_DEVICE_PROBE_WINDOW;
    let mut attempted = 0_usize;
    let mut nonmatching = Vec::new();
    let mut identity_failures = Vec::new();
    let mut stopped_reason = None;

    for device in devices.iter().take(MAX_BLUETOOTH_DEVICE_PROBES) {
        cancellation.check()?;
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if !bluetooth_device_probe_fits(remaining) {
            stopped_reason =
                Some("the rest of the 100 seconds is too short for another device".to_owned());
            break;
        }
        attempted += 1;

        match probe_bluetooth_device_identity(device, helper_executable, cancellation).await? {
            BluetoothDeviceProbe::Unavailable => {}
            BluetoothDeviceProbe::Identified(actual) => {
                if &actual == expected {
                    // The caller opens this address again and compares the
                    // serial number once more.
                    return Ok(device.clone());
                }
                nonmatching.push(format!(
                    "{} ({}) has {actual}",
                    device.display_name(),
                    device.address()
                ));
            }
            BluetoothDeviceProbe::IdentityFailed(error) => {
                identity_failures.push(format!(
                    "{} ({}): {error}",
                    device.display_name(),
                    device.address()
                ));
            }
        }
        if std::time::Instant::now() > deadline {
            stopped_reason = Some("the 100 seconds for the search are over".to_owned());
            break;
        }
    }

    if stopped_reason.is_none() && attempted < devices.len() {
        stopped_reason = Some(format!(
            "the search ends after {MAX_BLUETOOTH_DEVICE_PROBES} devices"
        ));
    }

    if let Some(reason) = stopped_reason {
        return Err(DvGatewayRecoveryError::BluetoothIdentityUnavailable {
            detail: format!(
                "only {attempted} of {} paired devices were asked for their serial number: {reason}",
                devices.len()
            ),
        });
    }

    let mut detail =
        format!("none of the {attempted} paired devices answered with serial number {expected}");
    if !nonmatching.is_empty() {
        detail.push_str("; other radios: ");
        detail.push_str(&nonmatching.join(", "));
    }
    if !identity_failures.is_empty() {
        detail.push_str("; no serial number: ");
        detail.push_str(&identity_failures.join(", "));
    }
    Err(DvGatewayRecoveryError::BluetoothIdentityUnavailable { detail })
}

#[cfg(target_os = "macos")]
#[derive(Debug)]
pub(crate) struct OpenedBluetoothSelection {
    pub(crate) transport: BluetoothTransport,
    pub(crate) exact_address: Option<String>,
}

#[cfg(target_os = "macos")]
pub(crate) async fn open_selected_bluetooth_transport(
    helper_executable: std::path::PathBuf,
    bluetooth_address: Option<String>,
    expected: &SerialNumber,
    cancellation: &RecoveryCancellation,
) -> Result<OpenedBluetoothSelection, DvGatewayRecoveryError> {
    if let Some(address) = bluetooth_address {
        let explicit_helper = helper_executable.clone();
        let open_cancellation = cancellation.bluetooth_open_cancellation();
        let selected_address = address.clone();
        let explicit_open = tokio::task::spawn_blocking(move || {
            BluetoothTransport::open_with_helper_executable_cancellable(
                Some(&selected_address),
                explicit_helper,
                &open_cancellation,
            )
        })
        .await;
        cancellation.check()?;
        let transport = explicit_open
            .map_err(|error| map_helper_task_failure(&error))?
            .map_err(|error| map_transport_failure(&error))?;
        return Ok(OpenedBluetoothSelection {
            transport,
            exact_address: Some(address),
        });
    }

    // The name of a paired device does not tell which radio it is.
    let devices =
        enumerate_paired_bluetooth_devices_cancellable(helper_executable.clone(), cancellation)
            .await?;
    let selected =
        select_matching_bluetooth_device(&devices, expected, &helper_executable, cancellation)
            .await?;
    let exact_address = selected.address().as_str().to_owned();
    let transport = open_exact_bluetooth_device(selected, helper_executable, cancellation)
        .await?
        .ok_or_else(|| DvGatewayRecoveryError::BluetoothUnavailable {
            detail: "the radio was found, but could not be opened again; bring it within range and try again"
                .to_owned(),
        })?;
    Ok(OpenedBluetoothSelection {
        transport,
        exact_address: Some(exact_address),
    })
}

/// Whether [`DvGatewayUsbRoutingOperation::run`] changed the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DvGatewayUsbRoutingOutcome {
    /// Menu 985 or Menu 650 was changed, and the radio restarts.
    ChangedRadioRebooting,
    /// Both menus were set already. The radio restarts nevertheless.
    AlreadyRouted,
}

impl From<DetachedMcpPageUpdate> for DvGatewayUsbRoutingOutcome {
    fn from(value: DetachedMcpPageUpdate) -> Self {
        match value {
            DetachedMcpPageUpdate::ChangedRadioRebooting => Self::ChangedRadioRebooting,
            DetachedMcpPageUpdate::UnchangedCatReady => Self::AlreadyRouted,
        }
    }
}

/// Result of
/// [`AutomationController::disable_dv_gateway`](crate::AutomationController::disable_dv_gateway).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DvGatewayCatDisableResult {
    /// Whether Menu 650 was changed.
    pub outcome: DvGatewayRecoveryOutcome,
    /// Serial number of the radio. Expect the same after the restart.
    pub radio_serial_number: String,
}

/// Result of
/// [`AutomationController::recover_aprs_current_mode`](crate::AutomationController::recover_aprs_current_mode).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AprsCurrentModeRecoveryResult {
    /// Whether Menu 650 was changed.
    pub outcome: DvGatewayRecoveryOutcome,
    /// Serial number of the radio, for
    /// [`AprsStartAuthority::CurrentModeRecovery`](crate::AprsStartAuthority::CurrentModeRecovery).
    pub radio_serial_number: String,
    /// Interface for KISS (Menu 983): 0 USB, 1 Bluetooth.
    pub kiss_interface_raw_value: u8,
    /// Band of the TNC (Menu 506), for
    /// [`AprsStartAuthority::CurrentModeRecovery`](crate::AprsStartAuthority::CurrentModeRecovery).
    pub data_band: TncDataBand,
}

/// Why
/// [`AutomationController::recover_aprs_current_mode`](crate::AutomationController::recover_aprs_current_mode)
/// failed.
///
/// Nothing was written unless a variant says otherwise.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum AprsCurrentModeRecoveryError {
    /// The call was cancelled in time.
    #[error("preparing the radio for APRS was cancelled; no setting was changed")]
    Cancelled,
    /// The session has ended. If it ended during the call, Menu 650 can have
    /// changed, and `detail` says so.
    #[error("there is no session with the radio: {detail}")]
    ControllerUnavailable {
        /// What went wrong.
        detail: String,
    },
    /// The given serial number has the wrong form.
    #[error("the given serial number is not valid: {detail}")]
    InvalidExpectedRadioSerial {
        /// What is wrong.
        detail: String,
    },
    /// The radio did not tell its model, firmware or serial number.
    #[error("the radio did not say which one it is: {detail}")]
    CatIdentityUnavailable {
        /// What went wrong.
        detail: String,
    },
    /// It is another radio.
    #[error("the radio has serial number {actual}, not {expected}; no setting was changed")]
    RadioIdentityMismatch {
        /// Serial number that was given.
        expected: String,
        /// Serial number of the radio.
        actual: String,
    },
    /// Azimuth does not work with the firmware of the radio.
    #[error("{firmware}; no setting was changed")]
    UnsupportedFirmware {
        /// The firmware.
        firmware: UnsupportedFirmware,
    },
    /// APRS, IF-DSP or the dashboard runs. Stop it first.
    #[error("the radio is in use, because {detail}; no setting was changed")]
    RadioBusy {
        /// What runs.
        detail: String,
    },
    /// Menu 983 names the other interface.
    #[error("Menu 983 sends KISS to interface {actual}, not to {expected}; no setting was changed")]
    KissInterfaceMismatch {
        /// Interface that was given: 0 USB, 1 Bluetooth.
        expected: u8,
        /// Interface in Menu 983.
        actual: u8,
    },
    /// Menu 983 names the other interface, and the programming mode or the
    /// connection could not be ended.
    #[error(
        "Menu 983 sends KISS to interface {actual}, not to {expected}; no setting was changed; {detail}"
    )]
    KissInterfaceMismatchAndCleanupFailed {
        /// Interface that was given: 0 USB, 1 Bluetooth.
        expected: u8,
        /// Interface in Menu 983.
        actual: u8,
        /// What went wrong at the end.
        detail: String,
    },
    /// Menu 506 has a value that is no band.
    #[error("Menu 506 is {actual}, which is not a band; no setting was changed")]
    InvalidTncDataBand {
        /// Value in Menu 506.
        actual: u8,
    },
    /// Menu 506 has a value that is no band, and the programming mode or the
    /// connection could not be ended.
    #[error("Menu 506 is {actual}, which is not a band; no setting was changed; {detail}")]
    InvalidTncDataBandAndCleanupFailed {
        /// Value in Menu 506.
        actual: u8,
        /// What went wrong at the end.
        detail: String,
    },
    /// The exchange failed before a write.
    #[error("could not prepare the radio for APRS; no setting was changed: {detail}")]
    NoSettingChanged {
        /// What went wrong.
        detail: String,
    },
    /// A write failed. Menu 650 can have changed. The radio takes commands again.
    #[error("Menu 650 can have changed: {detail}; look at Menu 650 before you try again")]
    RadioOperation {
        /// What went wrong.
        detail: String,
    },
    /// Everything went well, but the connection could not be closed.
    #[error("the radio is prepared for APRS, but closing the connection failed: {detail}")]
    CompletedButReleaseFailed {
        /// The result.
        result: AprsCurrentModeRecoveryResult,
        /// Why the connection could not be closed.
        detail: String,
    },
    /// A write failed, and the programming mode could not be ended. Switch the
    /// radio off and on, and look at Menu 650.
    #[error(
        "Menu 650 can have changed: {detail}; switch the radio off and on and look at Menu 650 before you try again"
    )]
    OutcomeUncertain {
        /// What went wrong.
        detail: String,
    },
}

/// What failed before the connection could not be closed either.
///
/// It stands in the variants `OperationAndReleaseFailed` and has the meaning of
/// the variant with the same name there.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Enum)]
pub enum RecoveryOperationFailure {
    /// The call was cancelled in time.
    #[error("the call was cancelled; no setting was changed")]
    Cancelled,
    /// The object was used before.
    #[error("the object was used before")]
    OperationAlreadyRun,
    /// The Bluetooth address has the wrong form.
    #[error("{address} is not a Bluetooth address")]
    InvalidBluetoothAddress {
        /// Address that was given.
        address: String,
    },
    /// There is no Bluetooth connection on this system.
    #[error("Bluetooth to the radio works only on a Mac")]
    UnsupportedPlatform,
    /// Bluetooth could not be opened.
    #[error("could not open Bluetooth to the radio: {detail}")]
    BluetoothUnavailable {
        /// What went wrong.
        detail: String,
    },
    /// The session has ended.
    #[error("there is no session with the radio: {detail}")]
    ControllerUnavailable {
        /// What went wrong.
        detail: String,
    },
    /// The given serial number has the wrong form.
    #[error("the given serial number is not valid: {detail}")]
    InvalidExpectedRadioSerial {
        /// What is wrong.
        detail: String,
    },
    /// The radio did not tell its model, firmware or serial number.
    #[error("the radio did not say which one it is: {detail}")]
    CatIdentityUnavailable {
        /// What went wrong.
        detail: String,
    },
    /// It is another radio.
    #[error("the radio has serial number {actual}, not {expected}")]
    RadioIdentityMismatch {
        /// Serial number that was given.
        expected: String,
        /// Serial number of the radio.
        actual: String,
    },
    /// Azimuth does not work with the firmware of the radio.
    #[error("{firmware}; no setting was changed")]
    UnsupportedFirmware {
        /// The firmware.
        firmware: UnsupportedFirmware,
    },
    /// The exchange failed before a write.
    #[error("the exchange with the radio failed; no setting was changed: {detail}")]
    NoSettingChanged {
        /// What went wrong.
        detail: String,
    },
    /// A write failed. Settings can have changed. The radio takes commands again.
    #[error("settings can have changed: {detail}")]
    RadioOperation {
        /// What went wrong.
        detail: String,
    },
    /// A write failed, and the programming mode could not be ended.
    #[error("settings can have changed, and the radio has to be switched off and on: {detail}")]
    OutcomeUncertain {
        /// What went wrong.
        detail: String,
    },
}

/// Why
/// [`AutomationController::disable_dv_gateway`](crate::AutomationController::disable_dv_gateway)
/// failed.
///
/// Nothing was written unless a variant says otherwise.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum DvGatewayCatDisableError {
    /// The call was cancelled in time.
    #[error("turning DV Gateway off was cancelled; no setting was changed")]
    Cancelled,
    /// The session has ended. If it ended during the call, Menu 650 can have
    /// changed, and `detail` says so.
    #[error("there is no session with the radio: {detail}")]
    ControllerUnavailable {
        /// What went wrong.
        detail: String,
    },
    /// The given serial number has the wrong form.
    #[error("the given serial number is not valid: {detail}")]
    InvalidExpectedRadioSerial {
        /// What is wrong.
        detail: String,
    },
    /// The radio did not tell its model, firmware or serial number.
    #[error("the radio did not say which one it is: {detail}")]
    CatIdentityUnavailable {
        /// What went wrong.
        detail: String,
    },
    /// It is another radio.
    #[error("the radio has serial number {actual}, not {expected}; no setting was changed")]
    RadioIdentityMismatch {
        /// Serial number that was given.
        expected: String,
        /// Serial number of the radio.
        actual: String,
    },
    /// Azimuth does not work with the firmware of the radio.
    #[error("{firmware}; no setting was changed")]
    UnsupportedFirmware {
        /// The firmware.
        firmware: UnsupportedFirmware,
    },
    /// APRS, IF-DSP or the dashboard runs. Stop it first.
    #[error("the radio is in use, because {detail}; no setting was changed")]
    RadioBusy {
        /// What runs.
        detail: String,
    },
    /// The exchange failed before a write.
    #[error("could not turn Menu 650 (DV Gateway) off; no setting was changed: {detail}")]
    NoSettingChanged {
        /// What went wrong.
        detail: String,
    },
    /// A write failed. Menu 650 can have changed. The radio takes commands again.
    #[error("Menu 650 can have changed: {detail}; look at Menu 650 before you try again")]
    RadioOperation {
        /// What went wrong.
        detail: String,
    },
    /// A write failed, and the programming mode could not be ended. Switch the
    /// radio off and on, and look at Menu 650.
    #[error(
        "Menu 650 can have changed: {detail}; switch the radio off and on and look at Menu 650 before you try again"
    )]
    OutcomeUncertain {
        /// What went wrong.
        detail: String,
    },
    /// Everything went well, but the connection could not be closed.
    #[error("DV Gateway is off, but closing the connection failed: {detail}")]
    CompletedButReleaseFailed {
        /// The result.
        result: DvGatewayCatDisableResult,
        /// Why the connection could not be closed.
        detail: String,
    },
    /// The call failed, and the connection could not be closed.
    #[error("{operation}; closing the connection failed too: {release_detail}")]
    OperationAndReleaseFailed {
        /// Why the call failed.
        #[source]
        operation: RecoveryOperationFailure,
        /// Why the connection could not be closed.
        release_detail: String,
    },
}

/// Why a menu of the radio was not changed, or can have changed.
#[derive(Debug)]
enum ChangeFailure {
    /// The call was cancelled before the exchange.
    Cancelled,
    /// The radio did not say which one it is.
    NoIdentity { detail: String },
    /// The radio has another serial number.
    OtherRadio { expected: String, actual: String },
    /// Azimuth does not work with the firmware of the radio.
    OtherFirmware { firmware: UnsupportedFirmware },
    /// The exchange failed before a write.
    NothingWritten { detail: String },
    /// A write had begun. The radio takes commands again.
    MaybeWritten { detail: String },
    /// A write had begun, and the programming mode could not be ended.
    MaybeWrittenAndNotEnded { detail: String },
}

impl From<ChangeFailure> for DvGatewayCatDisableError {
    fn from(failure: ChangeFailure) -> Self {
        match failure {
            ChangeFailure::Cancelled => Self::Cancelled,
            ChangeFailure::NoIdentity { detail } => Self::CatIdentityUnavailable { detail },
            ChangeFailure::OtherRadio { expected, actual } => {
                Self::RadioIdentityMismatch { expected, actual }
            }
            ChangeFailure::OtherFirmware { firmware } => Self::UnsupportedFirmware { firmware },
            ChangeFailure::NothingWritten { detail } => Self::NoSettingChanged { detail },
            ChangeFailure::MaybeWritten { detail } => Self::RadioOperation { detail },
            ChangeFailure::MaybeWrittenAndNotEnded { detail } => Self::OutcomeUncertain { detail },
        }
    }
}

impl From<ChangeFailure> for AprsCurrentModeRecoveryError {
    fn from(failure: ChangeFailure) -> Self {
        match failure {
            ChangeFailure::Cancelled => Self::Cancelled,
            ChangeFailure::NoIdentity { detail } => Self::CatIdentityUnavailable { detail },
            ChangeFailure::OtherRadio { expected, actual } => {
                Self::RadioIdentityMismatch { expected, actual }
            }
            ChangeFailure::OtherFirmware { firmware } => Self::UnsupportedFirmware { firmware },
            ChangeFailure::NothingWritten { detail } => Self::NoSettingChanged { detail },
            ChangeFailure::MaybeWritten { detail } => Self::RadioOperation { detail },
            ChangeFailure::MaybeWrittenAndNotEnded { detail } => Self::OutcomeUncertain { detail },
        }
    }
}

impl From<ChangeFailure> for DvGatewayUsbRoutingError {
    fn from(failure: ChangeFailure) -> Self {
        match failure {
            ChangeFailure::Cancelled => Self::Cancelled,
            ChangeFailure::NoIdentity { detail } => Self::UsbCatIdentityUnavailable { detail },
            ChangeFailure::OtherRadio { expected, actual } => {
                Self::RadioIdentityMismatch { expected, actual }
            }
            ChangeFailure::OtherFirmware { firmware } => Self::UnsupportedFirmware { firmware },
            ChangeFailure::NothingWritten { detail } => Self::NoSettingChanged { detail },
            ChangeFailure::MaybeWritten { detail } => Self::RadioOperation { detail },
            ChangeFailure::MaybeWrittenAndNotEnded { detail } => Self::OutcomeUncertain { detail },
        }
    }
}

impl From<ChangeFailure> for DvGatewayRecoveryError {
    fn from(failure: ChangeFailure) -> Self {
        match failure {
            ChangeFailure::Cancelled => Self::Cancelled,
            ChangeFailure::NoIdentity { detail } => Self::BluetoothIdentityUnavailable { detail },
            ChangeFailure::OtherRadio { expected, actual } => {
                Self::RadioIdentityMismatch { expected, actual }
            }
            ChangeFailure::OtherFirmware { firmware } => Self::UnsupportedFirmware { firmware },
            ChangeFailure::NothingWritten { detail } => Self::NoSettingChanged { detail },
            ChangeFailure::MaybeWritten { detail } => Self::RadioOperation { detail },
            ChangeFailure::MaybeWrittenAndNotEnded { detail } => Self::OutcomeUncertain { detail },
        }
    }
}

/// Check that the radio has this serial number and that Azimuth works with its
/// firmware. Every operation here does it before it enters programming mode.
///
/// Another serial number is reported first, whatever the firmware is.
async fn check_radio<T: Transport>(
    radio: &mut Radio<T>,
    expected: &SerialNumber,
    cancellation: &RecoveryCancellation,
) -> Result<(), ChangeFailure> {
    let identity = tokio::select! {
        biased;
        () = cancellation.cancelled() => return Err(ChangeFailure::Cancelled),
        identity = read_identity(radio) => identity,
    };
    let (actual, firmware) = identity.map_err(|detail| ChangeFailure::NoIdentity { detail })?;
    if &actual != expected {
        return Err(ChangeFailure::OtherRadio {
            expected: expected.to_string(),
            actual: actual.to_string(),
        });
    }
    require_firmware(&firmware).map_err(|firmware| ChangeFailure::OtherFirmware { firmware })
}

/// End the programming mode after an exchange that failed with `error`, and
/// tell what this means for the settings.
async fn end_failed_exchange<T: Transport>(
    radio: &mut Radio<T>,
    error: &RadioError,
) -> ChangeFailure {
    let maybe_written = matches!(
        error,
        RadioError::DetachedMcpPageUpdate(update) if !update.possibly_written_pages().is_empty()
    );
    let exchange = exchange_failure(error);
    match end_programming(radio).await {
        Ok(()) if maybe_written => ChangeFailure::MaybeWritten { detail: exchange },
        Ok(()) => ChangeFailure::NothingWritten { detail: exchange },
        // The text of this outcome says to switch the radio off and on.
        Err(end) if maybe_written => ChangeFailure::MaybeWrittenAndNotEnded {
            detail: format!("{exchange}; {}", end_failure(&end)),
        },
        Err(end) => ChangeFailure::NothingWritten {
            detail: format!("{exchange}; {}; {LEAVE_PROGRAMMING}", end_failure(&end)),
        },
    }
}

/// End a programming mode that can still be on.
///
/// The library also returns an error if the radio did not confirm the end but
/// takes commands again. Then it has left programming mode, and this succeeds.
async fn end_programming<T: Transport>(radio: &mut Radio<T>) -> Result<(), RadioError> {
    match radio.recover_from_interrupted_mcp().await {
        Err(error) if radio.cat_recovery_required() => Err(error),
        Ok(()) | Err(_) => Ok(()),
    }
}

/// What to do if the radio can still be in programming mode.
const LEAVE_PROGRAMMING: &str =
    "if its display shows PROG MCP, switch it off and on before you connect again";

/// Why an exchange ended after
/// [`AutomationController::end_early`](crate::AutomationController::end_early).
const NO_TIME: &str = "the app had no more time";

/// Why an exchange failed, without the memory pages and without what became of
/// the programming mode afterwards.
fn exchange_failure(error: &RadioError) -> String {
    match error {
        RadioError::McpOperationAndCleanupFailed { operation, .. } => exchange_failure(operation),
        RadioError::DetachedMcpPageUpdate(update) => match update {
            DetachedMcpPageUpdateError::Entry { source } => entry_failure(source),
            DetachedMcpPageUpdateError::Operation { source, .. }
            | DetachedMcpPageUpdateError::OperationAndCleanup {
                operation: source, ..
            } => exchange_failure(source),
            DetachedMcpPageUpdateError::Cleanup { source, .. } => end_failure(source),
            _ => update.to_string(),
        },
        RadioError::McpEndedEarly => NO_TIME.to_owned(),
        _ => error.to_string(),
    }
}

/// Why the exchange did not begin. After a refusal the radio takes commands as
/// before. After anything else it can be in programming mode.
fn entry_failure(error: &RadioError) -> String {
    match error {
        RadioError::McpOperationAndCleanupFailed { operation, .. } => entry_failure(operation),
        RadioError::McpRefused { .. } => "the radio refused programming mode".to_owned(),
        RadioError::McpEndedEarly => NO_TIME.to_owned(),
        _ => format!("the radio did not confirm programming mode: {error}"),
    }
}

/// Why the programming mode could not be ended.
fn end_failure(error: &RadioError) -> String {
    match error {
        RadioError::McpStoppedMidExchange => {
            "the radio can still be in programming mode".to_owned()
        }
        RadioError::NoCatAfterMcp { cause } => {
            format!("the radio does not answer commands after programming mode: {cause}")
        }
        RadioError::McpOperationAndCleanupFailed { operation, .. } => end_failure(operation),
        _ => format!("ending the programming mode failed: {error}"),
    }
}

fn end_failed_twice(first: &str, second: &RadioError) -> String {
    format!("ending the programming mode failed twice: {first}; {second}")
}

fn close_failed_too(before: &impl std::fmt::Display, close: &RadioError) -> String {
    format!("{before}; closing the connection failed too: {close}")
}

pub(crate) async fn disable_dv_gateway_over_cat<T: Transport>(
    mut radio: Radio<T>,
    expected_radio_serial_number: &SerialNumber,
    cancellation: &RecoveryCancellation,
) -> Result<DvGatewayCatDisableResult, DvGatewayCatDisableError> {
    let result =
        disable_dv_gateway_over_cat_inner(&mut radio, expected_radio_serial_number, cancellation)
            .await;
    let release = radio.disconnect().await;
    match (result, release) {
        (result, Ok(())) => result,
        (Ok(result), Err(error)) => Err(DvGatewayCatDisableError::CompletedButReleaseFailed {
            result,
            detail: error.to_string(),
        }),
        (Err(error), Err(release_error)) => Err(cat_disable_release_failure(error, &release_error)),
    }
}

async fn disable_dv_gateway_over_cat_inner<T: Transport>(
    radio: &mut Radio<T>,
    expected_radio_serial_number: &SerialNumber,
    cancellation: &RecoveryCancellation,
) -> Result<DvGatewayCatDisableResult, DvGatewayCatDisableError> {
    check_radio(radio, expected_radio_serial_number, cancellation).await?;

    cancellation
        .begin_mcp_operation()
        .map_err(|_cancelled| DvGatewayCatDisableError::Cancelled)?;
    let update = match radio.disable_dv_gateway_detached().await {
        Ok(update) => update,
        Err(error) => return Err(end_failed_exchange(radio, &error).await.into()),
    };

    Ok(DvGatewayCatDisableResult {
        outcome: update.into(),
        radio_serial_number: expected_radio_serial_number.to_string(),
    })
}

fn cat_disable_release_failure(
    error: DvGatewayCatDisableError,
    release_error: &RadioError,
) -> DvGatewayCatDisableError {
    let operation = match error {
        DvGatewayCatDisableError::CompletedButReleaseFailed { result, detail } => {
            return DvGatewayCatDisableError::CompletedButReleaseFailed {
                result,
                detail: close_failed_too(&detail, release_error),
            };
        }
        DvGatewayCatDisableError::OperationAndReleaseFailed {
            operation,
            release_detail,
        } => {
            return DvGatewayCatDisableError::OperationAndReleaseFailed {
                operation,
                release_detail: close_failed_too(&release_detail, release_error),
            };
        }
        DvGatewayCatDisableError::Cancelled => RecoveryOperationFailure::Cancelled,
        DvGatewayCatDisableError::ControllerUnavailable { detail } => {
            RecoveryOperationFailure::ControllerUnavailable { detail }
        }
        DvGatewayCatDisableError::InvalidExpectedRadioSerial { detail } => {
            RecoveryOperationFailure::InvalidExpectedRadioSerial { detail }
        }
        DvGatewayCatDisableError::CatIdentityUnavailable { detail } => {
            RecoveryOperationFailure::CatIdentityUnavailable { detail }
        }
        DvGatewayCatDisableError::RadioIdentityMismatch { expected, actual } => {
            RecoveryOperationFailure::RadioIdentityMismatch { expected, actual }
        }
        DvGatewayCatDisableError::UnsupportedFirmware { firmware } => {
            RecoveryOperationFailure::UnsupportedFirmware { firmware }
        }
        DvGatewayCatDisableError::RadioBusy { detail }
        | DvGatewayCatDisableError::NoSettingChanged { detail } => {
            RecoveryOperationFailure::NoSettingChanged { detail }
        }
        DvGatewayCatDisableError::RadioOperation { detail } => {
            RecoveryOperationFailure::RadioOperation { detail }
        }
        DvGatewayCatDisableError::OutcomeUncertain { detail } => {
            RecoveryOperationFailure::OutcomeUncertain { detail }
        }
    };
    DvGatewayCatDisableError::OperationAndReleaseFailed {
        operation,
        release_detail: release_error.to_string(),
    }
}

/// A wrong Menu 983 or 506, found before anything was written.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ZeroWriteAprsRecoveryMismatch {
    KissInterfaceClean {
        expected: u8,
        actual: u8,
    },
    KissInterfaceCleanupFailed {
        expected: u8,
        actual: u8,
        cleanup: String,
    },
    InvalidTncDataBandClean {
        actual: u8,
    },
    InvalidTncDataBandCleanupFailed {
        actual: u8,
        cleanup: String,
    },
}

fn kiss_interface_mismatch(source: &RadioError) -> Option<(u8, u8)> {
    let RadioError::KissInterfaceMismatch { expected, actual } = source else {
        return None;
    };
    Some((u8::from(*expected), *actual))
}

fn invalid_tnc_data_band(source: &RadioError) -> Option<u8> {
    let RadioError::InvalidTncDataBand { actual } = source else {
        return None;
    };
    Some(*actual)
}

fn zero_write_aprs_recovery_mismatch(error: &RadioError) -> Option<ZeroWriteAprsRecoveryMismatch> {
    let RadioError::DetachedMcpPageUpdate(error) = error else {
        return None;
    };
    match error {
        kenwood_thd75::radio::programming::DetachedMcpPageUpdateError::Operation {
            possibly_written_pages,
            verified_written_pages,
            source,
        } if possibly_written_pages.is_empty() && verified_written_pages.is_empty() => {
            if let Some((expected, actual)) = kiss_interface_mismatch(source) {
                Some(ZeroWriteAprsRecoveryMismatch::KissInterfaceClean { expected, actual })
            } else {
                let actual = invalid_tnc_data_band(source)?;
                Some(ZeroWriteAprsRecoveryMismatch::InvalidTncDataBandClean { actual })
            }
        }
        kenwood_thd75::radio::programming::DetachedMcpPageUpdateError::OperationAndCleanup {
            possibly_written_pages,
            verified_written_pages,
            operation,
            cleanup,
        } if possibly_written_pages.is_empty() && verified_written_pages.is_empty() => {
            if let Some((expected, actual)) = kiss_interface_mismatch(operation) {
                Some(ZeroWriteAprsRecoveryMismatch::KissInterfaceCleanupFailed {
                    expected,
                    actual,
                    cleanup: cleanup.to_string(),
                })
            } else {
                let actual = invalid_tnc_data_band(operation)?;
                Some(
                    ZeroWriteAprsRecoveryMismatch::InvalidTncDataBandCleanupFailed {
                        actual,
                        cleanup: cleanup.to_string(),
                    },
                )
            }
        }
        _ => None,
    }
}

pub(crate) async fn recover_aprs_current_mode_over_cat<T: Transport>(
    mut radio: Radio<T>,
    expected_radio_serial_number: &SerialNumber,
    expected_kiss_interface: AprsKissInterface,
    cancellation: &RecoveryCancellation,
) -> Result<AprsCurrentModeRecoveryResult, AprsCurrentModeRecoveryError> {
    let result = recover_aprs_current_mode_over_cat_inner(
        &mut radio,
        expected_radio_serial_number,
        expected_kiss_interface,
        cancellation,
    )
    .await;
    let release = radio.disconnect().await;
    match (result, release) {
        (result, Ok(())) => result,
        (Ok(result), Err(error)) => Err(AprsCurrentModeRecoveryError::CompletedButReleaseFailed {
            result,
            detail: error.to_string(),
        }),
        (Err(error), Err(release_error)) => {
            Err(aprs_recovery_release_failure(error, &release_error))
        }
    }
}

async fn recover_aprs_current_mode_over_cat_inner<T: Transport>(
    radio: &mut Radio<T>,
    expected_radio_serial_number: &SerialNumber,
    expected_kiss_interface: AprsKissInterface,
    cancellation: &RecoveryCancellation,
) -> Result<AprsCurrentModeRecoveryResult, AprsCurrentModeRecoveryError> {
    let expected_interface = match expected_kiss_interface {
        AprsKissInterface::Usb => PcOutputInterface::Usb,
        AprsKissInterface::Bluetooth => PcOutputInterface::Bluetooth,
    };
    check_radio(radio, expected_radio_serial_number, cancellation).await?;

    cancellation
        .begin_mcp_operation()
        .map_err(|_cancelled| AprsCurrentModeRecoveryError::Cancelled)?;
    let recovery_update = match radio
        .disable_dv_gateway_for_kiss_interface_detached(expected_interface)
        .await
    {
        Ok(update) => update,
        Err(operation_error) => {
            if let Some(mismatch) = zero_write_aprs_recovery_mismatch(&operation_error) {
                return match mismatch {
                    ZeroWriteAprsRecoveryMismatch::KissInterfaceClean { expected, actual } => {
                        Err(AprsCurrentModeRecoveryError::KissInterfaceMismatch {
                            expected,
                            actual,
                        })
                    }
                    ZeroWriteAprsRecoveryMismatch::KissInterfaceCleanupFailed {
                        expected,
                        actual,
                        cleanup,
                    } => match end_programming(radio).await {
                        Ok(()) => Err(AprsCurrentModeRecoveryError::KissInterfaceMismatch {
                            expected,
                            actual,
                        }),
                        Err(recovery) => Err(
                            AprsCurrentModeRecoveryError::KissInterfaceMismatchAndCleanupFailed {
                                expected,
                                actual,
                                detail: end_failed_twice(&cleanup, &recovery),
                            },
                        ),
                    },
                    ZeroWriteAprsRecoveryMismatch::InvalidTncDataBandClean { actual } => {
                        Err(AprsCurrentModeRecoveryError::InvalidTncDataBand { actual })
                    }
                    ZeroWriteAprsRecoveryMismatch::InvalidTncDataBandCleanupFailed {
                        actual,
                        cleanup,
                    } => match end_programming(radio).await {
                        Ok(()) => Err(AprsCurrentModeRecoveryError::InvalidTncDataBand { actual }),
                        Err(recovery) => Err(
                            AprsCurrentModeRecoveryError::InvalidTncDataBandAndCleanupFailed {
                                actual,
                                detail: end_failed_twice(&cleanup, &recovery),
                            },
                        ),
                    },
                };
            }
            return Err(end_failed_exchange(radio, &operation_error).await.into());
        }
    };

    Ok(AprsCurrentModeRecoveryResult {
        outcome: recovery_update.update.into(),
        radio_serial_number: expected_radio_serial_number.to_string(),
        kiss_interface_raw_value: expected_kiss_interface.as_raw(),
        data_band: recovery_update.data_band.into(),
    })
}

fn aprs_recovery_release_failure(
    error: AprsCurrentModeRecoveryError,
    release_error: &RadioError,
) -> AprsCurrentModeRecoveryError {
    match error {
        AprsCurrentModeRecoveryError::KissInterfaceMismatch { expected, actual } => {
            AprsCurrentModeRecoveryError::KissInterfaceMismatchAndCleanupFailed {
                expected,
                actual,
                detail: format!("closing the connection failed: {release_error}"),
            }
        }
        AprsCurrentModeRecoveryError::KissInterfaceMismatchAndCleanupFailed {
            expected,
            actual,
            detail,
        } => AprsCurrentModeRecoveryError::KissInterfaceMismatchAndCleanupFailed {
            expected,
            actual,
            detail: close_failed_too(&detail, release_error),
        },
        AprsCurrentModeRecoveryError::InvalidTncDataBand { actual } => {
            AprsCurrentModeRecoveryError::InvalidTncDataBandAndCleanupFailed {
                actual,
                detail: format!("closing the connection failed: {release_error}"),
            }
        }
        AprsCurrentModeRecoveryError::InvalidTncDataBandAndCleanupFailed { actual, detail } => {
            AprsCurrentModeRecoveryError::InvalidTncDataBandAndCleanupFailed {
                actual,
                detail: close_failed_too(&detail, release_error),
            }
        }
        AprsCurrentModeRecoveryError::OutcomeUncertain { detail } => {
            AprsCurrentModeRecoveryError::OutcomeUncertain {
                detail: close_failed_too(&detail, release_error),
            }
        }
        AprsCurrentModeRecoveryError::NoSettingChanged { detail } => {
            AprsCurrentModeRecoveryError::NoSettingChanged {
                detail: close_failed_too(&detail, release_error),
            }
        }
        error @ (AprsCurrentModeRecoveryError::Cancelled
        | AprsCurrentModeRecoveryError::ControllerUnavailable { .. }
        | AprsCurrentModeRecoveryError::InvalidExpectedRadioSerial { .. }
        | AprsCurrentModeRecoveryError::CatIdentityUnavailable { .. }
        | AprsCurrentModeRecoveryError::RadioIdentityMismatch { .. }
        | AprsCurrentModeRecoveryError::UnsupportedFirmware { .. }
        | AprsCurrentModeRecoveryError::RadioBusy { .. }) => {
            AprsCurrentModeRecoveryError::NoSettingChanged {
                detail: close_failed_too(&error, release_error),
            }
        }
        AprsCurrentModeRecoveryError::RadioOperation { detail } => {
            AprsCurrentModeRecoveryError::RadioOperation {
                detail: close_failed_too(&detail, release_error),
            }
        }
        AprsCurrentModeRecoveryError::CompletedButReleaseFailed { result, detail } => {
            AprsCurrentModeRecoveryError::CompletedButReleaseFailed {
                result,
                detail: close_failed_too(&detail, release_error),
            }
        }
    }
}

/// Why [`DvGatewayUsbRoutingOperation::run`] failed.
///
/// Nothing was written unless a variant says otherwise.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum DvGatewayUsbRoutingError {
    /// The run was cancelled in time.
    #[error("moving DV Gateway to USB was cancelled; no setting was changed")]
    Cancelled,
    /// The object was used before. Make a new one.
    #[error("the object was used before; make a new one")]
    OperationAlreadyRun,
    /// The given serial number has the wrong form.
    #[error("the given serial number is not valid: {detail}")]
    InvalidExpectedRadioSerial {
        /// What is wrong.
        detail: String,
    },
    /// The radio did not tell its model, firmware or serial number.
    #[error("the radio did not say which one it is: {detail}")]
    UsbCatIdentityUnavailable {
        /// What went wrong.
        detail: String,
    },
    /// It is another radio.
    #[error("the USB radio has serial number {actual}, not {expected}; no setting was changed")]
    RadioIdentityMismatch {
        /// Serial number that was given.
        expected: String,
        /// Serial number of the radio.
        actual: String,
    },
    /// Azimuth does not work with the firmware of the radio.
    #[error("{firmware}; no setting was changed")]
    UnsupportedFirmware {
        /// The firmware.
        firmware: UnsupportedFirmware,
    },
    /// The exchange failed before a write.
    #[error("could not move DV Gateway to USB; no setting was changed: {detail}")]
    NoSettingChanged {
        /// What went wrong.
        detail: String,
    },
    /// A write failed. Menus 985 and 650 can have changed. The radio takes commands
    /// again.
    #[error("Menus 985 and 650 can have changed: {detail}; look at both before you try again")]
    RadioOperation {
        /// What went wrong.
        detail: String,
    },
    /// A write failed, and the programming mode could not be ended. Switch the
    /// radio off and on, and look at Menus 985 and 650.
    #[error(
        "Menus 985 and 650 can have changed: {detail}; switch the radio off and on and look at both before you try again"
    )]
    OutcomeUncertain {
        /// What went wrong.
        detail: String,
    },
    /// Everything went well, but the connection could not be closed.
    #[error("DV Gateway uses USB, but closing the connection failed: {detail}")]
    CompletedButReleaseFailed {
        /// The result.
        outcome: DvGatewayUsbRoutingOutcome,
        /// Why the connection could not be closed.
        detail: String,
    },
    /// The run failed, and the connection could not be closed.
    #[error("{operation}; closing the connection failed too: {release_detail}")]
    OperationAndReleaseFailed {
        /// Why the run failed.
        #[source]
        operation: RecoveryOperationFailure,
        /// Why the connection could not be closed.
        release_detail: String,
    },
}

/// Moves DV Gateway mode to USB, so that Bluetooth speaks CAT again. An object
/// runs once.
#[derive(Debug, uniffi::Object)]
pub struct DvGatewayUsbRoutingOperation {
    transport: Arc<dyn ByteTransport>,
    expected_radio_serial_number: SerialNumber,
    cancellation: RecoveryCancellation,
    run_once: RunOnce,
}

#[uniffi::export(async_runtime = "tokio")]
impl DvGatewayUsbRoutingOperation {
    /// Make an operation for the radio with this serial number at `transport`, an
    /// open USB connection that answers CAT commands.
    ///
    /// The D-STAR modem that answers over Bluetooth tells no serial number, so
    /// another TH-D75 can be at the USB port. Read the number with
    /// [`RadioLinkCheck::identify`](crate::RadioLinkCheck::identify), and let the
    /// user confirm that it is the same radio.
    ///
    /// # Errors
    ///
    /// Returns [`DvGatewayUsbRoutingError::InvalidExpectedRadioSerial`] if the
    /// serial number has the wrong form.
    #[uniffi::constructor]
    pub fn new(
        transport: Arc<dyn ByteTransport>,
        expected_radio_serial_number: String,
    ) -> Result<Arc<Self>, DvGatewayUsbRoutingError> {
        let expected_radio_serial_number = SerialNumber::try_from(expected_radio_serial_number)
            .map_err(
                |error| DvGatewayUsbRoutingError::InvalidExpectedRadioSerial {
                    detail: error.to_string(),
                },
            )?;
        Ok(Arc::new(Self {
            transport,
            expected_radio_serial_number,
            cancellation: RecoveryCancellation::default(),
            run_once: RunOnce::default(),
        }))
    }

    /// Cancel [`Self::run`] unless the radio is in programming mode already.
    ///
    /// The run then finishes and returns its result.
    pub fn cancel(&self) {
        self.cancellation.request();
    }

    /// Set Menu 985 to USB and Menu 650 to Reflector Terminal.
    ///
    /// Checks model, firmware and serial number first. The connection is closed at
    /// the end, also after an error, and the radio restarts. Then open Bluetooth
    /// again and compare the serial number.
    ///
    /// # Errors
    ///
    /// Returns [`DvGatewayUsbRoutingError`], which says whether the settings can
    /// have changed.
    pub async fn run(
        self: Arc<Self>,
    ) -> Result<DvGatewayUsbRoutingOutcome, DvGatewayUsbRoutingError> {
        if !self.run_once.begin() {
            return Err(DvGatewayUsbRoutingError::OperationAlreadyRun);
        }
        self.cancellation
            .check()
            .map_err(|_cancelled| DvGatewayUsbRoutingError::Cancelled)?;
        let radio = Radio::new(SwiftByteTransport::new(Arc::clone(&self.transport)));
        route_dv_gateway_to_usb(
            radio,
            &self.expected_radio_serial_number,
            &self.cancellation,
        )
        .await
    }
}

async fn route_dv_gateway_to_usb<T: Transport>(
    mut radio: Radio<T>,
    expected_serial: &SerialNumber,
    cancellation: &RecoveryCancellation,
) -> Result<DvGatewayUsbRoutingOutcome, DvGatewayUsbRoutingError> {
    let result = route_dv_gateway_to_usb_inner(&mut radio, expected_serial, cancellation).await;
    let release = radio.disconnect().await;
    match (result, release) {
        (result, Ok(())) => result,
        (Ok(outcome), Err(error)) => Err(DvGatewayUsbRoutingError::CompletedButReleaseFailed {
            outcome,
            detail: error.to_string(),
        }),
        (Err(error), Err(release)) => Err(usb_routing_release_failure(error, &release)),
    }
}

async fn route_dv_gateway_to_usb_inner<T: Transport>(
    radio: &mut Radio<T>,
    expected_serial: &SerialNumber,
    cancellation: &RecoveryCancellation,
) -> Result<DvGatewayUsbRoutingOutcome, DvGatewayUsbRoutingError> {
    check_radio(radio, expected_serial, cancellation).await?;

    // From here on a cancellation has no effect: programming mode must not be
    // left in the middle of an exchange.
    cancellation
        .begin_mcp_operation()
        .map_err(|_cancelled| DvGatewayUsbRoutingError::Cancelled)?;
    let update = match radio
        .set_reflector_terminal_mode_detached(PcOutputInterface::Usb)
        .await
    {
        Ok(update) => update,
        Err(error) => return Err(end_failed_exchange(radio, &error).await.into()),
    };

    Ok(update.into())
}

fn usb_routing_release_failure(
    error: DvGatewayUsbRoutingError,
    release: &RadioError,
) -> DvGatewayUsbRoutingError {
    let operation = match error {
        DvGatewayUsbRoutingError::Cancelled => RecoveryOperationFailure::Cancelled,
        DvGatewayUsbRoutingError::InvalidExpectedRadioSerial { detail } => {
            RecoveryOperationFailure::InvalidExpectedRadioSerial { detail }
        }
        DvGatewayUsbRoutingError::UsbCatIdentityUnavailable { detail } => {
            RecoveryOperationFailure::CatIdentityUnavailable { detail }
        }
        DvGatewayUsbRoutingError::RadioIdentityMismatch { expected, actual } => {
            RecoveryOperationFailure::RadioIdentityMismatch { expected, actual }
        }
        DvGatewayUsbRoutingError::UnsupportedFirmware { firmware } => {
            RecoveryOperationFailure::UnsupportedFirmware { firmware }
        }
        DvGatewayUsbRoutingError::NoSettingChanged { detail } => {
            RecoveryOperationFailure::NoSettingChanged { detail }
        }
        DvGatewayUsbRoutingError::RadioOperation { detail } => {
            RecoveryOperationFailure::RadioOperation { detail }
        }
        DvGatewayUsbRoutingError::OutcomeUncertain { detail } => {
            RecoveryOperationFailure::OutcomeUncertain { detail }
        }
        DvGatewayUsbRoutingError::CompletedButReleaseFailed { outcome, detail } => {
            return DvGatewayUsbRoutingError::CompletedButReleaseFailed {
                outcome,
                detail: close_failed_too(&detail, release),
            };
        }
        DvGatewayUsbRoutingError::OperationAndReleaseFailed {
            operation,
            release_detail,
        } => {
            return DvGatewayUsbRoutingError::OperationAndReleaseFailed {
                operation,
                release_detail: close_failed_too(&release_detail, release),
            };
        }
        DvGatewayUsbRoutingError::OperationAlreadyRun => {
            RecoveryOperationFailure::OperationAlreadyRun
        }
    };
    DvGatewayUsbRoutingError::OperationAndReleaseFailed {
        operation,
        release_detail: release.to_string(),
    }
}

/// Whether Menu 650 was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DvGatewayRecoveryOutcome {
    /// It was on and is off now. The radio restarts.
    ChangedRadioRebooting,
    /// It was off already. The radio takes CAT commands.
    AlreadyOffCatReady,
}

impl From<DetachedMcpPageUpdate> for DvGatewayRecoveryOutcome {
    fn from(value: DetachedMcpPageUpdate) -> Self {
        match value {
            DetachedMcpPageUpdate::ChangedRadioRebooting => Self::ChangedRadioRebooting,
            DetachedMcpPageUpdate::UnchangedCatReady => Self::AlreadyOffCatReady,
        }
    }
}

/// Which paired device to open.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum BluetoothRecoverySelector {
    /// The one with this address.
    ExactAddress {
        /// Six pairs of hexadecimal digits with `-` or `:` between them.
        address: String,
    },
}

/// Why [`DvGatewayRecoveryOperation::run`] failed.
///
/// Nothing was written unless a variant says otherwise.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum DvGatewayRecoveryError {
    /// The run was cancelled in time.
    #[error("turning DV Gateway off was cancelled; no setting was changed")]
    Cancelled,
    /// The object was used before. Make a new one.
    #[error("the object was used before; make a new one")]
    OperationAlreadyRun,
    /// The Bluetooth address has the wrong form.
    #[error("{address} is not a Bluetooth address, which has six pairs of hexadecimal digits")]
    InvalidBluetoothAddress {
        /// Address that was given.
        address: String,
    },
    /// There is no Bluetooth connection on this system: only on a Mac.
    #[error("Bluetooth to the radio works only on a Mac")]
    UnsupportedPlatform,
    /// Bluetooth could not be opened, or no device is paired.
    #[error("could not open Bluetooth to the radio: {detail}")]
    BluetoothUnavailable {
        /// What went wrong.
        detail: String,
    },
    /// The given serial number has the wrong form.
    #[error("the given serial number is not valid: {detail}")]
    InvalidExpectedRadioSerial {
        /// What is wrong.
        detail: String,
    },
    /// The radio did not tell its model, firmware or serial number, or none of the
    /// paired devices has the given serial number.
    #[error("could not find the radio: {detail}")]
    BluetoothIdentityUnavailable {
        /// What went wrong.
        detail: String,
    },
    /// It is another radio.
    #[error(
        "the Bluetooth radio has serial number {actual}, not {expected}; no setting was changed"
    )]
    RadioIdentityMismatch {
        /// Serial number that was given.
        expected: String,
        /// Serial number of the radio.
        actual: String,
    },
    /// Azimuth does not work with the firmware of the radio.
    #[error("{firmware}; no setting was changed")]
    UnsupportedFirmware {
        /// The firmware.
        firmware: UnsupportedFirmware,
    },
    /// The radio took no commands, or the exchange failed before a write.
    #[error("could not turn Menu 650 (DV Gateway) off; no setting was changed: {detail}")]
    NoSettingChanged {
        /// What went wrong.
        detail: String,
    },
    /// A write failed. Menu 650 can have changed. The radio takes commands again.
    #[error("Menu 650 can have changed: {detail}; look at Menu 650 before you try again")]
    RadioOperation {
        /// What went wrong.
        detail: String,
    },
    /// A write failed, and the programming mode could not be ended. Switch the
    /// radio off and on, and look at Menu 650.
    #[error(
        "Menu 650 can have changed: {detail}; switch the radio off and on and look at Menu 650 before you try again"
    )]
    OutcomeUncertain {
        /// What went wrong.
        detail: String,
    },
    /// Everything went well, but Bluetooth could not be closed.
    #[error("DV Gateway is off, but closing the connection failed: {detail}")]
    CompletedButReleaseFailed {
        /// The result.
        outcome: DvGatewayRecoveryOutcome,
        /// Why Bluetooth could not be closed.
        detail: String,
    },
    /// The run failed, and Bluetooth could not be closed.
    #[error("{operation}; closing the connection failed too: {release_detail}")]
    OperationAndReleaseFailed {
        /// Why the run failed.
        #[source]
        operation: RecoveryOperationFailure,
        /// Why Bluetooth could not be closed.
        release_detail: String,
    },
}

/// Turns DV Gateway mode off over Bluetooth, when USB speaks MMDVM. An object
/// runs once.
#[derive(uniffi::Object)]
pub struct DvGatewayRecoveryOperation {
    expected_radio_serial_number: SerialNumber,
    bluetooth_address: Option<String>,
    cancellation: RecoveryCancellation,
    run_once: RunOnce,
}

impl std::fmt::Debug for DvGatewayRecoveryOperation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DvGatewayRecoveryOperation")
            .field(
                "expected_radio_serial_number",
                &self.expected_radio_serial_number,
            )
            .field("bluetooth_address", &self.bluetooth_address)
            .field("run_once", &self.run_once)
            .finish_non_exhaustive()
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl DvGatewayRecoveryOperation {
    /// Make an operation for the radio with this serial number.
    ///
    /// `bluetooth_selector` names its Bluetooth address. `None` asks the paired
    /// devices one after the other for their serial number: at most eight devices,
    /// and no longer than 100 seconds.
    ///
    /// # Errors
    ///
    /// Returns [`DvGatewayRecoveryError::InvalidBluetoothAddress`] or
    /// [`DvGatewayRecoveryError::InvalidExpectedRadioSerial`] if an argument has
    /// the wrong form.
    #[uniffi::constructor]
    pub fn new(
        expected_radio_serial_number: String,
        bluetooth_selector: Option<BluetoothRecoverySelector>,
    ) -> Result<Arc<Self>, DvGatewayRecoveryError> {
        let expected_radio_serial_number = SerialNumber::try_from(expected_radio_serial_number)
            .map_err(|error| DvGatewayRecoveryError::InvalidExpectedRadioSerial {
                detail: error.to_string(),
            })?;
        let bluetooth_address = bluetooth_selector
            .map(|selector| match selector {
                BluetoothRecoverySelector::ExactAddress { address } => {
                    canonicalize_bluetooth_address(&address)
                        .ok_or(DvGatewayRecoveryError::InvalidBluetoothAddress { address })
                }
            })
            .transpose()?;
        Ok(Arc::new(Self {
            expected_radio_serial_number,
            bluetooth_address,
            cancellation: RecoveryCancellation::default(),
            run_once: RunOnce::default(),
        }))
    }

    /// Cancel [`Self::run`] unless the radio is in programming mode already.
    ///
    /// The run then finishes and returns its result.
    pub fn cancel(&self) {
        self.cancellation.request();
    }

    /// Turn Menu 650 off if it is on.
    ///
    /// Close the USB connection first. The call opens Bluetooth, ends packet mode,
    /// checks model, firmware and serial number, and closes Bluetooth at the end.
    /// Wait for the restart of the radio before you open USB again.
    ///
    /// # Errors
    ///
    /// Returns [`DvGatewayRecoveryError`], which says whether Menu 650 can have
    /// changed.
    pub async fn run(self: Arc<Self>) -> Result<DvGatewayRecoveryOutcome, DvGatewayRecoveryError> {
        if !self.run_once.begin() {
            return Err(DvGatewayRecoveryError::OperationAlreadyRun);
        }
        self.cancellation.check()?;

        #[cfg(target_os = "macos")]
        {
            disable_dv_gateway_mode_via_bluetooth(
                &self.expected_radio_serial_number,
                self.bluetooth_address.clone(),
                &self.cancellation,
            )
            .await
        }

        #[cfg(not(target_os = "macos"))]
        {
            std::future::ready(Err(DvGatewayRecoveryError::UnsupportedPlatform)).await
        }
    }
}

#[cfg(target_os = "macos")]
async fn disable_dv_gateway_mode_via_bluetooth(
    expected_serial: &SerialNumber,
    bluetooth_address: Option<String>,
    cancellation: &RecoveryCancellation,
) -> Result<DvGatewayRecoveryOutcome, DvGatewayRecoveryError> {
    cancellation.check()?;
    let helper_executable = bundled_bluetooth_helper_executable()?;
    let selection = open_selected_bluetooth_transport(
        helper_executable,
        bluetooth_address,
        expected_serial,
        cancellation,
    )
    .await?;

    // Another program can have left this interface in KISS or MMDVM mode.
    let connection = Radio::connect_with_tnc_exit(selection.transport);
    tokio::pin!(connection);
    let connected = tokio::select! {
        biased;
        () = cancellation.cancelled() => None,
        result = &mut connection => Some(result),
    };
    let Some(connected) = connected else {
        return Err(DvGatewayRecoveryError::Cancelled);
    };
    let radio = connected.map_err(|error| DvGatewayRecoveryError::NoSettingChanged {
        detail: error.to_string(),
    })?;
    disable_dv_gateway_over_bluetooth(radio, expected_serial, cancellation).await
}

#[cfg(any(target_os = "macos", test))]
async fn disable_dv_gateway_over_bluetooth<T: Transport>(
    mut radio: Radio<T>,
    expected_serial: &SerialNumber,
    cancellation: &RecoveryCancellation,
) -> Result<DvGatewayRecoveryOutcome, DvGatewayRecoveryError> {
    let result =
        disable_dv_gateway_over_bluetooth_inner(&mut radio, expected_serial, cancellation).await;
    let release = radio.disconnect().await;
    match (result, release) {
        (result, Ok(())) => result,
        (Ok(outcome), Err(error)) => Err(DvGatewayRecoveryError::CompletedButReleaseFailed {
            outcome,
            detail: error.to_string(),
        }),
        (Err(error), Err(release)) => Err(bluetooth_recovery_release_failure(error, &release)),
    }
}

#[cfg(any(target_os = "macos", test))]
async fn disable_dv_gateway_over_bluetooth_inner<T: Transport>(
    radio: &mut Radio<T>,
    expected_serial: &SerialNumber,
    cancellation: &RecoveryCancellation,
) -> Result<DvGatewayRecoveryOutcome, DvGatewayRecoveryError> {
    check_radio(radio, expected_serial, cancellation).await?;

    // From here on a cancellation has no effect: programming mode must not be
    // left in the middle of an exchange.
    cancellation.begin_mcp_operation()?;
    let update = match radio.disable_dv_gateway_detached().await {
        Ok(update) => update,
        Err(error) => return Err(end_failed_exchange(radio, &error).await.into()),
    };

    Ok(update.into())
}

#[cfg(any(target_os = "macos", test))]
fn bluetooth_recovery_release_failure(
    error: DvGatewayRecoveryError,
    release: &RadioError,
) -> DvGatewayRecoveryError {
    let operation = match error {
        DvGatewayRecoveryError::Cancelled => RecoveryOperationFailure::Cancelled,
        DvGatewayRecoveryError::OperationAlreadyRun => {
            RecoveryOperationFailure::OperationAlreadyRun
        }
        DvGatewayRecoveryError::InvalidBluetoothAddress { address } => {
            RecoveryOperationFailure::InvalidBluetoothAddress { address }
        }
        DvGatewayRecoveryError::UnsupportedPlatform => {
            RecoveryOperationFailure::UnsupportedPlatform
        }
        DvGatewayRecoveryError::BluetoothUnavailable { detail } => {
            RecoveryOperationFailure::BluetoothUnavailable { detail }
        }
        DvGatewayRecoveryError::InvalidExpectedRadioSerial { detail } => {
            RecoveryOperationFailure::InvalidExpectedRadioSerial { detail }
        }
        DvGatewayRecoveryError::BluetoothIdentityUnavailable { detail } => {
            RecoveryOperationFailure::CatIdentityUnavailable { detail }
        }
        DvGatewayRecoveryError::RadioIdentityMismatch { expected, actual } => {
            RecoveryOperationFailure::RadioIdentityMismatch { expected, actual }
        }
        DvGatewayRecoveryError::UnsupportedFirmware { firmware } => {
            RecoveryOperationFailure::UnsupportedFirmware { firmware }
        }
        DvGatewayRecoveryError::NoSettingChanged { detail } => {
            RecoveryOperationFailure::NoSettingChanged { detail }
        }
        DvGatewayRecoveryError::RadioOperation { detail } => {
            RecoveryOperationFailure::RadioOperation { detail }
        }
        DvGatewayRecoveryError::OutcomeUncertain { detail } => {
            RecoveryOperationFailure::OutcomeUncertain { detail }
        }
        DvGatewayRecoveryError::CompletedButReleaseFailed { outcome, detail } => {
            return DvGatewayRecoveryError::CompletedButReleaseFailed {
                outcome,
                detail: close_failed_too(&detail, release),
            };
        }
        DvGatewayRecoveryError::OperationAndReleaseFailed {
            operation,
            release_detail,
        } => {
            return DvGatewayRecoveryError::OperationAndReleaseFailed {
                operation,
                release_detail: close_failed_too(&release_detail, release),
            };
        }
    };
    DvGatewayRecoveryError::OperationAndReleaseFailed {
        operation,
        release_detail: release.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use kenwood_thd75::{
        protocol::programming,
        protocol::programming::{McpPage, WritableMcpPage},
    };
    use kenwood_transport::MockTransport;

    use crate::script::{EndsAt, SharedScript};
    use crate::transport::ByteTransportError;

    const GATEWAY_INTERFACE_PAGE: u16 = 0x10;
    const GATEWAY_INTERFACE_BYTE: usize = 0x93;
    const KISS_INTERFACE_BYTE: usize = 0x90;
    const TNC_DATA_BAND_PAGE: u16 = 0x12;
    const TNC_DATA_BAND_BYTE: usize = 0x0B;
    const GATEWAY_MODE_PAGE: u16 = 0x1C;
    const GATEWAY_MODE_BYTE: usize = 0xA0;

    #[derive(Debug)]
    struct ClosingTransport {
        script: MockTransport,
        closes: Arc<std::sync::atomic::AtomicUsize>,
        fail_close: bool,
    }

    impl Transport for ClosingTransport {
        async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
            self.script.write(bytes).await
        }
        async fn read(&mut self, bytes: &mut [u8]) -> Result<usize, TransportError> {
            self.script.read(bytes).await
        }
        async fn close(&mut self) -> Result<(), TransportError> {
            self.script.assert_complete();
            let _previous = self.closes.fetch_add(1, Ordering::AcqRel);
            if self.fail_close {
                Err(TransportError::Disconnected(std::io::Error::other(
                    "injected close failure",
                )))
            } else {
                self.script.close().await
            }
        }
        async fn reopen(&mut self) -> Result<(), TransportError> {
            self.script.reopen().await
        }
    }

    fn closing_radio(
        script: MockTransport,
        fail_close: bool,
    ) -> (Radio<ClosingTransport>, Arc<std::sync::atomic::AtomicUsize>) {
        let closes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let radio = Radio::new(ClosingTransport {
            script,
            closes: Arc::clone(&closes),
            fail_close,
        });
        (radio, closes)
    }

    #[test]
    fn the_search_goes_on_after_a_device_that_does_not_open()
    -> Result<(), Box<dyn std::error::Error>> {
        use kenwood_transport::error::BluetoothOpenStage;

        for stage in [
            BluetoothOpenStage::ContextAllocation,
            BluetoothOpenStage::SdpStart,
            BluetoothOpenStage::ConnectDeadline,
            BluetoothOpenStage::SdpCompletion,
            BluetoothOpenStage::SdpDeadline,
            BluetoothOpenStage::RfcommStart,
            BluetoothOpenStage::RfcommCompletion,
            BluetoothOpenStage::RfcommDeadline,
            BluetoothOpenStage::RfcommEndpoint,
        ] {
            let candidates = [Err(TransportError::BluetoothOpen { stage }), Ok(42)];
            let mut attempted = 0;
            let selected = candidates
                .into_iter()
                .find_map(|result| {
                    attempted += 1;
                    fixed_channel_open_result(result).transpose()
                })
                .transpose()?;
            assert_eq!(selected, Some(42), "continue after {stage}");
            assert_eq!(attempted, 2, "consume each candidate once after {stage}");
        }
        assert!(
            fixed_channel_open_result::<()>(Err(TransportError::NotFound))?.is_none(),
            "an absent paired candidate remains unavailable"
        );
        Ok(())
    }

    #[test]
    fn the_search_ends_after_a_failure_of_the_helper() {
        use kenwood_transport::error::{BluetoothCloseFailure, BluetoothOpenStage};

        let terminal_errors = [
            TransportError::BluetoothOpen {
                stage: BluetoothOpenStage::ServiceResolution,
            },
            TransportError::BluetoothDeviceNameAmbiguous,
            TransportError::BluetoothHelper {
                context: "launching the selected helper".to_owned(),
                source: std::io::Error::other("scripted helper launch failure"),
            },
            TransportError::BluetoothHelper {
                context: "validating readiness framing".to_owned(),
                source: std::io::Error::other("scripted framing failure"),
            },
            TransportError::BluetoothClose {
                failure: BluetoothCloseFailure::ChannelUnconfirmed,
            },
            TransportError::BluetoothClose {
                failure: BluetoothCloseFailure::HelperExited { code: Some(89) },
            },
            TransportError::BluetoothClose {
                failure: BluetoothCloseFailure::ForcedTermination,
            },
            TransportError::BluetoothClose {
                failure: BluetoothCloseFailure::ReapPending,
            },
        ];
        for error in terminal_errors {
            let expected_detail = transport_error_detail(&error);
            let result = fixed_channel_open_result::<()>(Err(error));
            assert!(
                matches!(result, Err(DvGatewayRecoveryError::BluetoothUnavailable { detail }) if detail == expected_detail),
                "retain terminal failure and its causes: {expected_detail}"
            );
        }
        assert!(
            matches!(
                fixed_channel_open_result::<()>(Err(TransportError::BluetoothOpenInterrupted)),
                Err(DvGatewayRecoveryError::Cancelled)
            ),
            "cancellation never becomes an unavailable candidate"
        );
    }

    #[test]
    fn an_opened_device_is_passed_on() -> Result<(), Box<dyn std::error::Error>> {
        let owner = Box::new(42);
        let original = std::ptr::from_ref(owner.as_ref());
        let admitted = fixed_channel_open_result(Ok(owner))?.ok_or("successful owner lost")?;
        assert_eq!(
            std::ptr::from_ref(admitted.as_ref()),
            original,
            "classification hands off the exact owner"
        );
        Ok(())
    }

    #[derive(Debug)]
    struct UnusedByteTransport;

    #[async_trait::async_trait]
    impl ByteTransport for UnusedByteTransport {
        fn connection(&self) -> crate::RadioConnection {
            crate::RadioConnection::Unknown
        }

        async fn write(&self, _bytes: Vec<u8>) -> Result<(), ByteTransportError> {
            Err(ByteTransportError::Platform {
                message: "unused test transport was written".to_owned(),
            })
        }

        async fn read(&self, _max_length: u32) -> Result<Vec<u8>, ByteTransportError> {
            Err(ByteTransportError::Platform {
                message: "unused test transport was read".to_owned(),
            })
        }

        async fn close(&self) -> Result<(), ByteTransportError> {
            Ok(())
        }

        async fn reopen(&self) -> Result<(), ByteTransportError> {
            Err(ByteTransportError::Platform {
                message: "unused test transport was reopened".to_owned(),
            })
        }

        fn set_baud_rate(&self, _baud: u32) -> Result<(), ByteTransportError> {
            Ok(())
        }
    }

    fn mcp_read_response(page: u16, data: &[u8; programming::PAGE_SIZE]) -> Vec<u8> {
        let [high, low] = page.to_be_bytes();
        let mut response = vec![b'W', high, low, 0, 0];
        response.extend_from_slice(data);
        response
    }

    fn expect_mcp_page_read(
        transport: &mut MockTransport,
        page: McpPage,
        data: &[u8; programming::PAGE_SIZE],
    ) {
        transport.expect(
            &programming::build_read_command(page),
            mcp_read_response(page.as_raw(), data),
        );
        transport.expect(&[programming::ACK], &[programming::ACK]);
    }

    fn expect_gateway_disable_update(
        transport: &mut MockTransport,
    ) -> Result<(), Box<dyn std::error::Error>> {
        transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        let page = McpPage::new(GATEWAY_MODE_PAGE)?;
        let mut before = [0_u8; programming::PAGE_SIZE];
        before[GATEWAY_MODE_BYTE] = 1;
        let after = [0_u8; programming::PAGE_SIZE];
        expect_mcp_page_read(transport, page, &before);
        let write =
            programming::build_write_command(WritableMcpPage::new(GATEWAY_MODE_PAGE)?, &after);
        transport.expect(&write, &[programming::ACK]);
        expect_mcp_page_read(transport, page, &after);
        transport.expect(&[programming::EXIT], &[programming::ACK]);
        Ok(())
    }

    #[tokio::test]
    async fn turning_off_over_cat_reports_the_result_and_a_failed_close()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut script = MockTransport::new();
        script.expect(b"ID\r", b"ID TH-D75\r");
        script.expect(b"FV\r", b"FV 1.03.AZM\r");
        script.expect(b"AE\r", b"AE SYN00001,K01\r");
        expect_gateway_disable_update(&mut script)?;
        let (radio, closes) = closing_radio(script, true);
        let expected = SerialNumber::new("SYN00001")?;
        let result =
            disable_dv_gateway_over_cat(radio, &expected, &RecoveryCancellation::default()).await;
        assert_eq!(closes.load(Ordering::Acquire), 1);
        assert!(
            matches!(result, Err(DvGatewayCatDisableError::CompletedButReleaseFailed {
            result: DvGatewayCatDisableResult { outcome: DvGatewayRecoveryOutcome::ChangedRadioRebooting, ref radio_serial_number }, ..
        }) if radio_serial_number == "SYN00001"),
            "{result:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn turning_off_over_bluetooth_reports_the_result_and_a_failed_close()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut script = MockTransport::new();
        script.expect(b"ID\r", b"ID TH-D75\r");
        script.expect(b"FV\r", b"FV 1.03.AZM\r");
        script.expect(b"AE\r", b"AE SYN00001,K01\r");
        expect_gateway_disable_update(&mut script)?;
        let (radio, closes) = closing_radio(script, true);
        let expected = SerialNumber::new("SYN00001")?;
        let result =
            disable_dv_gateway_over_bluetooth(radio, &expected, &RecoveryCancellation::default())
                .await;
        assert_eq!(closes.load(Ordering::Acquire), 1);
        assert!(
            matches!(
                result,
                Err(DvGatewayRecoveryError::CompletedButReleaseFailed {
                    outcome: DvGatewayRecoveryOutcome::ChangedRadioRebooting,
                    ..
                })
            ),
            "{result:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn routing_reports_the_result_and_a_failed_close()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut script = MockTransport::new();
        script.expect(b"ID\r", b"ID TH-D75\r");
        script.expect(b"FV\r", b"FV 1.03.AZM\r");
        script.expect(b"AE\r", b"AE SYN00001,K01\r");
        script.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        let interface_page = McpPage::new(GATEWAY_INTERFACE_PAGE)?;
        let mut before = [0_u8; programming::PAGE_SIZE];
        before[GATEWAY_INTERFACE_BYTE] = u8::from(PcOutputInterface::Bluetooth);
        let after = [0_u8; programming::PAGE_SIZE];
        let mode_page = McpPage::new(GATEWAY_MODE_PAGE)?;
        let mut mode = [0_u8; programming::PAGE_SIZE];
        mode[GATEWAY_MODE_BYTE] = 1;
        expect_mcp_page_read(&mut script, interface_page, &before);
        expect_mcp_page_read(&mut script, mode_page, &mode);
        let write =
            programming::build_write_command(WritableMcpPage::new(GATEWAY_INTERFACE_PAGE)?, &after);
        script.expect(&write, &[programming::ACK]);
        expect_mcp_page_read(&mut script, interface_page, &after);
        script.expect(&[programming::EXIT], &[programming::ACK]);
        let (radio, closes) = closing_radio(script, true);
        let expected = SerialNumber::new("SYN00001")?;
        let cancellation = RecoveryCancellation::default();
        let result = route_dv_gateway_to_usb(radio, &expected, &cancellation).await;
        assert_eq!(closes.load(Ordering::Acquire), 1);
        assert!(
            matches!(
                result,
                Err(DvGatewayUsbRoutingError::CompletedButReleaseFailed {
                    outcome: DvGatewayUsbRoutingOutcome::ChangedRadioRebooting,
                    ..
                })
            ),
            "{result:?}"
        );
        Ok(())
    }

    #[test]
    fn turning_off_tells_whether_the_radio_restarts() {
        assert_eq!(
            DvGatewayRecoveryOutcome::from(DetachedMcpPageUpdate::ChangedRadioRebooting),
            DvGatewayRecoveryOutcome::ChangedRadioRebooting
        );
        assert_eq!(
            DvGatewayRecoveryOutcome::from(DetachedMcpPageUpdate::UnchangedCatReady),
            DvGatewayRecoveryOutcome::AlreadyOffCatReady
        );
    }

    const STILL_PROGRAMMING: &str = "the radio can still be in programming mode";

    /// The operations that change a menu in programming mode.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Operation {
        OffOverCat,
        OffForAprs,
        OffOverBluetooth,
        Routing,
    }

    /// How the radio fails in the exchange.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Fault {
        /// It refuses programming mode.
        RefusedEntry,
        /// Its answer to the start of programming mode says nothing.
        UnclearEntry,
        /// It sends another page than the one that was asked for.
        OtherPage,
        /// It confirms a write, but the page keeps its old bytes.
        LostWrite,
        /// It does not confirm a write.
        RefusedWrite,
    }

    impl Operation {
        const ALL: [Self; 4] = [
            Self::OffOverCat,
            Self::OffForAprs,
            Self::OffOverBluetooth,
            Self::Routing,
        ];

        /// The pages that it reads, in this order.
        const fn pages(self) -> &'static [u16] {
            match self {
                Self::OffOverCat | Self::OffOverBluetooth => &[GATEWAY_MODE_PAGE],
                Self::OffForAprs => &[
                    GATEWAY_INTERFACE_PAGE,
                    TNC_DATA_BAND_PAGE,
                    GATEWAY_MODE_PAGE,
                ],
                Self::Routing => &[GATEWAY_INTERFACE_PAGE, GATEWAY_MODE_PAGE],
            }
        }

        /// Script a radio in DV Gateway mode over Bluetooth, which then has
        /// `fault`.
        fn script(self, fault: Fault) -> Result<MockTransport, Box<dyn std::error::Error>> {
            let mut script = MockTransport::new();
            script.expect(b"ID\r", b"ID TH-D75\r");
            script.expect(b"FV\r", b"FV 1.03.AZM\r");
            script.expect(b"AE\r", b"AE SYN00001,K01\r");
            let entry: &[u8] = match fault {
                Fault::RefusedEntry => b"N\r",
                Fault::UnclearEntry => b"0X\r",
                _ => programming::ENTER_RESPONSE,
            };
            script.expect(programming::ENTER_PROGRAMMING, entry);
            if entry != programming::ENTER_RESPONSE {
                // The radio is silent now. Without that, `N` is no refusal.
                script.pend_when_empty();
                return Ok(script);
            }

            let stored = |page: u16| {
                let mut data = [0_u8; programming::PAGE_SIZE];
                if page == GATEWAY_INTERFACE_PAGE {
                    data[GATEWAY_INTERFACE_BYTE] = u8::from(PcOutputInterface::Bluetooth);
                } else if page == GATEWAY_MODE_PAGE {
                    data[GATEWAY_MODE_BYTE] = 1;
                }
                data
            };
            if fault == Fault::OtherPage {
                let asked = *self.pages().first().ok_or("no page")?;
                let other = McpPage::new(asked + 1)?;
                for _attempt in 0..2 {
                    script.expect(
                        &programming::build_read_command(McpPage::new(asked)?),
                        mcp_read_response(other.as_raw(), &stored(other.as_raw())),
                    );
                    script.expect(&[programming::ACK], &[programming::ACK]);
                }
            } else {
                for &page in self.pages() {
                    expect_mcp_page_read(&mut script, McpPage::new(page)?, &stored(page));
                }
                let written = if self == Self::Routing {
                    GATEWAY_INTERFACE_PAGE
                } else {
                    GATEWAY_MODE_PAGE
                };
                let write = programming::build_write_command(
                    WritableMcpPage::new(written)?,
                    &[0_u8; programming::PAGE_SIZE],
                );
                if fault == Fault::RefusedWrite {
                    script.expect(&write, b"\x15");
                    return Ok(script);
                }
                script.expect(&write, &[programming::ACK]);
                expect_mcp_page_read(&mut script, McpPage::new(written)?, &stored(written));
            }
            // The exchange was completed, so the radio leaves programming mode and
            // answers CAT commands again.
            script.expect(&[programming::EXIT], &[programming::ACK]);
            script.expect(b"ID\r", b"ID TH-D75\r");
            script.expect(b"AE\r", b"AE SYN00001,K01\r");
            Ok(script)
        }

        /// Run it, and return its error as text. The four errors have the same
        /// names for the same outcome.
        async fn error<T: Transport>(
            self,
            radio: Radio<T>,
            cancellation: &RecoveryCancellation,
        ) -> Result<String, Box<dyn std::error::Error>> {
            let serial_number = SerialNumber::new("SYN00001")?;
            let error = match self {
                Self::OffOverCat => {
                    disable_dv_gateway_over_cat(radio, &serial_number, cancellation)
                        .await
                        .err()
                        .map(|error| format!("{error:?}"))
                }
                Self::OffForAprs => recover_aprs_current_mode_over_cat(
                    radio,
                    &serial_number,
                    AprsKissInterface::Usb,
                    cancellation,
                )
                .await
                .err()
                .map(|error| format!("{error:?}")),
                Self::OffOverBluetooth => {
                    disable_dv_gateway_over_bluetooth(radio, &serial_number, cancellation)
                        .await
                        .err()
                        .map(|error| format!("{error:?}"))
                }
                Self::Routing => route_dv_gateway_to_usb(radio, &serial_number, cancellation)
                    .await
                    .err()
                    .map(|error| format!("{error:?}")),
            };
            Ok(error.ok_or("the operation succeeded")?)
        }
    }

    #[tokio::test]
    async fn only_the_given_radio_with_the_firmware_of_azimuth_changes()
    -> Result<(), Box<dyn std::error::Error>> {
        const AZIMUTH: &str = "FV 1.03.AZM\r";
        const GIVEN: &str = "AE SYN00001,K01\r";
        const OTHER: &str = "AE SYN00002,K01\r";
        const MISMATCH: &str =
            r#"RadioIdentityMismatch { expected: "SYN00001", actual: "SYN00002" }"#;
        for (firmware, serial_number, variant, text) in [
            (
                "FV 1.03\r",
                GIVEN,
                r#"UnsupportedFirmware { actual: "1.03", required: "1.03.AZM" }"#,
                "firmware 1.03, and Azimuth works only with 1.03.AZM",
            ),
            (
                "FV 1.03.000\r",
                GIVEN,
                r#"UnsupportedFirmware { actual: "1.03.000", required: "1.03.AZM" }"#,
                "firmware 1.03.000, and Azimuth works only with 1.03.AZM",
            ),
            (
                "FV 1.04\r",
                GIVEN,
                r#"UnsupportedFirmware { actual: "1.04", required: "1.03.AZM" }"#,
                "firmware 1.04, and Azimuth works only with 1.03.AZM",
            ),
            (AZIMUTH, OTHER, MISMATCH, "SYN00002, not SYN00001"),
            // It has to be another radio, not this one with another firmware.
            ("FV 1.03\r", OTHER, MISMATCH, "SYN00002, not SYN00001"),
            (
                AZIMUTH,
                "AE NOT-A-SERIAL,K01\r",
                r#"IdentityUnavailable { detail: "could not read the serial number"#,
                "could not read the serial number",
            ),
        ] {
            for operation in Operation::ALL {
                for fail_close in [false, true] {
                    // The radio takes only the questions. Any other byte, such as the
                    // start of programming mode, would give another error.
                    let mut script = MockTransport::new();
                    script.expect(b"ID\r", b"ID TH-D75\r");
                    script.expect(b"FV\r", firmware.as_bytes());
                    script.expect(b"AE\r", serial_number.as_bytes());
                    let (radio, closes) = closing_radio(script, fail_close);

                    let error = operation
                        .error(radio, &RecoveryCancellation::default())
                        .await?;

                    let context = format!("{operation:?} after {firmware:?}, {serial_number:?}");
                    assert_eq!(closes.load(Ordering::Acquire), 1, "{context}: closed");
                    // The APRS operation has both reasons in one text.
                    let expected = if fail_close && operation == Operation::OffForAprs {
                        text
                    } else {
                        variant
                    };
                    assert!(error.contains(expected), "{context}: {error}");
                    assert_eq!(
                        error.contains("connection lost"),
                        fail_close,
                        "{context}: tells whether the connection was closed: {error}"
                    );
                }
            }
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancellation_ends_the_questions_at_once() -> Result<(), Box<dyn std::error::Error>> {
        let moment = std::time::Duration::from_secs(1);
        for operation in Operation::ALL {
            let mut silent = MockTransport::new();
            silent.expect(b"ID\r", b"");
            silent.pend_when_empty();
            let cancellation = RecoveryCancellation::default();
            let start = tokio::time::Instant::now();
            let (error, ()) =
                tokio::join!(operation.error(Radio::new(silent), &cancellation), async {
                    tokio::time::sleep(moment).await;
                    cancellation.request();
                });
            assert_eq!(error?, "Cancelled", "{operation:?}");
            assert_eq!(start.elapsed(), moment, "{operation:?} ends at once");
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_error_tells_whether_a_setting_can_have_changed()
    -> Result<(), Box<dyn std::error::Error>> {
        for operation in Operation::ALL {
            for (fault, variant, ended) in [
                (Fault::RefusedEntry, "NoSettingChanged", true),
                (Fault::UnclearEntry, "NoSettingChanged", false),
                (Fault::OtherPage, "NoSettingChanged", true),
                (Fault::LostWrite, "RadioOperation", true),
                (Fault::RefusedWrite, "OutcomeUncertain", false),
            ] {
                let radio = Radio::new(operation.script(fault)?);
                let error = operation
                    .error(radio, &RecoveryCancellation::default())
                    .await?;
                assert!(
                    error.starts_with(variant),
                    "{operation:?} after {fault:?} is {variant}: {error}"
                );
                assert_eq!(
                    error.contains(STILL_PROGRAMMING),
                    !ended,
                    "{operation:?} after {fault:?} tells whether the mode has ended: {error}"
                );
                assert_eq!(
                    error.contains(LEAVE_PROGRAMMING),
                    !ended && variant == "NoSettingChanged",
                    "{operation:?} after {fault:?} tells once what to do: {error}"
                );
                assert_eq!(
                    error.contains("the radio refused programming mode"),
                    fault == Fault::RefusedEntry,
                    "{operation:?} after {fault:?} tells a refusal: {error}"
                );
                assert!(
                    !error.contains("pages") && !error.contains("boundary"),
                    "{operation:?} after {fault:?} tells only the reason: {error}"
                );
            }
        }
        Ok(())
    }

    /// The app can have no more time before the exchange or during it.
    #[tokio::test(start_paused = true)]
    async fn an_operation_without_time_changes_nothing() -> Result<(), Box<dyn std::error::Error>> {
        let last_question = b"AE\r";
        let page = programming::build_read_command(McpPage::new(GATEWAY_MODE_PAGE)?);
        for operation in [Operation::OffOverCat, Operation::OffOverBluetooth] {
            for (command, begins) in [(&last_question[..], false), (&page[..], true)] {
                let mut script = MockTransport::new();
                script.expect(b"ID\r", b"ID TH-D75\r");
                script.expect(b"FV\r", b"FV 1.03.AZM\r");
                script.expect(b"AE\r", b"AE SYN00001,K01\r");
                if begins {
                    script.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
                    let mut stored = [0_u8; programming::PAGE_SIZE];
                    stored[GATEWAY_MODE_BYTE] = 1;
                    expect_mcp_page_read(&mut script, McpPage::new(GATEWAY_MODE_PAGE)?, &stored);
                    script.expect(&[programming::EXIT], &[programming::ACK]);
                    script.expect_reopen(Ok(()));
                    script.expect(b"ID\r", b"ID TH-D75\r");
                    script.expect(b"AE\r", b"AE SYN00001,K01\r");
                }
                let connection = SharedScript::new(script);
                let radio = EndsAt::radio(connection.clone(), command);

                let error = operation
                    .error(radio, &RecoveryCancellation::default())
                    .await?;

                let expected = format!("NoSettingChanged {{ detail: \"{NO_TIME}\" }}");
                assert_eq!(error, expected, "{operation:?}, in the exchange: {begins}");
                // The end of programming mode closes it too, and opens it again.
                let closes = 1 + usize::from(begins);
                assert_eq!(connection.finish().await, closes, "closed at the end");
            }
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_error_keeps_its_outcome_if_the_connection_does_not_close()
    -> Result<(), Box<dyn std::error::Error>> {
        for operation in Operation::ALL {
            for (fault, variant) in [
                (Fault::RefusedEntry, "NoSettingChanged"),
                (Fault::UnclearEntry, "NoSettingChanged"),
                (Fault::RefusedWrite, "OutcomeUncertain"),
            ] {
                let (radio, _closes) = closing_radio(operation.script(fault)?, true);
                let error = operation
                    .error(radio, &RecoveryCancellation::default())
                    .await?;
                let (start, end) = if operation == Operation::OffForAprs {
                    (variant.to_owned(), "closing the connection failed too")
                } else {
                    (
                        format!("OperationAndReleaseFailed {{ operation: {variant}"),
                        "release_detail",
                    )
                };
                assert!(
                    error.starts_with(&start) && error.contains(end),
                    "{operation:?} after {fault:?}: {error}"
                );
                assert_eq!(
                    error.contains(STILL_PROGRAMMING),
                    fault != Fault::RefusedEntry,
                    "{operation:?} after {fault:?} tells whether the mode has ended: {error}"
                );
            }
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn programming_mode_has_ended_if_the_radio_takes_commands_again()
    -> Result<(), Box<dyn std::error::Error>> {
        for found_again in [true, false] {
            let mut script = MockTransport::new();
            script.expect(b"ID\r", b"ID TH-D75\r");
            script.expect(b"FV\r", b"FV 1.03.AZM\r");
            script.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
            // This does not confirm the end.
            script.expect(&[programming::EXIT], b"\x15");
            if found_again {
                script.expect_reopen(Ok(()));
                script.expect(b"ID\r", b"ID TH-D75\r");
            } else {
                script.expect_reopen(Err(TransportError::NotFound));
            }
            let mut radio = Radio::new(script);
            drop(radio.enter_mcp().await?);

            let end = end_programming(&mut radio).await;

            assert_eq!(end.is_ok(), found_again, "{end:?}");
        }
        Ok(())
    }

    #[test]
    fn routing_tells_whether_a_setting_was_changed() {
        assert_eq!(
            DvGatewayUsbRoutingOutcome::from(DetachedMcpPageUpdate::ChangedRadioRebooting),
            DvGatewayUsbRoutingOutcome::ChangedRadioRebooting
        );
        assert_eq!(
            DvGatewayUsbRoutingOutcome::from(DetachedMcpPageUpdate::UnchangedCatReady),
            DvGatewayUsbRoutingOutcome::AlreadyRouted
        );
    }

    #[tokio::test]
    async fn a_cancelled_routing_does_nothing_and_cannot_run_again()
    -> Result<(), Box<dyn std::error::Error>> {
        let transport = Arc::new(UnusedByteTransport);
        let operation = DvGatewayUsbRoutingOperation::new(transport, "SYN00001".to_owned())?;
        operation.cancel();

        let first = Arc::clone(&operation).run().await;
        assert!(matches!(first, Err(DvGatewayUsbRoutingError::Cancelled)));
        let second = Arc::clone(&operation).run().await;
        assert!(matches!(
            second,
            Err(DvGatewayUsbRoutingError::OperationAlreadyRun)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn routing_writes_only_menu_985_if_the_mode_is_on()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut transport = MockTransport::new();
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"FV\r", b"FV 1.03.AZM\r");
        transport.expect(b"AE\r", b"AE SYN00001,K01\r");
        transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let mut interface_before = [0_u8; programming::PAGE_SIZE];
        interface_before[GATEWAY_INTERFACE_BYTE] = u8::from(PcOutputInterface::Bluetooth);
        let mut interface_after = interface_before;
        interface_after[GATEWAY_INTERFACE_BYTE] = u8::from(PcOutputInterface::Usb);
        let mut mode = [0_u8; programming::PAGE_SIZE];
        mode[GATEWAY_MODE_BYTE] = 1;
        let interface_page = McpPage::new(GATEWAY_INTERFACE_PAGE)?;
        let mode_page = McpPage::new(GATEWAY_MODE_PAGE)?;
        expect_mcp_page_read(&mut transport, interface_page, &interface_before);
        expect_mcp_page_read(&mut transport, mode_page, &mode);
        let write = programming::build_write_command(
            WritableMcpPage::new(GATEWAY_INTERFACE_PAGE)?,
            &interface_after,
        );
        transport.expect(&write, &[programming::ACK]);
        expect_mcp_page_read(&mut transport, interface_page, &interface_after);
        transport.expect(&[programming::EXIT], &[programming::ACK]);

        let radio = Radio::new(transport);
        let expected = SerialNumber::new("SYN00001")?;
        let cancellation = RecoveryCancellation::default();

        let outcome = route_dv_gateway_to_usb(radio, &expected, &cancellation).await?;

        assert_eq!(outcome, DvGatewayUsbRoutingOutcome::ChangedRadioRebooting);
        assert_ne!(
            cancellation.state.load(Ordering::Acquire) & MCP_OPERATION_STARTED,
            0
        );
        Ok(())
    }

    #[tokio::test]
    async fn turning_off_over_cat_returns_the_serial_number()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut transport = MockTransport::new();
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"FV\r", b"FV 1.03.AZM\r");
        transport.expect(b"AE\r", b"AE SYN00001,K01\r");
        transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

        let mut mode_before = [0_u8; programming::PAGE_SIZE];
        mode_before[GATEWAY_MODE_BYTE] = 1;
        let mut mode_after = mode_before;
        mode_after[GATEWAY_MODE_BYTE] = 0;
        let mode_page = McpPage::new(GATEWAY_MODE_PAGE)?;
        expect_mcp_page_read(&mut transport, mode_page, &mode_before);
        let write =
            programming::build_write_command(WritableMcpPage::new(GATEWAY_MODE_PAGE)?, &mode_after);
        transport.expect(&write, &[programming::ACK]);
        expect_mcp_page_read(&mut transport, mode_page, &mode_after);
        transport.expect(&[programming::EXIT], &[programming::ACK]);

        let radio = Radio::new(transport);
        let cancellation = RecoveryCancellation::default();
        let expected_serial = SerialNumber::new("SYN00001")?;
        let result = disable_dv_gateway_over_cat(radio, &expected_serial, &cancellation).await?;

        assert_eq!(
            result,
            DvGatewayCatDisableResult {
                outcome: DvGatewayRecoveryOutcome::ChangedRadioRebooting,
                radio_serial_number: "SYN00001".to_owned(),
            }
        );
        assert_ne!(
            cancellation.state.load(Ordering::Acquire) & MCP_OPERATION_STARTED,
            0
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_recovery_with_another_kiss_interface_writes_nothing()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut transport = MockTransport::new();
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"FV\r", b"FV 1.03.AZM\r");
        transport.expect(b"AE\r", b"AE SYN00001,K01\r");
        transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        let interface_page = McpPage::new(GATEWAY_INTERFACE_PAGE)?;
        let mut interface = [0_u8; programming::PAGE_SIZE];
        interface[KISS_INTERFACE_BYTE] = u8::from(PcOutputInterface::Usb);
        expect_mcp_page_read(&mut transport, interface_page, &interface);
        let data_band_page = McpPage::new(TNC_DATA_BAND_PAGE)?;
        let mut data_band = [0_u8; programming::PAGE_SIZE];
        data_band[TNC_DATA_BAND_BYTE] = u8::from(kenwood_thd75::types::TncDataBand::A);
        expect_mcp_page_read(&mut transport, data_band_page, &data_band);
        let mode_page = McpPage::new(GATEWAY_MODE_PAGE)?;
        let mut mode = [0_u8; programming::PAGE_SIZE];
        mode[GATEWAY_MODE_BYTE] = 1;
        expect_mcp_page_read(&mut transport, mode_page, &mode);
        transport.expect(&[programming::EXIT], &[programming::ACK]);
        transport.expect_reopen(Ok(()));
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"AE\r", b"AE SYN00001,K01\r");

        let radio = Radio::new(transport);
        let cancellation = RecoveryCancellation::default();
        let expected_serial = SerialNumber::new("SYN00001")?;
        let result = recover_aprs_current_mode_over_cat(
            radio,
            &expected_serial,
            AprsKissInterface::Bluetooth,
            &cancellation,
        )
        .await;

        assert_eq!(
            result,
            Err(AprsCurrentModeRecoveryError::KissInterfaceMismatch {
                expected: 1,
                actual: 0,
            })
        );
        assert_ne!(
            cancellation.state.load(Ordering::Acquire) & MCP_OPERATION_STARTED,
            0,
            "the fresh Menu 983 read belongs inside the MCP gate"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_recovery_returns_interface_and_band() -> Result<(), Box<dyn std::error::Error>> {
        let mut transport = MockTransport::new();
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"FV\r", b"FV 1.03.AZM\r");
        transport.expect(b"AE\r", b"AE SYN00001,K01\r");
        transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        let interface_page = McpPage::new(GATEWAY_INTERFACE_PAGE)?;
        let mut interface = [0_u8; programming::PAGE_SIZE];
        interface[KISS_INTERFACE_BYTE] = u8::from(PcOutputInterface::Bluetooth);
        expect_mcp_page_read(&mut transport, interface_page, &interface);
        let data_band_page = McpPage::new(TNC_DATA_BAND_PAGE)?;
        let mut data_band = [0_u8; programming::PAGE_SIZE];
        data_band[TNC_DATA_BAND_BYTE] = u8::from(kenwood_thd75::types::TncDataBand::B);
        expect_mcp_page_read(&mut transport, data_band_page, &data_band);
        let mode_page = McpPage::new(GATEWAY_MODE_PAGE)?;
        let mut mode_before = [0_u8; programming::PAGE_SIZE];
        mode_before[GATEWAY_MODE_BYTE] = 1;
        let mut mode_after = mode_before;
        mode_after[GATEWAY_MODE_BYTE] = 0;
        expect_mcp_page_read(&mut transport, mode_page, &mode_before);
        let write =
            programming::build_write_command(WritableMcpPage::new(GATEWAY_MODE_PAGE)?, &mode_after);
        transport.expect(&write, &[programming::ACK]);
        expect_mcp_page_read(&mut transport, mode_page, &mode_after);
        transport.expect(&[programming::EXIT], &[programming::ACK]);

        let radio = Radio::new(transport);
        let cancellation = RecoveryCancellation::default();
        let expected_serial = SerialNumber::new("SYN00001")?;
        let result = recover_aprs_current_mode_over_cat(
            radio,
            &expected_serial,
            AprsKissInterface::Bluetooth,
            &cancellation,
        )
        .await?;

        assert_eq!(
            result,
            AprsCurrentModeRecoveryResult {
                outcome: DvGatewayRecoveryOutcome::ChangedRadioRebooting,
                radio_serial_number: "SYN00001".to_owned(),
                kiss_interface_raw_value: 1,
                data_band: TncDataBand::B,
            }
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_recovery_without_a_valid_band_writes_nothing()
    -> Result<(), Box<dyn std::error::Error>> {
        for invalid_band in [2_u8, 3_u8] {
            let mut transport = MockTransport::new();
            transport.expect(b"ID\r", b"ID TH-D75\r");
            transport.expect(b"FV\r", b"FV 1.03.AZM\r");
            transport.expect(b"AE\r", b"AE SYN00001,K01\r");
            transport.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);

            let interface_page = McpPage::new(GATEWAY_INTERFACE_PAGE)?;
            let mut interface = [0_u8; programming::PAGE_SIZE];
            interface[KISS_INTERFACE_BYTE] = u8::from(PcOutputInterface::Bluetooth);
            expect_mcp_page_read(&mut transport, interface_page, &interface);

            let data_band_page = McpPage::new(TNC_DATA_BAND_PAGE)?;
            let mut data_band = [0_u8; programming::PAGE_SIZE];
            data_band[TNC_DATA_BAND_BYTE] = invalid_band;
            expect_mcp_page_read(&mut transport, data_band_page, &data_band);

            let mode_page = McpPage::new(GATEWAY_MODE_PAGE)?;
            let mut mode = [0_u8; programming::PAGE_SIZE];
            mode[GATEWAY_MODE_BYTE] = 1;
            expect_mcp_page_read(&mut transport, mode_page, &mode);
            transport.expect(&[programming::EXIT], &[programming::ACK]);
            transport.expect_reopen(Ok(()));
            transport.expect(b"ID\r", b"ID TH-D75\r");
            transport.expect(b"AE\r", b"AE SYN00001,K01\r");

            let radio = Radio::new(transport);
            let cancellation = RecoveryCancellation::default();
            let expected_serial = SerialNumber::new("SYN00001")?;
            let result = recover_aprs_current_mode_over_cat(
                radio,
                &expected_serial,
                AprsKissInterface::Bluetooth,
                &cancellation,
            )
            .await;

            assert_eq!(
                result,
                Err(AprsCurrentModeRecoveryError::InvalidTncDataBand {
                    actual: invalid_band,
                })
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_cancelled_operation_does_nothing_and_cannot_run_again()
    -> Result<(), Box<dyn std::error::Error>> {
        let operation = DvGatewayRecoveryOperation::new("SYN00001".to_owned(), None)?;
        operation.cancel();

        let first = Arc::clone(&operation).run().await;
        assert!(matches!(first, Err(DvGatewayRecoveryError::Cancelled)));

        let second = Arc::clone(&operation).run().await;
        assert!(matches!(
            second,
            Err(DvGatewayRecoveryError::OperationAlreadyRun)
        ));
        Ok(())
    }

    #[test]
    fn an_operation_needs_a_serial_number_of_the_right_form()
    -> Result<(), Box<dyn std::error::Error>> {
        let result = DvGatewayRecoveryOperation::new("not-a-valid-radio-serial".to_owned(), None);
        assert!(
            matches!(
                result,
                Err(DvGatewayRecoveryError::InvalidExpectedRadioSerial { .. })
            ),
            "{result:?}"
        );
        let operation = DvGatewayRecoveryOperation::new("SYN00001".to_owned(), None)?;
        assert_eq!(operation.expected_radio_serial_number.as_str(), "SYN00001");

        let transport = Arc::new(UnusedByteTransport);
        let result =
            DvGatewayUsbRoutingOperation::new(transport.clone(), "not-a-serial".to_owned());
        assert!(
            matches!(
                result,
                Err(DvGatewayUsbRoutingError::InvalidExpectedRadioSerial { .. })
            ),
            "{result:?}"
        );
        let operation = DvGatewayUsbRoutingOperation::new(transport, "SYN00001".to_owned())?;
        assert_eq!(operation.expected_radio_serial_number.as_str(), "SYN00001");
        Ok(())
    }

    #[test]
    fn an_operation_needs_an_address_of_the_right_form() -> Result<(), Box<dyn std::error::Error>> {
        let operation = DvGatewayRecoveryOperation::new(
            "SYN00001".to_owned(),
            Some(BluetoothRecoverySelector::ExactAddress {
                address: "02:a1:b2:c3:d4:e5".to_owned(),
            }),
        )?;
        assert_eq!(
            operation.bluetooth_address.as_deref(),
            Some("02-A1-B2-C3-D4-E5")
        );

        assert!(matches!(
            DvGatewayRecoveryOperation::new(
                "SYN00001".to_owned(),
                Some(BluetoothRecoverySelector::ExactAddress {
                    address: "TH-D75".to_owned(),
                }),
            ),
            Err(DvGatewayRecoveryError::InvalidBluetoothAddress { .. })
        ));
        Ok(())
    }

    #[tokio::test]
    async fn a_cancellation_counts_only_before_the_programming_mode()
    -> Result<(), Box<dyn std::error::Error>> {
        let pre_gate = Arc::new(RecoveryCancellation::default());
        let waiter_signal = Arc::clone(&pre_gate);
        let waiter = tokio::spawn(async move {
            waiter_signal.cancelled().await;
        });
        tokio::task::yield_now().await;
        pre_gate.request();
        tokio::time::timeout(std::time::Duration::from_secs(1), waiter).await??;
        assert!(matches!(
            pre_gate.begin_mcp_operation(),
            Err(DvGatewayRecoveryError::Cancelled)
        ));

        let post_gate = RecoveryCancellation::default();
        post_gate.begin_mcp_operation()?;
        post_gate.request();
        let state = post_gate.state.load(Ordering::Acquire);
        assert_ne!(state & MCP_OPERATION_STARTED, 0);
        assert_ne!(state & CANCELLATION_REQUESTED, 0);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn the_helper_runs_once_at_a_time() -> Result<(), Box<dyn std::error::Error>> {
        let first = BLUETOOTH_HELPER_ENUMERATION_GATE.lock().await;
        let (started_sender, started_receiver) = tokio::sync::oneshot::channel();
        let (acquired_sender, mut acquired_receiver) = tokio::sync::oneshot::channel();
        let waiter = tokio::spawn(async move {
            let _started_result = started_sender.send(());
            let _second = BLUETOOTH_HELPER_ENUMERATION_GATE.lock().await;
            let _acquired_result = acquired_sender.send(());
        });

        started_receiver.await?;
        assert!(matches!(
            acquired_receiver.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        drop(first);
        tokio::time::timeout(std::time::Duration::from_secs(1), acquired_receiver).await??;
        waiter.await?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn another_device_is_asked_only_if_the_time_is_enough() {
        assert!(!bluetooth_device_probe_fits(
            std::time::Duration::from_secs(59)
        ));
        assert!(bluetooth_device_probe_fits(BLUETOOTH_DEVICE_PROBE_RESERVE));
        assert!(BLUETOOTH_DEVICE_PROBE_RESERVE < BLUETOOTH_DEVICE_PROBE_WINDOW);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_cancelled_search_does_not_wait_for_the_helper()
    -> Result<(), Box<dyn std::error::Error>> {
        let first = BLUETOOTH_HELPER_ENUMERATION_GATE.lock().await;
        let cancellation = RecoveryCancellation::default();
        let operation = async {
            let enumeration = enumerate_paired_bluetooth_devices_cancellable(
                std::path::PathBuf::from("unused-helper-path"),
                &cancellation,
            );
            let cancel = async {
                tokio::task::yield_now().await;
                cancellation.request();
            };
            let (result, ()) = tokio::join!(enumeration, cancel);
            result
        };

        let result = tokio::time::timeout(std::time::Duration::from_secs(1), operation).await?;
        assert!(matches!(result, Err(DvGatewayRecoveryError::Cancelled)));
        drop(first);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn only_a_th_d75_is_asked_for_its_serial_number() -> Result<(), Box<dyn std::error::Error>>
    {
        let cancellation = RecoveryCancellation::default();

        let mut exact_transport = MockTransport::new();
        exact_transport.expect(b"ID\r", b"ID TH-D75\r");
        exact_transport.expect(b"AE\r", b"AE SYN00001,K01\r");
        let mut exact_radio = Radio::new(exact_transport);
        let exact = query_bluetooth_device_identity(&mut exact_radio, &cancellation).await?;
        assert!(matches!(
            exact,
            BluetoothDeviceProbe::Identified(serial) if serial.as_str() == "SYN00001"
        ));

        let mut other_transport = MockTransport::new();
        other_transport.expect(b"ID\r", b"ID TH-D74\r");
        let mut other_radio = Radio::new(other_transport);
        let other = query_bluetooth_device_identity(&mut other_radio, &cancellation).await?;
        assert!(matches!(
            other,
            BluetoothDeviceProbe::IdentityFailed(detail)
                if detail == "the radio is a TH-D74, not a TH-D75"
        ));

        let mut silent_transport = MockTransport::new();
        silent_transport.expect(b"ID\r", b"N\r");
        let mut silent_radio = Radio::new(silent_transport);
        let silent = query_bluetooth_device_identity(&mut silent_radio, &cancellation).await?;
        assert!(matches!(
            silent,
            BluetoothDeviceProbe::IdentityFailed(detail)
                if detail.contains("could not read the model")
        ));
        Ok(())
    }
}
