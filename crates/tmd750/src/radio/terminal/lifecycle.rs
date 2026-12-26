//! Entering Reflector Terminal, and putting the old settings back.
//!
//! [`TerminalLifecycle::prepare`] writes the settings and returns the
//! connection on which the radio answers as a modem.
//! [`TerminalRecovery::finish`] puts the old settings back:
//!
//! ```rust,no_run
//! use std::sync::atomic::AtomicBool;
//!
//! use kenwood_tmd750::transport::{DEFAULT_BAUD, SerialCandidate};
//! use kenwood_tmd750::{
//!     ModemHost, SystemControlHost, TerminalGatewayRoute, TerminalJournal, TerminalLifecycle,
//! };
//!
//! async fn run(
//!     port: SerialCandidate,
//!     modem: &mut impl ModemHost,
//!     journal: &mut impl TerminalJournal,
//! ) {
//!     let mut control = SystemControlHost::new();
//!     let stop = AtomicBool::new(false);
//!     let lifecycle = TerminalLifecycle::new(port, DEFAULT_BAUD, TerminalGatewayRoute::Bluetooth);
//!     let mut startup = lifecycle.prepare(&mut control, modem, journal, &stop).await;
//!     let mut released = startup.released();
//!     if let Some(proof) = startup.proof.take() {
//!         let connection = proof.into_transport();
//!         // Run the modem on `connection`, then close it.
//!         released &= modem.retire(connection).await.is_ok();
//!     }
//!     let report = startup.recovery.finish(&mut control, journal, released, &stop).await;
//!     println!("settings are back: {}", report.verified());
//! }
//! ```
//!
//! The program supplies three things: a [`ControlHost`] that opens the port for
//! commands, a [`ModemHost`] that opens the modem connection, and a
//! [`TerminalJournal`] that keeps the old settings in a file. Nothing here
//! makes the radio transmit.

use std::num::NonZeroU32;
use std::sync::atomic::AtomicBool;

use super::session::{
    TerminalJournal, TerminalProgramError, TerminalProgramReport, TerminalRequest, program_terminal,
};
use super::transition::{
    ModemHost, ModemOpenFailure, ProvenModem, TransitionAttempt, TransitionError, acquire_modem,
};
use super::{TerminalGatewayRoute, TerminalPlan, TerminalPlanError, TerminalTarget};
use crate::radio::readiness::{
    CloseFailure, ControlHost, ControlStage, Expectation, ObservationReport, ReadinessError,
    ReadinessOutcome, ReadinessReport, SettleReport, await_settled, observe_control,
    verify_readiness,
};
use crate::radio::{Identity, Radio};
use crate::transport::SerialCandidate;
use crate::types::DvGatewayMode;

#[cfg(test)]
mod tests;

/// Whether the old settings still have to be put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestorationState {
    /// No: nothing was changed.
    NotRequired,
    /// Yes: a page was written, or may have been.
    Owed,
    /// No: they are back, and the radio reports the old DV Gateway Mode on a new
    /// connection. [`TerminalRecovery::finish`] also ends with this when nothing
    /// was changed.
    Verified,
    /// Yes, but a connection may still be open, so nothing is sent.
    Blocked,
}

