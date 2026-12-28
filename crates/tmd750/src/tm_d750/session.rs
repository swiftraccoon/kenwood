//! A programming session for one call, on a task of its own.
//!
//! The task owns the open connection. A call that is dropped halfway so leaves
//! nothing in programming mode: the task sees that nobody waits for it, ends
//! the session in order and closes the port. The position is read on a task,
//! too, which ends what the radio sends for it.

use std::any::Any;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use kenwood_transport::{Transport, TransportError};
use nmea_codec::Fix;
use tokio::sync::oneshot;
use tokio::task::spawn_blocking;

use super::error::{Details, cause_of};
use super::port::Condition;
use super::stop::Observer;
use super::{Failure, StopHandle, TmD750, TmD750Error, Written};
use crate::error::{Error, McpError};
use crate::radio::readiness::{CLOSE_BUDGET, ControlHost, ControlStage, close_within};
use crate::radio::session::{
    Access, Attendant, Finished, Request, SessionExit, SessionReport, Shown, Writes,
    read_then_write,
};
use crate::radio::{Identity, Radio};
use crate::settings::{Change, Settings};
use crate::types::{DvGatewayMode, Page};

/// What a call has made of the memory, beside what is to be written.
#[derive(Debug)]
pub(super) struct Planned<T> {
    /// The settings that the radio holds, when the session writes.
    pub(super) before: Option<Settings>,
    /// The changes that put them back.
    pub(super) undo: Vec<Change>,
    /// What the call returns when the session succeeds.
    pub(super) value: T,
}

impl<T> Planned<T> {
    /// For a session that only reads.
    pub(super) const fn reading(value: T) -> Self {
        Self {
            before: None,
            undo: Vec::new(),
            value,
        }
    }
}

/// What the task of a session owns.
struct Session<C: Transport> {
    radio: Radio<C>,
    identity: Identity,
    /// The other USB ports of the radio.
    held: Vec<C>,
    stop: StopHandle,
    observer: Observer,
}

/// What the task gives back to its call.
struct Ended<C: Transport, T> {
    radio: Radio<C>,
    held: Vec<C>,
    finished: Finished<Planned<T>, Failure>,
}

type Panic = Box<dyn Any + Send>;

fn lock(panic: &Mutex<Option<Panic>>) -> MutexGuard<'_, Option<Panic>> {
    panic.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<C: Transport> Session<C> {
    /// Run the session, and give the ports and the result back to `call`. When that
    /// was dropped, close the ports here.
    async fn run<T: Send + 'static>(
        self,
        request: Request,
        prepare: impl FnOnce(Identity, Vec<(Page, Vec<u8>)>) -> Result<(Writes, Planned<T>), Failure>
        + Send
        + 'static,
        call: oneshot::Sender<Ended<C, T>>,
    ) -> SessionExit {
        let Self {
            mut radio,
            identity,
            held,
            stop,
            observer,
        } = self;
        // A panic of the observer that went on from here would leave the radio in
        // programming mode.
        let panic = Arc::new(Mutex::new(None));
        let stopped = || stop.is_set() || call.is_closed() || lock(&panic).is_some();
        let mut progress = |step| -> Shown {
            let (observer, panic) = (observer.clone(), Arc::clone(&panic));
            let shown = spawn_blocking(move || {
                let has_panicked = lock(&panic).is_some();
                if !has_panicked {
                    let shown = catch_unwind(AssertUnwindSafe(|| observer.step(step)));
                    *lock(&panic) = shown.err();
                }
            });
            Box::pin(async move {
                // It catches the panic itself, so only the end of the runtime fails here.
                let _shown = shown.await;
            })
        };
        let attendant = Attendant {
            stopped: &stopped,
            progress: &mut progress,
        };
        let mut finished = read_then_write(&mut radio, identity, request, prepare, attendant).await;
        if finished.panic.is_none() {
            finished.panic = lock(&panic).take();
        }
        let exit = finished.report.exit;
        let ended = Ended {
            radio,
            held,
            finished,
        };
        if let Err(Ended { radio, held, .. }) = call.send(ended) {
            let _closed = close_within(radio.into_transport(), CLOSE_BUDGET).await;
            for connection in held {
                let _closed = close_within(connection, CLOSE_BUDGET).await;
            }
        }
        exit
    }
}

/// What a session has written.
fn written(report: &SessionReport) -> Written {
    let is_damaged = matches!(
        report.error.as_ref().map(cause_of),
        Some(Error::Mcp(McpError::DamagedRequest { .. }))
    );
    if report.compare_exchange.is_some() && !report.journal.possibly_written.is_empty() {
        Written::Everything
    } else if is_damaged || !report.journal.possibly_written.is_empty() {
        Written::Partly
    } else {
        Written::Nothing
    }
}

