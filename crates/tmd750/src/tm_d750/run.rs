//! What the calls have in common that run a program and then put the settings
//! back: [`TmD750::run_terminal`] and [`TmD750::run_dstar_data`].

use std::any::Any;
use std::error::Error;
use std::future;
use std::iter;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use super::port::Condition;
use super::stop::{Observer, Panic};
use super::{Failure, RunError, StopHandle, TmD750, TmD750Error, Written};
use crate::error::McpError;
use crate::radio::dstar_data::GivenData;
use crate::radio::readiness::{ControlHost, ControlStage, RETRY_INTERVAL};
use crate::radio::{Radio, ToPutBack};
use crate::settings::Change;

/// What a call that runs a program keeps for its end.
pub(super) struct Run {
    /// The file for the second backup, beside that for the first one.
    backup: PathBuf,
    /// The observer, which keeps its panic until the settings are back.
    observer: Observer,
    /// The settings go back to the radio that had them.
    _call: Arc<()>,
}

/// How a program has ended.
pub(super) enum Ending {
    /// It has returned this. It is `Ok` after a stop, too, and when the program did
    /// not begin.
    Returned(Result<(), Box<dyn Error + Send + Sync>>),
    Panicked(Panic),
}

impl<H: ControlHost> TmD750<H> {
    /// Begin a call that runs a program and saves its first backup in `backup`.
    /// Fails when the file for the second one is there already.
    pub(super) fn begin_run(&mut self, backup: &Path) -> Result<Run, RunError> {
        Ok(Run {
            backup: second_backup(backup)?,
            observer: self.observer.keeping_panics(),
            _call: self.begin_call(),
        })
    }

    /// Put the settings back after the end of a program, and say how all of it
    /// went. `closed` is how its connections were closed, and `left` what the one
    /// for commands has left over. `given` is D-STAR data whose end was not seen.
    ///
    /// # Panics
    ///
    /// Panics when the program or the observer did, once the settings are back.
    pub(super) async fn end_run(
        &mut self,
        run: Run,
        ending: Ending,
        closed: Result<(), Failure>,
        left: ToPutBack,
        given: Option<GivenData>,
        undo: Vec<Change>,
    ) -> Result<(), RunError> {
        let shielded = Shielded::from_all(self, &run.observer);
        let radio = &mut *shielded.radio;
        // On the heap, because the caller's future holds that of the program as well.
        let put_back = Box::pin(radio.put_back(&run.backup, &undo, given)).await;
        let finished = match &put_back {
            Ok(()) => radio.finish_left(left).await,
            Err(_) => Ok(()),
        };
        drop(shielded);
        let (panic, returned) = match ending {
            Ending::Returned(returned) => (None, returned),
            Ending::Panicked(panic) => (Some((PROGRAM, panic)), Ok(())),
        };
        let panic = panic.or_else(|| Some((OBSERVER, run.observer.take_panic()?)));
        let answers = match put_back {
            Err(error) if error.written() != Written::Everything => {
                let panic = panic.map(|(whose, panic)| said(whose, &*panic));
                return Err(RunError::NotPutBack {
                    error,
                    undo,
                    before: returned.err().or_else(|| panic.map(Into::into)),
                });
            }
            answers => answers,
        };
        if let Some((_, panic)) = panic {
            resume_unwind(panic);
        }
        returned.map_err(RunError::Program)?;
        answers
            .and(finished)
            .and_then(|()| closed.map_err(TmD750Error::from))
            .map_err(RunError::AtTheEnd)
    }

    /// Put the settings back after the radio did not get ready for the program.
    ///
    /// # Panics
    ///
    /// Panics when the observer did, once the settings are back.
    pub(super) async fn not_started(&mut self, run: Run, error: TmD750Error) -> RunError {
        let undo = error.undo().into_iter();
        let undo: Vec<Change> = undo.map(Change::allow_all).collect();
        let observer = &run.observer;
        if error.needs_power_cycle() && !undo.is_empty() {
            // The radio answers nothing before that.
            let panic = observer.take_panic();
            return RunError::NotPutBack {
                error,
                undo,
                before: panic.map(|panic| said(OBSERVER, &*panic).into()),
            };
        }
        let panicked_first = observer.has_panicked();
        let shielded = Shielded::from_all(self, observer);
        // On the heap for the same reason as in `end_run`.
        let put_back = Box::pin(shielded.radio.put_back(&run.backup, &undo, None)).await;
        drop(shielded);
        match put_back {
            Err(failure) if failure.written() != Written::Everything => RunError::NotPutBack {
                error: failure,
                undo,
                before: Some(match observer.take_panic() {
                    Some(panic) if panicked_first => said(OBSERVER, &*panic).into(),
                    _ => error.into(),
                }),
            },
            _ => {
                self.observer.let_go_on(observer);
                // What failed first says why the program did not run.
                RunError::NotStarted(error)
            }
        }
    }