/// What made [`TerminalLifecycle::prepare`] stop.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LifecycleError {
    /// The port for commands gave no identity or no DV Gateway Mode.
    /// [`TerminalStartup::preflight`] has the reason.
    #[error("the control endpoint did not complete its identity and Gateway preflight")]
    ControlPreflight,
    /// The radio is not one of [`WRITE_TARGETS`](crate::radio::WRITE_TARGETS).
    #[error(
        "control endpoint identity {actual} is not one of {targets}",
        targets = crate::radio::write_targets_list()
    )]
    UnsupportedTarget {
        /// The radio that answered.
        actual: Identity,
    },
    /// DV Gateway Mode is neither off nor Terminal Mode.
    #[error("control endpoint Gateway state {actual} is neither Off nor Terminal")]
    UnsupportedGateway {
        /// What the radio reports.
        actual: DvGatewayMode,
    },
    /// The modem connection could not be opened.
    #[error("modem link open failed: {0}")]
    ModemOpen(#[source] ModemOpenFailure),
    /// The port for commands kept disappearing, so it was not opened to write the
    /// settings.
    #[error("the control endpoint did not settle before active-route programming")]
    ControlNotSettled,
    /// The port for commands could not be opened to write the settings.
    #[error("control endpoint open failed for active-route programming: {0}")]
    ControlOpen(#[source] kenwood_transport::TransportError),
    /// The settings were not written, or not all of them.
    #[error(transparent)]
    Program(#[from] Box<TerminalProgramError>),
    /// No plan could be made that puts the old settings back.
    #[error(transparent)]
    RestorationPlan(#[from] TerminalPlanError),
    /// The settings were written, but the port for commands could not be closed.
    #[error("the control endpoint was not confirmed closed after programming: {0}")]
    ControlClose(#[source] CloseFailure),
    /// The radio did not answer as a modem in time.
    #[error("modem framing was not proved: {0}")]
    Transition(#[source] TransitionError),
}

/// Enters Reflector Terminal. The [module](self) shows how.
#[derive(Debug, Clone)]
pub struct TerminalLifecycle {
    control_endpoint: SerialCandidate,
    baud: NonZeroU32,
    route: TerminalGatewayRoute,
}

impl TerminalLifecycle {
    /// Use `control_endpoint` at `baud` for commands, and the port `route` as the
    /// modem.
    ///
    /// `route` has to be the port that the [`ModemHost`] opens.
    #[must_use]
    pub const fn new(
        control_endpoint: SerialCandidate,
        baud: NonZeroU32,
        route: TerminalGatewayRoute,
    ) -> Self {
        Self {
            control_endpoint,
            baud,
            route,
        }
    }

    /// The port for commands.
    #[must_use]
    pub const fn control_endpoint(&self) -> &SerialCandidate {
        &self.control_endpoint
    }

    /// Enter Reflector Terminal and return the modem connection.
    ///
    /// 1. Read the identity and DV Gateway Mode over the port for commands.
    /// 2. Open the modem connection.
    /// 3. Write the settings in one programming session: over the modem connection
    ///    while DV Gateway Mode is off, and over the port for commands while
    ///    Terminal Mode is on already, because the modem connection takes no
    ///    commands then.
    /// 4. Wait until the radio answers as a modem.
    ///
    /// The result has a [`TerminalRecovery`] in every case. After an error nothing
    /// is put back until its [`TerminalRecovery::finish`] is called.
    pub async fn prepare<C, M, J>(
        &self,
        control: &mut C,
        modem: &mut M,
        journal: &mut J,
        cancelled: &AtomicBool,
    ) -> TerminalStartup<M::Connection>
    where
        C: ControlHost,
        M: ModemHost,
        J: TerminalJournal,
    {
        let mut startup = TerminalStartup::new(self.control_endpoint.clone(), self.baud);
        control.stage(ControlStage::Preflight);
        let preflight = observe_control(
            control,
            &self.control_endpoint,
            self.baud,
            Expectation::default(),
            cancelled,
        )
        .await;
        let observed = preflight
            .observed()
            .map(|(identity, gateway)| (identity.clone(), gateway));
        startup.preflight = Some(preflight);
        let Some((identity, gateway)) = observed else {
            return startup.fail(LifecycleError::ControlPreflight);
        };
        if !identity.is_write_target() {
            return startup.fail(LifecycleError::UnsupportedTarget { actual: identity });
        }
        if !matches!(gateway, DvGatewayMode::Off | DvGatewayMode::Terminal) {
            return startup.fail(LifecycleError::UnsupportedGateway { actual: gateway });
        }
        let modem_connection = match modem.open(cancelled).await {
            Ok(connection) => connection,
            Err(error) => return startup.fail(LifecycleError::ModemOpen(error)),
        };
        let modem_connection = match self
            .program(
                control,
                modem_connection,
                &identity,
                gateway,
                journal,
                cancelled,
                &mut startup,
            )
            .await
        {
            Ok(connection) => connection,
            Err((connection, error)) => {
                startup.cleanup_error = modem.retire(connection).await.err();
                return startup.fail(error);
            }
        };
        let transition = acquire_modem(modem, Some(modem_connection), cancelled).await;
        startup.transition_attempts = transition.attempts;
        startup.cleanup_error = startup.cleanup_error.or(transition.cleanup_error);
        match transition.proof {
            Some(proof) => {
                startup.proof = Some(proof);
                startup
            }
            None => startup.fail(LifecycleError::Transition(
                transition.error.unwrap_or(TransitionError::WindowExpired),
            )),
        }
    }

    /// Write the settings, over the modem connection while DV Gateway Mode is off
    /// and otherwise over the port for commands.
    #[expect(
        clippy::too_many_arguments,
        reason = "one programming pass threads both hosts, the observed target, the sink, \
                  cancellation and the startup report; a bundle would only relocate the wiring"
    )]
    async fn program<C, MC, J>(
        &self,
        control: &mut C,
        modem_connection: MC,
        identity: &Identity,
        gateway: DvGatewayMode,
        journal: &mut J,
        cancelled: &AtomicBool,
        startup: &mut TerminalStartup<MC>,
    ) -> Result<MC, (MC, LifecycleError)>
    where
        C: ControlHost,
        MC: kenwood_transport::Transport,
        J: TerminalJournal,
    {
        let request = TerminalRequest::Enter { route: self.route };
        if gateway == DvGatewayMode::Off {
            // The port of the modem still takes commands. Over Bluetooth the
            // first reply can be late.
            let mut radio = if self.route == TerminalGatewayRoute::Bluetooth {
                Radio::new_bluetooth(modem_connection)
            } else {
                Radio::new(modem_connection)
            };
            let result =
                program_terminal(&mut radio, identity, gateway, request, journal, cancelled).await;
            let connection = radio.into_transport();
            match Self::record_program(result, identity, startup) {
                Ok(()) => Ok(connection),
                Err(error) => Err((connection, error)),
            }
        } else {
            // The port of the modem may take no commands any more.
            let settle = await_settled(control, &self.control_endpoint, cancelled).await;
            let settled = settle.settled();
            startup.settle = Some(settle);
            if !settled {
                return Err((modem_connection, LifecycleError::ControlNotSettled));
            }
            control.stage(ControlStage::ActiveEntry);
            let control_connection = match control.open(&self.control_endpoint, self.baud) {
                Ok(connection) => connection,
                Err(error) => return Err((modem_connection, LifecycleError::ControlOpen(error))),
            };
            let mut radio = Radio::new(control_connection);
            let result =
                program_terminal(&mut radio, identity, gateway, request, journal, cancelled).await;
            let result = Self::record_program(result, identity, startup);
            let closed = control.close(radio.into_transport()).await;
            match (result, closed) {
                (Ok(()), Ok(())) => Ok(modem_connection),
                (Ok(()), Err(error)) => {
                    Err((modem_connection, LifecycleError::ControlClose(error)))
                }
                (Err(error), closed) => {
                    startup.control_cleanup_error = closed.err();
                    Err((modem_connection, error))
                }
            }
        }
    }

    /// Keep the plan that puts the old settings back as soon as a page may have
    /// been written.
    fn record_program<T>(
        result: Result<TerminalProgramReport, Box<TerminalProgramError>>,
        identity: &Identity,
        startup: &mut TerminalStartup<T>,
    ) -> Result<(), LifecycleError> {
        let changed_plan = match &result {
            Ok(report) if report.write_started => Some(&report.plan),
            Err(error) if error.write_started => error.plan.as_ref(),
            _ => None,
        };
        if let Some(plan) = changed_plan {
            startup.recovery.owed = Some(OwedRestoration {
                identity: identity.clone(),
                plan: plan.restoration()?,
            });
            startup.recovery.state = RestorationState::Owed;
        }
        match result {
            Ok(report) => {
                startup.entry = Some(report);
                Ok(())
            }
            Err(error) => Err(LifecycleError::Program(error)),
        }
    }
}

/// What [`TerminalLifecycle::prepare`] has done.
#[derive(Debug)]
pub struct TerminalStartup<T> {
    /// The modem connection, when everything succeeded.
    pub proof: Option<ProvenModem<T>>,
    /// Puts the old settings back, also after an error.
    pub recovery: TerminalRecovery,
    /// What failed first.
    pub error: Option<LifecycleError>,
    /// The identity and DV Gateway Mode at the beginning.
    pub preflight: Option<ObservationReport>,
    /// The wait until the port for commands stays, when the settings were written
    /// over it.
    pub settle: Option<SettleReport>,
    /// The programming session, when it succeeded.
    pub entry: Option<TerminalProgramReport>,
    /// Every attempt to reach the modem.
    pub transition_attempts: Vec<TransitionAttempt>,
    /// Why a modem connection could not be closed.
    pub cleanup_error: Option<CloseFailure>,
    /// Why the port for commands could not be closed, after writing over it had
    /// failed.
    pub control_cleanup_error: Option<CloseFailure>,
}

impl<T> TerminalStartup<T> {
    const fn new(control_endpoint: SerialCandidate, baud: NonZeroU32) -> Self {
        Self {
            proof: None,
            recovery: TerminalRecovery::nothing_owed(control_endpoint, baud),
            error: None,
            preflight: None,
            settle: None,
            entry: None,
            transition_attempts: Vec::new(),
            cleanup_error: None,
            control_cleanup_error: None,
        }
    }

    fn fail(mut self, error: LifecycleError) -> Self {
        if self.recovery.state == RestorationState::Owed
            && (self.cleanup_error.is_some()
                || self.control_cleanup_error.is_some()
                || matches!(&error, LifecycleError::ControlClose(_)))
        {
            self.recovery.state = RestorationState::Blocked;
        }
        self.error = Some(error);
        self
    }

    /// Whether there is a modem connection.
    #[must_use]
    pub const fn succeeded(&self) -> bool {
        self.proof.is_some() && self.error.is_none()
    }

    /// Whether every connection other than `proof` is closed.
    #[must_use]
    pub fn released(&self) -> bool {
        self.cleanup_error.is_none()
            && self.control_cleanup_error.is_none()
            && !matches!(&self.error, Some(LifecycleError::ControlClose(_)))
            && !matches!(&self.error, Some(LifecycleError::ModemOpen(error)) if !error.released)
            && self.transition_attempts.iter().all(|attempt| {
                attempt.retirement_error.is_none()
                    && attempt
                        .reopen_error
                        .as_ref()
                        .is_none_or(|error| error.released)
            })
    }
}

/// Puts the settings back that entering Reflector Terminal has changed.
///
/// It uses the port for commands, so it works after the modem connection has
/// failed.
#[derive(Debug)]
pub struct TerminalRecovery {
    control_endpoint: SerialCandidate,
    baud: NonZeroU32,
    owed: Option<OwedRestoration>,
    state: RestorationState,
}

/// The radio, and the plan that puts its settings back.
#[derive(Debug, Clone)]
struct OwedRestoration {
    identity: Identity,
    plan: TerminalPlan,
}

impl TerminalRecovery {
    /// A recovery with nothing to put back, for a program that changed nothing.
    /// [`Self::finish`] sends nothing then.
    #[must_use]
    pub const fn nothing_owed(control_endpoint: SerialCandidate, baud: NonZeroU32) -> Self {
        Self {
            control_endpoint,
            baud,
            owed: None,
            state: RestorationState::NotRequired,
        }
    }

    /// Whether the old settings still have to be put back.
    #[must_use]
    pub const fn state(&self) -> RestorationState {
        self.state
    }

    /// The plan that puts the old settings back, from the moment that a page may
    /// have been written until they are back.
    #[must_use]
    pub fn restoration(&self) -> Option<&TerminalPlan> {
        self.owed.as_ref().map(|owed| &owed.plan)
    }

    /// Put the old settings back.
    ///
    /// Close the modem connection first and pass whether that succeeded as
    /// `released`; if not, nothing is sent and the result is
    /// [`RestorationState::Blocked`]. When nothing was changed, nothing is sent
    /// either, and the result is [`RestorationState::Verified`].
    ///
    /// Otherwise it waits until the radio answers on the port for commands and the
    /// port stays, writes the pages back, and reads the identity and DV Gateway
    /// Mode on a new connection. After an error the state is
    /// [`RestorationState::Owed`], and this can be called again.
    ///
    /// The pages are written back only if all of them are as entering left them.
    /// When entering, or an earlier call of this, has written only some of them,
    /// this therefore fails; the old bytes are in the records of the
    /// [`TerminalJournal`].
    pub async fn finish<C, J>(
        &mut self,
        control: &mut C,
        journal: &mut J,
        released: bool,
        cancelled: &AtomicBool,
    ) -> RestorationReport
    where
        C: ControlHost,
        J: TerminalJournal,
    {
        let mut report = RestorationReport::new();
        let Some(owed) = self.owed.clone() else {
            self.state = RestorationState::Verified;
            report.state = self.state;
            return report;
        };
        if !released {
            self.state = RestorationState::Blocked;
            report.state = self.state;
            report.error = Some(RestorationError::ModemNotReleased);
            return report;
        }
        self.run_restore(
            control,
            journal,
            &owed.identity,
            &owed.plan,
            cancelled,
            &mut report,
        )
        .await;
        report
    }

    async fn run_restore<C, J>(
        &mut self,
        control: &mut C,
        journal: &mut J,
        identity: &Identity,
        plan: &TerminalPlan,
        cancelled: &AtomicBool,
        report: &mut RestorationReport,
    ) where
        C: ControlHost,
        J: TerminalJournal,
    {
        control.stage(ControlStage::ReadinessBeforeRestore);
        let before = verify_readiness(
            control,
            &self.control_endpoint,
            self.baud,
            identity,
            None,
            cancelled,
        )
        .await;
        let ready = before.succeeded();
        report.readiness_before = Some(before);
        if !ready {
            report.state = RestorationState::Owed;
            report.error = Some(RestorationError::ControlNotReady);
            self.state = RestorationState::Owed;
            return;
        }
        let settle = await_settled(control, &self.control_endpoint, cancelled).await;
        let settled = settle.settled();
        report.settle = Some(settle);
        if !settled {
            report.state = RestorationState::Owed;
            report.error = Some(RestorationError::ControlNotSettled);
            self.state = RestorationState::Owed;
            return;
        }
        control.stage(ControlStage::Restore);
        let control_connection = match control.open(&self.control_endpoint, self.baud) {
            Ok(connection) => connection,
            Err(error) => {
                report.state = RestorationState::Owed;
                report.error = Some(RestorationError::ControlOpen(error));
                self.state = RestorationState::Owed;
                return;
            }
        };
        let mut radio = Radio::new(control_connection);
        let result = program_terminal(
            &mut radio,
            identity,
            DvGatewayMode::Terminal,
            TerminalRequest::Restore { plan },
            journal,
            cancelled,
        )
        .await;
        let closed = control.close(radio.into_transport()).await;
        report.restore = Some(match &result {
            Ok(_report) => RestoreOutcome::Written,
            Err(_error) => RestoreOutcome::Failed,
        });
        let program_failed = result.is_err();
        let close_failed = closed.is_err();
        report.program = Some(result);
        report.close = Some(closed);
        if program_failed || close_failed {
            report.state = RestorationState::Owed;
            report.error = Some(if program_failed {
                RestorationError::RestoreWrite
            } else {
                RestorationError::ControlClose
            });
            self.state = RestorationState::Owed;
            return;
        }
        self.verify_restored(control, identity, plan, cancelled, report)
            .await;
    }

    async fn verify_restored<C: ControlHost>(
        &mut self,
        control: &mut C,
        identity: &Identity,
        plan: &TerminalPlan,
        cancelled: &AtomicBool,
        report: &mut RestorationReport,
    ) {
        let expected_gateway = match plan.target() {
            TerminalTarget::Off => DvGatewayMode::Off,
            TerminalTarget::ReflectorTerminal => DvGatewayMode::Terminal,
        };
        control.stage(ControlStage::ReadinessAfterRestore);
        let after = verify_readiness(
            control,
            &self.control_endpoint,
            self.baud,
            identity,
            Some(expected_gateway),
            cancelled,
        )
        .await;
        let verified = after.succeeded();
        let gateway_mismatch = after.attempts.last().is_some_and(|attempt| {
            matches!(
                attempt.outcome,
                ReadinessOutcome::Failed(ReadinessError::GatewayMismatch { .. })
            )
        });
        report.readiness_after = Some(after);
        if verified {
            self.state = RestorationState::Verified;
            self.owed = None;
        } else {
            self.state = RestorationState::Owed;
            report.error = Some(if gateway_mismatch {
                RestorationError::GatewayNotVerified
            } else {
                RestorationError::ControlNotReady
            });
        }
        report.state = self.state;
    }
}

/// What made [`TerminalRecovery::finish`] stop.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RestorationError {
    /// The modem connection may still be open. Nothing was sent.
    #[error("the modem connection was not confirmed closed; no restoration was sent")]
    ModemNotReleased,
    /// The radio did not answer on the port for commands in time.
    #[error("the control endpoint did not regain CAT readiness")]
    ControlNotReady,
    /// The port for commands kept disappearing, so it was not opened.
    #[error("the control endpoint did not settle before restoration programming")]
    ControlNotSettled,
    /// The port for commands could not be opened.
    #[error("the control endpoint could not be opened for restoration: {0}")]
    ControlOpen(#[source] kenwood_transport::TransportError),
    /// The old settings were not written, or not all of them.
    /// [`RestorationReport::program`] has the reason.
    #[error("the reverse plan could not be written")]
    RestoreWrite,
    /// The old settings were written, but the port for commands could not be
    /// closed.
    #[error("the control endpoint was not confirmed closed after restoration")]
    ControlClose,
    /// A new connection reports another DV Gateway Mode than the old one.
    #[error("the restored Gateway state did not verify on a fresh connection")]
    GatewayNotVerified,
}

/// Whether the old settings were written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreOutcome {
    /// They were written and read back.
    Written,
    /// Writing failed. The journal has the pages that may have changed.
    Failed,
}

/// What [`TerminalRecovery::finish`] has done.
#[derive(Debug)]
pub struct RestorationReport {
    /// Whether the old settings still have to be put back.
    pub state: RestorationState,
    /// What failed first.
    pub error: Option<RestorationError>,
    /// The wait until the radio answered.
    pub readiness_before: Option<ReadinessReport>,
    /// The wait until the port for commands stayed.
    pub settle: Option<SettleReport>,
    /// Whether the old settings were written, when that was begun.
    pub restore: Option<RestoreOutcome>,
    /// The programming session, when there was one.
    pub program: Option<Result<TerminalProgramReport, Box<TerminalProgramError>>>,
    /// Whether the port for commands was closed after the session.
    pub close: Option<Result<(), CloseFailure>>,
    /// The new connection afterwards, which read the identity and DV Gateway Mode.
    pub readiness_after: Option<ReadinessReport>,
}

impl RestorationReport {
    const fn new() -> Self {
        Self {
            state: RestorationState::NotRequired,
            error: None,
            readiness_before: None,
            settle: None,
            restore: None,
            program: None,
            close: None,
            readiness_after: None,
        }
    }

    /// Whether the old settings are back, or nothing had to be put back.
    #[must_use]
    pub const fn verified(&self) -> bool {
        matches!(self.state, RestorationState::Verified)
    }
}
