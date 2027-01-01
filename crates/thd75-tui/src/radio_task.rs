//! The task that has the connection to the radio.
//!
//! It reads the values of the radio, does what the keys ask for, and runs
//! APRS. When the connection is lost, it searches for the same radio:
//!
//! - It closes the old connection first, and each candidate before it opens
//!   the next. If one cannot be closed, the search and the program end.
//! - By USB it tries the old port, then all other ports of a TH-D75. Over
//!   Bluetooth it uses the same address, or the same serial port.
//! - It sends only `ID` and `AE` until model, serial number and model code are
//!   those of the lost radio. Then it turns auto-information on.
//! - It never sends what ends a packet mode to a radio that it does not know.
//! - It refuses commands meanwhile, so that none reaches the radio later.
//!
//! At every end it turns auto-information off, because the radio goes on with
//! it after the connection is closed.

use std::fmt;
use std::future::Future;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use ax25_codec::Ax25Address;
use kenwood_thd75::protocol::Response;
use kenwood_thd75::radio::LinkState;
use kenwood_thd75::radio::programming::{
    McpPageExchangeError, McpPageExchangeOperationError, McpStop,
};
use kenwood_thd75::transport::{
    EitherTransport, SerialEndpoint, SerialSelectionError, SerialTransport,
};
use kenwood_thd75::types::{
    Band, DstarCallsignEntry, DstarSlot, DvGatewayMode, GpsRadioMode, PcOutputInterface,
    SerialInformation, TncDataBand,
};
use kenwood_thd75::{
    CatMonitor, Error, FirmwareProfile, LinkDiagnosis, MemoryImage, MonitorEvent,
    MonitorSubscription, Radio, StateChange,
};
use kenwood_transport::{Transport, TransportError};
use tokio::sync::{mpsc, watch};

use crate::app::{BandState, Message, RadioState};
use crate::editor::Action;
use crate::event::{CommandRejection, RadioCommand};
use crate::journal::ActionFailure;
use ending::{ReportsOn, Stage, WorkerCompletion, leave};

mod aprs_mode;
pub(crate) mod ending;

/// Time from one reading of all values to the next.
const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Time between two searches for the lost radio.
const RECONNECT_INTERVAL: Duration = Duration::from_secs(1);

/// Why the memory was not read, or a setting in it not written.
#[derive(Debug, Clone)]
pub(crate) enum McpFailure {
    /// The memory was not read completely.
    Read(Arc<Error>),
    /// The radio has another model or firmware. Nothing was written.
    Preflight(Arc<Error>),
    /// The page was not compared or not written.
    Write(Arc<McpPageExchangeError>),
}

impl McpFailure {
    /// Whether the memory of the radio may differ from the copy now.
    pub(crate) fn outdates_copy(&self) -> bool {
        match self {
            Self::Read(_) | Self::Preflight(_) => false,
            Self::Write(error) => outdates_copy(error),
        }
    }
}

/// Whether the memory of the radio may differ from the copy after this error: a
/// page was perhaps written, or had other bytes than the copy.
pub(crate) fn outdates_copy(error: &McpPageExchangeError) -> bool {
    !error.possibly_written_pages().is_empty()
        || matches!(
            error,
            McpPageExchangeError::Operation { operation, .. }
                | McpPageExchangeError::OperationAndCleanup { operation, .. }
                if matches!(
                    **operation,
                    McpPageExchangeOperationError::CompareMismatch { .. }
                )
        )
}

impl fmt::Display for McpFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(formatter, "The memory was not read: {error}"),
            Self::Preflight(error) => write!(formatter, "Nothing was written: {error}"),
            Self::Write(error) if error.possibly_written_pages().is_empty() => {
                write!(formatter, "Nothing was written: {error}")
            }
            Self::Write(error) => write!(formatter, "The setting may be written: {error}"),
        }
    }
}
impl std::error::Error for McpFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(error) | Self::Preflight(error) => Some(error.as_ref()),
            Self::Write(error) => Some(error.as_ref()),
        }
    }
}

/// A command that failed.
#[derive(Debug, Clone)]
pub(crate) struct RadioFailure(pub(crate) Arc<Error>);
impl fmt::Display for RadioFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}
impl std::error::Error for RadioFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}

/// Why no port was opened.
#[derive(Debug)]
pub(crate) enum OpenFailure {
    /// The search failed, or the port could not be opened.
    Transport(TransportError),
    /// The search found these ports and must not choose one.
    AmbiguousPorts(Vec<String>),
}

impl From<SerialSelectionError> for OpenFailure {
    fn from(error: SerialSelectionError) -> Self {
        match error {
            SerialSelectionError::Ambiguous { paths } => Self::AmbiguousPorts(paths),
            SerialSelectionError::Invalid(error) => Self::Transport(error),
        }
    }
}

impl OpenFailure {
    /// Whether a connection may still be open, so that no other may be opened.
    const fn prevents_replacement(&self) -> bool {
        matches!(
            self,
            Self::Transport(
                TransportError::BluetoothClose { .. }
                    | TransportError::BluetoothOpenWithCleanup { .. }
            )
        )
    }
}
impl fmt::Display for OpenFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(error) => error.fmt(formatter),
            Self::AmbiguousPorts(paths) => write!(
                formatter,
                "There are several radios: {}. Choose one with --port",
                paths.join(", ")
            ),
        }
    }
}
impl std::error::Error for OpenFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(error) => Some(error),
            Self::AmbiguousPorts(_) => None,
        }
    }
}

#[derive(Debug)]
enum ConnectionCause {
    Open(OpenFailure),
    Radio(Error),
}
impl fmt::Display for ConnectionCause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open(error) => error.fmt(formatter),
            Self::Radio(error) => error.fmt(formatter),
        }
    }
}
impl std::error::Error for ConnectionCause {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Open(error) => Some(error),
            Self::Radio(error) => Some(error),
        }
    }
}

/// Why no session starts.
#[derive(Debug)]
pub(crate) struct ConnectFailure {
    cause: ConnectionCause,
    /// What the user reads.
    pub(crate) message: String,
    /// What the radio does instead, if the program asked it.
    pub(crate) diagnosis: Option<LinkDiagnosis>,
    /// Why the connection could not be closed afterwards.
    pub(crate) release: Option<Error>,
    /// Why the radio may still report changes.
    reports: Option<ReportsOn>,
    retry: Option<Endpoint>,
}
impl ConnectFailure {
    /// No port was opened.
    pub(crate) fn generic(error: OpenFailure) -> Self {
        Self {
            message: error.to_string(),
            cause: ConnectionCause::Open(error),
            diagnosis: None,
            release: None,
            reports: None,
            retry: None,
        }
    }
    /// The port that was open, to open the same one again without a search.
    pub(crate) const fn take_retry_endpoint(&mut self) -> Option<Endpoint> {
        self.retry.take()
    }
}
impl fmt::Display for ConnectFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)?;
        if let Some(error) = &self.release {
            write!(formatter, "\nThe connection was not closed: {error}")?;
        }
        if let Some(reports) = &self.reports {
            write!(formatter, "\n{reports}")?;
        }
        Ok(())
    }
}
impl std::error::Error for ConnectFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.cause)
    }
}

/// The running task.
#[derive(Debug)]
pub(crate) struct RadioWorker {
    stop: watch::Sender<bool>,
    stage: watch::Receiver<Stage>,
    task: Option<tokio::task::JoinHandle<WorkerCompletion>>,
}
impl RadioWorker {
    /// Start a task. It gets the wish to stop, and tells its stage.
    pub(crate) fn spawn<Fut>(
        task: impl FnOnce(watch::Receiver<bool>, watch::Sender<Stage>) -> Fut,
    ) -> Self
    where
        Fut: Future<Output = WorkerCompletion> + Send + 'static,
    {
        let (stop, stopped) = watch::channel(false);
        let (stage, current) = watch::channel(Stage::Commands);
        Self {
            stop,
            stage: current,
            task: Some(tokio::spawn(task(stopped, stage))),
        }
    }

    /// Whether the task has ended by itself.
    pub(crate) fn is_finished(&self) -> bool {
        self.task
            .as_ref()
            .is_none_or(tokio::task::JoinHandle::is_finished)
    }

    /// Ask the task to end. It first finishes what the radio is doing.
    pub(crate) fn request_stop(&self) {
        let _previous = self.stop.send_replace(true);
    }

    /// What the radio may be doing.
    pub(crate) fn stage(&self) -> Stage {
        *self.stage.borrow()
    }

