//! Opening the ports of the radio, and waiting until it answers.

use std::io;
use std::time::Duration;

use kenwood_transport::TransportError;

use super::{Failure, UsbRadio, UsbRadioError};
use crate::error::{Error, ProtocolError};
use crate::radio::readiness::{
    Answer, CloseFailure, ConnectionAttempt, ControlHost, ControlStage, Expectation,
    READINESS_BUDGET, ReadinessEnding, ReadinessError, ReadinessOutcome, SETTLE, SettleOutcome,
    await_answer, await_settled,
};
use crate::radio::session::{SessionExit, SessionStep};
use crate::radio::{Identity, Radio};
use crate::transport::{SerialCandidate, UsbRole};
use crate::types::DvGatewayMode;

/// How long a call waits for a radio that an earlier one left in programming mode.
/// One that is turned off and on answers within this time.
const POWER_CYCLE_BUDGET: Duration = Duration::from_secs(30);

/// What is known about the radio before a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Condition {
    /// It answered the last time, or was not asked yet. A call asks it once.
    Answers,
    /// It may be starting: a connection was given out, on which anything can have
    /// been done, or the radio did not come back in time. A call that gets no
    /// answer waits for one.
    MayRestart,
    /// It was made to start again. A call waits until it has.
    Restarts,
    /// It was left in programming mode, and answers when it was turned off and on.
    Stuck,
}

/// How to wait for the radio.
struct Patience {
    /// How long to wait before looking for its port.
    first_wait: Duration,
    /// How long to try after that.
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
            first_wait: Duration::ZERO,
            budget,
            identity: None,
            gateway: None,
        }
    }
}

/// Whether a radio that is starting can be the reason of `failure`.
fn can_be_starting(failure: &Failure) -> bool {
    match failure {
        Failure::PortInUse { .. }
        | Failure::PortUnsteady(_)
        | Failure::Stopped
        | Failure::Radio(
            Error::ModemOnThisPort | Error::Protocol(ProtocolError::UnexpectedIdentity { .. }),
        ) => false,
        Failure::Port { source, .. } => source.kind() != io::ErrorKind::PermissionDenied,
        _ => true,
    }
}

