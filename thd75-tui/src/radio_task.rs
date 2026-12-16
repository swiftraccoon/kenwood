//! Retained radio task, checked reconnect identity, CAT observations and APRS cleanup.

use std::fmt;
use std::future::Future;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use kenwood_thd75::protocol::Response;
use kenwood_thd75::radio::LinkState;
use kenwood_thd75::transport::{
    EitherTransport, SerialEndpoint, SerialSelectionError, SerialTransport,
};
use kenwood_thd75::types::{
    Band, DvGatewayMode, GpsRadioMode, PcOutputInterface, SerialInformation,
};
use kenwood_thd75::{
    CatMonitor, Error, FirmwareProfile, LinkDiagnosis, MonitorEvent, MonitorSubscription, Radio,
    StateChange,
};
use kenwood_transport::{Transport, TransportError};
use tokio::sync::{mpsc, watch};

use crate::app::{BandState, Message, RadioState};
use crate::editor::Action;
use crate::event::{CommandRejection, RadioCommand};

/// Interval between complete CAT observation passes.
const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Delay between unsuccessful replacement searches.
const RECONNECT_INTERVAL: Duration = Duration::from_secs(1);

/// MCP failure retaining the model's full progress and independent cleanup errors.
#[derive(Debug, Clone)]
pub(crate) enum McpFailure {
    /// Reading a complete memory image failed.
    Read(Arc<Error>),
    /// Schema identification failed before the write transaction.
    Preflight(Arc<Error>),
    /// Comparing or writing a page failed.
    Write(Arc<kenwood_thd75::radio::programming::McpPageExchangeError>),
}
impl fmt::Display for McpFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(formatter, "MCP read failed: {error}"),
            Self::Preflight(error) => write!(formatter, "MCP write preflight failed: {error}"),
            Self::Write(error) => write!(formatter, "guarded MCP write failed: {error}"),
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

/// One failed radio operation, without erasing the library error classification.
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

/// Backend discovery or opening refusal with its original transport diagnostics.
#[derive(Debug)]
pub(crate) enum OpenFailure {
    /// The selected backend failed discovery or opening.
    Transport(TransportError),
    /// More than one distinct serial endpoint matched discovery.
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
    /// Whether the backend reported an unconfirmed release that forbids another open.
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
                "multiple TH-D75 ports found ({}); select --port explicitly",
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

/// Connection failure and any independent failure to close its open connection.
#[derive(Debug)]
pub(crate) struct ConnectFailure {
    cause: ConnectionCause,
    /// Operator-facing connection failure.
    pub(crate) message: String,
    /// Protocol probe classification, when a probe completed.
    pub(crate) diagnosis: Option<LinkDiagnosis>,
    /// Failure to close the rejected connection.
    pub(crate) release: Option<Error>,
    retry: Option<Endpoint>,
}
impl ConnectFailure {
    /// Describe a failure before an open connection exists.
    pub(crate) fn generic(error: OpenFailure) -> Self {
        Self {
            message: error.to_string(),
            cause: ConnectionCause::Open(error),
            diagnosis: None,
            release: None,
            retry: None,
        }
    }
    /// Transfer the exact selected endpoint for a guided retry without discovery.
    pub(crate) const fn take_retry_endpoint(&mut self) -> Option<Endpoint> {
        self.retry.take()
    }
}
impl fmt::Display for ConnectFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)?;
        if let Some(error) = &self.release {
            write!(formatter, "; connection close failed: {error}")?;
        }
        Ok(())
    }
}
impl std::error::Error for ConnectFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.cause)
    }
}

