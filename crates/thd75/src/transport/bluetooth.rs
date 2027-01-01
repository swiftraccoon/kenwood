//! Bluetooth to a paired radio, on macOS.
//!
//! [`BluetoothTransport`] uses the [type with the same
//! name](kenwood_transport::bluetooth::BluetoothTransport) in
//! `kenwood-transport` and adds what is special about this radio: its name, its
//! channel and a second attempt.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kenwood_transport::bluetooth::{
    BluetoothAddress, BluetoothDeviceName, BluetoothDeviceSelector, BluetoothOpenCancellation,
    BluetoothService, BluetoothTransport as NativeBluetoothTransport, PairedBluetoothDevice,
    RfcommChannel,
};
use kenwood_transport::error::{BluetoothCloseFailure, BluetoothOpenStage};
use kenwood_transport::{Transport, TransportError};

/// A Bluetooth connection to a paired radio, on macOS.
///
/// ```no_run
/// use kenwood_thd75::transport::BluetoothTransport;
///
/// let transport = BluetoothTransport::open(None)?; // the paired device `TH-D75`
/// println!("connected to {}", transport.address().as_str());
/// # Ok::<(), kenwood_transport::TransportError>(())
/// ```
///
/// All functions that connect use RFCOMM channel 2. They block their thread,
/// for up to about 22 seconds for each attempt, so call them from
/// [`spawn_blocking`](tokio::task::spawn_blocking) in async code. If the radio
/// is not found, or macOS cannot open the channel, the `open` functions wait 1
/// second and try once more. After other errors, and in the `probe` functions,
/// there is no second attempt.
///
/// [`reopen`](Transport::reopen) connects to the address of the first
/// connection, and so never to another device with the same name.
///
/// macOS can block a program forever in its calls for Bluetooth, so these run
/// in a helper process. The [type in
/// `kenwood-transport`](kenwood_transport::bluetooth::BluetoothTransport) says
/// what this means for reading, writing and closing, and for an app in the App
/// Sandbox.
#[derive(Debug)]
pub struct BluetoothTransport {
    inner: NativeBluetoothTransport,
    address: BluetoothAddress,
    helper_executable: PathBuf,
}

impl BluetoothTransport {
    /// Returns the Bluetooth address of the radio.
    #[must_use]
    pub const fn address(&self) -> &BluetoothAddress {
        &self.address
    }

    /// Connects to a paired radio.
    ///
    /// `device_name` is its name or its address, such as `00:11:22:33:44:55`.
    /// Without it this connects to the device `TH-D75`.
    ///
    /// # Errors
    ///
    /// Returns the errors of the [same
    /// function](kenwood_transport::bluetooth::BluetoothTransport::open) in
    /// `kenwood-transport`. If several paired devices have the name, use the
    /// address.
    pub fn open(device_name: Option<&str>) -> Result<Self, TransportError> {
        Self::open_with_helper_executable(device_name, executable()?)
    }

    /// Connects like [`open`](Self::open), with another executable as the helper.
    ///
    /// An app in the App Sandbox needs this. The
    /// [same function](kenwood_transport::bluetooth::BluetoothTransport::open_with_helper_executable)
    /// in `kenwood-transport` says which executable can serve.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`open`](Self::open), also if the path is not
    /// absolute.
    pub fn open_with_helper_executable(
        device_name: Option<&str>,
        helper_executable: impl AsRef<Path>,
    ) -> Result<Self, TransportError> {
        Self::open_with_helper_executable_cancellable(
            device_name,
            helper_executable,
            &BluetoothOpenCancellation::default(),
        )
    }

    /// Connects like
    /// [`open_with_helper_executable`](Self::open_with_helper_executable), until
    /// `cancellation` is set.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`open_with_helper_executable`](Self::open_with_helper_executable), and
    /// [`TransportError::BluetoothOpenInterrupted`] if it was cancelled.
    pub fn open_with_helper_executable_cancellable(
        device_name: Option<&str>,
        helper_executable: impl AsRef<Path>,
        cancellation: &BluetoothOpenCancellation,
    ) -> Result<Self, TransportError> {
        let name = device_name.unwrap_or("TH-D75");
        let selector = match name.parse::<BluetoothAddress>() {
            Ok(address) => BluetoothDeviceSelector::Address(address),
            Err(_) => BluetoothDeviceSelector::Name(BluetoothDeviceName::new(name)?),
        };
        Self::open_selected(&selector, helper_executable.as_ref(), cancellation, true)
    }