    /// Wait until the task has ended APRS, turned the reports off and closed the
    /// connection.
    ///
    /// Drop this future and call again to go on waiting. A call after the end
    /// was reported returns an empty result.
    pub(crate) async fn shutdown(&mut self) -> Result<WorkerCompletion, tokio::task::JoinError> {
        self.request_stop();
        let result = match self.task.as_mut() {
            Some(task) => task.await,
            None => return Ok(WorkerCompletion::default()),
        };
        self.task = None;
        result
    }

    /// Wait for the task no longer. The radio stays as it is.
    pub(crate) fn give_up(&mut self) -> WorkerCompletion {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        WorkerCompletion {
            stage: self.stage(),
            reports: Some(ReportsOn::NotAsked),
            ..WorkerCompletion::default()
        }
    }
}
impl Drop for RadioWorker {
    fn drop(&mut self) {
        self.request_stop();
    }
}

/// Where the radio is connected.
#[derive(Debug, Clone)]
pub(crate) enum Endpoint {
    Serial {
        path: String,
        baud: NonZeroU32,
    },
    BluetoothSerial(String),
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    Bluetooth(kenwood_transport::bluetooth::BluetoothAddress),
}

/// Which connection to open.
#[derive(Debug)]
pub(crate) enum ConnectionRequest {
    /// The named port, or the one that a search finds.
    Discover {
        port: Option<String>,
        baud: NonZeroU32,
    },
    /// This one and no other.
    Retained(Endpoint),
}
impl ConnectionRequest {
    /// Open the connection and return its name.
    pub(crate) fn open(self) -> Result<(String, EitherTransport), OpenFailure> {
        self.open_with(discover_and_open_transport, open_retry)
    }
    fn open_with(
        self,
        discover: impl FnOnce(
            Option<&str>,
            NonZeroU32,
        ) -> Result<(String, EitherTransport), OpenFailure>,
        retained: impl FnOnce(Endpoint) -> Result<(String, EitherTransport), OpenFailure>,
    ) -> Result<(String, EitherTransport), OpenFailure> {
        match self {
            Self::Discover { port, baud } => discover(port.as_deref(), baud),
            Self::Retained(endpoint) => retained(endpoint),
        }
    }
}
fn open_retry(endpoint: Endpoint) -> Result<(String, EitherTransport), OpenFailure> {
    let path = match &endpoint {
        Endpoint::Serial { path, .. } | Endpoint::BluetoothSerial(path) => path.clone(),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        Endpoint::Bluetooth(address) => format!("bluetooth:{address}"),
    };
    open_endpoint(endpoint).map(|transport| (path, transport))
}
impl Endpoint {
    fn from_transport(path: &str, baud: NonZeroU32, transport: &EitherTransport) -> Self {
        #[cfg(target_os = "macos")]
        if let EitherTransport::Bluetooth(bluetooth) = transport {
            return Self::Bluetooth(bluetooth.address().clone());
        }
        #[cfg(target_os = "linux")]
        if let EitherTransport::Rfcomm(socket) = transport {
            return Self::Bluetooth(socket.address().clone());
        }
        if transport.uses_bluetooth() {
            return Self::BluetoothSerial(path.to_owned());
        }
        Self::Serial {
            path: path.to_owned(),
            baud,
        }
    }

    const fn interface(&self) -> PcOutputInterface {
        match self {
            Self::Serial { .. } => PcOutputInterface::Usb,
            Self::BluetoothSerial(_) => PcOutputInterface::Bluetooth,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Self::Bluetooth(_) => PcOutputInterface::Bluetooth,
        }
    }
}

/// Open the named port, else the only radio on USB, else the paired radio.
///
/// Nothing is opened if the search finds several. On macOS the paired radio is
/// found by the name `TH-D75`, and elsewhere by its Bluetooth serial port.
pub(crate) fn discover_and_open_transport(
    port: Option<&str>,
    baud: NonZeroU32,
) -> Result<(String, EitherTransport), OpenFailure> {
    if let Some(path) = port.filter(|path| *path != "auto") {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let Ok(address) = path.parse::<kenwood_transport::bluetooth::BluetoothAddress>() {
            return open_retry(Endpoint::Bluetooth(address));
        }
        #[cfg(not(target_os = "macos"))]
        if let Some(name) = path.strip_prefix("bluetooth:") {
            return open_retry(Endpoint::BluetoothSerial(name.to_owned()));
        }
        #[cfg(target_os = "windows")]
        if SerialTransport::discover_bluetooth()
            .map_err(OpenFailure::Transport)?
            .iter()
            .any(|entry| entry.port_name.eq_ignore_ascii_case(path))
        {
            return open_retry(Endpoint::BluetoothSerial(path.to_owned()));
        }
        return open_serial(path, baud);
    }
    let usb = SerialTransport::discover_usb().map_err(OpenFailure::Transport)?;
    if let Some(port) = SerialEndpoint::unique(usb, PcOutputInterface::Usb)? {
        return open_selected(&port, baud);
    }
    #[cfg(target_os = "macos")]
    {
        let bluetooth =
            kenwood_thd75::BluetoothTransport::open(None).map_err(OpenFailure::Transport)?;
        Ok((
            format!("bluetooth:{}", bluetooth.address()),
            EitherTransport::Bluetooth(bluetooth),
        ))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let bluetooth = SerialTransport::discover_bluetooth().map_err(OpenFailure::Transport)?;
        let port = SerialEndpoint::unique(bluetooth, PcOutputInterface::Bluetooth)?
            .ok_or(OpenFailure::Transport(TransportError::NotFound))?;
        open_selected(&port, baud)
    }
}
fn open_selected(
    port: &SerialEndpoint,
    baud: NonZeroU32,
) -> Result<(String, EitherTransport), OpenFailure> {
    let transport = port.open(baud).map_err(OpenFailure::Transport)?;
    Ok((port.path().to_owned(), EitherTransport::Serial(transport)))
}
fn open_serial(path: &str, baud: NonZeroU32) -> Result<(String, EitherTransport), OpenFailure> {
    SerialTransport::open_with_baud(path, baud)
        .map(|transport| (path.to_owned(), EitherTransport::Serial(transport)))
        .map_err(OpenFailure::Transport)
}

/// A radio with its reports from the first command on, so that a squelch that
/// opens before auto-information is confirmed is not missed.
struct ObservedRadio<T: Transport> {
    radio: Radio<T>,
    subscription: MonitorSubscription,
}

impl<T: Transport> ObservedRadio<T> {
    fn new(transport: T) -> Self {
        let mut radio = Radio::new(transport);
        let subscription = radio.monitor().pause();
        Self {
            radio,
            subscription,
        }
    }
}

/// Check the model, read the serial number and turn auto-information on.
/// Returns which radio it is.
async fn connect<T: Transport>(
    path: &str,
    endpoint: &Endpoint,
    transport: T,
) -> Result<(SerialInformation, ObservedRadio<T>), Box<ConnectFailure>> {
    let ObservedRadio {
        mut radio,
        subscription,
    } = ObservedRadio::new(transport);
    if let Err(error) = radio.identify().await {
        let (message, diagnosis) = if matches!(error, Error::OtherModel { .. }) {
            let message = format!("On {path} {error}. Choose another port with --port.");
            (message, None)
        } else {
            let diagnosis = radio.probe_silent_link().await;
            let message = format!(
                "The radio does not answer as a TH-D75: {error}. {}",
                diagnosis.guidance()
            );
            (message, Some(diagnosis))
        };
        let release = radio.disconnect().await.err();
        return Err(Box::new(ConnectFailure {
            message,
            cause: ConnectionCause::Radio(error),
            diagnosis,
            release,
            reports: None,
            retry: Some(endpoint.clone()),
        }));
    }
    let serial = match radio.get_serial_information().await {
        Ok(identity) => identity,
        Err(error) => {
            return Err(Box::new(ConnectFailure {
                message: format!("The serial number was not read: {error}"),
                cause: ConnectionCause::Radio(error),
                diagnosis: None,
                release: radio.disconnect().await.err(),
                reports: None,
                retry: Some(endpoint.clone()),
            }));
        }
    };
    if let Err(error) = radio.set_auto_info(true).await {
        // It can be on all the same.
        let end = leave(radio, Stage::Commands, Vec::new()).await;
        return Err(Box::new(ConnectFailure {
            message: format!("The radio did not turn auto-information on: {error}"),
            cause: ConnectionCause::Radio(error),
            diagnosis: None,
            release: end.release,
            reports: end.reports,
            retry: Some(endpoint.clone()),
        }));
    }
    Ok((
        serial,
        ObservedRadio {
            radio,
            subscription,
        },
    ))
}

