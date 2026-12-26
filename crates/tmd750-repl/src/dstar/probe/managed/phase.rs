//! One phase of a managed probe, as the parent module describes it: three
//! connections, for the exchange of pages, the wait until the radio answers
//! again, and the check of the identity and the DV Gateway mode.

use std::fs::File;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

use kenwood_tmd750::radio::terminal::{TerminalPlan, TerminalTarget};
use kenwood_tmd750::transport::{DEFAULT_BAUD, SerialCandidate};
use kenwood_tmd750::{DvGatewayMode, Page, PageReplacement, Radio, SessionExit};
use kenwood_transport::Transport;
use tokio::sync::Mutex;

use crate::capture::{CaptureTransport, Event, Recorder, synchronize_in_background};
use crate::mcp::reconnect::{Backend, verify_readiness};
use crate::{AppResult, CommandError};

use super::super::{Borrowed, Limits, is_only_port, select_endpoint};
use super::evidence::{ConnectionResult, Exit, FailureStage, PageEvidence, PhaseResult, Problem};
use super::{JournalEvent, Phase, record_journal};

pub(super) struct Captures {
    pub(super) exchange: Recorder<File>,
    pub(super) readiness: Recorder<File>,
    pub(super) verification: Recorder<File>,
}

#[derive(Clone, Copy)]
enum Operation<'a> {
    Compare(&'a TerminalPlan),
    Verify(&'a TerminalPlan),
}

impl<'a> Operation<'a> {
    const fn plan(self) -> &'a TerminalPlan {
        match self {
            Self::Compare(plan) | Self::Verify(plan) => plan,
        }
    }

    const fn expected_gateway(self) -> DvGatewayMode {
        match self {
            Self::Compare(plan) => plan.before(),
            Self::Verify(plan) => match plan.target() {
                TerminalTarget::Off => DvGatewayMode::Off,
                TerminalTarget::ReflectorTerminal => DvGatewayMode::Terminal,
            },
        }
    }
}

pub(super) fn check_cancellation(cancelled: &AtomicBool) -> io::Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "cancelled before write intent",
        ))
    } else {
        Ok(())
    }
}

struct Context<'a> {
    endpoint: &'a SerialCandidate,
    operation: Operation<'a>,
    phase: Phase,
    cancelled: &'a AtomicBool,
    limits: Limits,
}

/// What happens before a page is written: the transcript and then the record of
/// the page reach the disk.
struct Intents<'a> {
    context: &'a Context<'a>,
    raw: &'a File,
    journal: &'a mut Recorder<File>,
    /// Whether the journal has a page. A cancellation has no effect after that.
    recorded: bool,
    /// Why the transcript did not reach the disk.
    problem: Option<Problem>,
}

impl Intents<'_> {
    async fn save(&mut self, page: &PageReplacement) -> io::Result<()> {
        if let Err(error) = synchronize_in_background(self.raw.try_clone()?).await {
            self.problem = Some(Problem::new(FailureStage::Capture, &error));
            return Err(error);
        }
        if !self.recorded {
            check_cancellation(self.context.cancelled)?;
        }
        self.journal.record(JournalEvent::BeforeWrite {
            phase: self.context.phase,
            page: page.into(),
        });
        self.journal.synchronize_in_background().await?;
        self.recorded = true;
        Ok(())
    }
}

/// Check the identity and the DV Gateway mode, then exchange the pages.
///
/// A cancelled phase ends before its first write. After that record is in the
/// journal, the exchange runs to its end and programming mode is left.
async fn operate(
    radio: &mut Radio<impl Transport>,
    context: &Context<'_>,
    raw: &File,
    journal: &mut Recorder<File>,
    result: &mut ConnectionResult,
) -> AppResult<()> {
    check_cancellation(context.cancelled)?;
    let identity = radio.identify().await?;
    result.identity = Some((&identity).into());
    if &identity != context.operation.plan().identity() {
        return Err(
            CommandError("control identity differs from the completed backup".to_owned()).into(),
        );
    }
    check_cancellation(context.cancelled)?;
    let gateway = radio.get_dv_gateway_mode().await?;
    result.gateway = Some(gateway.into());
    if gateway != context.operation.expected_gateway() {
        return Err(CommandError(
            "fresh control Gateway differs from the planned state".to_owned(),
        )
        .into());
    }
    let Operation::Compare(plan) = context.operation else {
        return Ok(());
    };
    check_cancellation(context.cancelled)?;
    result.exit = Exit::Uncertain;
    let mut session = radio.enter_mcp().await.inspect_err(|error| {
        if SessionExit::after_failed_entry(error) == SessionExit::NotEntered {
            result.exit = Exit::NotEntered;
        }
    })?;
    let intents = Mutex::new(Intents {
        context,
        raw,
        journal,
        recorded: false,
        problem: None,
    });
    let before_write = |page: &PageReplacement| {
        let (intents, page) = (&intents, page.clone());
        async move { intents.lock().await.save(&page).await }
    };
    let outcome = session
        .compare_exchange_terminal(plan, before_write, |_progress| async {})
        .await;
    let intents = intents.into_inner();
    result.intent_recorded = intents.recorded;
    result.problems.extend(intents.problem);
    result.possible = evidence(&session.journal().possibly_written);
    result.verified = evidence(&session.journal().verified);
    if session.is_ready() {
        match session.exit().await {
            Ok(()) => result.exit = Exit::Acknowledged,
            Err(error) => result
                .problems
                .push(Problem::new(FailureStage::Exit, &error)),
        }
    }
    let report = outcome?;
    result.compared = evidence(&[report.compared_pages, report.already_written_pages].concat());
    Ok(())
}