/// Radio operation and connection-release failures observed during task completion.
#[derive(Debug, Default)]
pub(crate) struct WorkerCompletion {
    /// Every failed operation that prevented orderly CAT restoration.
    pub(crate) operations: Vec<Error>,
    /// Failure to close the last retained connection.
    pub(crate) release: Option<Error>,
    /// A retained blocking/open task ended by unwinding or cancellation.
    pub(crate) task: Option<tokio::task::JoinError>,
    /// An open failure whose backend could not confirm resource release.
    pub(crate) open: Option<OpenFailure>,
}
impl WorkerCompletion {
    /// Whether all required mode restoration and connection release completed.
    pub(crate) const fn is_clean(&self) -> bool {
        self.operations.is_empty()
            && self.release.is_none()
            && self.task.is_none()
            && self.open.is_none()
    }
}
impl fmt::Display for WorkerCompletion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for error in &self.operations {
            write!(formatter, "radio operation failed: {error}; ")?;
        }
        if let Some(error) = &self.task {
            write!(formatter, "transport task failed: {error}; ")?;
        }
        if let Some(error) = &self.open {
            write!(formatter, "transport open failed: {error}; ")?;
        }
        match &self.release {
            Some(error) => write!(formatter, "connection close failed: {error}"),
            None => formatter.write_str("connection closed"),
        }
    }
}

/// Stop notification and retained task handle; shutdown may be cancelled and retried.
#[derive(Debug)]
pub(crate) struct RadioWorker {
    stop: watch::Sender<bool>,
    task: Option<tokio::task::JoinHandle<WorkerCompletion>>,
}
impl RadioWorker {
    /// Whether the retained task has a completion or panic ready to observe.
    pub(crate) fn is_finished(&self) -> bool {
        self.task
            .as_ref()
            .is_none_or(tokio::task::JoinHandle::is_finished)
    }

    /// Signal shutdown without dropping the retained task or its open connection.
    pub(crate) fn request_stop(&self) {
        let _previous = self.stop.send_replace(true);
    }

    /// Finish the current operation, restore CAT from APRS, close, then join.
    ///
    /// Completion is consumed once. A cancelled wait retains the task for retry;
    /// calls after a completed join return an empty completion record.
    pub(crate) async fn shutdown(&mut self) -> Result<WorkerCompletion, tokio::task::JoinError> {
        self.request_stop();
        let result = match self.task.as_mut() {
            Some(task) => task.await,
            None => return Ok(WorkerCompletion::default()),
        };
        self.task = None;
        result
    }
}
impl Drop for RadioWorker {
    fn drop(&mut self) {
        self.request_stop();
    }
}

/// Endpoint used for replacement searches after the original connection closes.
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