    /// Put the old values of settings back, for a caller that has
    /// [shielded](Shielded::from_all) this radio.
    ///
    /// When the radio goes on transmitting, this ends the transmission. A program
    /// that was stopped in [`Radio::transmit_until`] has left it on.
    ///
    /// After `given` D-STAR data it never does that: such data can have
    /// [blocked the radio](crate::radio::dstar_data#a-blocked-radio), and an `RX`
    /// would silence it. This makes the radio start again then.
    ///
    /// # Errors
    ///
    /// Fails with [`Written::Everything`] when the settings are back, but the radio
    /// does not answer since.
    ///
    /// [`Radio::transmit_until`]: crate::Radio::transmit_until
    async fn put_back(
        &mut self,
        backup: &Path,
        undo: &[Change],
        given: Option<GivenData>,
    ) -> Result<(), TmD750Error> {
        if undo.is_empty() {
            return Ok(());
        }
        if self.condition == Condition::Answers {
            // It can have been turned off and on meanwhile.
            self.condition = Condition::MayRestart;
        }
        if let Some(given) = given {
            self.finish_data(given).await;
        }
        let mut changed = self.change_settings(backup, undo.to_vec()).await;
        if changed.as_ref().is_err_and(is_transmitting) {
            match given {
                Some(given) => self.finish_data(given).await,
                None => self.end_transmission().await,
            }
            changed = self.change_settings(backup, undo.to_vec()).await;
        }
        changed.map(|_report| ())
    }

    /// Put back what an earlier connection has `left` over, because it failed or
    /// the radio went on refusing it. This tries once, on a connection for that,
    /// and a stop does not end it.
    ///
    /// # Panics
    ///
    /// Panics when the observer does, once this is back.
    pub(super) async fn finish_left(&mut self, left: ToPutBack) -> Result<(), TmD750Error> {
        if left == ToPutBack::NOTHING {
            return Ok(());
        }
        let observer = self.observer.keeping_panics();
        let shielded = Shielded::from_all(self, &observer);
        let finished = shielded
            .radio
            .on_a_connection(async |radio| radio.finish_for(left).await);
        finished.await?;
        drop(shielded);
        self.observer.let_go_on(&observer);
        Ok(())
    }

    /// End a transmission, on a connection for that. Whether it has ended shows in
    /// what comes next.
    async fn end_transmission(&mut self) {
        let ended = self.on_a_connection(async |radio| radio.receive().await);
        if let Err(error) = ended.await {
            tracing::debug!(%error, "the radio did not confirm the end of a transmission");
        }
    }

    /// Wait for the end of a D-STAR call with the data `given`, on a connection for
    /// that. When the data has blocked the radio, make it start again. Whether that
    /// was done shows in what comes next.
    async fn finish_data(&mut self, given: GivenData) {
        let finished = self.on_a_connection(async |radio| radio.finish_data(given).await);
        match finished.await {
            Ok(false) => {}
            Ok(true) => self.condition = Condition::Restarts(self.host.now()),
            Err(error) => tracing::debug!(%error, "the end of a D-STAR call was not seen"),
        }
    }

    /// Open a connection, do `step` with the radio, and close it again.
    async fn on_a_connection<R>(
        &mut self,
        step: impl AsyncFnOnce(&mut Radio<H::Connection>) -> Result<R, crate::Error>,
    ) -> Result<R, TmD750Error> {
        let (mut radio, _identity) = self.open(ControlStage::Commands).await?;
        let done = step(&mut radio).await;
        let closed = self.close(radio.into_transport()).await;
        let done = done.map_err(Failure::Radio)?;
        closed?;
        Ok(done)
    }

    /// Wait before the next try to open the other USB port of a radio that has just
    /// started. That port can come back later than the first answer.
    ///
    /// # Errors
    ///
    /// Returns `failure`, that of the last try, when there is to be no other one.
    /// None comes later than `end`.
    pub(super) async fn await_next_try(
        &mut self,
        failure: Failure,
        end: Duration,
    ) -> Result<(), Failure> {
        let is_final = matches!(failure, Failure::Stopped | Failure::PortUnsteady(_));
        if is_final || self.host.now() >= end {
            return Err(failure);
        }
        self.host.wait(RETRY_INTERVAL).await;
        Ok(())
    }
}

/// A radio whose calls the program cannot end, or not by a panic of the
/// observer, until this is dropped.
pub(super) struct Shielded<'a, H> {
    pub(super) radio: &'a mut TmD750<H>,
    /// What the program has set.
    stop: StopHandle,
    observer: Observer,
}