impl<H: ControlHost> TmD750<H> {
    /// Run one programming session, and return what `prepare` made and the file
    /// that was saved, when the radio answers commands again.
    ///
    /// It does not wait for the radio when the session was stopped, or when the
    /// port takes no commands any more with the new settings
    /// ([`Settings::port_taken_by`]).
    ///
    /// # Panics
    ///
    /// Panics when `prepare` or the observer does, once the session has ended.
    pub(super) async fn session<T: Send + 'static>(
        &mut self,
        request: Request,
        prepare: impl FnOnce(Identity, Vec<(Page, Vec<u8>)>) -> Result<(Writes, Planned<T>), Failure>
        + Send
        + 'static,
    ) -> Result<(T, Option<PathBuf>), TmD750Error> {
        // On the heap, because the future of a call is part of that of its caller.
        Box::pin(async move {
            let access = request.access;
            let (radio, identity) = self.open(ControlStage::Programming).await?;
            let held = match self.hold_other_ports().await {
                Ok(held) => held,
                Err(failure) => {
                    let _closed = self.close(radio.into_transport()).await;
                    return Err(failure.into());
                }
            };
            let session = Session {
                radio,
                identity,
                held,
                stop: self.stop.clone(),
                observer: self.observer.clone(),
            };
            let (call, result) = oneshot::channel();
            let task = session.run(request, prepare, call);
            let Some(ended) = self.run_to_end(task, result).await else {
                let written = match access {
                    Access::Read => Written::Nothing,
                    Access::Write => Written::Partly,
                };
                return Err(TmD750Error::new(Failure::InProgrammingMode, written));
            };
            self.session_ended(ended.finished.report.exit);
            let closed = self.close(ended.radio.into_transport()).await;
            let others_closed = self.close_all(ended.held).await;
            self.conclude(ended.finished, closed.and(others_closed))
                .await
        })
        .await
    }

    /// Read the position over `radio`, and give that back. When this call is
    /// dropped, the radio still stops sending the data of its receiver.
    pub(super) async fn position_over(
        &mut self,
        mut radio: Radio<H::Connection>,
    ) -> Result<(Radio<H::Connection>, Result<Option<Fix>, Error>), Failure> {
        let (call, result) = oneshot::channel();
        let task = async move {
            let fix = radio.read_position().await;
            if let Err((radio, _fix)) = call.send((radio, fix)) {
                let _closed = close_within(radio.into_transport(), CLOSE_BUDGET).await;
            }
            SessionExit::NotEntered
        };
        let read = self.run_to_end(task, result).await;
        read.ok_or_else(|| {
            let ended = TransportError::Disconnected(io::ErrorKind::Interrupted.into());
            Failure::Radio(ended.into())
        })
    }

    /// Run `task` to its end, also when this call is dropped, and return what it
    /// sends to `result`. The next call waits for it.
    ///
    /// `None` when the runtime has ended the task.
    ///
    /// # Panics
    ///
    /// Panics when the task does.
    async fn run_to_end<T>(
        &mut self,
        task: impl Future<Output = SessionExit> + Send + 'static,
        result: oneshot::Receiver<T>,
    ) -> Option<T> {
        let running = self.running.insert(tokio::spawn(task));
        if let Ok(ended) = result.await {
            self.running = None;
            return Some(ended);
        }
        let ended = running.await;
        self.running = None;
        self.condition = Condition::Stuck;
        if let Err(error) = ended
            && error.is_panic()
        {
            resume_unwind(error.into_panic());
        }
        None
    }

    /// Wait for the radio after a session, and turn the outcome into a result.
    async fn conclude<T>(
        &mut self,
        finished: Finished<Planned<T>, Failure>,
        closed: Result<(), Failure>,
    ) -> Result<(T, Option<PathBuf>), TmD750Error> {
        let uncertain = finished.uncertain();
        let Finished {
            mut report,
            prepared,
            replacements,
            backup,
            refusal,
            stopped,
            panic,
        } = finished;
        if let Some(panic) = panic {
            resume_unwind(panic);
        }
        let (before, undo, value) = match prepared {
            Some(planned) => (planned.before, planned.undo, Some(planned.value)),
            None => (None, Vec::new(), None),
        };
        let written = written(&report);
        let after = before
            .as_ref()
            .filter(|_| written == Written::Everything)
            .map(|before| before.with_pages(&replacements));
        let returned = if stopped || report.exit != SessionExit::Acknowledged {
            Ok(())
        } else if self.is_taken(before.as_ref(), after.as_ref()) {
            self.condition = Condition::MayRestart;
            Ok(())
        } else {
            let gateway = match written {
                Written::Nothing => report.gateway,
                Written::Partly => None,
                // How the radio starts with a value without a name is not known.
                Written::Everything => after
                    .as_ref()
                    .map(Settings::dv_gateway_mode)
                    .filter(|mode| !matches!(mode, DvGatewayMode::Unnamed(_))),
            };
            self.await_restart(report.identity.clone(), gateway).await
        };
        let failure = if refusal.is_some() {
            refusal
        } else if stopped {
            Some(self.stopped())
        } else if let Some(error) = report.error.take() {
            let (failure, error) = Failure::of_session(error, report.exit);
            report.error = error;
            Some(failure)
        } else if report.exit_error.is_some() {
            Some(Failure::CutOff)
        } else {
            closed.and(returned).err()
        };
        let Some(failure) = failure else {
            let value = value.unwrap_or_else(|| unreachable!("a session that succeeds prepares"));
            return Ok((value, backup));
        };
        let uncertain = before
            .map(|before| before.differences(&before.with_pages(&uncertain)))
            .unwrap_or_default();
        Err(Details {
            uncertain,
            backup,
            undo: match written {
                Written::Nothing => Vec::new(),
                Written::Partly | Written::Everything => undo,
            },
            session: Some(report),
            ..Details::new(failure, written)
        }
        .into())
    }

    /// Whether the radio took commands with the settings `before` on the connection
    /// in use, and takes none there with those `after`.
    fn is_taken(&self, before: Option<&Settings>, after: Option<&Settings>) -> bool {
        let taken = |settings: Option<&Settings>| {
            settings.and_then(|settings| settings.port_taken_by(self.endpoint.interface()?))
        };
        taken(after).is_some() && taken(before) != taken(after)
    }
}