/// Connect to the radio and start the task. Returns which radio it is.
pub(crate) async fn spawn_with_transport(
    path: &str,
    baud: NonZeroU32,
    transport: EitherTransport,
    tx: mpsc::UnboundedSender<Message>,
    cmd_rx: mpsc::Receiver<RadioCommand>,
) -> Result<(SerialInformation, RadioWorker), Box<ConnectFailure>> {
    let endpoint = Endpoint::from_transport(path, baud, &transport);
    let (serial, observed) = connect(path, &endpoint, transport).await?;
    let expected = serial.clone();
    let worker = RadioWorker::spawn(|stop, stage| {
        let inputs = WorkerInputs {
            endpoint,
            serial: expected,
            tx,
            commands: cmd_rx,
            stop,
            stage,
        };
        run_radio(
            observed,
            inputs,
            |endpoint, serial, tx, mut stop| async move {
                search(
                    &endpoint,
                    &serial,
                    &tx,
                    &mut stop,
                    open_replacements,
                    open_retry,
                )
                .await
            },
        )
    });
    Ok((serial, worker))
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    if *stop.borrow() {
        return;
    }
    let _changed = stop.wait_for(|stopped| *stopped).await;
}

struct WorkerInputs {
    endpoint: Endpoint,
    serial: SerialInformation,
    tx: mpsc::UnboundedSender<Message>,
    commands: mpsc::Receiver<RadioCommand>,
    stop: watch::Receiver<bool>,
    stage: watch::Sender<Stage>,
}

/// The radio that was lost, and its port. `None` if the program ends before it
/// is found.
type Found<T> = Result<Option<(String, ObservedRadio<T>)>, Box<WorkerCompletion>>;

async fn run_radio<T, F, Fut>(
    observed: ObservedRadio<T>,
    inputs: WorkerInputs,
    mut replace: F,
) -> WorkerCompletion
where
    T: Transport + 'static,
    F: FnMut(
            Endpoint,
            SerialInformation,
            mpsc::UnboundedSender<Message>,
            watch::Receiver<bool>,
        ) -> Fut
        + Send,
    Fut: Future<Output = Found<T>> + Send,
{
    let WorkerInputs {
        endpoint,
        serial,
        tx,
        mut commands,
        mut stop,
        stage,
    } = inputs;
    let ObservedRadio {
        mut radio,
        mut subscription,
    } = observed;
    let mut operations = Vec::new();
    loop {
        let action = run_cat(
            subscription,
            &mut radio,
            endpoint.interface(),
            &tx,
            &mut commands,
            &mut stop,
            &stage,
        )
        .await;
        match action {
            CatExit::Stop => break,
            CatExit::Aprs { band, source } => {
                let _previous = stage.send_replace(Stage::Kiss);
                let (restored, errors) =
                    aprs_mode::run(radio, band, source, &tx, &mut commands, &mut stop).await;
                radio = restored;
                if !radio.cat_recovery_required() {
                    let _previous = stage.send_replace(Stage::Commands);
                }
                if is_ended(&stop, &commands, &tx) {
                    operations = errors;
                    break;
                }
                for error in errors {
                    let _send = tx.send(Message::RadioError(RadioFailure(Arc::new(error))));
                }
                if !reconnect_required_after_mcp(&radio) {
                    subscription = radio.monitor().pause();
                    continue;
                }
            }
            CatExit::Reconnect(error) => {
                let _send = tx.send(Message::RadioError(RadioFailure(Arc::new(error))));
                if is_ended(&stop, &commands, &tx) {
                    break;
                }
            }
        }
        let _send = tx.send(Message::Disconnected);
        let mut lost = WorkerCompletion {
            stage: *stage.borrow(),
            reports: Some(ReportsOn::RadioLost),
            ..WorkerCompletion::default()
        };
        if let Err(error) = radio.disconnect().await {
            lost.release = Some(error);
            return lost;
        }
        let search = replace(endpoint.clone(), serial.clone(), tx.clone(), stop.clone());
        match refuse_during(search, &mut commands, &tx).await {
            Ok(Some((path, found))) => {
                radio = found.radio;
                subscription = found.subscription;
                let _previous = stage.send_replace(Stage::Commands);
                let _send = tx.send(Message::Reconnected(path));
            }
            Ok(None) => return lost,
            Err(failure) => {
                return WorkerCompletion {
                    stage: lost.stage,
                    reports: lost.reports,
                    ..*failure
                };
            }
        }
    }
    let stage = *stage.borrow();
    leave(radio, stage, operations).await
}

/// Whether the task has to end.
fn is_ended(
    stop: &watch::Receiver<bool>,
    commands: &mpsc::Receiver<RadioCommand>,
    tx: &mpsc::UnboundedSender<Message>,
) -> bool {
    *stop.borrow() || commands.is_closed() || tx.is_closed()
}

/// Wait for `search`, and refuse every command until then. It was meant for the
/// radio as it was before.
async fn refuse_during<R>(
    search: impl Future<Output = R>,
    commands: &mut mpsc::Receiver<RadioCommand>,
    tx: &mpsc::UnboundedSender<Message>,
) -> R {
    let refuse = |command| {
        let reason = CommandRejection::NoConnection;
        let _send = tx.send(Message::CommandRejected { command, reason });
    };
    tokio::pin!(search);
    let found = loop {
        tokio::select! {
            biased;
            found = &mut search => break found,
            Some(command) = commands.recv() => refuse(command),
        }
    };
    while let Ok(command) = commands.try_recv() {
        refuse(command);
    }
    found
}

enum CatExit {
    Stop,
    Reconnect(Error),
    Aprs {
        band: TncDataBand,
        source: Ax25Address,
    },
}