/// Fresh discovery or a retry pinned to the endpoint that already opened.
#[derive(Debug)]
pub(crate) enum ConnectionRequest {
    /// Select one initial connection using the requested serial options.
    Discover {
        port: Option<String>,
        baud: NonZeroU32,
    },
    /// Reopen the exact previously selected endpoint without rediscovery.
    Retained(Endpoint),
}
impl ConnectionRequest {
    /// Open through the selected model transport policy.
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

/// Open exactly one discovered serial port, or the native TH-D75 Bluetooth name.
///
/// Serial ambiguity is rejected before opening. Native name selection rejects
/// duplicate paired names; reconnect retains the actual opened Bluetooth address.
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

/// Retain pushes from the first identity exchange, including a busy transition
/// before the auto-information acknowledgement. Identity checks still precede
/// every command that changes a setting.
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

/// Prove CAT identity and retain the task before enabling UI keyboard input.
pub(crate) async fn spawn_with_transport(
    path: String,
    baud: NonZeroU32,
    transport: EitherTransport,
    tx: mpsc::UnboundedSender<Message>,
    cmd_rx: mpsc::Receiver<RadioCommand>,
) -> Result<(String, RadioWorker), Box<ConnectFailure>> {
    let endpoint = Endpoint::from_transport(&path, baud, &transport);
    let ObservedRadio {
        mut radio,
        subscription,
    } = ObservedRadio::new(transport);
    if let Err(error) = radio.identify().await {
        let diagnosis = radio.probe_silent_link().await;
        let release = radio.disconnect().await.err();
        return Err(Box::new(ConnectFailure {
            message: format!(
                "Could not establish CAT control: {error}. {}",
                diagnosis.guidance()
            ),
            cause: ConnectionCause::Radio(error),
            diagnosis: Some(diagnosis),
            release,
            retry: Some(endpoint),
        }));
    }
    let serial = match radio.get_serial_information().await {
        Ok(identity) => identity,
        Err(error) => {
            return Err(Box::new(ConnectFailure {
                message: format!("CAT serial identity unavailable: {error}"),
                cause: ConnectionCause::Radio(error),
                diagnosis: None,
                release: radio.disconnect().await.err(),
                retry: Some(endpoint),
            }));
        }
    };
    if let Err(error) = radio.set_auto_info(true).await {
        return Err(Box::new(ConnectFailure {
            message: format!("Auto-information setup failed: {error}"),
            cause: ConnectionCause::Radio(error),
            diagnosis: None,
            release: radio.disconnect().await.err(),
            retry: Some(endpoint),
        }));
    }
    let (stop, stopped) = watch::channel(false);
    let inputs = WorkerInputs {
        endpoint,
        serial,
        tx,
        commands: cmd_rx,
        stop: stopped,
    };
    let task = tokio::spawn(run_radio(
        ObservedRadio {
            radio,
            subscription,
        },
        inputs,
        |endpoint, serial, tx, mut stop| async move {
            reconnect(&endpoint, &serial, &tx, &mut stop).await
        },
    ));
    Ok((
        path,
        RadioWorker {
            stop,
            task: Some(task),
        },
    ))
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
}

async fn run_radio<T, F, Fut>(
    observed: ObservedRadio<T>,
    inputs: WorkerInputs,
    mut replace: F,
) -> WorkerCompletion
where
    T: Transport,
    F: FnMut(
            Endpoint,
            SerialInformation,
            mpsc::UnboundedSender<Message>,
            watch::Receiver<bool>,
        ) -> Fut
        + Send,
    Fut: Future<Output = Result<Option<ObservedRadio<T>>, Box<WorkerCompletion>>> + Send,
{
    let WorkerInputs {
        endpoint,
        serial,
        tx,
        mut commands,
        mut stop,
    } = inputs;
    let ObservedRadio {
        mut radio,
        mut subscription,
    } = observed;
    let mut completion = WorkerCompletion::default();
    loop {
        let action = run_cat(
            subscription,
            &mut radio,
            endpoint.interface(),
            &tx,
            &mut commands,
            &mut stop,
        )
        .await;
        match action {
            CatExit::Stop => break,
            CatExit::Aprs(config) => {
                let (restored, errors) =
                    enter_aprs_session(radio, *config, &tx, &mut commands, &mut stop).await;
                radio = restored;
                if *stop.borrow() || commands.is_closed() || tx.is_closed() {
                    completion.operations = errors;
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
            }
        }
        let _send = tx.send(Message::Disconnected);
        if let Err(error) = radio.disconnect().await {
            completion.release = Some(error);
            return completion;
        }
        match replace(endpoint.clone(), serial.clone(), tx.clone(), stop.clone()).await {
            Ok(Some(replacement)) => {
                radio = replacement.radio;
                subscription = replacement.subscription;
            }
            Ok(None) => return completion,
            Err(failure) => return *failure,
        }
    }
    completion.release = radio.disconnect().await.err();
    completion
}

enum CatExit {
    Stop,
    Reconnect(Error),
    Aprs(Box<kenwood_thd75::AprsClientConfig>),
}

async fn run_cat<T: Transport>(
    mut subscription: MonitorSubscription,
    radio: &mut Radio<T>,
    interface: PcOutputInterface,
    tx: &mpsc::UnboundedSender<Message>,
    commands: &mut mpsc::Receiver<RadioCommand>,
    stop: &mut watch::Receiver<bool>,
) -> CatExit {
    if *stop.borrow() || commands.is_closed() || tx.is_closed() {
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
        if *stop.borrow() || commands.is_closed() || tx.is_closed() {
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
            if let Some(exit) =
                dispatch_command(radio, &mut subscription, interface, tx, command).await
            {
                return exit;
            }
        } else {
            match poll_once(radio, profile, subscription, tx).await {
                Ok((state, paused)) => {
                    subscription = paused;
                    if tx.send(Message::RadioUpdate(state)).is_err() {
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
                "Use USB control to turn Bluetooth off.".to_owned(),
            ));
        }
        RadioCommand::EnterAprs { config } => return Some(CatExit::Aprs(config)),
        RadioCommand::Reviewed(action) => {
            if matches!(&*action, Action::Journal(review) if review.is_local()) {
                let result = crate::journal::execute(radio, &action)
                    .await
                    .map_err(|error| error.to_string());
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
            let progress = tx.clone();
            match radio
                .read_memory_image_with_progress(move |page, total| {
                    let _send = progress.send(Message::McpProgress { page, total });
                })
                .await
            {
                Ok(bytes) => {
                    let _send = tx.send(Message::McpReadComplete(bytes));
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
                reason: CommandRejection::WrongMode,
            });
        }
        command => match execute_cat(radio, command).await {
            Ok(()) => {
                let _send = tx.send(Message::Status("CAT command completed".to_owned()));
            }
            Err(error) => {
                let _send = tx.send(Message::RadioError(RadioFailure(Arc::new(error))));
            }
        },
    }
    None
}

/// Direct tuning requires AI off. The dashboard owns AI while connected.
/// Keep the operation outcome separate from a later AI restoration failure.
async fn reviewed<T: Transport>(
    radio: &mut Radio<T>,
    action: &Action,
) -> (Result<String, String>, Result<(), Error>) {
    if matches!(action, Action::Beacon(_)) {
        return (
            Err("APRS session closed. Position withheld.".into()),
            Ok(()),
        );
    }
    let result = match radio.disable_auto_info_after_monitor().await {
        Ok(()) => crate::journal::execute(radio, action)
            .await
            .map_err(|error| error.to_string()),
        Err(error) => Err(format!("Cannot pause auto-information. {error}")),
    };
    let restore = if reconnect_required_after_mcp(radio) {
        Err(Error::CatRecoveryRequired)
    } else {
        radio.set_auto_info(true).await
    };
    (result, restore)
}

/// Send only observations from the current stream. A gap discards both bands.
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
            tx.send(Message::StreamReset).is_ok()
                && tx
                    .send(Message::Status(format!(
                        "Missed {missed} CAT notifications. Waiting for fresh observations."
                    )))
                    .is_ok()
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
        RadioCommand::SetUrcall { callsign, suffix } => radio.set_urcall(callsign, suffix).await?,
        RadioCommand::PrepareReflectorLink { name, module } => {
            radio.prepare_reflector_link(name, module).await?;
        }
        RadioCommand::PrepareReflectorUnlink => radio.prepare_reflector_unlink().await?,
        RadioCommand::SetCQ => radio.set_cq().await?,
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

/// Identify a replacement using only CAT reads before any state mutation.
async fn qualify_replacement<T: Transport>(
    radio: &mut Radio<T>,
    expected: &SerialInformation,
) -> Result<bool, Error> {
    let _model = radio.identify().await?;
    let identity = radio.get_serial_information().await?;
    Ok(&identity == expected)
}

async fn reconnect(
    endpoint: &Endpoint,
    serial: &SerialInformation,
    tx: &mpsc::UnboundedSender<Message>,
    stop: &mut watch::Receiver<bool>,
) -> Result<Option<ObservedRadio<EitherTransport>>, Box<WorkerCompletion>> {
    loop {
        if *stop.borrow() || tx.is_closed() {
            return Ok(None);
        }
        let _send = tx.send(Message::Status(
            "Searching for the same CAT serial identity".to_owned(),
        ));
        let endpoint = endpoint.clone();
        let opened = tokio::task::spawn_blocking(move || open_replacements(endpoint)).await;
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
        // Each candidate is opened only after the previous candidate is closed.
        for candidate in candidates {
            if *stop.borrow() || tx.is_closed() {
                return Ok(None);
            }
            let opened = tokio::task::spawn_blocking(move || open_retry(candidate)).await;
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
            let qualification = if *stop.borrow() {
                Ok(false)
            } else {
                qualify_replacement(&mut radio, serial).await
            };
            match qualification {
                Ok(true) if !*stop.borrow() => {
                    if let Err(error) = radio.set_auto_info(true).await {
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
                    let _send = tx.send(Message::Reconnected(path));
                    return Ok(Some(ObservedRadio {
                        radio,
                        subscription,
                    }));
                }
                Ok(_) => {
                    let _send = tx.send(Message::Status(
                        "Replacement CAT serial identity did not match".to_owned(),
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

/// Preserve read failures as unavailable; a lost or ambiguous stream stops the pass.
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
    let mut state = RadioState {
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
        dstar_urcall: observation!(radio, radio.get_urcall()),
        dstar_rpt1: observation!(radio, radio.get_rpt1()),
        dstar_rpt2: observation!(radio, radio.get_rpt2()),
        dstar_slot: observation!(radio, radio.get_dstar_slot()),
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

/// Each reply follows exactly this many already queued notifications.
struct BandPoll {
    state: BandState,
    before_frequency: usize,
    before_squelch: usize,
    before_mode: usize,
}

/// Drain notifications routed during the poll before publishing the snapshot.
/// Later pushes replace earlier replies. A gap invalidates only observations
/// that preceded the last lost frame.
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
                let _send = tx.send(Message::Status(format!(
                    "Missed {missed} CAT notifications during polling."
                )));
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

async fn enter_aprs_session<T: Transport>(
    radio: Radio<T>,
    config: kenwood_thd75::AprsClientConfig,
    tx: &mpsc::UnboundedSender<Message>,
    commands: &mut mpsc::Receiver<RadioCommand>,
    stop: &mut watch::Receiver<bool>,
) -> (Radio<T>, Vec<Error>) {
    let band = config.data_band();
    let local = config.source().cloned();
    let fix = radio.live_gps_fix();
    let mut client = match kenwood_thd75::AprsClient::start(radio, config).await {
        Ok(client) => client,
        Err(failure) => {
            let (radio, error) = *failure;
            let _send = tx.send(Message::AprsRecoveryFailed(error.to_string()));
            return (radio, vec![error]);
        }
    };
    let _send = tx.send(Message::GpsFix(fix));
    let _send = tx.send(Message::AprsStarted { band, local });
    let mut errors = Vec::new();
    if let Err(error) = run_aprs_loop(&mut client, fix, tx, commands, stop).await {
        errors.push(error);
    }
    let desynced = match client.stop().await {
        Ok(desynced) => desynced,
        Err((client, error)) => {
            errors.push(error);
            let _send = tx.send(Message::AprsRecoveryFailed(
                "KISS exit failed; connection must close".to_owned(),
            ));
            return ((*client).into_radio_recovery_required(), errors);
        }
    };
    match desynced.restore().await {
        Ok(radio) => {
            let _send = tx.send(Message::AprsStopped);
            (radio, errors)
        }
        Err(failure) => {
            let (desynced, error) = *failure;
            errors.push(error);
            let _send = tx.send(Message::AprsRecoveryFailed(
                "CAT restoration failed; connection must close".to_owned(),
            ));
            (desynced.into_radio_unproven(), errors)
        }
    }
}
async fn run_aprs_loop<T: Transport>(
    client: &mut kenwood_thd75::AprsClient<T>,
    fix: Option<kenwood_thd75::radio::live_gps::LiveGpsFix>,
    tx: &mpsc::UnboundedSender<Message>,
    commands: &mut mpsc::Receiver<RadioCommand>,
    stop: &mut watch::Receiver<bool>,
) -> Result<(), Error> {
    loop {
        if *stop.borrow() || tx.is_closed() {
            return Ok(());
        }
        tokio::select! {
            biased;
            () = stopped(stop) => return Ok(()),
            command = commands.recv() => match command {
                None | Some(RadioCommand::ExitAprs) => return Ok(()),
                Some(RadioCommand::Reviewed(action)) => {
                    let result = match &*action {
                        Action::Beacon(request) => request.send(client, fix).await.map_err(|error| error.to_string()),
                        _ => Err(CommandRejection::WrongMode.to_string()),
                    };
                    let _send = tx.send(Message::Completed { action, result });
                }
                Some(RadioCommand::SendAprsMessage {addressee,text}) => match client.queue_message(&addressee,&text) {
                    Ok(message_id) => { let _send = tx.send(Message::AprsMessageQueued {addressee,text,message_id}); }
                    Err(error) => { let _send = tx.send(Message::RadioError(RadioFailure(Arc::new(error)))); }
                },
                Some(command) => { let _send = tx.send(Message::CommandRejected {command,reason:CommandRejection::WrongMode}); }
            },
            event = client.next_event() => {
                // One RF packet can produce several client events. Timers can
                // produce events without receiving a packet at all.
                if let Some(packet) = client.take_last_rf_packet() {
                    let _send = tx.send(Message::PacketReceived {
                        source: packet.header.source,
                        received: std::time::Instant::now(),
                    });
                }
                match event {
                    Ok(Some(event)) => { if tx.send(Message::AprsEvent(Box::new(event))).is_err() { return Ok(()); } }
                    Ok(None) | Err(Error::Timeout(_)) => {},
                    Err(error) => return Err(error),
                }
            },
        }
    }
}

#[cfg(test)]
mod dashboard_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_transport::MockTransport;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug)]
    struct CloseProbe {
        closes: Arc<AtomicUsize>,
        writes: Arc<AtomicUsize>,
        fail: bool,
    }
    impl Transport for CloseProbe {
        fn write(&mut self, _bytes: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
            std::future::poll_fn(move |_| {
                let _previous = self.writes.fetch_add(1, Ordering::AcqRel);
                std::task::Poll::Ready(Err(TransportError::Write(std::io::Error::other(
                    "unexpected fixture write",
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
            let writes = Arc::new(AtomicUsize::new(0));
            let radio = ObservedRadio::new(CloseProbe {
                closes: Arc::clone(&closes),
                writes: Arc::clone(&writes),
                fail,
            });
            let (_stop, stopped_rx) = watch::channel(true);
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
            assert_eq!(
                writes.load(Ordering::Acquire),
                0,
                "stopped worker started another CAT operation"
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
        mock.expect(b"AE\r", b"AE C3C10368,K01\r");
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
        let (_commands, mut commands) = mpsc::channel(1);
        let exit = run_cat(
            subscription,
            &mut radio,
            PcOutputInterface::Usb,
            &messages,
            &mut commands,
            &mut stopped_rx,
        )
        .await;
        assert!(
            matches!(exit, CatExit::Reconnect(Error::Transport(_))),
            "idle disconnect ignored"
        );
        let mut app = crate::app::App::with_cache_path(String::new(), None);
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
        mock.expect(b"FQ 1\r", b"BY 1,1\rFQ 1,0431500000\r");
        mock.expect(b"SQ 1\r", b"SQ 1,04\r");
        mock.expect(b"MD 1\r", b"SQ 0,03\rMD 1,2\r");
        mock.expect(b"PC 1\r", b"N\r");
        mock.expect(b"RA 1\r", b"N\r");
        mock.expect(b"SF 1\r", b"MD 0,1\rN\r");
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
        let mut app = crate::app::App::with_cache_path(String::new(), None);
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
        let (_commands, mut commands) = mpsc::channel(1);
        let exit = run_cat(
            radio.monitor().pause(),
            &mut radio,
            PcOutputInterface::Usb,
            &messages,
            &mut commands,
            &mut stopped_rx,
        )
        .await;
        assert!(
            matches!(exit, CatExit::Reconnect(Error::Transport(_))),
            "idle read failure did not reconnect"
        );
        let mut app = crate::app::App::with_cache_path(String::new(), None);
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
                    &mut stopped_rx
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
                    &mut stopped_rx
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
            kenwood_thd75::SerialNumber::new("C3C10368")?,
            kenwood_thd75::ModelCode::new("K01")?,
        ))
    }

    #[tokio::test]
    async fn replacement_serial_is_proved_before_any_mutating_command()
    -> Result<(), Box<dyn std::error::Error>> {
        let expected = fixture_identity()?;
        let mut mock = MockTransport::new();
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE C5310165,K01\r");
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
        mock.expect(b"AE\r", b"AE C3C10368,E01\r");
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
        let (stop, mut stopped_rx) = watch::channel(false);
        let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            stopped(&mut stopped_rx).await;
            let _closed = closed_rx.await;
            WorkerCompletion::default()
        });
        let mut worker = RadioWorker {
            stop,
            task: Some(task),
        };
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
                && band.step_size.is_none(),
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
