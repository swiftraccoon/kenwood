//! A programming session for one call, on a task of its own.
//!
//! The task owns the open connection. A call that is dropped halfway so leaves
//! nothing in programming mode: the task sees that nobody waits for it, ends
//! the session in order and closes the port. The position is read on a task,
//! too, which ends what the radio sends for it, and so are settings changed
//! with commands, because one change can take several.
//!
//! A call that would take long with WLAN on has a session before its own, which
//! turns [WLAN off](crate::radio::session::wlan).

use std::io;
use std::panic::resume_unwind;
use std::path::PathBuf;

use kenwood_transport::{Transport, TransportError};
use nmea_codec::Fix;
use tokio::sync::{mpsc, oneshot};
use tokio::task::spawn_blocking;
use tokio::time::Instant;

use super::error::{Details, cause_of};
use super::port::Condition;
use super::run::Shielded;
use super::stop::Observer;
use super::wlan::difference;
use super::{Failure, StopHandle, TmD750, TmD750Error, Written};
use crate::error::{Error, McpError};
use crate::radio::programming::end_lost_session_at;
use crate::radio::readiness::{CLOSE_BUDGET, ControlHost, ControlStage, close_within};
use crate::radio::session::wlan::{WlanPause, is_exposed};
use crate::radio::session::{
    Access, Attendant, Finished, Request, SessionExit, SessionReport, SessionStep, Shown, Work,
    Writes, read_then_write,
};
use crate::radio::{Identity, Radio};
use crate::settings::{Change, Difference, Settings};
use crate::types::{DvGatewayMode, Page};

/// What a call has made of the memory, beside what is to be written.
#[derive(Debug)]
pub(super) struct Planned<T> {
    /// The settings that the radio holds, when the session writes and has read all
    /// of them.
    pub(super) before: Option<Settings>,
    /// What it changes, each setting with its page, when it has read no others.
    pub(super) differences: Vec<(Page, Difference)>,
    /// The changes that put the settings back.
    pub(super) undo: Vec<Change>,
    /// Whether the call makes only some of its changes in this session, and the
    /// others in the next one.
    pub(super) is_part: bool,
    /// What the call returns when the session succeeds.
    pub(super) value: T,
}

impl<T> Planned<T> {
    /// For a session that only reads.
    pub(super) const fn reading(value: T) -> Self {
        Self {
            before: None,
            differences: Vec::new(),
            undo: Vec::new(),
            is_part: false,
            value,
        }
    }

