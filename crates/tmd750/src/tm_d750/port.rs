//! Connecting to the radio, and waiting until it answers.

use std::io;
use std::time::Duration;

use kenwood_transport::TransportError;
use tokio::time::Instant;

use super::neighbors::OwnPorts;
use super::{Failure, TmD750, TmD750Error};
use crate::error::{Error, ProtocolError};
use crate::radio::readiness::{
    Answer, CloseFailure, ConnectionAttempt, ControlHost, ControlStage, Expectation, PANEL_START,
    READINESS_BUDGET, RETRY_INTERVAL, ReadinessEnding, ReadinessError, ReadinessOutcome,
    SettleOutcome, await_answer, await_settled, pause, settle_time, unless_cancelled,
};
use crate::radio::session::{SessionExit, SessionStep};
use crate::radio::{Identity, Radio};
use crate::transport::reenumeration::{Reenumeration, select_pinned};
use crate::transport::{Endpoint, Interface};
use crate::types::DvGatewayMode;

/// How long a call waits for a radio that an earlier one left in programming
/// mode. One that is turned off and on answers within this time.
const POWER_CYCLE_BUDGET: Duration = Duration::from_secs(30);

/// How long the next session needs no wait of its own at the panel's port. A
/// radio that has started since the last one gives no answer for longer.
const STAYS_STEADY: Duration = Duration::from_secs(5);

/// How long a call waits for the end of the last connection over Bluetooth. A
/// connection that was only dropped ends a moment later.
const BLUETOOTH_RELEASE: Duration = Duration::from_secs(3);
/// How often it tries meanwhile.
const RELEASE_INTERVAL: Duration = Duration::from_millis(250);

/// What is known about the radio before a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Condition {
    /// It answered the last time, or was not asked yet. A call asks it once.
    Answers,
    /// It may be starting: a connection was given out, on which anything can have
    /// been done, or the radio did not come back in time. A call that gets no
    /// answer waits for one.
    MayRestart,
    /// It was made to start again at this time. A call waits until it has.
    Restarts(Duration),
    /// It was left in programming mode, and answers when it was turned off and on.
    Stuck,
}

/// What is known about the panel's port. It goes away once more within some
/// seconds after the first answer of a radio that has started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelPort {
    /// Nothing says that the radio has just started.
    Unwatched,
    /// The radio answered at this time, and can have started just before.
    CanLeave(Duration),
    /// The port had stayed for long enough at this time.
    Steady(Duration),
}

/// How to wait for the radio.
struct Patience {
    /// When it began to start again. It is looked for once it can be back, or at
    /// once with `None`.
    since: Option<Duration>,
    /// How long to try then.
    budget: Duration,
    /// The radio that has to answer. With `None`, any is right.
    identity: Option<Identity>,
    /// DV Gateway Mode that it has to report. With `None`, any is right.
    gateway: Option<DvGatewayMode>,
}

impl Patience {
    /// To wait for whichever radio answers.
    const fn for_any_radio(budget: Duration) -> Self {
        Self {
            since: None,
            budget,
            identity: None,
            gateway: None,
        }
    }
}

/// Whether the next try has to end in the same way.
const fn is_final(failure: &Failure) -> bool {
    matches!(
        failure,
        Failure::Stopped
            | Failure::Bluetooth {
                source: TransportError::BluetoothUnsupported,
                ..
            }
            | Failure::Radio(
                Error::ModemOnThisPort | Error::Protocol(ProtocolError::UnexpectedIdentity { .. }),
            )
            | Failure::Close(_)
    )
}

/// Whether a radio that is starting can be the reason of `failure`.
fn can_be_starting(failure: &Failure) -> bool {
    match failure {
        Failure::PortInUse { .. } | Failure::PortUnsteady(_) => false,
        Failure::Port { source, .. } => source.kind() != io::ErrorKind::PermissionDenied,
        failure => !is_final(failure),
    }
}

/// Whether another connection is the reason of `error`.
fn is_in_use(error: &TransportError) -> bool {
    match error {
        // The system can report a port in use as one that is not there.
        TransportError::Open { source, .. } => matches!(
            source.kind(),
            io::ErrorKind::ResourceBusy | io::ErrorKind::NotFound
        ),
        TransportError::BluetoothHelper { source, .. } => {
            source.kind() == io::ErrorKind::WouldBlock
        }
        TransportError::RfcommConnect(source) => source.kind() == io::ErrorKind::ResourceBusy,
        _ => false,
    }
}