impl<'a, H> Shielded<'a, H> {
    /// A panic of `observer`, which keeps it, stops the calls.
    pub(super) fn from_panics(radio: &'a mut TmD750<H>, observer: &Observer) -> Self {
        let stop = radio.stop.clone();
        Self::with(radio, stop, observer.clone())
    }

    /// Neither a stop nor a panic of `observer`, which keeps it, ends a call. The
    /// stop is left for the next one.
    pub(super) fn from_all(radio: &'a mut TmD750<H>, observer: &Observer) -> Self {
        Self::with(radio, StopHandle::default(), observer.hiding_panics())
    }

    const fn with(radio: &'a mut TmD750<H>, stop: StopHandle, observer: Observer) -> Self {
        Self {
            stop: std::mem::replace(&mut radio.stop, stop),
            observer: std::mem::replace(&mut radio.observer, observer),
            radio,
        }
    }
}

impl<H> Drop for Shielded<'_, H> {
    fn drop(&mut self) {
        std::mem::swap(&mut self.radio.stop, &mut self.stop);
        std::mem::swap(&mut self.radio.observer, &mut self.observer);
    }
}

/// Whether a call did not begin because the radio transmits.
const fn is_transmitting(error: &TmD750Error) -> bool {
    matches!(
        error.failure(),
        Failure::Radio(crate::Error::Mcp(McpError::Transmitting))
    )
}

/// The file for the second backup, beside `backup`. Fails when it is there
/// already.
fn second_backup(backup: &Path) -> Result<PathBuf, RunError> {
    let mut name = backup.file_stem().unwrap_or_default().to_owned();
    name.push("-end");
    if let Some(extension) = backup.extension() {
        name.push(".");
        name.push(extension);
    }
    let second = backup.with_file_name(name);
    let is_free = durable_file::check_new(&second).map_err(Failure::from);
    is_free.map_err(|failure| RunError::NotStarted(failure.into()))?;
    Ok(second)
}

impl Run {
    /// The radio with which a call gets ready for the program. A panic of the
    /// observer stops that.
    pub(super) fn shield<'a, H>(&self, radio: &'a mut TmD750<H>) -> Shielded<'a, H> {
        Shielded::from_panics(radio, &self.observer)
    }

    /// Run `program` until it ends, or until someone asks for a stop. It does not
    /// begin when the observer has panicked.
    pub(super) async fn until_stopped(
        &self,
        program: impl Future<Output = Result<(), Box<dyn Error + Send + Sync>>>,
        stop: &StopHandle,
    ) -> Ending {
        if self.observer.has_panicked() {
            return Ending::Returned(Ok(()));
        }
        let mut program = Box::pin(program);
        let mut stopped = pin!(stop.stopped());
        let ending = future::poll_fn(|context| {
            // The program comes first: it can take the stop itself.
            let polled = catch_unwind(AssertUnwindSafe(|| program.as_mut().poll(context)));
            match polled {
                Ok(Poll::Ready(Err(error))) if is_stop(&*error) => {
                    Poll::Ready(Ending::Returned(Ok(())))
                }
                Ok(Poll::Ready(returned)) => Poll::Ready(Ending::Returned(returned)),
                Ok(Poll::Pending) => {
                    let stopped = stopped.as_mut().poll(context);
                    stopped.map(|()| Ending::Returned(Ok(())))
                }
                Err(panic) => Poll::Ready(Ending::Panicked(panic)),
            }
        })
        .await;
        // What the program still holds can panic, too.
        let dropped = catch_unwind(AssertUnwindSafe(|| drop(program)));
        dropped.map_or_else(Ending::Panicked, |()| ending)
    }
}

/// Whether a stop has ended a call of the program to the radio. The program can
/// have put the error of that into one of its own.
fn is_stop(error: &(dyn Error + 'static)) -> bool {
    iter::successors(Some(error), |&error| error.source()).any(|error| {
        let error = error.downcast_ref::<TmD750Error>();
        error.is_some_and(|error| matches!(error.failure(), Failure::Stopped))
    })
}

/// Whose panic an error tells of.
const PROGRAM: &str = "the program";
const OBSERVER: &str = "the progress display";

/// What a panic said, and `whose` it was.
fn said(whose: &str, panic: &(dyn Any + Send)) -> String {
    let text = panic.downcast_ref::<&str>().copied();
    let text = text.or_else(|| panic.downcast_ref::<String>().map(String::as_str));
    let text = text.unwrap_or("it gave no reason");
    format!("{whose} panicked: {text}")
}