    /// For a session that has read all settings and writes. `undo` puts them back.
    pub(super) const fn writing(undo: Vec<Change>, value: T, before: Settings) -> Self {
        Self {
            before: Some(before),
            differences: Vec::new(),
            undo,
            is_part: false,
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
    wlan: WlanPause,
    stop: StopHandle,
    /// It keeps a panic, which would leave the radio in programming mode.
    observer: Observer,
}

/// What the task gives back to its call.
struct Ended<C: Transport, T> {
    radio: Radio<C>,
    held: Vec<C>,
    /// When programming mode ended.
    at: Instant,
    finished: Finished<Planned<T>, Failure>,
}

impl<C: Transport> Session<C> {
    /// Run the session, and give the ports and the result back to `call`. When that
    /// was dropped, close the ports here. Returns how programming mode ended, and
    /// when.
    async fn run<T: Send + 'static>(
        self,
        work: Work<Planned<T>, Failure>,
        call: oneshot::Sender<Ended<C, T>>,
    ) -> (SessionExit, Instant) {
        let Self {
            mut radio,
            identity,
            held,
            wlan,
            stop,
            observer,
        } = self;
        let stopped = || stop.is_set() || call.is_closed() || observer.has_panicked();
        let (steps, queue) = mpsc::unbounded_channel();
        let showing = tokio::spawn(show_each(queue, observer.clone()));
        let mut progress = |step| -> Shown {
            let (shown, is_shown) = oneshot::channel();
            let _queued = steps.send((step, shown));
            Box::pin(async move {
                let _shown = is_shown.await;
            })
        };
        let attendant = Attendant::new(&stopped, &mut progress);
        let mut finished = read_then_write(&mut radio, identity, work, &wlan, attendant).await;
        let mut others: Vec<Radio<C>> = held.into_iter().map(Radio::new).collect();
        if radio.has_lost_a_session() && !others.is_empty() {
            // Before anything else, because the radio waits for one second only.
            match end_lost_session_at(&mut others).await {
                Ok(()) => {
                    finished.report.exit = SessionExit::Acknowledged;
                    finished.report.exit_error = None;
                }
                Err(error) => {
                    tracing::debug!(%error, "programming mode was not ended at another port");
                }
            }
        }
        // The radio starts again now, however long the call goes on.
        let at = Instant::now();
        let held = others.into_iter().map(Radio::into_transport).collect();
        // The threads of the call go on when its connection has failed.
        finished.finish_work().await;
        // The observer can be behind the session.
        drop(steps);
        let _shown = showing.await;
        let exit = finished.report.exit;
        let ended = Ended {
            radio,
            held,
            at,
            finished,
        };
        if let Err(Ended { radio, held, .. }) = call.send(ended) {
            let _closed = close_within(radio.into_transport(), CLOSE_BUDGET).await;
            for connection in held {
                let _closed = close_within(connection, CLOSE_BUDGET).await;
            }
        }
        (exit, at)
    }
}

/// Show `observer` one of the `steps` after the other, each on a thread for
/// that, and tell the sender of each when it was shown.
async fn show_each(
    mut steps: mpsc::UnboundedReceiver<(SessionStep, oneshot::Sender<()>)>,
    observer: Observer,
) {
    while let Some((step, shown)) = steps.recv().await {
        let observer = observer.clone();
        // It catches the panic itself, so only the end of the runtime fails here.
        let _shown = spawn_blocking(move || observer.step(step)).await;
        let _told = shown.send(());
    }
}

/// Whether the connection of a session failed.
fn is_cut_off(error: Option<&Error>) -> bool {
    matches!(error.map(cause_of), Some(Error::Transport(_)))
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
    /// Read and write in programming mode, and return what `prepare` made and the
    /// file that was saved, when the radio answers commands again.
    ///
    /// It takes one session, or two if WLAN has to be turned off first. A third one
    /// follows when somebody turns WLAN on at the radio in between.
    ///
    /// It does not wait for the radio when the session was stopped, when its
    /// connection failed before it was done, or when the port takes no commands
    /// any more with the new settings ([`Settings::port_taken_by`]).
    ///
    /// # Panics
    ///
    /// Panics when `prepare` or the observer does, once the session has ended. When
    /// the observer does so while WLAN is off, the session that turns it on again
    /// still follows. If that fails, this returns its error instead.
    ///
    /// With an observer that [keeps its panic](Observer::keeping_panics) this stops
    /// then, as after a stop.
    pub(super) async fn session<T: Send + 'static>(
        &mut self,
        request: Request,
        prepare: impl FnOnce(Identity, Vec<(Page, Vec<u8>)>) -> Result<(Writes, Planned<T>), Failure>
        + Send
        + 'static,
    ) -> Result<(T, Option<PathBuf>), TmD750Error> {
        // On the heap, because the future of a call is part of that of its caller.
        Box::pin(async move {
            let _call = self.begin_call();
            let mut work = Work {
                is_exposed: is_exposed(&request, self.endpoint.interface()),
                request,
                prepare: Box::new(prepare),
            };
            let observer = self.observer.keeping_panics();
            let mut times_off = 0;
            let done = loop {
                let (mut finished, closed) = match self.run_session(work, &observer).await {
                    Ok(ended) => ended,
                    Err(error) => break Err(error),
                };
                let goes_on = closed.is_ok() && finished.report.exit == SessionExit::Acknowledged;
                match finished.postponed.take() {
                    Some(postponed) if goes_on => {
                        times_off += 1;
                        work = Work {
                            // A radio that turns WLAN on itself must not start for ever.
                            is_exposed: times_off < 2,
                            ..postponed
                        };
                    }
                    _ => {
                        // The error says that WLAN is off. A panic would not.
                        if !self.wlan.keeps_it_off() {
                            self.observer.let_go_on(&observer);
                        }
                        break self.conclude(finished, closed).await;
                    }
                }
            };
            done.map_err(|error| error.with_wlan_off(self.wlan.profiles()))
        })
        .await
    }