impl<H: ControlHost> TmD750<H> {
    /// Wait until the radio answers, for example because it was just turned on, and
    /// return which one it is.
    ///
    /// Every other call asks the radio once and fails when it gets no answer. It
    /// waits only for a radio that this program can have made to start again.
    ///
    /// ```no_run
    /// use std::time::Duration;
    ///
    /// use kenwood_tmd750::TmD750;
    /// use kenwood_tmd750::tm_d750::FindError;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// // A radio that is off has no USB port.
    /// let mut radio = loop {
    ///     match TmD750::find() {
    ///         Err(FindError::NoRadio) => tokio::time::sleep(Duration::from_secs(1)).await,
    ///         found => break found?,
    ///     }
    /// };
    /// println!("{}", radio.wait_until_ready(Duration::from_secs(60)).await?);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// For `timeout` it tries again and again, also while another program has the
    /// port and while this user may not open it: on Linux, both can be so for a
    /// moment when the port is new. It finishes a try that has begun, which takes
    /// up to ten seconds, or 40 over Bluetooth. A radio whose panel has stopped
    /// altogether can still have a USB port: at that one, a try takes about two
    /// minutes on macOS.
    ///
    /// The USB port of the operation panel is there before the panel has started.
    /// When it comes back during this call, it is left alone for [`PANEL_START`].
    /// It can go away once more after the first answer. So at that port this also
    /// waits until it has stayed for ten seconds, however long the radio has been
    /// on. At any other port, the next call that uses the panel's port as well,
    /// such as [`TmD750::start_terminal`], waits for that.
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`] with the reason of the last try. It does not try
    /// again when another device answers at the port, when the radio takes no
    /// commands there because of Terminal Mode ([`Error::ModemOnThisPort`]), and
    /// when [`TmD750::stop_when`] or a [`StopHandle`](super::StopHandle) ends the
    /// call.
    pub async fn wait_until_ready(&mut self, timeout: Duration) -> Result<Identity, TmD750Error> {
        self.await_dropped_call().await;
        let deadline = self.host.now().saturating_add(timeout);
        loop {
            self.check_stop()?;
            let failure = match self.ask_and_settle().await {
                Ok(identity) => {
                    self.condition = Condition::Answers;
                    self.identity = Some(identity.clone());
                    return Ok(identity);
                }
                Err(Failure::Radio(Error::Silent)) if self.condition == Condition::Stuck => {
                    Failure::InProgrammingMode
                }
                Err(failure) => failure,
            };
            if is_final(&failure) || self.host.now() >= deadline {
                return Err(failure.into());
            }
            self.pause(RETRY_INTERVAL).await;
            let is_back = self.look_again() && matches!(failure, Failure::PortMissing { .. });
            if is_back && self.endpoint.interface() == Some(Interface::PanelUsb) {
                let left = deadline.saturating_sub(self.host.now());
                self.pause(PANEL_START.min(left)).await;
            }
        }
    }

    /// Wait for `time`, or until the call is stopped.
    async fn pause(&mut self, time: Duration) {
        pause(&mut self.host, time, self.stop.flag()).await;
    }

    /// Ask the radio which one it is. At the panel's port, wait until that is
    /// steady, and ask once more.
    async fn ask_and_settle(&mut self) -> Result<Identity, Failure> {
        let identity = self.ask().await?;
        // So the next call waits for the panel's port if this one does not, or was
        // stopped meanwhile.
        if !self.is_steady_still() {
            self.panel = PanelPort::CanLeave(self.host.now());
        }
        if self.endpoint.interface() != Some(Interface::PanelUsb) {
            return Ok(identity);
        }
        self.endpoint = self.settle(self.endpoint.clone()).await?;
        self.ask().await
    }

    /// Ask the radio which one it is, on a connection for that.
    async fn ask(&mut self) -> Result<Identity, Failure> {
        self.host.stage(ControlStage::Commands);
        let endpoint = self.endpoint.clone();
        let (mut radio, identity) = self.open_at(&endpoint).await?;
        let recognized = self.recognize(&mut radio).await;
        self.close(radio.into_transport()).await?;
        recognized.map(|()| identity)
    }

    /// Take the path that the port of the radio has now, which can be another one
    /// after a start. Returns whether the port is there.
    fn look_again(&mut self) -> bool {
        let Some(port) = self.endpoint.serial() else {
            return false;
        };
        // Opening the port fails, too, when the ports are not listed.
        let ports = self
            .others
            .leave_out(self.host.enumerate().unwrap_or_default());
        let Reenumeration::Ready(port) = select_pinned(port, &ports) else {
            return false;
        };
        self.endpoint = port.into();
        true
    }

    /// Connect to the radio for what `stage` says, and check that a TM-D750
    /// answers.
    ///
    /// Before that it waits for the session of a call that was dropped, for a radio
    /// that is starting, and until the panel's port is steady if that is needed.
    pub(super) async fn open(
        &mut self,
        stage: ControlStage,
    ) -> Result<(Radio<H::Connection>, Identity), TmD750Error> {
        self.await_dropped_call().await;
        loop {
            self.check_stop()?;
            let patience = match self.condition {
                Condition::Answers | Condition::MayRestart => {
                    match self.open_in_use(stage).await {
                        Ok((radio, identity)) => {
                            self.condition = Condition::Answers;
                            self.identity = Some(identity.clone());
                            return Ok((radio, identity));
                        }
                        Err(failure)
                            if self.condition == Condition::MayRestart
                                && can_be_starting(&failure) => {}
                        Err(failure) => return Err(failure.into()),
                    }
                    Patience::for_any_radio(READINESS_BUDGET)
                }
                Condition::Restarts(since) => Patience {
                    since: Some(since),
                    identity: self.identity.clone(),
                    ..Patience::for_any_radio(READINESS_BUDGET)
                },
                Condition::Stuck => Patience::for_any_radio(POWER_CYCLE_BUDGET),
            };
            let may_restart = self.condition == Condition::MayRestart;
            match self.await_radio(patience).await {
                // `check_stop` ends the call then.
                Ok(()) | Err(Failure::Stopped) => {}
                // Ask once more: the reason of that failure says more than the end
                // of a wait.
                Err(_) if may_restart => self.condition = Condition::Answers,
                Err(failure) => return Err(failure.into()),
            }
        }
    }

    /// [`Self::open`] for a radio that answers.
    async fn open_in_use(
        &mut self,
        stage: ControlStage,
    ) -> Result<(Radio<H::Connection>, Identity), Failure> {
        self.host.stage(stage);
        let endpoint = self.endpoint.clone();
        self.endpoint = if stage == ControlStage::Programming {
            self.settle(endpoint).await?
        } else {
            self.steady(endpoint).await?
        };
        let endpoint = self.endpoint.clone();
        let (mut radio, identity) = self.open_at(&endpoint).await?;
        if let Err(failure) = self.recognize(&mut radio).await {
            let _closed = self.close(radio.into_transport()).await;
            return Err(failure);
        }
        Ok((radio, identity))
    }

    /// Connect to the radio at `endpoint`, and check that a TM-D750 answers there.
    pub(super) async fn open_at(
        &mut self,
        endpoint: &Endpoint,
    ) -> Result<(Radio<H::Connection>, Identity), Failure> {
        let mut radio = Radio::new(self.open_silently(endpoint).await?);
        let asked = unless_cancelled(radio.identify_or_end_kiss(), self.stop.flag()).await;
        let failure = match asked {
            Some(Ok(identity)) => return Ok((radio, identity)),
            Some(Err(error)) => Failure::Radio(error),
            None => self.stopped(),
        };
        let _closed = self.close(radio.into_transport()).await;
        Err(failure)
    }

    /// Connect to the radio at `endpoint`, and send nothing.
    pub(super) async fn open_silently(
        &mut self,
        endpoint: &Endpoint,
    ) -> Result<H::Connection, Failure> {
        let mut waited = Duration::ZERO;
        loop {
            let opening = self.host.open(endpoint, self.baud);
            let Some(opened) = unless_cancelled(opening, self.stop.flag()).await else {
                return Err(self.stopped());
            };
            match opened {
                Err(error)
                    if endpoint.uses_bluetooth()
                        && is_in_use(&error)
                        && waited < BLUETOOTH_RELEASE =>
                {
                    self.host.wait(RELEASE_INTERVAL).await;
                    waited += RELEASE_INTERVAL;
                }
                Err(error) => return Err(self.not_opened(endpoint, error)),
                Ok(connection) => return Ok(connection),
            }
        }
    }

    /// Why the radio was not reached at `endpoint`.
    fn not_opened(&mut self, endpoint: &Endpoint, error: TransportError) -> Failure {
        let port = endpoint.name().to_owned();
        let is_missing = endpoint.serial().is_some_and(|port| {
            let listed = self.host.enumerate();
            listed.is_ok_and(|listed| !listed.contains(port))
        });
        if is_missing {
            return Failure::PortMissing { port };
        }
        if is_in_use(&error) {
            return if endpoint.interface() == self.endpoint.interface() {
                Failure::PortInUse { port }
            } else {
                Failure::OtherPortInUse { port }
            };
        }
        if endpoint.uses_bluetooth() {
            return Failure::Bluetooth {
                radio: port,
                source: error,
            };
        }
        let source = match error {
            TransportError::Open { source, .. } => source,
            error => io::Error::other(error),
        };
        Failure::Port { port, source }
    }

    /// `endpoint`, after waiting until it stays if the radio has started since the
    /// last time.
    pub(super) async fn steady(&mut self, endpoint: Endpoint) -> Result<Endpoint, Failure> {
        match self.panel {
            PanelPort::CanLeave(_) => self.settle(endpoint).await,
            PanelPort::Unwatched | PanelPort::Steady(_) => Ok(endpoint),
        }
    }

    /// Whether an earlier wait for the panel's port still counts, as it does for
    /// [`STAYS_STEADY`].
    fn is_steady_still(&self) -> bool {
        matches!(
            self.panel,
            PanelPort::Steady(at) if self.host.now().saturating_sub(at) < STAYS_STEADY
        )
    }

    /// Wait until `endpoint` stays, if it is the panel's port and
    /// [is not steady still](Self::is_steady_still), and return where it is then.
    async fn settle(&mut self, endpoint: Endpoint) -> Result<Endpoint, Failure> {
        let Some(port) = endpoint.serial() else {
            return Ok(endpoint);
        };
        if self.is_steady_still() {
            return Ok(endpoint);
        }
        if endpoint.interface() == Some(Interface::PanelUsb) {
            self.observer.step(SessionStep::Settling);
        }
        let mut own = OwnPorts {
            host: &mut self.host,
            others: &mut self.others,
        };
        let report = await_settled(&mut own, port, self.stop.flag()).await;
        match report.outcome {
            SettleOutcome::Settled => {
                self.panel = PanelPort::Steady(self.host.now());
                Ok(report.endpoint.into())
            }
            SettleOutcome::NotRequired => Ok(endpoint),
            SettleOutcome::Cancelled => Err(self.stopped()),
            SettleOutcome::Failed(error) => Err(Failure::PortUnsteady(error)),
        }
    }

    /// Wait for a radio that was made to start again ([`Condition::Restarts`]),
    /// once the work of a call is done.
    ///
    /// The stop handle ends the wait and not the call, which has a result. The next
    /// call stops then, and the one after it waits for the rest of the time.
    pub(super) async fn await_restart(
        &mut self,
        identity: Identity,
        gateway: Option<DvGatewayMode>,
    ) -> Result<(), Failure> {
        let since = match self.condition {
            Condition::Restarts(since) => Some(since),
            Condition::Answers | Condition::MayRestart | Condition::Stuck => None,
        };
        let patience = Patience {
            since,
            budget: READINESS_BUDGET,
            identity: Some(identity),
            gateway,
        };
        match self.await_radio(patience).await {
            Err(Failure::Stopped) => Ok(()),
            waited => waited,
        }
    }

    /// Wait until the radio answers, and take the port at which it does.
    ///
    /// [`Failure::Stopped`] leaves the stop handle as it is.
    async fn await_radio(&mut self, patience: Patience) -> Result<(), Failure> {
        let first_wait = match patience.since {
            Some(_) => settle_time(&self.endpoint),
            None => Duration::ZERO,
        };
        let answer = Answer {
            since: patience.since.unwrap_or_else(|| self.host.now()),
            first_wait,
            budget: patience.budget,
            expected: Expectation {
                identity: patience.identity.as_ref(),
                gateway: patience.gateway,
            },
        };
        self.observer.step(SessionStep::Restarting);
        self.host.stage(ControlStage::ReadinessAfterProgramming);
        if let Some(since) = patience.since {
            self.note_others(since).await;
        }
        let mut own = OwnPorts {
            host: &mut self.host,
            others: &mut self.others,
        };
        let stop = self.stop.flag();
        let mut report = await_answer(&mut own, &self.endpoint, self.baud, answer, stop).await;
        if let Some(endpoint) = report.endpoint() {
            self.endpoint = endpoint.clone();
            self.condition = Condition::Answers;
            self.panel = PanelPort::CanLeave(self.host.now());
            return Ok(());
        }
        let last = report.attempts.pop();
        let Some(attempt) = last.filter(|_| report.ending != ReadinessEnding::Cancelled) else {
            return Err(Failure::Stopped);
        };
        let ReadinessOutcome::Failed(error) = attempt.outcome else {
            return Err(Failure::Stopped);
        };
        Err(self.not_back(error, attempt.connection))
    }

    /// Why the radio did not answer, given how the last try ended.
    fn not_back(
        &mut self,
        error: ReadinessError,
        connection: Option<ConnectionAttempt>,
    ) -> Failure {
        let is_stuck = self.condition == Condition::Stuck;
        if !is_stuck {
            self.condition = Condition::MayRestart;
        }
        let (endpoint, close) = connection.map_or((None, None), |connection| {
            (Some(connection.endpoint), connection.close)
        });
        if let Some(Err(failure @ CloseFailure::Host(_))) = close {
            return Failure::Close(failure);
        }
        match (error, endpoint) {
            (ReadinessError::Open(error), Some(endpoint)) => self.not_opened(&endpoint, error),
            (error @ (ReadinessError::Enumeration(_) | ReadinessError::Ambiguous { .. }), _) => {
                Failure::NoAnswer(error)
            }
            (ReadinessError::EndpointAbsent { .. }, _) if is_stuck => Failure::PortMissing {
                port: self.endpoint.name().to_owned(),
            },
            _ if is_stuck => Failure::InProgrammingMode,
            (error, _) => Failure::NoAnswer(error),
        }
    }

    /// Wait until the session of a call that was dropped has ended.
    async fn await_dropped_call(&mut self) {
        if let Some(running) = &mut self.running {
            let ended = running.await;
            self.running = None;
            let (exit, at) =
                ended.unwrap_or_else(|_error| (SessionExit::RecoveryRequired, Instant::now()));
            self.session_ended(exit, at);
        }
    }

    /// Note how a session has left the radio, and when.
    pub(super) fn session_ended(&mut self, exit: SessionExit, at: Instant) {
        match exit {
            SessionExit::NotEntered => {}
            SessionExit::Acknowledged => {
                // The host has a clock of its own.
                let at = self.host.now().saturating_sub(at.elapsed());
                self.condition = Condition::Restarts(at);
                self.knows_others = false;
            }
            SessionExit::NotAcknowledged | SessionExit::RecoveryRequired => {
                self.condition = Condition::Stuck;
            }
        }
    }

    /// Close a connection that is not needed any more.
    ///
    /// What was to be done on it is done, and it is dropped in every case. So only
    /// a failure of the host's own work counts.
    pub(super) async fn close(&mut self, connection: H::Connection) -> Result<(), Failure> {
        match self.host.close(connection).await {
            Err(failure @ CloseFailure::Host(_)) => Err(Failure::Close(failure)),
            Ok(()) | Err(CloseFailure::Timeout { .. } | CloseFailure::Transport(_)) => Ok(()),
        }
    }

    /// Fail when the call was stopped, and allow the next one. A panic of the
    /// observer stops the call, too, when it is kept for its end.
    pub(super) fn check_stop(&self) -> Result<(), Failure> {
        if self.stop.reset() || self.observer.has_panicked() {
            return Err(Failure::Stopped);
        }
        Ok(())
    }

    /// The failure of a call that was stopped. The next one is allowed.
    pub(super) fn stopped(&self) -> Failure {
        let _was_stopped = self.stop.reset();
        Failure::Stopped
    }
}