fn evidence(pages: &[Page]) -> Vec<PageEvidence> {
    pages.iter().copied().map(PageEvidence::from).collect()
}

/// Open the port, run `operate` on it and close it once.
///
/// The connection is closed after every outcome, and each failure is one of the
/// problems of the result.
async fn connection(
    backend: &mut impl Backend,
    context: Context<'_>,
    mut recorder: Recorder<File>,
    journal: &mut Recorder<File>,
) -> ConnectionResult {
    let mut result = ConnectionResult::new(recorder.summary());
    let opened = prepare_open(backend, &context, &mut recorder);
    match opened {
        Err(error) => result
            .problems
            .push(Problem::new(FailureStage::Admission, error.as_ref())),
        Ok((connection, raw)) => {
            let mut transport = CaptureTransport::required(connection, recorder);
            match transport.synchronize() {
                Ok(()) => {
                    let mut radio = Radio::new(Borrowed(&mut transport));
                    radio.set_timeout(context.limits.cat_io_step);
                    if let Err(error) =
                        operate(&mut radio, &context, &raw, journal, &mut result).await
                    {
                        result
                            .problems
                            .push(Problem::new(FailureStage::Operation, error.as_ref()));
                    }
                }
                Err(error) => result
                    .problems
                    .push(Problem::new(FailureStage::Capture, &error)),
            }
            match tokio::time::timeout(context.limits.close, transport.close()).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => result
                    .problems
                    .push(Problem::new(FailureStage::Close, &error)),
                Err(error) => result
                    .problems
                    .push(Problem::new(FailureStage::Close, &error)),
            }
            recorder = transport.into_recorder();
        }
    }
    if let Err(error) = recorder.synchronize() {
        result
            .problems
            .push(Problem::new(FailureStage::Capture, &error));
    }
    result.transcript = recorder.summary();
    result
}

fn prepare_open<B: Backend>(
    backend: &mut B,
    context: &Context<'_>,
    recorder: &mut Recorder<File>,
) -> AppResult<(B::Connection, File)> {
    check_cancellation(context.cancelled)?;
    let candidates = backend.enumerate()?;
    let selected = select_endpoint(&context.endpoint.path, candidates.clone())?;
    if selected != *context.endpoint || !is_only_port(&selected, &candidates) {
        return Err(CommandError(
            "control endpoint metadata changed or became ambiguous".to_owned(),
        )
        .into());
    }
    let raw = recorder.synchronization_handle()?;
    recorder.record(Event::OpenRequested {
        path: &selected.path,
        baud: DEFAULT_BAUD,
    });
    recorder.synchronize()?;
    match backend.open(&selected, DEFAULT_BAUD) {
        Ok(connection) => {
            recorder.record(Event::OpenCompleted);
            Ok((connection, raw))
        }
        Err(error) => {
            recorder.record(Event::OpenFailed {
                error: crate::capture::Failure::from_error(&error),
            });
            Err(error.into())
        }
    }
}

pub(super) struct Request<'a> {
    pub(super) endpoint: &'a SerialCandidate,
    pub(super) plan: &'a TerminalPlan,
    pub(super) phase: Phase,
    pub(super) cancelled: &'a AtomicBool,
    pub(super) limits: Limits,
}

pub(super) async fn run(
    backend: &mut impl Backend,
    request: Request<'_>,
    captures: Captures,
    journal: &mut Recorder<File>,
) -> PhaseResult {
    let exchange = connection(
        backend,
        Context {
            endpoint: request.endpoint,
            operation: Operation::Compare(request.plan),
            phase: request.phase,
            cancelled: request.cancelled,
            limits: request.limits,
        },
        captures.exchange,
        journal,
    )
    .await;
    let mut result = PhaseResult {
        exchange,
        readiness: None,
        verification: None,
    };
    if let Err(error) = record_journal(
        journal,
        JournalEvent::ExchangeFinished {
            phase: request.phase,
            evidence: &result.exchange,
        },
    ) {
        result
            .exchange
            .problems
            .push(Problem::new(FailureStage::Journal, &error));
    }
    if !result.exchange.clean_release()
        || result.exchange.exit != Exit::Acknowledged
        || (!result.exchange.succeeded() && !result.exchange.intent_recorded)
    {
        return result;
    }
    // After a write Ctrl-C no longer stops the check. A transcript that cannot be
    // written still does.
    let finish_required = AtomicBool::new(false);
    let cancelled = if result.exchange.intent_recorded {
        &finish_required
    } else {
        request.cancelled
    };
    let readiness = verify_readiness(
        backend,
        request.endpoint,
        DEFAULT_BAUD,
        request.plan.identity(),
        captures.readiness,
        cancelled,
    )
    .await;
    let ready = readiness.succeeded();
    result.readiness = Some(readiness);
    if ready {
        result.verification = Some(
            connection(
                backend,
                Context {
                    endpoint: request.endpoint,
                    operation: Operation::Verify(request.plan),
                    phase: request.phase,
                    cancelled,
                    limits: request.limits,
                },
                captures.verification,
                journal,
            )
            .await,
        );
    }
    result
}