    /// Run one session of a call, and return how it went and whether its
    /// connections were closed.
    ///
    /// While WLAN is off for a session, neither a stop nor a panic of the observer
    /// ends the wait for the radio. The session then turns WLAN on again before it
    /// stops.
    async fn run_session<T: Send + 'static>(
        &mut self,
        work: Work<Planned<T>, Failure>,
        observer: &Observer,
    ) -> Result<(Finished<Planned<T>, Failure>, Result<(), Failure>), TmD750Error> {
        let access = work.request.access;
        let opened = if self.wlan.keeps_it_off() {
            Shielded::from_all(self, observer).radio.open_all().await
        } else {
            self.open_all().await
        };
        let (radio, identity, held) = opened?;
        let session = Session {
            radio,
            identity,
            held,
            wlan: self.wlan.clone(),
            stop: self.stop.clone(),
            observer: observer.clone(),
        };
        let (call, result) = oneshot::channel();
        let task = session.run(work, call);
        let Some(ended) = self.run_to_end(task, result).await else {
            let written = match access {
                Access::Read => Written::Nothing,
                Access::Write | Access::WlanOff => Written::Partly,
            };
            return Err(TmD750Error::new(Failure::InProgrammingMode, written));
        };
        self.session_ended(ended.finished.report.exit, ended.at);
        let closed = self.close(ended.radio.into_transport()).await;
        let others_closed = self.close_all(ended.held).await;
        Ok((ended.finished, closed.and(others_closed)))
    }

    /// Open the connection for a session, and the other USB ports of the radio,
    /// which it keeps from other programs meanwhile.
    async fn open_all(
        &mut self,
    ) -> Result<(Radio<H::Connection>, Identity, Vec<H::Connection>), TmD750Error> {
        let (radio, identity) = self.open(ControlStage::Programming).await?;
        match self.hold_other_ports().await {
            Ok(held) => Ok((radio, identity, held)),
            Err(failure) => {
                let _closed = self.close(radio.into_transport()).await;
                Err(failure.into())
            }
        }
    }

    /// Read the position over `radio`, and give that back. When this call is
    /// dropped, the radio still stops sending the data of its receiver.
    pub(super) async fn position_over(
        &mut self,
        mut radio: Radio<H::Connection>,
    ) -> Result<(Radio<H::Connection>, Result<Option<Fix>, Error>), Failure> {
        let work = async move {
            let fix = radio.read_position().await;
            (radio, fix)
        };
        self.work_to_its_end(work).await
    }

    /// Run `work` to its end, also when this call is dropped, and return what it
    /// does. It gives back the radio that it has used, for [`Radio::finish`]. When
    /// nobody waits for that any more, close the connection.
    ///
    /// # Errors
    ///
    /// Fails when the runtime has ended the work.
    pub(super) async fn work_to_its_end<R: Send + 'static>(
        &mut self,
        work: impl Future<Output = (Radio<H::Connection>, R)> + Send + 'static,
    ) -> Result<(Radio<H::Connection>, R), Failure> {
        let (call, result) = oneshot::channel();
        let task = async move {
            let (mut radio, done) = work.await;
            if let Err(error) = radio.finish().await {
                // Its connection knows what is left.
                tracing::debug!(%error, "the work on the radio was not finished");
            }
            if let Err((radio, _done)) = call.send((radio, done)) {
                let _closed = close_within(radio.into_transport(), CLOSE_BUDGET).await;
            }
            (SessionExit::NotEntered, Instant::now())
        };
        let done = self.run_to_end(task, result).await;
        done.ok_or_else(|| {
            let ended = TransportError::Disconnected(io::ErrorKind::Interrupted.into());
            Failure::Radio(ended.into())
        })
    }

    /// Run `task` to its end, also when this call is dropped, and return what it
    /// sends to `result`. The next call waits for it, and learns how it left
    /// programming mode, and when.
    ///
    /// `None` when the runtime has ended the task.
    ///
    /// # Panics
    ///
    /// Panics when the task does.
    async fn run_to_end<T>(
        &mut self,
        task: impl Future<Output = (SessionExit, Instant)> + Send + 'static,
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
            wlan_in_doubt,
            ..
        } = finished;
        if let Some(panic) = panic {
            resume_unwind(panic);
        }
        let is_part = prepared.as_ref().is_some_and(|planned| planned.is_part);
        let (before, differences, undo, value) = match prepared {
            Some(planned) => (
                planned.before,
                planned.differences,
                planned.undo,
                Some(planned.value),
            ),
            None => (None, Vec::new(), Vec::new(), None),
        };
        let written = written(&report);
        let after = before
            .as_ref()
            .filter(|_| written == Written::Everything)
            .map(|before| before.with_pages(&replacements));
        // With its connection gone or WLAN off, the call says so now, and the next one
        // waits.
        let waits = !stopped
            && !self.wlan.keeps_it_off()
            && !is_cut_off(report.error.as_ref())
            && report.exit == SessionExit::Acknowledged;
        let returned = if !waits {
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
        let mut uncertain: Vec<Difference> = before.map_or_else(
            || {
                let is_uncertain = |page| uncertain.iter().any(|written| written.page() == page);
                let in_doubt = differences.into_iter();
                let in_doubt = in_doubt.filter(|(page, _)| is_uncertain(*page));
                in_doubt.map(|(_, difference)| difference).collect()
            },
            |before| before.differences(&before.with_pages(&uncertain)),
        );
        if let Some((profile, on)) = wlan_in_doubt
            && written != Written::Nothing
        {
            uncertain.push(difference(profile, on));
        }
        let written = match written {
            Written::Everything if is_part => Written::Partly,
            written => written,
        };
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