async fn run_cat<T: Transport>(
    mut subscription: MonitorSubscription,
    radio: &mut Radio<T>,
    interface: PcOutputInterface,
    tx: &mpsc::UnboundedSender<Message>,
    commands: &mut mpsc::Receiver<RadioCommand>,
    stop: &mut watch::Receiver<bool>,
    stage: &watch::Sender<Stage>,
) -> CatExit {
    if is_ended(stop, commands, tx) {
        return CatExit::Stop;
    }
    let (firmware_version, profile) = read_firmware_profile(radio).await;
    if radio.cat_recovery_required() {
        return CatExit::Reconnect(Error::CatRecoveryRequired);
    }
    let radio_type = radio
        .get_radio_type()
        .await
        .map(|kind| format!("{} v{}", kind.region(), kind.hardware_variant()))
        .unwrap_or_default();
    let _send = tx.send(Message::RadioIdentity {
        firmware_version,
        radio_type,
    });
    let mut poll = tokio::time::interval(POLL_INTERVAL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut health = None;
    let mut previous_fix = None;
    loop {
        let fix = radio.live_gps_fix();
        if fix != previous_fix {
            let _send = tx.send(Message::GpsFix(fix));
            previous_fix = fix;
        }
        let current = radio.link_health();
        if health != Some(current) {
            let _send = tx.send(Message::LinkHealth(current));
            health = Some(current);
        }
        if is_ended(stop, commands, tx) {
            return CatExit::Stop;
        }
        if reconnect_required_after_mcp(radio) {
            return CatExit::Reconnect(Error::CatRecoveryRequired);
        }
        let mut monitor = radio.resume_monitor(subscription);
        // An opening may arrive during an ordinary command, an entire poll
        // or an idle read. Only idle reads may be interrupted by the select.
        if let Err(error) = monitor.sample_pending().await {
            let _send = tx.send(Message::RadioError(RadioFailure(Arc::new(error))));
            subscription = monitor.pause();
            continue;
        }
        let command = tokio::select! {
            biased;
            () = stopped(stop) => return CatExit::Stop,
            command = commands.recv() => match command {
                Some(command) => Some(command),
                None => return CatExit::Stop,
            },
            event = monitor.next_event() => {
                let event = match event {
                    Ok(event) => event,
                    Err(error) => return CatExit::Reconnect(error),
                };
                if !publish_event(&monitor, &event, tx) {
                    return CatExit::Stop;
                }
                subscription = monitor.pause();
                continue;
            }
            _instant = poll.tick() => None,
        };
        subscription = monitor.pause();
        if let Some(command) = command {
            if command.uses_programming_mode() {
                let _previous = stage.send_replace(Stage::Programming);
            }
            let exit =
                dispatch_command(radio, &mut subscription, interface, tx, stop, command).await;
            if !radio.cat_recovery_required() {
                let _previous = stage.send_replace(Stage::Commands);
            }
            if let Some(exit) = exit {
                return exit;
            }
        } else {
            match poll_once(radio, profile, subscription, tx).await {
                Ok((values, paused)) => {
                    subscription = paused;
                    if tx.send(Message::RadioUpdate(values)).is_err() {
                        return CatExit::Stop;
                    }
                }
                Err(error) => {
                    let _send = tx.send(Message::LinkHealth(radio.link_health()));
                    return CatExit::Reconnect(error);
                }
            }
        }
    }
}

async fn dispatch_command<T: Transport>(
    radio: &mut Radio<T>,
    subscription: &mut MonitorSubscription,
    interface: PcOutputInterface,
    tx: &mpsc::UnboundedSender<Message>,
    stop: &mut watch::Receiver<bool>,
    command: RadioCommand,
) -> Option<CatExit> {
    if matches!(
        command,
        RadioCommand::ReadMemory | RadioCommand::ApplySetting(_) | RadioCommand::EnterAprs { .. }
    ) {
        let _send = tx.send(Message::StreamReset);
    }
    match command {
        RadioCommand::SetBluetooth(false) if interface == PcOutputInterface::Bluetooth => {
            let _send = tx.send(Message::Status(
                "Bluetooth is this connection. Turn it off by USB.".to_owned(),
            ));
        }
        RadioCommand::EnterAprs { band, source } => return Some(CatExit::Aprs { band, source }),
        RadioCommand::Reviewed(action) => {
            if matches!(&*action, Action::Journal(review) if review.is_local()) {
                let result = crate::journal::execute(radio, &action).await;
                let _send = tx.send(Message::Completed { action, result });
                return None;
            }
            let _send = tx.send(Message::StreamReset);
            let (result, restore) = reviewed(radio, &action).await;
            let _send = tx.send(Message::Completed { action, result });
            if let Err(error) = restore {
                return Some(CatExit::Reconnect(error));
            }
            *subscription = radio.monitor().pause();
        }
        RadioCommand::ReadMemory => {
            match read_memory(radio, tx, stop).await {
                Ok(image) => {
                    let _send = tx.send(Message::McpReadComplete(image));
                }
                Err(error) => {
                    let _send = tx.send(Message::McpError(McpFailure::Read(Arc::new(error))));
                }
            }
            *subscription = radio.monitor().pause();
        }
        RadioCommand::ApplySetting(edit) => {
            let result = match radio.verify_mcp_schema_target().await {
                Ok(()) => radio
                    .compare_exchange_memory_pages(std::slice::from_ref(edit.exchange()))
                    .await
                    .map_err(|error| McpFailure::Write(Arc::new(error))),
                Err(error) => Err(McpFailure::Preflight(Arc::new(error))),
            };
            match result {
                Ok(_) => {
                    let _send = tx.send(Message::McpSettingApplied(edit));
                }
                Err(error) => {
                    let _send = tx.send(Message::McpError(error));
                }
            }
            *subscription = radio.monitor().pause();
        }
        command @ (RadioCommand::ExitAprs | RadioCommand::SendAprsMessage { .. }) => {
            let _send = tx.send(Message::CommandRejected {
                command,
                reason: CommandRejection::AprsEnded,
            });
        }
        command => match execute_cat(radio, command).await {
            Ok(()) => {
                let _send = tx.send(Message::Status(
                    "The radio confirmed the command.".to_owned(),
                ));
            }
            Err(error) => {
                let _send = tx.send(Message::RadioError(RadioFailure(Arc::new(error))));
            }
        },
    }
    None
}

/// Read the memory, and tell after each page how far it is.
///
/// When the program ends, this ends after the page, and the radio takes
/// commands again.
async fn read_memory<T: Transport>(
    radio: &mut Radio<T>,
    tx: &mpsc::UnboundedSender<Message>,
    stop: &mut watch::Receiver<bool>,
) -> Result<MemoryImage, Error> {
    let early_end = McpStop::default();
    radio.set_mcp_stop(early_end.clone());
    let read = radio.read_memory_image_with_progress(|page, total| {
        let _send = tx.send(Message::McpProgress { page, total });
    });
    tokio::pin!(read);
    tokio::select! {
        biased;
        result = &mut read => return result,
        () = stopped(stop) => early_end.request(),
    }
    read.await
}

/// Do what was confirmed, with auto-information off, and turn it on again.
/// Returns the result, and separately whether that last step worked.
async fn reviewed<T: Transport>(
    radio: &mut Radio<T>,
    action: &Action,
) -> (Result<String, ActionFailure>, Result<(), Error>) {
    if matches!(action, Action::Beacon(_)) {
        return (
            Err(ActionFailure::memory_untouched(
                "APRS has ended. Your position was not sent.",
            )),
            Ok(()),
        );
    }
    let result = match radio.disable_auto_info_after_monitor().await {
        Ok(()) => crate::journal::execute(radio, action).await,
        Err(error) => Err(ActionFailure::memory_untouched(format_args!(
            "Auto-information stayed on, so nothing was changed. {error}"
        ))),
    };
    let restore = if reconnect_required_after_mcp(radio) {
        Err(Error::CatRecoveryRequired)
    } else {
        radio.set_auto_info(true).await
    };
    (result, restore)
}

/// Say that the radio reported more than this program could take.
fn lost_reports(missed: u64) -> Message {
    Message::Status(format!(
        "Lost reports of the radio: {missed}. The values are read again."
    ))
}

/// Tell the screen what the radio reported. After lost reports the values of
/// both bands count as unknown.
fn publish_event<T: Transport>(
    monitor: &CatMonitor<'_, T>,
    event: &MonitorEvent,
    tx: &mpsc::UnboundedSender<Message>,
) -> bool {
    match event {
        MonitorEvent::Notification {
            change: Some(change),
            ..
        } => {
            let (StateChange::Frequency { band }
            | StateChange::Mode { band }
            | StateChange::Squelch { band }
            | StateChange::BecameBusy { band }
            | StateChange::BecameIdle { band }
            | StateChange::SMeter { band }) = change
            else {
                return true;
            };
            tx.send(Message::Pushed(*change, *monitor.band(*band)))
                .is_ok()
        }
        MonitorEvent::Lagged { missed } => {
            tx.send(Message::StreamReset).is_ok() && tx.send(lost_reports(*missed)).is_ok()
        }
        _ => true,
    }
}

async fn execute_cat<T: Transport>(
    radio: &mut Radio<T>,
    command: RadioCommand,
) -> Result<(), Error> {
    match command {
        RadioCommand::TuneChannel { band, channel } => radio.tune_channel(band, channel).await?,
        RadioCommand::FreqUp(band) => {
            radio.set_band(band).await?;
            let _frequency = radio.frequency_up().await?;
        }
        RadioCommand::FreqDown(band) => {
            radio.set_band(band).await?;
            let _frequency = radio.frequency_down().await?;
        }
        RadioCommand::SetSquelch { band, level } => radio.set_squelch(band, level).await?,
        RadioCommand::SetAttenuator { band, enabled } => {
            radio.set_attenuator(band, enabled).await?;
        }
        RadioCommand::SetOperatingMode { band, mode } => {
            radio.set_operating_mode(band, mode).await?;
        }
        RadioCommand::SetBandMode(mode) => radio.set_band_mode(mode).await?,
        RadioCommand::SetBluetooth(enabled) => radio.set_bluetooth(enabled).await?,
        RadioCommand::SetVox(enabled) => radio.set_vox(enabled).await?,
        RadioCommand::SetVoxGain(gain) => radio.set_vox_gain(gain).await?,
        RadioCommand::SetVoxDelay(delay) => radio.set_vox_delay(delay).await?,
        RadioCommand::SetPacketDataRate(rate) => radio.set_packet_data_rate(rate).await?,
        RadioCommand::SetBeaconMode(mode) => radio.set_beacon_mode(mode).await?,
        RadioCommand::SetGpsSettings(settings) => radio.set_gps_settings(settings).await?,
        RadioCommand::SetStepSize { band, step } => radio.set_step_size(band, step).await?,
        RadioCommand::SetPower { band, level } => radio.set_power_level(band, level).await?,
        RadioCommand::ReadMemory
        | RadioCommand::Reviewed(_)
        | RadioCommand::ApplySetting(_)
        | RadioCommand::EnterAprs { .. }
        | RadioCommand::ExitAprs
        | RadioCommand::SendAprsMessage { .. } => {
            unreachable!("session commands are dispatched before CAT execution")
        }
    }
    Ok(())
}

/// Whether this is the lost radio. Only `ID` and `AE` are sent.
async fn qualify_replacement<T: Transport>(
    radio: &mut Radio<T>,
    expected: &SerialInformation,
) -> Result<bool, Error> {
    let _model = radio.identify().await?;
    let identity = radio.get_serial_information().await?;
    Ok(&identity == expected)
}

/// Search for the radio with this serial number, until it is found or the
/// program ends. `find` names the ports to try, and `open` opens one.
///
/// Auto-information is on afterwards, unless the program ends.
async fn search<T: Transport + 'static>(
    endpoint: &Endpoint,
    serial: &SerialInformation,
    tx: &mpsc::UnboundedSender<Message>,
    stop: &mut watch::Receiver<bool>,
    find: impl Fn(Endpoint) -> Result<Vec<Endpoint>, OpenFailure> + Clone + Send + 'static,
    open: impl Fn(Endpoint) -> Result<(String, T), OpenFailure> + Clone + Send + 'static,
) -> Found<T> {
    loop {
        if *stop.borrow() || tx.is_closed() {
            return Ok(None);
        }
        let _send = tx.send(Message::Status(
            "Searching for the radio with the same serial number.".to_owned(),
        ));
        let (endpoint, find) = (endpoint.clone(), find.clone());
        let opened = tokio::task::spawn_blocking(move || find(endpoint)).await;
        let candidates = match opened {
            Ok(Ok(candidates)) => candidates,
            Ok(Err(error)) => {
                let _send = tx.send(Message::ConnectionError(Arc::new(error)));
                Vec::new()
            }
            Err(error) => {
                return Err(Box::new(WorkerCompletion {
                    task: Some(error),
                    ..WorkerCompletion::default()
                }));
            }
        };
        for candidate in candidates {
            if *stop.borrow() || tx.is_closed() {
                return Ok(None);
            }
            let open = open.clone();
            let opened = tokio::task::spawn_blocking(move || open(candidate)).await;
            let (path, transport) = match opened {
                Ok(Ok(opened)) => opened,
                Ok(Err(error)) => {
                    if error.prevents_replacement() {
                        return Err(Box::new(WorkerCompletion {
                            open: Some(error),
                            ..WorkerCompletion::default()
                        }));
                    }
                    let _send = tx.send(Message::ConnectionError(Arc::new(error)));
                    continue;
                }
                Err(error) => {
                    return Err(Box::new(WorkerCompletion {
                        task: Some(error),
                        ..WorkerCompletion::default()
                    }));
                }
            };
            let ObservedRadio {
                mut radio,
                subscription,
            } = ObservedRadio::new(transport);
            match qualify_replacement(&mut radio, serial).await {
                Ok(true) => {
                    // At the end of the program the reports only have to go off.
                    if !*stop.borrow()
                        && let Err(error) = radio.set_auto_info(true).await
                    {
                        let release = radio.disconnect().await.err();
                        if let Some(release) = release {
                            return Err(Box::new(WorkerCompletion {
                                operations: vec![error],
                                release: Some(release),
                                ..WorkerCompletion::default()
                            }));
                        }
                        let _send = tx.send(Message::RadioError(RadioFailure(Arc::new(error))));
                        continue;
                    }
                    let found = ObservedRadio {
                        radio,
                        subscription,
                    };
                    return Ok(Some((path, found)));
                }
                Ok(false) => {
                    let _send = tx.send(Message::Status(
                        "Another radio answered. It is not used.".to_owned(),
                    ));
                }
                Err(error) => {
                    let _send = tx.send(Message::RadioError(RadioFailure(Arc::new(error))));
                }
            }
            if let Err(error) = radio.disconnect().await {
                return Err(Box::new(WorkerCompletion {
                    release: Some(error),
                    ..WorkerCompletion::default()
                }));
            }
            if *stop.borrow() {
                return Ok(None);
            }
        }
        tokio::select! { () = stopped(stop) => return Ok(None), () = tokio::time::sleep(RECONNECT_INTERVAL) => {} }
    }
}
fn open_replacements(endpoint: Endpoint) -> Result<Vec<Endpoint>, OpenFailure> {
    match endpoint {
        Endpoint::Serial { path, baud } => {
            let mut paths = vec![path];
            for port in SerialTransport::discover_usb().map_err(OpenFailure::Transport)? {
                if !paths.contains(&port.port_name) {
                    paths.push(port.port_name);
                }
            }
            Ok(paths
                .into_iter()
                .map(|path| Endpoint::Serial { path, baud })
                .collect())
        }
        Endpoint::BluetoothSerial(path) => Ok(vec![Endpoint::BluetoothSerial(path)]),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        Endpoint::Bluetooth(address) => Ok(vec![Endpoint::Bluetooth(address)]),
    }
}
fn open_endpoint(endpoint: Endpoint) -> Result<EitherTransport, OpenFailure> {
    match endpoint {
        Endpoint::Serial { path, baud } => open_serial(&path, baud).map(|(_, transport)| transport),
        Endpoint::BluetoothSerial(path) => SerialTransport::open_bluetooth(&path)
            .map(EitherTransport::Serial)
            .map_err(OpenFailure::Transport),
        #[cfg(target_os = "linux")]
        Endpoint::Bluetooth(address) => tokio::runtime::Handle::current()
            .block_on(EitherTransport::connect_rfcomm(address))
            .map_err(OpenFailure::Transport),
        #[cfg(target_os = "macos")]
        Endpoint::Bluetooth(address) => {
            kenwood_thd75::BluetoothTransport::open(Some(address.as_str()))
                .map(EitherTransport::Bluetooth)
                .map_err(OpenFailure::Transport)
        }
    }
}

