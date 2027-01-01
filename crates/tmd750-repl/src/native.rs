//! Connections over native Bluetooth, and the commands that run over them.
//!
//! [`discovery`] finds the paired radio, [`opening`] connects to its address,
//! and [`repl`] and [`workflow`] use the connection. This exists on macOS only:
//! on other systems every search and every open fails.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[cfg(any(target_os = "macos", test))]
use kenwood_transport::bluetooth::BluetoothOpenCancellation;
use kenwood_transport::bluetooth::{BluetoothAddress, BluetoothService};
use kenwood_transport::error::{BluetoothCloseFailure, BluetoothOpenStage};
use kenwood_transport::{Transport, TransportError};
use serde::Serialize;
use serde::ser::SerializeStruct;

use crate::capture::Failure;
use crate::connection::Connection;
use crate::{AppResult, CommandError};

pub(crate) mod cat;
pub(crate) mod discovery;
mod input;
pub(crate) mod opening;
pub(crate) mod repl;
#[cfg(test)]
mod tests;
pub(crate) mod workflow;

/// Fail on a system other than macOS.
pub(crate) fn require_macos() -> AppResult<()> {
    if cfg!(target_os = "macos") {
        return Ok(());
    }
    let message = "native Bluetooth is currently available only on macOS";
    Err(CommandError(message.to_owned()).into())
}

/// The Bluetooth device to open, as [`discovery::resolve`] finds it, which
/// fails on a system other than macOS.
#[derive(Clone, Debug)]
pub(crate) struct Endpoint {
    pub(crate) address: BluetoothAddress,
    pub(crate) helper: Option<PathBuf>,
}

/// The address and the RFCOMM channel of an open connection.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Resolved {
    pub(crate) address: String,
    pub(crate) rfcomm_channel: u8,
}

/// An open connection with its address and channel.
pub(crate) struct Opened<T> {
    pub(crate) connection: T,
    pub(crate) resolved: Resolved,
}

/// Why an open failed, and whether a connection that came too late was closed.
#[derive(Debug)]
pub(crate) struct OpenFailure {
    pub(crate) error: Failure,
    pub(crate) close_error: Option<Failure>,
    sources: Vec<Box<dyn std::error::Error + Send + Sync>>,
    retry_admission: RetryAdmission,
    host_retirement_confirmed: bool,
}

impl Serialize for OpenFailure {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut evidence = serializer.serialize_struct("OpenFailure", 4)?;
        evidence.serialize_field("error", &self.error)?;
        evidence.serialize_field("close_error", &self.close_error)?;
        evidence.serialize_field("retry_admission", &self.retry_admission)?;
        evidence.serialize_field(
            "host_retirement_confirmed",
            &self.host_retirement_confirmed(),
        )?;
        evidence.end()
    }
}

/// Whether the open may be tried again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum RetryAdmission {
    /// No.
    Refused,
    /// Yes: no device answered, or the search for the service or the connection to
    /// its channel failed.
    NativeOpening,
}

impl std::fmt::Display for OpenFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.error)?;
        if let Some(error) = &self.close_error {
            write!(formatter, "; late-open cleanup: {error}")?;
        }
        Ok(())
    }
}

impl std::error::Error for OpenFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.sources.first()?.as_ref())
    }
}

impl OpenFailure {
    pub(crate) fn from_error(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        let source = error.into();
        let error = source.as_ref();
        let retry_admission = match error.downcast_ref::<TransportError>() {
            Some(TransportError::NotFound) => RetryAdmission::NativeOpening,
            Some(
                TransportError::BluetoothOpen { stage }
                | TransportError::BluetoothOpenWithCleanup {
                    stage,
                    cleanup: BluetoothCloseFailure::ChannelUnconfirmed,
                },
            ) if retryable_open_stage(*stage) => RetryAdmission::NativeOpening,
            _ => RetryAdmission::Refused,
        };
        Self {
            error: Failure::from_error(error),
            close_error: None,
            retry_admission,
            host_retirement_confirmed: matches!(
                error.downcast_ref::<TransportError>(),
                Some(
                    TransportError::NotFound
                        | TransportError::BluetoothOpen { .. }
                        | TransportError::BluetoothOpenWithCleanup {
                            cleanup: BluetoothCloseFailure::ChannelUnconfirmed,
                            ..
                        }
                        | TransportError::BluetoothParameter { .. }
                )
            ),
            sources: vec![source],
        }
    }

