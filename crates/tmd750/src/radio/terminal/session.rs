//! Writing a [`TerminalPlan`] in one programming session, with a record of
//! every step.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

use kenwood_transport::Transport;

use super::{TerminalGatewayRoute, TerminalPlan, TerminalPlanError};
use crate::error::Error;
use crate::memory::Configuration;
use crate::protocol::mcp::regions;
use crate::radio::programming::{McpJournal, McpSession, PageReplacement};
use crate::radio::{Identity, Radio};
use crate::types::DvGatewayMode;

#[cfg(test)]
mod tests;

/// Whether a session enters Reflector Terminal or goes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalPhase {
    /// It reads the settings, makes the plan and writes it.
    Entry,
    /// It writes a plan that puts the old settings back.
    Restore,
}

/// Where a program keeps what it needs to repair the settings after an
/// interruption.
///
/// Each method has to write its record to a file and synchronize it before it
/// returns `Ok`. After an error, nothing is written that the record was for.
///
/// The radio waits meanwhile, and gives up after
/// [`SESSION_IDLE_LIMIT`](crate::radio::SESSION_IDLE_LIMIT), so return well
/// before that.
pub trait TerminalJournal {
    /// Keep the settings as they were read from the radio.
    ///
    /// This is called once when a session enters Reflector Terminal, before the
    /// plan is made.
    ///
    /// # Errors
    ///
    /// An error ends the session before anything is written.
    fn backup(&mut self, backup: &Configuration) -> io::Result<()>;

    /// Keep the plan, with the old and the new bytes of its pages.
    ///
    /// This is called once when a session enters Reflector Terminal, after
    /// [`Self::backup`].
    ///
    /// # Errors
    ///
    /// An error ends the session before anything is written.
    fn planned(&mut self, plan: &TerminalPlan) -> io::Result<()>;

    /// Keep the page that is written next, with its old and its new bytes.
    ///
    /// Pages that are only compared are left out.
    ///
    /// # Errors
    ///
    /// After an error this page and the later ones are not written.
    fn before_write(&mut self, phase: TerminalPhase, page: &PageReplacement) -> io::Result<()>;

    /// Keep how the session ended: whether the radio acknowledged the end of
    /// programming mode, and which pages were written.
    ///
    /// This is called at the end of every session that has entered programming
    /// mode, also after an error.
    ///
    /// # Errors
    ///
    /// The error is returned beside any earlier one.
    fn checkpoint(
        &mut self,
        phase: TerminalPhase,
        acknowledged_exit: bool,
        journal: &McpJournal,
    ) -> io::Result<()>;
}

/// What [`program_terminal`] writes.
#[derive(Debug, Clone, Copy)]
pub enum TerminalRequest<'a> {
    /// Read the settings, plan Reflector Terminal and write the plan.
    Enter {
        /// The port that becomes the modem.
        route: TerminalGatewayRoute,
    },
    /// Write a plan that puts the old settings back.
    Restore {
        /// The plan, made by [`TerminalPlan::restoration`].
        plan: &'a TerminalPlan,
    },
}

impl TerminalRequest<'_> {
    const fn phase(&self) -> TerminalPhase {
        match self {
            Self::Enter { .. } => TerminalPhase::Entry,
            Self::Restore { .. } => TerminalPhase::Restore,
        }
    }
}

/// What a session has written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalProgramReport {
    /// The plan.
    pub plan: TerminalPlan,
    /// Whether a page was written. If not, the radio was set like this already.
    pub write_started: bool,
    /// Whether the radio acknowledged the end of programming mode, which is always
    /// so here.
    pub exit_acknowledged: bool,
}

/// Why a session failed. What went wrong while writing, at the end of the
/// session and in the journal stands side by side.
#[derive(Debug, thiserror::Error)]
pub struct TerminalProgramError {
    /// The plan, if it was made before the failure.
    pub plan: Option<TerminalPlan>,
    /// Whether a page may have been written.
    pub write_started: bool,
    /// The pages that were written.
    pub journal: McpJournal,
    /// What failed before the end of the session.
    #[source]
    pub operation: Option<TerminalOperationError>,
    /// Why programming mode was not left properly.
    pub exit: Option<Error>,
    /// What [`TerminalJournal::checkpoint`] returned.
    pub checkpoint: Option<io::Error>,
}

impl TerminalProgramError {
    /// A failure before programming mode.
    fn operation(operation: TerminalOperationError) -> Self {
        Self {
            plan: None,
            write_started: false,
            journal: McpJournal::default(),
            operation: Some(operation),
            exit: None,
            checkpoint: None,
        }
    }
}

impl std::fmt::Display for TerminalProgramError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Terminal programming incomplete")?;
        if let Some(error) = &self.operation {
            write!(formatter, "; operation: {error}")?;
        }
        if let Some(error) = &self.exit {
            write!(formatter, "; exit: {error}")?;
        }
        if let Some(error) = &self.checkpoint {
            write!(formatter, "; checkpoint: {error}")?;
        }
        Ok(())
    }
}