fn reconnect_required_after_mcp<T: Transport>(radio: &Radio<T>) -> bool {
    radio.cat_recovery_required() || *radio.link_state().borrow() == LinkState::Down
}

/// The value, or `None` if the radio refuses the command. An answer that does
/// not come ends the reading, because the next one could be misunderstood.
macro_rules! observation {
    ($radio:expr, $call:expr) => {
        match $call.await {
            Ok(value) => Some(value),
            Err(error) => {
                if $radio.cat_recovery_required()
                    || error.is_link_lost()
                    || matches!(error, Error::Timeout(_))
                {
                    return Err(error);
                }
                None
            }
        }
    };
}

async fn poll_once<T: Transport>(
    radio: &mut Radio<T>,
    profile: Option<FirmwareProfile>,
    subscription: MonitorSubscription,
    tx: &mpsc::UnboundedSender<Message>,
) -> Result<(RadioState, MonitorSubscription), Error> {
    let mut a = poll_band(radio, Band::A, &subscription).await?;
    let mut b = poll_band(radio, Band::B, &subscription).await?;
    let mut dstar_callsigns = <[Option<DstarCallsignEntry>; 6]>::default();
    for (number, entry) in (DstarSlot::MIN..).zip(&mut dstar_callsigns) {
        let slot = DstarSlot::new(number)?;
        *entry = observation!(radio, radio.get_dstar_callsign(slot));
    }
    let mut state = RadioState {
        dstar_callsigns,
        active_band: observation!(radio, radio.get_band()),
        battery_level: observation!(radio, radio.get_battery_level()),
        band_mode: observation!(radio, radio.get_band_mode()),
        bluetooth: observation!(radio, radio.get_bluetooth()),
        vox: observation!(radio, radio.get_vox()),
        vox_gain: observation!(radio, radio.get_vox_gain()),
        vox_delay: observation!(radio, radio.get_vox_delay()),
        af_gain: observation!(radio, radio.get_af_gain()),
        gps_settings: observation!(radio, radio.get_gps_settings()),
        gps_sentences: observation!(radio, radio.get_gps_sentences()),
        tnc: observation!(radio, radio.get_tnc_mode()),
        beacon_mode: observation!(radio, radio.get_beacon_mode()),
        packet_data_rate: observation!(radio, radio.get_packet_data_rate()),
        fine_step: observation!(radio, radio.get_fine_step()),
        filter_width_ssb: observation!(
            radio,
            radio.get_filter_width(kenwood_thd75::types::FilterMode::Ssb)
        ),
        filter_width_cw: observation!(
            radio,
            radio.get_filter_width(kenwood_thd75::types::FilterMode::Cw)
        ),
        filter_width_am: observation!(
            radio,
            radio.get_filter_width(kenwood_thd75::types::FilterMode::Am)
        ),
        aprs_callsign: observation!(radio, radio.get_aprs_callsign()).flatten(),
        dstar_slot: observation!(radio, radio.get_dstar_slot()),
        fm_radio: observation!(radio, radio.get_fm_radio()),
        ..RadioState::default()
    };
    (state.gps_mode, state.dstar_gateway_mode) =
        poll_collision_sensitive_state(radio, profile).await?;
    let paused = reconcile_poll(radio, subscription, &mut a, &mut b, tx).await?;
    state.gps_reports = Some(radio.gps_report_count());
    state.band_a = a.state;
    state.band_b = b.state;
    Ok((state, paused))
}