    /// Connects to a device from the [list of paired
    /// devices](kenwood_transport::bluetooth::BluetoothTransport::paired_devices),
    /// with another executable as the helper.
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`open_with_helper_executable`](Self::open_with_helper_executable).
    pub fn open_paired_device_with_helper_executable(
        device: &PairedBluetoothDevice,
        helper_executable: impl AsRef<Path>,
    ) -> Result<Self, TransportError> {
        Self::open_paired_device_with_helper_executable_cancellable(
            device,
            helper_executable,
            &BluetoothOpenCancellation::default(),
        )
    }

    /// Connects like [`open_paired_device_with_helper_executable`], until
    /// `cancellation` is set.
    ///
    /// [`open_paired_device_with_helper_executable`]: Self::open_paired_device_with_helper_executable
    ///
    /// # Errors
    ///
    /// Returns the errors of [`open_with_helper_executable_cancellable`].
    ///
    /// [`open_with_helper_executable_cancellable`]: Self::open_with_helper_executable_cancellable
    pub fn open_paired_device_with_helper_executable_cancellable(
        device: &PairedBluetoothDevice,
        helper_executable: impl AsRef<Path>,
        cancellation: &BluetoothOpenCancellation,
    ) -> Result<Self, TransportError> {
        Self::open_selected(
            &BluetoothDeviceSelector::Address(device.address().clone()),
            helper_executable.as_ref(),
            cancellation,
            true,
        )
    }

    /// Connects like [`open_paired_device_with_helper_executable`], with one
    /// attempt only.
    ///
    /// This is for a search through several devices.
    ///
    /// [`open_paired_device_with_helper_executable`]: Self::open_paired_device_with_helper_executable
    ///
    /// # Errors
    ///
    /// Returns the errors of
    /// [`open_with_helper_executable`](Self::open_with_helper_executable).
    pub fn probe_paired_device_with_helper_executable(
        device: &PairedBluetoothDevice,
        helper_executable: impl AsRef<Path>,
    ) -> Result<Self, TransportError> {
        Self::probe_paired_device_with_helper_executable_cancellable(
            device,
            helper_executable,
            &BluetoothOpenCancellation::default(),
        )
    }

    /// Connects like [`probe_paired_device_with_helper_executable`], until
    /// `cancellation` is set.
    ///
    /// [`probe_paired_device_with_helper_executable`]: Self::probe_paired_device_with_helper_executable
    ///
    /// # Errors
    ///
    /// Returns the errors of [`open_with_helper_executable_cancellable`].
    ///
    /// [`open_with_helper_executable_cancellable`]: Self::open_with_helper_executable_cancellable
    pub fn probe_paired_device_with_helper_executable_cancellable(
        device: &PairedBluetoothDevice,
        helper_executable: impl AsRef<Path>,
        cancellation: &BluetoothOpenCancellation,
    ) -> Result<Self, TransportError> {
        Self::open_selected(
            &BluetoothDeviceSelector::Address(device.address().clone()),
            helper_executable.as_ref(),
            cancellation,
            false,
        )
    }

    fn open_selected(
        selector: &BluetoothDeviceSelector,
        helper_executable: &Path,
        cancellation: &BluetoothOpenCancellation,
        selected_retry: bool,
    ) -> Result<Self, TransportError> {
        let channel = RfcommChannel::new(2)?;
        let inner = open_with_retry(
            selected_retry,
            || {
                NativeBluetoothTransport::open_with_helper_executable(
                    selector,
                    BluetoothService::FixedChannel(channel),
                    helper_executable,
                    cancellation,
                )
            },
            || wait_retry(cancellation),
        )?;
        Ok(Self {
            address: inner.address().clone(),
            inner,
            helper_executable: helper_executable.to_owned(),
        })
    }
}

impl Transport for BluetoothTransport {
    fn uses_bluetooth(&self) -> bool {
        self.inner.uses_bluetooth()
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        self.inner.write(bytes).await
    }

