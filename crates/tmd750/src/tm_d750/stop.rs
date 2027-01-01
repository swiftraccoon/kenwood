//! Following a call and stopping it.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::Notify;

use super::{SessionStep, TmD750};
use crate::radio::readiness::ControlHost;

impl<H: ControlHost> TmD750<H> {
    /// Call `observer` at each step of a call in programming mode, for a display
    /// of its progress. It takes the place of the observer set before.
    ///
    /// `observer` gets one step after the other and may take long for each. While
    /// the radio is in programming mode, it runs on a thread of its own. A session
    /// that has found [WLAN](super#wlan) off waits for it, and keeps the radio
    /// there. Every other session goes on meanwhile, so a stop that `observer` asks
    /// for can come too late for it. Before the next session begins and before the
    /// call returns, `observer` has got every step.
    ///
    /// When `observer` panics, it is shown nothing more, and the call panics too.
    /// Before that the call leaves programming mode and puts back what it always
    /// puts back at its end: [WLAN](super#wlan), and the settings of
    /// [`Self::run_terminal`] and [`Self::run_dstar_data`]. When that fails, it
    /// returns the error for that instead.
    ///
    /// ```no_run
    /// # let mut radio = kenwood_tmd750::TmD750::find()?;
    /// radio.on_progress(|step| println!("{step}"));
    /// # Ok::<(), kenwood_tmd750::tm_d750::FindError>(())
    /// ```
    pub fn on_progress(&mut self, observer: impl FnMut(SessionStep) + Send + 'static) {
        self.observer.set(Box::new(observer));
    }

    /// A handle that stops a call from another task or a signal handler.
    #[must_use]
    pub fn stop_handle(&self) -> StopHandle {
        self.stop.clone()
    }

    /// Stop the running call, or the next one, when `signal` ends, whatever it
    /// returns.
    ///
    /// It is for one stop: call it again for another signal. With Ctrl-C the
    /// program goes on after the call has failed with [`Failure::Stopped`]:
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// radio.stop_when(tokio::signal::ctrl_c());
    /// let _saved = radio.back_up("radio.d750").await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// On Unix, a terminal window that is closed ends its programs, too, and so
    /// does `kill`. The radio stays in programming mode then, unless the program
    /// waits for these signals as well:
    ///
    /// ```no_run
    /// # #[cfg(unix)]
    /// # fn example(radio: &kenwood_tmd750::TmD750) -> std::io::Result<()> {
    /// use tokio::signal::unix::{SignalKind, signal};
    ///
    /// let mut hangup = signal(SignalKind::hangup())?;
    /// let mut terminate = signal(SignalKind::terminate())?;
    /// radio.stop_when(async move {
    ///     tokio::select! {
    ///         _ = tokio::signal::ctrl_c() => {}
    ///         _ = hangup.recv() => {}
    ///         _ = terminate.recv() => {}
    ///     }
    /// });
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A program that waits for the same signal between two calls does that with
    /// [`StopHandle::stopped`].
    ///
    /// # Panics
    ///
    /// Panics outside a Tokio runtime.
    ///
    /// [`Failure::Stopped`]: super::Failure::Stopped
    pub fn stop_when(&self, signal: impl Future + Send + 'static) {
        let stop = self.stop_handle();
        let _detached = tokio::spawn(async move {
            let _output = signal.await;
            stop.stop();
        });
    }
}

/// Stops the running call of the [`TmD750`] it came from, or the next one.
///
/// The call ends with [`Failure::Stopped`](super::Failure::Stopped) at the next
/// point where the radio can be left in order, before anything is written. It
/// does not wait until the radio answers again; the next call does.
///
/// A call that has begun to write finishes and returns its result. The next one
/// is stopped then.
#[derive(Debug, Clone, Default)]
pub struct StopHandle(Arc<Stop>);

/// A stop that was asked for, until a call or the program takes it.
#[derive(Debug, Default)]
struct Stop {
    is_set: AtomicBool,
    /// Told each time `is_set` becomes true.
    asked: Notify,
}