    /// Whether this process holds no connection: none was opened, the helper
    /// process has ended, or the connection that came too late was closed.
    ///
    /// The operating system can still hold the RFCOMM channel.
    pub(crate) const fn host_retirement_confirmed(&self) -> bool {
        self.host_retirement_confirmed && self.close_error.is_none()
    }

    /// A failure before anything was opened.
    pub(crate) fn before_open(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        let mut failure = Self::from_error(error);
        failure.host_retirement_confirmed = true;
        failure
    }

    /// Record how the close of a connection went that came after this failure.
    pub(crate) fn record_close(&mut self, error: Option<Failure>) {
        self.host_retirement_confirmed = error.is_none();
        self.close_error = error;
    }

    /// Add how the open itself failed to this failure, which says that its time was
    /// over or that it was cancelled.
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn retain_open_failure(&mut self, cause: Self) {
        self.host_retirement_confirmed = cause.host_retirement_confirmed();
        self.close_error = cause.close_error;
        self.error.causes.push(cause.error.message);
        self.error.causes.extend(cause.error.causes);
        self.sources.extend(cause.sources);
    }

    /// Whether the open may be tried once more: its cause allows it, and no
    /// connection that came too late is still open.
    pub(crate) const fn retry_allowed(&self) -> bool {
        matches!(self.retry_admission, RetryAdmission::NativeOpening) && self.close_error.is_none()
    }
}