/// The values of a band, and how many reports of the radio were waiting when
/// each of them was read.
struct BandPoll {
    state: BandState,
    before_frequency: usize,
    before_squelch: usize,
    before_mode: usize,
}

/// Take over what the radio reported while its values were read. A report that
/// is newer than a value replaces it. After lost reports the older values are
/// unknown.
async fn reconcile_poll<T: Transport>(
    radio: &mut Radio<T>,
    subscription: MonitorSubscription,
    a: &mut BandPoll,
    b: &mut BandPoll,
    tx: &mpsc::UnboundedSender<Message>,
) -> Result<MonitorSubscription, Error> {
    let queued = subscription.queued_notifications();
    let mut monitor = radio.resume_monitor(subscription);
    let mut index = 0usize;
    while index < queued {
        match monitor.next_event().await? {
            MonitorEvent::Lagged { missed } => {
                index = index.saturating_add(usize::try_from(missed).unwrap_or(usize::MAX));
                for poll in [&mut *a, &mut *b] {
                    if index > poll.before_frequency {
                        poll.state.frequency = None;
                    }
                    if index > poll.before_squelch {
                        poll.state.squelch = None;
                    }
                    if index > poll.before_mode {
                        poll.state.mode = None;
                    }
                }
                let _send = tx.send(lost_reports(missed));
            }
            MonitorEvent::Notification { response, .. } => {
                index = index.saturating_add(1);
                let poll = match response {
                    Response::Frequency { band, .. }
                    | Response::Squelch { band, .. }
                    | Response::OperatingMode { band, .. } => match band {
                        Band::A => &mut *a,
                        Band::B => &mut *b,
                    },
                    _ => continue,
                };
                match response {
                    Response::Frequency { frequency, .. } if index > poll.before_frequency => {
                        poll.state.frequency = Some(frequency);
                    }
                    Response::Squelch { level, .. } if index > poll.before_squelch => {
                        poll.state.squelch = Some(level);
                    }
                    Response::OperatingMode { mode, .. } if index > poll.before_mode => {
                        poll.state.mode = Some(mode);
                    }
                    _ => {}
                }
            }
            _ => break,
        }
    }
    for (band, poll) in [(Band::A, a), (Band::B, b)] {
        poll.state.s_meter = monitor.band(band).s_meter;
        poll.state.busy = monitor.band(band).busy;
    }
    Ok(monitor.pause())
}

async fn poll_band<T: Transport>(
    radio: &mut Radio<T>,
    band: Band,
    subscription: &MonitorSubscription,
) -> Result<BandPoll, Error> {
    let frequency = observation!(radio, radio.get_frequency(band));
    let before_frequency = subscription.queued_notifications();
    let squelch = observation!(radio, radio.get_squelch(band));
    let before_squelch = subscription.queued_notifications();
    let mode = observation!(radio, radio.get_operating_mode(band));
    let before_mode = subscription.queued_notifications();
    let state = BandState {
        frequency,
        squelch,
        mode,
        power_level: observation!(radio, radio.get_power_level(band)),
        attenuator: observation!(radio, radio.get_attenuator(band)),
        step_size: observation!(radio, radio.get_step_size(band)),
        tuning_mode: observation!(radio, radio.get_tuning_mode(band)),
        destination: observation!(radio, radio.get_frequency_full(band))
            .map(|channel| channel.ur_call),
        ..BandState::default()
    };
    Ok(BandPoll {
        state,
        before_frequency,
        before_squelch,
        before_mode,
    })
}
async fn read_firmware_profile<T: Transport>(
    radio: &mut Radio<T>,
) -> (
    Option<kenwood_thd75::FirmwareIdentity>,
    Option<FirmwareProfile>,
) {
    let identity = radio.get_firmware_version().await.ok();
    let profile = identity.as_ref().map(FirmwareProfile::from_identity);
    (identity, profile)
}
async fn poll_collision_sensitive_state<T: Transport>(
    radio: &mut Radio<T>,
    profile: Option<FirmwareProfile>,
) -> Result<(Option<GpsRadioMode>, Option<DvGatewayMode>), Error> {
    let gps = if profile.is_some_and(FirmwareProfile::supports_bare_gps_mode) {
        observation!(radio, radio.read_gps_mode())
    } else {
        None
    };
    let gateway = if profile.is_some_and(FirmwareProfile::supports_bare_gateway) {
        observation!(radio, radio.read_gateway())
    } else {
        None
    };
    Ok((gps, gateway))
}

#[cfg(test)]
pub(crate) mod dashboard_tests;

#[cfg(test)]
pub(crate) mod ending_tests;