    async fn read(&mut self, bytes: &mut [u8]) -> Result<usize, TransportError> {
        self.inner.read(bytes).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.inner.close().await
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        let closed = self.close().await;
        *self = reopen_after_cleanup(
            &self.address,
            &self.helper_executable,
            closed,
            |selector, helper| {
                Self::open_selected(
                    selector,
                    helper,
                    &BluetoothOpenCancellation::default(),
                    true,
                )
            },
        )?;
        Ok(())
    }
}

fn reopen_after_cleanup<T>(
    address: &BluetoothAddress,
    helper: &Path,
    closed: Result<(), TransportError>,
    open: impl FnOnce(&BluetoothDeviceSelector, &Path) -> Result<T, TransportError>,
) -> Result<T, TransportError> {
    // The address and not the name, because another device can have the same name.
    let selector = BluetoothDeviceSelector::Address(address.clone());
    if let Err(error) = closed {
        if !matches!(error, TransportError::BluetoothClose { .. }) {
            return Err(error);
        }
        // The old helper was killed, so the old channel can still be open. This is no
        // problem: no new helper starts before the old one has ended.
        tracing::warn!(error = %error, selector = selector.as_str(),
            "reopening TH-D75 endpoint after unconfirmed native cleanup");
    }
    open(&selector, helper)
}

fn executable() -> Result<PathBuf, TransportError> {
    std::env::current_exe().map_err(|source| TransportError::BluetoothHelper {
        context: "locating the current executable".to_owned(),
        source,
    })
}

fn wait_retry(cancellation: &BluetoothOpenCancellation) -> Result<(), TransportError> {
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        if cancellation.is_cancelled() {
            return Err(TransportError::BluetoothOpenInterrupted);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        std::thread::sleep(remaining.min(Duration::from_millis(5)));
    }
}

fn open_with_retry<T>(
    selected_retry: bool,
    mut open: impl FnMut() -> Result<T, TransportError>,
    wait: impl FnOnce() -> Result<(), TransportError>,
) -> Result<T, TransportError> {
    match open() {
        Err(error) if selected_retry && fixed_channel_retry_eligible(&error) => {
            tracing::warn!(error = %error,
                "TH-D75 selected Bluetooth open failed; waiting before one fresh-helper retry");
            wait()?;
            open()
        }
        result => result,
    }
}