impl<H: ControlHost> UsbRadio<H> {
    /// Open the port in use for what `stage` says, and check that a TM-D750 answers.
    ///
    /// Before that it waits for the session of a call that was dropped, for a radio
    /// that is starting, and until the panel's port is steady if that is needed.
    pub(super) async fn open(
        &mut self,
        stage: ControlStage,
    ) -> Result<(Radio<H::Connection>, Identity), UsbRadioError> {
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
                Condition::Restarts => Patience {
                    first_wait: SETTLE,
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
        self.open_port(&endpoint).await
    }

    /// Open one of the radio's ports, and check that a TM-D750 answers there.
    async fn open_port(
        &mut self,
        endpoint: &SerialCandidate,
    ) -> Result<(Radio<H::Connection>, Identity), Failure> {
        let mut radio = Radio::new(self.open_silently(endpoint)?);
        match radio.identify_or_end_kiss().await {
            Ok(identity) => Ok((radio, identity)),
            Err(error) => {
                let _closed = self.close(radio.into_transport()).await;
                Err(Failure::Radio(error))
            }
        }
    }

    /// Open one of the radio's ports, and send nothing.
    pub(super) fn open_silently(
        &mut self,
        endpoint: &SerialCandidate,
    ) -> Result<H::Connection, Failure> {
        let opened = self.host.open(endpoint, self.baud);
        opened.map_err(|error| self.not_opened(endpoint, error))
    }

    /// Why the port `endpoint` did not open.
    fn not_opened(&mut self, endpoint: &SerialCandidate, error: TransportError) -> Failure {
        let port = endpoint.path.clone();
        let source = match error {
            TransportError::Open { source, .. } => source,
            error => io::Error::other(error),
        };
        let is_listed = self
            .host
            .enumerate()
            .map_or(true, |ports| ports.contains(endpoint));
        let is_other = endpoint.usb_role() != self.endpoint.usb_role();
        match source.kind() {
            _ if !is_listed => Failure::PortMissing { port },
            // The system can report a port in use as one that is not there.
            io::ErrorKind::ResourceBusy | io::ErrorKind::NotFound if is_other => {
                Failure::OtherPortInUse { port }
            }
            io::ErrorKind::ResourceBusy | io::ErrorKind::NotFound => Failure::PortInUse { port },
            _ => Failure::Port { port, source },
        }
    }

    /// `endpoint`, after waiting until it stays if the radio has started since the
    /// last time.
    pub(super) async fn steady(
        &mut self,
        endpoint: SerialCandidate,
    ) -> Result<SerialCandidate, Failure> {
        if self.is_steady {
            return Ok(endpoint);
        }
        self.settle(endpoint).await
    }

    /// Wait until `endpoint` stays, if it is the panel's port, and return where it is
    /// then.
    async fn settle(&mut self, endpoint: SerialCandidate) -> Result<SerialCandidate, Failure> {
        if endpoint.usb_role() == Some(UsbRole::OperationPanel) {
            self.observer.step(SessionStep::Settling);
        }
        let report = await_settled(&mut self.host, &endpoint, self.stop.flag()).await;
        match report.outcome {
            SettleOutcome::Settled => {
                self.is_steady = true;
                Ok(report.endpoint)
            }
            SettleOutcome::NotRequired => Ok(endpoint),
            SettleOutcome::Cancelled => Err(self.stopped()),
            SettleOutcome::Failed(error) => Err(Failure::PortUnsteady(error)),
        }
    }

    /// Wait for a radio that was made to start again, once the work of a call is
    /// done.
    ///
    /// The stop handle ends the wait and not the call, which has a result: the next
    /// call waits then, and stops.
    pub(super) async fn await_restart(
        &mut self,
        identity: Identity,
        gateway: Option<DvGatewayMode>,
    ) -> Result<(), Failure> {
        let patience = Patience {
            first_wait: SETTLE,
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
        let answer = Answer {
            first_wait: patience.first_wait,
            budget: patience.budget,
            expected: Expectation {
                identity: patience.identity.as_ref(),
                gateway: patience.gateway,
            },
        };
        self.observer.step(SessionStep::Restarting);
        self.host.stage(ControlStage::ReadinessAfterProgramming);
        let mut report = await_answer(
            &mut self.host,
            &self.endpoint,
            self.baud,
            answer,
            self.stop.flag(),
        )
        .await;
        if let Some(endpoint) = report.endpoint() {
            self.endpoint = endpoint.clone();
            self.condition = Condition::Answers;
            self.is_steady = false;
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
            _ if is_stuck => Failure::InProgrammingMode,
            (error, _) => Failure::NoAnswer(error),
        }
    }

    /// Wait until the session of a call that was dropped has ended.
    async fn await_dropped_call(&mut self) {
        if let Some(running) = &mut self.running {
            let exit = running.await.unwrap_or(SessionExit::RecoveryRequired);
            self.running = None;
            self.session_ended(exit);
        }
    }

    /// Note how a session has left the radio.
    pub(super) const fn session_ended(&mut self, exit: SessionExit) {
        match exit {
            SessionExit::NotEntered => {}
            SessionExit::Acknowledged => self.condition = Condition::Restarts,
            SessionExit::NotAcknowledged | SessionExit::RecoveryRequired => {
                self.condition = Condition::Stuck;
            }
        }
    }

    /// Open the other USB port of the radio, so that no other program can send
    /// anything there meanwhile. Nothing is sent on it here either.
    ///
    /// `None` when there is none, or when it can belong to another radio.
    pub(super) fn hold_other_port(&mut self) -> Result<Option<H::Connection>, Failure> {
        let ports = self.host.enumerate().unwrap_or_default();
        let role = self.endpoint.usb_role();
        let is_alone = ports.iter().filter(|port| port.usb_role() == role).count() <= 1;
        let Some(other) = self.other_port_among(&ports).filter(|_| is_alone) else {
            return Ok(None);
        };
        self.host.stage(ControlStage::OtherPort);
        match self.open_silently(&other) {
            Ok(connection) => Ok(Some(connection)),
            Err(Failure::PortMissing { .. }) => Ok(None),
            Err(failure) => Err(failure),
        }
    }

    /// The only port that can be the radio's other USB port.
    pub(super) fn other_port(&mut self) -> Option<SerialCandidate> {
        let ports = self.host.enumerate().unwrap_or_default();
        self.other_port_among(&ports)
    }

    /// The only port among `ports` that can be the other one of this radio.
    fn other_port_among(&self, ports: &[SerialCandidate]) -> Option<SerialCandidate> {
        let role = match self.endpoint.usb_role() {
            Some(UsbRole::MainUnit) => UsbRole::OperationPanel,
            _ => UsbRole::MainUnit,
        };
        let mut found = ports.iter().filter(|port| port.usb_role() == Some(role));
        match (found.next(), found.next()) {
            (Some(port), None) => Some(port.clone()),
            _ => None,
        }
    }

    /// Close `radio`, and open the other USB port of the same radio.
    ///
    /// `None` when there is no such port. The serial number tells whether the same
    /// radio is there.
    pub(super) async fn reopen_at_other_port(
        &mut self,
        mut radio: Radio<H::Connection>,
    ) -> Result<Option<Radio<H::Connection>>, Failure> {
        let other = self.other_port();
        let serial = match &other {
            Some(_) => radio.get_serial_information().await.ok(),
            None => None,
        };
        self.close(radio.into_transport()).await?;
        let (Some(other), Some(serial)) = (other, serial) else {
            return Ok(None);
        };
        self.check_stop()?;
        let other = self.steady(other).await?;
        self.host.stage(ControlStage::Commands);
        let (mut radio, _identity) = self.open_port(&other).await?;
        let found = radio.get_serial_information().await;
        if found.is_ok_and(|found| found == serial) {
            return Ok(Some(radio));
        }
        self.close(radio.into_transport()).await?;
        Ok(None)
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

    /// Fail when the call was stopped, and allow the next one.
    pub(super) fn check_stop(&self) -> Result<(), Failure> {
        if self.stop.reset() {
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