#[cfg(test)]
mod memory_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::MockTransport;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A lost connection, which remembers what it could not send.
    #[derive(Debug)]
    struct CloseProbe {
        closes: Arc<AtomicUsize>,
        writes: Arc<Mutex<Vec<Vec<u8>>>>,
        fail: bool,
    }
    impl Transport for CloseProbe {
        fn write(&mut self, bytes: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
            std::future::poll_fn(move |_| {
                if let Ok(mut writes) = self.writes.lock() {
                    writes.push(bytes.to_vec());
                }
                std::task::Poll::Ready(Err(TransportError::Write(std::io::Error::other(
                    "fixture write failure",
                ))))
            })
        }
        fn read(
            &mut self,
            _bytes: &mut [u8],
        ) -> impl Future<Output = Result<usize, TransportError>> {
            std::future::poll_fn(|_| {
                std::task::Poll::Ready(Err(TransportError::Read(std::io::Error::other(
                    "unexpected fixture read",
                ))))
            })
        }
        fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
            std::future::poll_fn(move |_| {
                let _previous = self.closes.fetch_add(1, Ordering::AcqRel);
                std::task::Poll::Ready(if self.fail {
                    Err(TransportError::Disconnected(std::io::Error::other(
                        "fixture close failure",
                    )))
                } else {
                    Ok(())
                })
            })
        }
    }

    #[tokio::test]
    async fn stopped_worker_closes_once_and_preserves_release_failure()
    -> Result<(), Box<dyn std::error::Error>> {
        for fail in [false, true] {
            let closes = Arc::new(AtomicUsize::new(0));
            let writes = Arc::new(Mutex::new(Vec::new()));
            let radio = ObservedRadio::new(CloseProbe {
                closes: Arc::clone(&closes),
                writes: Arc::clone(&writes),
                fail,
            });
            let (_stop, stopped_rx) = watch::channel(true);
            let (stage, _current) = watch::channel(Stage::Commands);
            let (messages, _receiver) = mpsc::unbounded_channel();
            let (commands, receiver) = mpsc::channel(1);
            commands.try_send(RadioCommand::FreqUp(Band::A))?;
            let inputs = WorkerInputs {
                endpoint: Endpoint::Serial {
                    path: "fixture".to_owned(),
                    baud: NonZeroU32::new(9600).ok_or("nonzero baud")?,
                },
                serial: fixture_identity()?,
                tx: messages,
                commands: receiver,
                stop: stopped_rx,
                stage,
            };
            let completion = run_radio(
                radio,
                inputs,
                |_endpoint, _serial, _messages, _stop| async {
                    Err(Box::new(WorkerCompletion {
                        operations: vec![Error::CatRecoveryRequired],
                        ..WorkerCompletion::default()
                    }))
                },
            )
            .await;
            assert_eq!(
                closes.load(Ordering::Acquire),
                1,
                "worker did not complete exactly one close"
            );
            let writes = writes.lock().map_err(|_poisoned| "a panic elsewhere")?;
            assert_eq!(
                *writes,
                [b"AI 0\r"],
                "a stopped worker only turns the reports off"
            );
            drop(writes);
            assert!(
                matches!(completion.reports, Some(ReportsOn::Unconfirmed(_))),
                "{completion}"
            );
            assert_eq!(
                completion.release.is_some(),
                fail,
                "release failure was discarded"
            );
            assert!(
                completion.operations.is_empty(),
                "stopped worker attempted reconnect"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn another_model_is_named_and_not_asked_for_a_modem()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TM-D750\r");
        let (messages, _receiver) = mpsc::unbounded_channel();
        let (_commands, commands) = mpsc::channel(1);
        let started = spawn_with_transport(
            "some-port",
            NonZeroU32::new(9600).ok_or("nonzero fixture baud")?,
            EitherTransport::Mock(mock),
            messages,
            commands,
        )
        .await;
        let Err(failure) = started else {
            return Err("a session with another model began".into());
        };
        assert_eq!(
            failure.to_string(),
            "On some-port the radio is a TM-D750, not a TH-D75. Choose another port with --port."
        );
        assert_eq!(failure.diagnosis, None, "nothing else was asked");
        Ok(())
    }

    #[test]
    fn guided_retry_uses_the_retained_endpoint_without_discovery()
    -> Result<(), Box<dyn std::error::Error>> {
        let baud = NonZeroU32::new(9600).ok_or("nonzero fixture baud")?;
        let request = ConnectionRequest::Retained(Endpoint::Serial {
            path: "selected-radio".to_owned(),
            baud,
        });
        let (path, transport) = request.open_with(
            |_port, _baud| Err(OpenFailure::AmbiguousPorts(vec!["wrong-radio".to_owned()])),
            |endpoint| match endpoint {
                Endpoint::Serial { path, baud: actual } => {
                    assert_eq!(actual, baud);
                    Ok((path, EitherTransport::Mock(MockTransport::new())))
                }
                Endpoint::BluetoothSerial(_) => Err(OpenFailure::AmbiguousPorts(Vec::new())),
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                Endpoint::Bluetooth(_) => Err(OpenFailure::AmbiguousPorts(Vec::new())),
            },
        )?;
        assert_eq!(
            path, "selected-radio",
            "guidance retry rediscovered another radio"
        );
        let EitherTransport::Mock(mock) = transport else {
            return Err("fixture opened a real transport".into());
        };
        mock.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn startup_preserves_busy_before_the_auto_info_reply()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"AI 1\r", b"BY 0,1\rAI 1\r");
        mock.expect(b"FV\r", b"FV 1.03\r");
        mock.expect(b"TY\r", b"TY K,2\r");
        mock.expect(b"SM 0\r", b"SM 0,0004\r");
        let ObservedRadio {
            mut radio,
            subscription,
        } = ObservedRadio::new(mock);
        assert!(
            qualify_replacement(&mut radio, &fixture_identity()?).await?,
            "unexpected identity"
        );
        radio.set_auto_info(true).await?;
        let (messages, mut receiver) = mpsc::unbounded_channel();
        let (_stop, mut stopped_rx) = watch::channel(false);
        let (stage, _current) = watch::channel(Stage::Commands);
        let (_commands, mut commands) = mpsc::channel(1);
        let exit = run_cat(
            subscription,
            &mut radio,
            PcOutputInterface::Usb,
            &messages,
            &mut commands,
            &mut stopped_rx,
            &stage,
        )
        .await;
        assert!(
            matches!(exit, CatExit::Reconnect(Error::Transport(_))),
            "idle disconnect ignored"
        );
        let mut app = crate::app::App::new(String::new(), None);
        while let Ok(message) = receiver.try_recv() {
            let _redraw = app.update(message);
        }
        assert_eq!(app.state.band_a.busy, Some(true));
        assert_eq!(
            app.state.band_a.s_meter,
            Some(kenwood_thd75::types::SMeterReading::new(4)?)
        );
        assert_eq!(radio.link_health().exchanges, 6);
        Ok(())
    }

    #[tokio::test]
    async fn poll_merges_pushes_in_reply_order_before_a_relative_edit()
    -> Result<(), Box<dyn std::error::Error>> {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use kenwood_thd75::types::{Frequency, OperatingMode, SquelchLevel};
        let mut mock = MockTransport::new();
        mock.expect(b"FQ 0\r", b"SQ 1,02\rMD 1,1\rFQ 0,0145000000\r");
        mock.expect(b"SQ 0\r", b"FQ 0,0145750000\rSQ 0,01\r");
        mock.expect(b"MD 0\r", b"MD 0,0\r");
        mock.expect(b"PC 0\r", b"FQ 1,0430000000\rN\r");
        mock.expect(b"RA 0\r", b"N\r");
        mock.expect(b"SF 0\r", b"N\r");
        mock.expect(b"VM 0\r", b"N\r");
        mock.expect(b"FO 0\r", b"N\r");
        mock.expect(b"FQ 1\r", b"BY 1,1\rFQ 1,0431500000\r");
        mock.expect(b"SQ 1\r", b"SQ 1,04\r");
        mock.expect(b"MD 1\r", b"SQ 0,03\rMD 1,2\r");
        mock.expect(b"PC 1\r", b"N\r");
        mock.expect(b"RA 1\r", b"N\r");
        mock.expect(b"SF 1\r", b"MD 0,1\rN\r");
        mock.expect(b"VM 1\r", b"N\r");
        mock.expect(b"FO 1\r", b"N\r");
        mock.expect(b"SM 1\r", b"SM 1,0003\r");
        let ObservedRadio {
            mut radio,
            subscription,
        } = ObservedRadio::new(mock);
        let (messages, _receiver) = mpsc::unbounded_channel();
        let mut a = poll_band(&mut radio, Band::A, &subscription).await?;
        let mut b = poll_band(&mut radio, Band::B, &subscription).await?;
        let paused = reconcile_poll(&mut radio, subscription, &mut a, &mut b, &messages).await?;
        assert_eq!(
            paused.queued_notifications(),
            0,
            "pending push can overwrite the poll"
        );
        assert_eq!(a.state.frequency, Some(Frequency::new(145_750_000)));
        assert_eq!(a.state.mode, Some(OperatingMode::Dv));
        assert_eq!(a.state.squelch, Some(SquelchLevel::new(3)?));
        assert_eq!(b.state.frequency, Some(Frequency::new(431_500_000)));
        assert_eq!(b.state.mode, Some(OperatingMode::Am));
        assert_eq!(b.state.squelch, Some(SquelchLevel::new(4)?));
        assert_eq!(b.state.busy, Some(true));
        let mut monitor = radio.resume_monitor(paused);
        monitor.sample_pending().await?;
        let _event = monitor.next_event().await?;
        assert_eq!(
            monitor.band(Band::B).s_meter,
            Some(kenwood_thd75::types::SMeterReading::new(3)?)
        );
        let (commands, mut receiver) = crate::event::command_channel(messages);
        let mut app = crate::app::App::new(String::new(), None);
        app.cmd_tx = Some(commands);
        app.focus = crate::app::Pane::BandB;
        assert!(app.update(Message::RadioUpdate(RadioState {
            band_a: a.state,
            band_b: b.state,
            ..RadioState::default()
        })));
        assert!(app.update(Message::Key(KeyEvent::new(
            KeyCode::Char(']'),
            KeyModifiers::NONE
        ))));
        let RadioCommand::SetSquelch { band, level } = receiver.try_recv()? else {
            return Err("relative adjustment did not queue a squelch edit".into());
        };
        assert_eq!((band, level), (Band::B, SquelchLevel::new(5)?));
        Ok(())
    }

    #[tokio::test]
    async fn poll_gap_discards_older_fields_but_keeps_newer_replies()
    -> Result<(), Box<dyn std::error::Error>> {
        use kenwood_thd75::types::{Frequency, OperatingMode, SquelchLevel};
        let mut mock = MockTransport::new();
        let mut burst = b"BY 1,0\r".repeat(65);
        burst.extend_from_slice(b"ID TH-D75\r");
        mock.expect(b"ID\r", burst);
        let ObservedRadio {
            mut radio,
            subscription,
        } = ObservedRadio::new(mock);
        let _model = radio.identify().await?;
        let poll = || BandPoll {
            state: BandState {
                frequency: Some(Frequency::new(145_500_000)),
                squelch: Some(SquelchLevel::OPEN),
                mode: Some(OperatingMode::Fm),
                ..BandState::default()
            },
            before_frequency: 0,
            before_squelch: 1,
            before_mode: 65,
        };
        let (mut a, mut b) = (poll(), poll());
        let (messages, mut feedback) = mpsc::unbounded_channel();
        let paused = reconcile_poll(&mut radio, subscription, &mut a, &mut b, &messages).await?;
        assert_eq!(paused.queued_notifications(), 0);
        assert_eq!(radio.link_health().missed_notifications, 1);
        assert!(
            matches!(feedback.try_recv()?, Message::Status(_)),
            "gap not reported"
        );
        assert_eq!(b.state.busy, Some(false));
        for observation in [a.state, b.state] {
            assert_eq!(observation.frequency, None);
            assert_eq!(observation.squelch, Some(SquelchLevel::OPEN));
            assert_eq!(observation.mode, Some(OperatingMode::Fm));
        }
        Ok(())
    }

    #[tokio::test]
    async fn idle_monitor_cancels_superseded_samples_and_reports_gaps()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut mock = MockTransport::new();
        mock.expect(b"FV\r", b"FV 1.03\r");
        let mut burst = b"BY 0,1\r".repeat(65);
        burst.extend_from_slice(b"TY K,2\rBY 0,0\rFQ 0,0145500000\rBY 1,1\r");
        mock.expect(b"TY\r", burst);
        mock.expect(b"SM 1\r", b"SM 1,0003\r");
        let mut radio = Radio::new(mock);
        let (messages, mut receiver) = mpsc::unbounded_channel();
        let (_stop, mut stopped_rx) = watch::channel(false);
        let (stage, _current) = watch::channel(Stage::Commands);
        let (_commands, mut commands) = mpsc::channel(1);
        let exit = run_cat(
            radio.monitor().pause(),
            &mut radio,
            PcOutputInterface::Usb,
            &messages,
            &mut commands,
            &mut stopped_rx,
            &stage,
        )
        .await;
        assert!(
            matches!(exit, CatExit::Reconnect(Error::Transport(_))),
            "idle read failure did not reconnect"
        );
        let mut app = crate::app::App::new(String::new(), None);
        app.state.band_b.busy = Some(false);
        let mut saw_reset = false;
        while let Ok(message) = receiver.try_recv() {
            let reset = matches!(message, Message::StreamReset);
            let _redraw = app.update(message);
            if reset {
                saw_reset = true;
                assert_eq!(app.state.band_b.busy, None, "pre-gap state leaked");
            }
        }
        assert!(
            saw_reset,
            "the overflowing CAT subscription kept stale data"
        );
        assert_eq!(
            app.state.band_a.frequency,
            Some(kenwood_thd75::types::Frequency::new(145_500_000))
        );
        assert_eq!(app.state.band_a.busy, Some(false));
        assert_eq!(
            app.state.band_a.s_meter,
            Some(kenwood_thd75::types::SMeterReading::ZERO)
        );
        assert_eq!(app.state.band_b.busy, Some(true));
        assert_eq!(
            app.state.band_b.s_meter,
            Some(kenwood_thd75::types::SMeterReading::new(3)?)
        );
        let health = app.link_health.ok_or("missing CAT health")?;
        assert_eq!(health.missed_notifications, 1);
        assert_eq!(
            health.exchanges, 3,
            "the closed band must not issue an SM read"
        );
        assert_eq!(health.errors, 0);
        Ok(())
    }

    #[tokio::test]
    async fn cancelled_or_closed_command_stream_starts_no_cat_reads()
    -> Result<(), Box<dyn std::error::Error>> {
        let (messages, _receiver) = mpsc::unbounded_channel();
        let (stop, mut stopped_rx) = watch::channel(true);
        let (stage, _current) = watch::channel(Stage::Commands);
        let (_commands, mut receiver) = mpsc::channel(1);
        let mut radio = Radio::new(MockTransport::new());
        assert!(
            matches!(
                run_cat(
                    radio.monitor().pause(),
                    &mut radio,
                    PcOutputInterface::Usb,
                    &messages,
                    &mut receiver,
                    &mut stopped_rx,
                    &stage
                )
                .await,
                CatExit::Stop
            ),
            "stop ignored before polling"
        );
        let _previous = stop.send_replace(false);
        receiver.close();
        assert!(
            matches!(
                run_cat(
                    radio.monitor().pause(),
                    &mut radio,
                    PcOutputInterface::Usb,
                    &messages,
                    &mut receiver,
                    &mut stopped_rx,
                    &stage
                )
                .await,
                CatExit::Stop
            ),
            "closed command receiver kept polling"
        );
        radio.disconnect().await?;
        Ok(())
    }

    fn fixture_identity() -> Result<SerialInformation, Box<dyn std::error::Error>> {
        Ok(SerialInformation::new(
            kenwood_thd75::SerialNumber::new("SYN00001")?,
            kenwood_thd75::ModelCode::new("K01")?,
        ))
    }

    #[tokio::test]
    async fn replacement_serial_is_proved_before_any_mutating_command()
    -> Result<(), Box<dyn std::error::Error>> {
        let expected = fixture_identity()?;
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE SYN00002,K01\r");
        let mut radio = Radio::new(mock);
        assert!(
            !qualify_replacement(&mut radio, &expected).await?,
            "another physical radio passed replacement identity"
        );
        radio.disconnect().await?;
        Ok(())
    }

    #[tokio::test]
    async fn replacement_rejects_changed_model_code() -> Result<(), Box<dyn std::error::Error>> {
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE SYN00001,E01\r");
        let mut radio = Radio::new(mock);
        assert!(
            !qualify_replacement(&mut radio, &fixture_identity()?).await?,
            "accepted a different model code"
        );
        radio.disconnect().await?;
        Ok(())
    }

    #[test]
    fn opaque_bluetooth_retry_preserves_interface() -> Result<(), Box<dyn std::error::Error>> {
        let ports = open_replacements(Endpoint::BluetoothSerial("COM7".to_owned()))?;
        assert!(
            matches!(ports.as_slice(), [Endpoint::BluetoothSerial(path)] if path == "COM7"),
            "lost SPP port"
        );
        Ok(())
    }

    #[tokio::test]
    async fn cancelled_shutdown_retains_join_until_the_connection_is_closed()
    -> Result<(), Box<dyn std::error::Error>> {
        let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
        let mut worker = RadioWorker::spawn(|mut stop, _stage| async move {
            stopped(&mut stop).await;
            let _closed = closed_rx.await;
            WorkerCompletion::default()
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(10), worker.shutdown())
                .await
                .is_err(),
            "shutdown did not wait for release"
        );
        assert!(
            worker.task.is_some(),
            "cancelled shutdown abandoned its task"
        );
        closed_tx
            .send(())
            .map_err(|()| "release task disappeared")?;
        assert!(worker.shutdown().await?.is_clean());
        assert!(worker.task.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn unknown_and_automation_firmware_skip_collision_sensitive_reads()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut mock = MockTransport::new();
        mock.expect(b"FV\r", b"FV 1.03.AZM\r");
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(mock);
        let (_, profile) = read_firmware_profile(&mut radio).await;
        assert_eq!(profile, Some(FirmwareProfile::AzimuthAutomation));
        assert_eq!(
            poll_collision_sensitive_state(&mut radio, profile).await?,
            (None, None)
        );
        assert_eq!(
            poll_collision_sensitive_state(&mut radio, None).await?,
            (None, None)
        );
        assert_eq!(
            radio.identify().await?.model,
            kenwood_thd75::RadioModel::ThD75
        );
        Ok(())
    }

    #[tokio::test]
    async fn unavailable_band_observations_are_not_false_or_zero()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut mock = MockTransport::new();
        for command in [
            b"FQ 0\r".as_slice(),
            b"SQ 0\r",
            b"MD 0\r",
            b"PC 0\r",
            b"RA 0\r",
            b"SF 0\r",
            b"VM 0\r",
            b"FO 0\r",
        ] {
            mock.expect(command, b"N\r");
        }
        mock.expect(b"ID\r", b"ID TH-D75\r");
        let mut radio = Radio::new(mock);
        let subscription = radio.monitor().pause();
        let band = poll_band(&mut radio, Band::A, &subscription).await?.state;
        assert!(
            band.frequency.is_none()
                && band.squelch.is_none()
                && band.mode.is_none()
                && band.power_level.is_none()
                && band.attenuator.is_none()
                && band.step_size.is_none()
                && band.tuning_mode.is_none()
                && band.destination.is_none(),
            "failed reads invented observations"
        );
        assert!(
            band.busy.is_none() && band.s_meter.is_none(),
            "AI state was fabricated"
        );
        assert_eq!(
            radio.identify().await?.model,
            kenwood_thd75::RadioModel::ThD75
        );
        Ok(())
    }
}