// Whether a second attempt can help. It cannot if the time was over before the
// first step (`StartupDeadline`), or if the old channel can still be open for a
// reason other than `ChannelUnconfirmed`. With a fixed channel,
// `ServiceResolution` does not occur.
const fn fixed_channel_retry_eligible(error: &TransportError) -> bool {
    let stage = match error {
        TransportError::NotFound => return true,
        TransportError::BluetoothOpen { stage }
        | TransportError::BluetoothOpenWithCleanup {
            stage,
            cleanup: BluetoothCloseFailure::ChannelUnconfirmed,
        } => stage,
        _ => return false,
    };
    matches!(
        stage,
        BluetoothOpenStage::ContextAllocation
            | BluetoothOpenStage::SdpStart
            | BluetoothOpenStage::ConnectDeadline
            | BluetoothOpenStage::SdpCompletion
            | BluetoothOpenStage::SdpDeadline
            | BluetoothOpenStage::RfcommStart
            | BluetoothOpenStage::RfcommCompletion
            | BluetoothOpenStage::RfcommDeadline
            | BluetoothOpenStage::RfcommEndpoint
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_folder::TestFolder;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[tokio::test]
    async fn framed_native_cleanup_retries_selected_open_but_not_probe() -> TestResult {
        use kenwood_transport::error::BluetoothCloseFailure;
        // Only this test takes the lock for the one helper of the process, so its two
        // cases must run one after the other.
        for selected_retry in [true, false] {
            let fixture = FailureHelperFixture::new()?;
            let selector = BluetoothDeviceSelector::Address("00-11-22-33-44-55".parse()?);
            let result = BluetoothTransport::open_selected(
                &selector,
                &fixture.helper,
                &BluetoothOpenCancellation::default(),
                selected_retry,
            );
            if selected_retry {
                let mut transport = result?;
                assert_eq!(transport.address.as_str(), selector.as_str());
                transport.close().await?;
                assert_eq!(
                    std::fs::read_to_string(&fixture.launches)?,
                    "launch\nlaunch\n"
                );
            } else {
                assert!(matches!(
                    result,
                    Err(TransportError::BluetoothOpenWithCleanup {
                        stage: BluetoothOpenStage::RfcommDeadline,
                        cleanup: BluetoothCloseFailure::ChannelUnconfirmed,
                    })
                ));
                assert_eq!(std::fs::read_to_string(&fixture.launches)?, "launch\n");
            }
        }
        Ok(())
    }

    /// A program that stands in for the helper. It uses no Bluetooth.
    struct FailureHelperFixture {
        helper: PathBuf,
        launches: PathBuf,
        /// Holds both files, and the mark that the helper has run.
        _folder: TestFolder,
    }

    impl FailureHelperFixture {
        fn new() -> Result<Self, Box<dyn std::error::Error>> {
            use std::io::Write as _;
            use std::os::unix::fs::OpenOptionsExt as _;
            let folder = TestFolder::new()?;
            let fixture = Self {
                helper: folder.path().join("helper"),
                launches: folder.path().join("helper.launches"),
                _folder: folder,
            };
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o700)
                .open(&fixture.helper)?;
            file.write_all(
                br#"#!/bin/sh
[ "$#" -eq 1 ] && [ "$1" = '--kenwood-bluetooth-helper' ] || exit 122
[ "$KENWOOD_BT_HELPER_PROCESS_V2" = '4d7f29c8b35a' ] || exit 122
[ "$KENWOOD_BT_HELPER_DEVICE" = '00-11-22-33-44-55' ] || exit 122
[ "$KENWOOD_BT_HELPER_CHANNEL" = '2' ] || exit 122
[ "$KENWOOD_BT_HELPER_LIVENESS_FD" = '3' ] || exit 122
printf 'launch\n' >> "$0.launches"
if [ ! -f "$0.first" ]; then
    : > "$0.first"
    printf 'KENWBT-ERROR-v1!\153\001'
    exit 89
fi
printf 'KENWBT-READY-v2!00-11-22-33-44-55\002'
if IFS= read -r unexpected; then exit 123; fi
exit 0
"#,
            )?;
            Ok(fixture)
        }
    }

    #[test]
    fn fixed_channel_native_stages_preserve_selected_retry_but_never_probe_retry() {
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
            for retry in [false, true] {
                let mut attempts = 0;
                let mut waits = 0;
                let result = open_with_retry::<()>(
                    retry,
                    || {
                        attempts += 1;
                        Err(TransportError::BluetoothOpen { stage })
                    },
                    || {
                        waits += 1;
                        Ok(())
                    },
                );
                assert!(
                    matches!(result, Err(TransportError::BluetoothOpen { stage: actual }) if actual == stage)
                );
                assert_eq!(attempts, if retry { 2 } else { 1 });
                assert_eq!(waits, usize::from(retry));
            }
        }
    }

    #[test]
    fn combined_cleanup_does_not_broaden_retry_authority() {
        for (stage, cleanup) in [
            (
                BluetoothOpenStage::StartupDeadline,
                BluetoothCloseFailure::ChannelUnconfirmed,
            ),
            (
                BluetoothOpenStage::ServiceResolution,
                BluetoothCloseFailure::ChannelUnconfirmed,
            ),
            (
                BluetoothOpenStage::RfcommDeadline,
                BluetoothCloseFailure::ForcedTermination,
            ),
            (
                BluetoothOpenStage::RfcommDeadline,
                BluetoothCloseFailure::ReapPending,
            ),
            (
                BluetoothOpenStage::RfcommDeadline,
                BluetoothCloseFailure::HelperExited { code: Some(89) },
            ),
        ] {
            let mut attempts = 0;
            let result = open_with_retry::<()>(
                true,
                || {
                    attempts += 1;
                    Err(TransportError::BluetoothOpenWithCleanup { stage, cleanup })
                },
                || Err(TransportError::NotFound),
            );
            assert!(
                matches!(result, Err(TransportError::BluetoothOpenWithCleanup {
                stage: actual_stage, cleanup: actual_cleanup,
            }) if actual_stage == stage && actual_cleanup == cleanup)
            );
            assert_eq!(attempts, 1);
        }
    }

    #[test]
    fn recovery_preserves_exact_selector_and_helper_after_unproved_cleanup() -> TestResult {
        use kenwood_transport::error::BluetoothCloseFailure;
        let address: BluetoothAddress = "00-11-22-33-44-55".parse()?;
        let selector = BluetoothDeviceSelector::Address(address.clone());
        let helper = Path::new("/absolute/qualified-helper");
        let recovered = reopen_after_cleanup(
            &address,
            helper,
            Err(TransportError::BluetoothClose {
                failure: BluetoothCloseFailure::ForcedTermination,
            }),
            |actual, executable| {
                assert_eq!(actual, &selector);
                assert_eq!(executable, helper);
                Ok(42)
            },
        )?;
        assert_eq!(recovered, 42);
        let busy = reopen_after_cleanup::<()>(
            &address,
            helper,
            Err(TransportError::BluetoothClose {
                failure: BluetoothCloseFailure::ReapPending,
            }),
            |_, _| {
                Err(TransportError::BluetoothHelper {
                    context: "reserving the process slot".to_owned(),
                    source: std::io::Error::from(std::io::ErrorKind::WouldBlock),
                })
            },
        );
        assert!(
            matches!(busy, Err(TransportError::BluetoothHelper { source, .. }) if source.kind() == std::io::ErrorKind::WouldBlock)
        );
        Ok(())
    }

    #[test]
    fn selected_open_retries_once_but_probe_and_other_errors_do_not() -> TestResult {
        for retry in [false, true] {
            let mut attempts = 0;
            let mut waits = 0;
            let result = open_with_retry::<()>(
                retry,
                || {
                    attempts += 1;
                    Err(TransportError::NotFound)
                },
                || {
                    waits += 1;
                    Ok(())
                },
            );
            assert!(matches!(result, Err(TransportError::NotFound)));
            assert_eq!(attempts, if retry { 2 } else { 1 });
            assert_eq!(waits, usize::from(retry));
        }
        for error in [
            TransportError::BluetoothDeviceNameAmbiguous,
            TransportError::BluetoothOpenInterrupted,
            TransportError::BluetoothOpen {
                stage: BluetoothOpenStage::ServiceResolution,
            },
            TransportError::BluetoothClose {
                failure: BluetoothCloseFailure::ChannelUnconfirmed,
            },
        ] {
            let mut attempts = 0;
            let mut original = Some(error);
            let result = open_with_retry::<()>(
                true,
                || {
                    attempts += 1;
                    Err(original.take().unwrap_or(TransportError::NotFound))
                },
                || Err(TransportError::NotFound),
            );
            assert!(result.is_err());
            assert_eq!(attempts, 1);
        }
        let mut attempts = 0;
        let result = open_with_retry(
            true,
            || {
                attempts += 1;
                if attempts == 1 {
                    Err(TransportError::NotFound)
                } else {
                    Ok(42)
                }
            },
            || Ok(()),
        )?;
        assert_eq!(result, 42);
        assert_eq!(attempts, 2);
        Ok(())
    }

    #[test]
    fn success_never_waits_and_cancellation_during_retry_prevents_second_open() -> TestResult {
        let mut waits = 0;
        assert_eq!(
            open_with_retry(
                true,
                || Ok(42),
                || {
                    waits += 1;
                    Ok(())
                }
            )?,
            42
        );
        assert_eq!(waits, 0);
        let cancellation = BluetoothOpenCancellation::default();
        let mut attempts = 0;
        let result = open_with_retry::<()>(
            true,
            || {
                attempts += 1;
                Err(TransportError::NotFound)
            },
            || {
                cancellation.cancel();
                wait_retry(&cancellation)
            },
        );
        assert!(matches!(
            result,
            Err(TransportError::BluetoothOpenInterrupted)
        ));
        assert_eq!(attempts, 1);
        Ok(())
    }

    #[test]
    fn default_and_exact_device_opens_remain_cancellable_before_launch() {
        let cancellation = BluetoothOpenCancellation::default();
        cancellation.cancel();
        for selector in [None, Some("00-11-22-33-44-55"), Some("Field Radio")] {
            let result = BluetoothTransport::open_with_helper_executable_cancellable(
                selector,
                "/nonexistent/kenwood-helper",
                &cancellation,
            );
            assert!(matches!(
                result,
                Err(TransportError::BluetoothOpenInterrupted)
            ));
        }
    }
}
