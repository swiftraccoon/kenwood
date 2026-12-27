//! Following a call and stopping it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::Notify;

use super::{SessionStep, TmD750};
use crate::radio::readiness::ControlHost;

impl<H: ControlHost> TmD750<H> {
    /// Call `observer` at each step of a call in programming mode, for a display
    /// of its progress. It takes the place of the observer set before.
    ///
    /// The call goes on when `observer` returns, however long that takes. While the
    /// radio is in programming mode, `observer` runs on a thread of its own, and
    /// the radio is kept there. When it panics, the call leaves programming mode
    /// before it panics too.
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

/// The observer that [`TmD750::on_progress`] sets. The task of a session has it
/// too.
#[derive(Clone, Default)]
pub(super) struct Observer(Arc<Mutex<Option<Watch>>>);

impl Observer {
    fn lock(&self) -> MutexGuard<'_, Option<Watch>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, observer: Watch) {
        *self.lock() = Some(observer);
    }

    pub(super) fn step(&self, step: SessionStep) {
        if let Some(observer) = self.lock().as_mut() {
            observer(step);
        }
    }
}