const fn retryable_open_stage(stage: BluetoothOpenStage) -> bool {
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

/// Time for one open.
///
/// A connection that comes later is closed, and the open waits for that before
/// it fails, so that it can take longer than this.
pub(crate) const OPEN_BUDGET: Duration = Duration::from_secs(25);
/// Time between two looks at the cancellation flag.
const CANCELLATION_POLL: Duration = Duration::from_millis(10);
/// Time for a connection to close.
pub(crate) const CLOSE_BUDGET: Duration = Duration::from_secs(2);

/// Opens connections and waits. Tests have one without Bluetooth.
pub(crate) trait Backend {
    type Connection: Transport + 'static;
    async fn open(
        &mut self,
        endpoint: &Endpoint,
        service: BluetoothService,
        cancelled: &AtomicBool,
    ) -> Result<Opened<Self::Connection>, Box<OpenFailure>>;
    async fn wait(&mut self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

pub(crate) struct SystemBackend;

impl Backend for SystemBackend {
    type Connection = Connection;

    async fn open(
        &mut self,
        endpoint: &Endpoint,
        service: BluetoothService,
        cancelled: &AtomicBool,
    ) -> Result<Opened<Connection>, Box<OpenFailure>> {
        open(endpoint, service, cancelled, OPEN_BUDGET).await
    }
}

/// Wait until `cancelled` is set.
async fn until_cancelled(cancelled: &AtomicBool) {
    while !cancelled.load(Ordering::Relaxed) {
        tokio::time::sleep(CANCELLATION_POLL).await;
    }
}

/// Let `backend` wait for `duration`, or until `cancelled` is set.
async fn wait_unless(backend: &mut impl Backend, duration: Duration, cancelled: &AtomicBool) {
    tokio::select! {
        biased;
        () = backend.wait(duration) => {}
        () = until_cancelled(cancelled) => {}
    }
}

/// Run `worker` on a blocking task and wait for its end, also after a
/// cancellation and when `budget` is over. A connection that it returns too
/// late is closed.
#[cfg(any(target_os = "macos", test))]
async fn open_worker<T, F>(
    cancelled: &AtomicBool,
    budget: Duration,
    worker: F,
) -> Result<Opened<T>, Box<OpenFailure>>
where
    T: Transport + 'static,
    F: FnOnce(BluetoothOpenCancellation) -> Result<Opened<T>, TransportError> + Send + 'static,
{
    if cancelled.load(Ordering::Relaxed) {
        return Err(Box::new(OpenFailure::before_open(
            TransportError::BluetoothOpenInterrupted,
        )));
    }
    let cancellation = BluetoothOpenCancellation::default();
    let worker_cancellation = cancellation.clone();
    let deadline = tokio::time::Instant::now() + budget;
    let mut task = tokio::task::spawn_blocking(move || worker(worker_cancellation));
    let completed = tokio::select! {
        biased;
        result = &mut task => Some(result),
        () = until_cancelled(cancelled) => None,
        () = tokio::time::sleep_until(deadline) => None,
    };
    let stopped = cancelled.load(Ordering::Relaxed);
    if !stopped
        && tokio::time::Instant::now() < deadline
        && let Some(result) = completed
    {
        return result
            .map_err(|error| Box::new(OpenFailure::from_error(error)))?
            .map_err(|error| Box::new(OpenFailure::from_error(error)));
    }
    cancellation.cancel();
    let reason = if stopped {
        TransportError::BluetoothOpenInterrupted
    } else {
        TransportError::Open {
            path: "native Bluetooth".to_owned(),
            source: std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "native helper open exceeded its host dispatch budget",
            ),
        }
    };
    let mut failure = OpenFailure::from_error(reason);
    let result = match completed {
        Some(result) => result,
        None => task.await,
    };
    match result {
        Ok(Ok(mut opened)) => {
            failure.record_close(close(&mut opened.connection).await);
            drop(opened);
        }
        Ok(Err(error)) => failure.retain_open_failure(OpenFailure::from_error(error)),
        Err(error) => {
            failure.error.causes.push(error.to_string());
            failure.sources.push(Box::new(error));
        }
    }
    Err(Box::new(failure))
}

/// Close `transport` within `CLOSE_BUDGET` and return the failure, if there is
/// one.
pub(crate) async fn close(transport: &mut impl Transport) -> Option<Failure> {
    match tokio::time::timeout(CLOSE_BUDGET, transport.close()).await {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(Failure::from_error(&error)),
        Err(error) => Some(Failure::from_error(&error)),
    }
}

#[cfg(target_os = "macos")]
async fn open(
    endpoint: &Endpoint,
    service: BluetoothService,
    cancelled: &AtomicBool,
    budget: Duration,
) -> Result<Opened<Connection>, Box<OpenFailure>> {
    use kenwood_transport::bluetooth::{BluetoothDeviceSelector, BluetoothTransport};

    let endpoint = endpoint.clone();
    open_worker(cancelled, budget, move |cancellation| {
        let selector = BluetoothDeviceSelector::Address(endpoint.address.clone());
        let transport = endpoint.helper.map_or_else(
            || BluetoothTransport::open(&selector, service, &cancellation),
            |helper| {
                BluetoothTransport::open_with_helper_executable(
                    &selector,
                    service,
                    helper,
                    &cancellation,
                )
            },
        )?;
        let resolved = Resolved {
            address: transport.address().to_string(),
            rfcomm_channel: transport.channel().get(),
        };
        Ok(Opened {
            connection: Connection::NativeBluetooth(transport),
            resolved,
        })
    })
    .await
}

#[cfg(not(target_os = "macos"))]
fn open(
    _endpoint: &Endpoint,
    _service: BluetoothService,
    _cancelled: &AtomicBool,
    _budget: Duration,
) -> std::future::Ready<Result<Opened<Connection>, Box<OpenFailure>>> {
    std::future::ready(Err(Box::new(OpenFailure::before_open(
        std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "native Bluetooth is currently available only on macOS",
        ),
    ))))
}