/// What failed before the end of a session.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TerminalOperationError {
    /// The caller stopped it before anything was written. A stop just before the
    /// first page is written shows as [`Self::Io`] instead.
    #[error("Terminal programming cancelled before any write")]
    Cancelled,
    /// The connected radio is not the expected one, or not one of
    /// [`WRITE_TARGETS`](crate::radio::WRITE_TARGETS).
    #[error("fresh identity {actual} is not a write target or differs from the observed identity")]
    Identity {
        /// The connected radio.
        actual: Identity,
    },
    /// DV Gateway Mode is not what was expected, or it is neither off nor Terminal
    /// Mode.
    #[error("fresh Gateway state {actual} differs from the expected {expected}")]
    Gateway {
        /// What the caller expected.
        expected: DvGatewayMode,
        /// What the radio reports.
        actual: DvGatewayMode,
    },
    /// The plan was made for another radio, or for another DV Gateway Mode than the
    /// expected one.
    #[error("restoration plan does not match the requested identity or Gateway")]
    RestorationMismatch,
    /// The memory holds another DV Gateway Mode than the radio reports.
    #[error("captured Gateway differs from the fresh CAT Gateway")]
    CapturedGatewayMismatch,
    /// An exchange with the radio failed, a page did not hold what was expected, or
    /// [`TerminalJournal::before_write`] returned an error.
    #[error(transparent)]
    Io(#[from] Error),
    /// The plan could not be made.
    #[error(transparent)]
    Plan(#[from] TerminalPlanError),
    /// [`TerminalJournal::backup`] or [`TerminalJournal::planned`] returned an
    /// error.
    #[error("Terminal journal record failed: {0}")]
    Journal(#[source] io::Error),
}

/// Enter Reflector Terminal or leave it, in one programming session.
///
/// The radio has to report the identity `expected` and the DV Gateway Mode
/// `gateway`, which is off or Terminal Mode.
///
/// [`TerminalRequest::Enter`] reads all settings, channels and lists, makes a
/// [`TerminalPlan`], and gives both to `journal`. [`TerminalRequest::Restore`]
/// uses the plan that it has. Then all pages of the plan are read and compared.
/// Those that change are written and read back, each after
/// [`TerminalJournal::before_write`]. At the end the session is ended, also
/// after an error if the last exchange with the radio was completed.
///
/// `cancelled` stops this until the first page is written. After that it runs
/// to its end.
///
/// # Errors
///
/// Returns a [`TerminalProgramError`]. Nothing was sent when the plan to
/// restore does not fit `expected` and `gateway`.
pub async fn program_terminal<T: Transport>(
    radio: &mut Radio<T>,
    expected: &Identity,
    gateway: DvGatewayMode,
    request: TerminalRequest<'_>,
    journal: &mut impl TerminalJournal,
    cancelled: &AtomicBool,
) -> Result<TerminalProgramReport, Box<TerminalProgramError>> {
    let phase = request.phase();
    if let TerminalRequest::Restore { plan } = request
        && (plan.identity() != expected || plan.before() != gateway)
    {
        return Err(Box::new(TerminalProgramError::operation(
            TerminalOperationError::RestorationMismatch,
        )));
    }
    if let Err(error) = check_cancelled(cancelled) {
        return Err(Box::new(TerminalProgramError::operation(error)));
    }
    if let Err(error) = identify_and_check(radio, expected, gateway).await {
        return Err(Box::new(TerminalProgramError::operation(error)));
    }
    if let Err(error) = check_cancelled(cancelled) {
        return Err(Box::new(TerminalProgramError::operation(error)));
    }
    let mut session = match radio.enter_mcp().await {
        Ok(session) => session,
        Err(error) => {
            return Err(Box::new(TerminalProgramError::operation(
                TerminalOperationError::Io(error),
            )));
        }
    };
    let mut progress = ProgrammingProgress::default();
    let operation = run_pages(
        &mut session,
        expected,
        gateway,
        request,
        journal,
        cancelled,
        &mut progress,
    )
    .await;
    let mcp_journal = session.journal().clone();
    let exit = if session.is_ready() {
        session.exit().await
    } else {
        Err(Error::from(crate::error::McpError::RecoveryRequired))
    };
    let checkpoint = journal.checkpoint(phase, exit.is_ok(), &mcp_journal);
    finish(operation, progress, mcp_journal, exit, checkpoint)
}

/// How far a session got, also when it fails.
#[derive(Default)]
struct ProgrammingProgress {
    plan: Option<TerminalPlan>,
    write_started: bool,
}

/// Make the plan and write its pages.
async fn run_pages<T: Transport>(
    session: &mut McpSession<'_, T>,
    expected: &Identity,
    gateway: DvGatewayMode,
    request: TerminalRequest<'_>,
    journal: &mut impl TerminalJournal,
    cancelled: &AtomicBool,
    progress: &mut ProgrammingProgress,
) -> Result<TerminalPlan, TerminalOperationError> {
    let phase = request.phase();
    let plan = prepare_plan(session, expected, gateway, request, journal, cancelled).await?;
    if matches!(request, TerminalRequest::Enter { .. }) {
        let _restoration = plan.restoration()?;
    }
    progress.plan = Some(plan.clone());
    let _report = session
        .compare_exchange_terminal(
            &plan,
            |page| {
                let started = &mut progress.write_started;
                let recorded = record_before_write(journal, phase, page, started, cancelled);
                std::future::ready(recorded)
            },
            |_progress| async {},
        )
        .await
        .map_err(operation_from_plan_error)?;
    Ok(plan)
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), TerminalOperationError> {
    if cancelled.load(Ordering::Relaxed) {
        Err(TerminalOperationError::Cancelled)
    } else {
        Ok(())
    }
}

/// Read the settings and plan Reflector Terminal, or take the plan of the
/// caller.
async fn prepare_plan<T: Transport>(
    session: &mut McpSession<'_, T>,
    expected: &Identity,
    gateway: DvGatewayMode,
    request: TerminalRequest<'_>,
    journal: &mut impl TerminalJournal,
    cancelled: &AtomicBool,
) -> Result<TerminalPlan, TerminalOperationError> {
    match request {
        TerminalRequest::Restore { plan } => Ok(plan.clone()),
        TerminalRequest::Enter { route } => {
            let backup = read_backup(session, expected, cancelled).await?;
            journal
                .backup(&backup)
                .map_err(TerminalOperationError::Journal)?;
            let plan = TerminalPlan::for_route(&backup, route)?;
            if plan.before() != gateway {
                return Err(TerminalOperationError::CapturedGatewayMismatch);
            }
            journal
                .planned(&plan)
                .map_err(TerminalOperationError::Journal)?;
            Ok(plan)
        }
    }
}

/// Read every page of the settings, channels and lists.
async fn read_backup<T: Transport>(
    session: &mut McpSession<'_, T>,
    identity: &Identity,
    cancelled: &AtomicBool,
) -> Result<Configuration, TerminalOperationError> {
    let mut pages = Vec::new();
    for region in regions::menu_regions() {
        for page in region.pages() {
            if cancelled.load(Ordering::Relaxed) {
                return Err(TerminalOperationError::Cancelled);
            }
            let bytes = session.read_page(page).await?;
            pages.push((page, bytes));
        }
    }
    Ok(Configuration::from_pages(identity.clone(), pages).map_err(TerminalPlanError::from)?)
}

/// Check that the connected radio is the expected one, in the expected state.
async fn identify_and_check<T: Transport>(
    radio: &mut Radio<T>,
    expected: &Identity,
    gateway: DvGatewayMode,
) -> Result<(), TerminalOperationError> {
    let identity = radio.identify().await?;
    if !identity.is_write_target() || identity != *expected {
        return Err(TerminalOperationError::Identity { actual: identity });
    }
    let observed = radio.get_dv_gateway_mode().await?;
    if !matches!(observed, DvGatewayMode::Off | DvGatewayMode::Terminal) || observed != gateway {
        return Err(TerminalOperationError::Gateway {
            expected: gateway,
            actual: observed,
        });
    }
    Ok(())
}

/// Give a page to the journal, and note that writing has begun.
///
/// Before the first page, `cancelled` still stops the session.
fn record_before_write(
    journal: &mut impl TerminalJournal,
    phase: TerminalPhase,
    page: &PageReplacement,
    write_started: &mut bool,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    if !*write_started && cancelled.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Terminal programming cancelled before the first write",
        ));
    }
    journal.before_write(phase, page)?;
    *write_started = true;
    Ok(())
}

/// What failed while a plan was written.
fn operation_from_plan_error(error: TerminalPlanError) -> TerminalOperationError {
    match error {
        TerminalPlanError::Operation(error) => TerminalOperationError::Io(error),
        other => TerminalOperationError::Plan(other),
    }
}

/// Put the results of the writing, of the end of the session and of the journal
/// together.
fn finish(
    operation: Result<TerminalPlan, TerminalOperationError>,
    progress: ProgrammingProgress,
    journal: McpJournal,
    exit: Result<(), Error>,
    checkpoint: io::Result<()>,
) -> Result<TerminalProgramReport, Box<TerminalProgramError>> {
    match (operation, exit, checkpoint) {
        (Ok(plan), Ok(()), Ok(())) => Ok(TerminalProgramReport {
            plan,
            write_started: progress.write_started,
            exit_acknowledged: true,
        }),
        (operation, exit, checkpoint) => Err(Box::new(TerminalProgramError {
            plan: progress.plan,
            write_started: progress.write_started,
            journal,
            operation: operation.err(),
            exit: exit.err(),
            checkpoint: checkpoint.err(),
        })),
    }
}