impl StopHandle {
    /// Stop the call.
    pub fn stop(&self) {
        self.0.is_set.store(true, Ordering::Relaxed);
        self.0.asked.notify_waiters();
    }

    /// Wait until someone asks for a stop, and take it: it stops no call then.
    ///
    /// This is for a program that has given Ctrl-C to [`TmD750::stop_when`] and
    /// does work of its own until Ctrl-C, such as with the modem of
    /// [`TmD750::start_terminal`]. If it waited for Ctrl-C itself, the same Ctrl-C
    /// would stop its next call, too.
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// radio.stop_when(tokio::signal::ctrl_c());
    /// let (modem, report) = radio.start_terminal("before.d750").await?;
    ///
    /// // Use the modem until Ctrl-C.
    /// radio.stop_handle().stopped().await;
    ///
    /// drop(modem);
    /// let _report = radio
    ///     .change_settings("between.d750", report.undo())
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn stopped(&self) {
        loop {
            let asked = self.0.asked.notified();
            if self.reset() {
                return;
            }
            asked.await;
        }
    }

    /// What says whether it was used and no call was stopped yet.
    pub(super) fn flag(&self) -> &AtomicBool {
        &self.0.is_set
    }

    /// Whether it was used and no call was stopped yet.
    pub(super) fn is_set(&self) -> bool {
        self.flag().load(Ordering::Relaxed)
    }

    /// Whether it was used, and allow the next call.
    pub(super) fn reset(&self) -> bool {
        self.flag().swap(false, Ordering::Relaxed)
    }
}

/// What a program does at each step.
type Watch = Box<dyn FnMut(SessionStep) + Send>;

/// What a panic brings with it.
pub(super) type Panic = Box<dyn Any + Send>;

/// The observer that [`TmD750::on_progress`] sets. The task of a session has it
/// too.
#[derive(Clone, Default)]
pub(super) struct Observer {
    watch: Arc<Mutex<Option<Watch>>>,
    /// Where its panic is kept, for a call that must not end there.
    kept: Option<Arc<Mutex<Option<Panic>>>>,
}

impl Observer {
    fn set(&self, observer: Watch) {
        *lock(&self.watch) = Some(observer);
    }

    /// The same observer, but its panic is kept and does not go on. The observer is
    /// shown nothing after that. All clones know of it, and so do those that this
    /// makes of one that keeps panics already.
    pub(super) fn keeping_panics(&self) -> Self {
        Self {
            watch: Arc::clone(&self.watch),
            kept: Some(self.kept.clone().unwrap_or_default()),
        }
    }

    /// Another observer that shows this one each step. A call that has it does not
    /// learn of a panic that this one keeps.
    pub(super) fn hiding_panics(&self) -> Self {
        let observer = self.clone();
        let other = Self::default();
        other.set(Box::new(move |step| observer.step(step)));
        other
    }

    /// Whether a panic of it is kept.
    pub(super) fn has_panicked(&self) -> bool {
        self.kept.as_ref().is_some_and(|kept| lock(kept).is_some())
    }

    /// The panic that is kept, if there is one.
    pub(super) fn take_panic(&self) -> Option<Panic> {
        self.kept.as_ref().and_then(|kept| lock(kept).take())
    }

    /// Let a panic that `keeping` has kept go on, unless this one keeps it, too.
    pub(super) fn let_go_on(&self, keeping: &Self) {
        if self.kept.is_none()
            && let Some(panic) = keeping.take_panic()
        {
            resume_unwind(panic);
        }
    }

    pub(super) fn step(&self, step: SessionStep) {
        let show = || {
            if let Some(observer) = lock(&self.watch).as_mut() {
                observer(step);
            }
        };
        match &self.kept {
            None => show(),
            Some(_) if self.has_panicked() => {}
            Some(kept) => {
                if let Err(panic) = catch_unwind(AssertUnwindSafe(show)) {
                    *lock(kept) = Some(panic);
                }
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
