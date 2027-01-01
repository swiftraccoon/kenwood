//! Who gets Ctrl-C and the other signals that ask the program to end.
//!
//! Without more, each of them ends the program at once, also while a command
//! waits for the radio. An operation that must not be cut off, such as a write
//! to the memory of the radio, holds a [`CriticalSignalGuard`]: it gets the
//! signal, and the session ends when the operation has ended. A backup ends
//! after the page that is being read.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cli_console::signals::EndSignals;
use cli_console::{Exit, Signal, aprintln};
use kenwood_thd75::Radio;
use kenwood_thd75::radio::programming::McpStop;
use kenwood_transport::Transport;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;

use crate::command::{CommandError, CommandResult};
use crate::{AppResult, finish_with_cleanup};

/// First signal that an operation took. The exit code names it, whatever the
/// operation returned.
static ROUTED_SIGNAL: Mutex<Option<Signal>> = Mutex::new(None);

pub(crate) fn routed_signal() -> MutexGuard<'static, Option<Signal>> {
    ROUTED_SIGNAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why an operation cannot go on, or not begin.
#[derive(Debug)]
pub(crate) enum SignalError {
    OperationActive,
    RouterStopped,
    /// The program was asked to end.
    Received(Signal),
}

impl std::fmt::Display for SignalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OperationActive => f.write_str("another operation is still running"),
            Self::RouterStopped => f.write_str("the listener for signals ended"),
            Self::Received(signal) => write!(f, "{signal} signal received"),
        }
    }
}

impl std::error::Error for SignalError {}

/// Hands each signal to the operation that runs, or ends the program.
#[derive(Clone, Debug, Default)]
pub(crate) struct SignalRouter {
    operation: Arc<Mutex<Option<Operation>>>,
}

/// The operation that must not be cut off.
#[derive(Debug)]
struct Operation {
    sender: mpsc::Sender<Signal>,
    /// While somebody listens here, Ctrl-C ends only what the user watches.
    watch: Option<mpsc::Sender<()>>,
}

impl SignalRouter {
    /// Take the signals until the program ends.
    ///
    /// They work also while the program waits for input, because another thread
    /// of the runtime takes them.
    pub(crate) fn install() -> AppResult<Self> {
        let mut signals = EndSignals::with_hangup()?;
        let router = Self::default();
        let task = router.clone();
        drop(tokio::spawn(async move {
            loop {
                task.route(signals.recv().await);
            }
        }));
        Ok(router)
    }

    fn operation(&self) -> MutexGuard<'_, Option<Operation>> {
        self.operation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Hold back signals until the guard is finished.
    pub(crate) fn begin_critical(&self) -> Result<CriticalSignalGuard, SignalError> {
        let mut operation = self.operation();
        if operation.is_some() {
            return Err(SignalError::OperationActive);
        }
        // One signal is enough to end the operation.
        let (sender, receiver) = mpsc::channel(1);
        *operation = Some(Operation {
            sender,
            watch: None,
        });
        drop(operation);
        Ok(CriticalSignalGuard {
            receiver,
            received: None,
            router: self.clone(),
        })
    }

    /// Let Ctrl-C end only what the running operation shows, until the result is
    /// dropped. The other signals still go to the guard.
    pub(crate) fn watch(&self) -> Interrupts {
        let (sender, receiver) = mpsc::channel(1);
        if let Some(operation) = self.operation().as_mut() {
            operation.watch = Some(sender);
        }
        Interrupts(receiver)
    }

    /// Give a signal to the running operation. Without one, end the program.
    pub(crate) fn route(&self, signal: Signal) {
        let taken = self
            .operation()
            .as_ref()
            .is_some_and(|operation| operation.take(signal));
        if !taken {
            std::process::exit(Exit::Signal(signal).code().into());
        }
    }
}

impl Operation {
    /// Returns whether somebody waits for the signal.
    fn take(&self, signal: Signal) -> bool {
        if signal == Signal::Interrupt
            && let Some(watch) = &self.watch
            && !matches!(watch.try_send(()), Err(TrySendError::Closed(())))
        {
            return true;
        }
        // A full channel has the first signal already.
        let taken = !matches!(self.sender.try_send(signal), Err(TrySendError::Closed(_)));
        if taken {
            let _first = *routed_signal().get_or_insert(signal);
        }
        taken
    }
}

/// Each Ctrl-C while the user watches something, from [`SignalRouter::watch`].
#[derive(Debug)]
pub(crate) struct Interrupts(mpsc::Receiver<()>);

impl Interrupts {
    /// Wait for a Ctrl-C.
    pub(crate) async fn recv(&mut self) {
        if self.0.recv().await.is_none() {
            // No operation runs, so Ctrl-C ends the program.
            std::future::pending::<()>().await;
        }
    }
}

/// Receives the signals while one operation runs.
#[derive(Debug)]
pub(crate) struct CriticalSignalGuard {
    receiver: mpsc::Receiver<Signal>,
    /// The signal that [`stop_early`](Self::stop_early) took.
    received: Option<Signal>,
    router: SignalRouter,
}

impl CriticalSignalGuard {
    /// End a command that may have used the programming mode of the radio.
    ///
    /// The session ends when the radio may still be in programming mode, and
    /// after a signal.
    pub(crate) fn finish_programming(
        self,
        radio: &Radio<impl Transport>,
        result: CommandResult,
    ) -> CommandResult {
        if !radio.cat_recovery_required() {
            return self.finish_command(result);
        }
        aprintln!("Warning: The radio may still be in programming mode. The program ends.");
        self.finish_command(Err(CommandError::SessionEnds(match result {
            Ok(()) => "look at the radio before you connect again".into(),
            Err(error) => error.into(),
        })))
    }

    /// End a command. After a signal the session ends, whatever the result.
    pub(crate) fn finish_command(self, result: CommandResult) -> CommandResult {
        match self.finish() {
            Ok(()) => result,
            Err(signal) => finish_with_cleanup(result.map_err(Into::into), Err(signal.into()))
                .map_err(CommandError::SessionEnds),
        }
    }

    /// Run a transfer that looks at `stop` before each page, and let a signal end
    /// it there.
    pub(crate) async fn stop_early<T>(
        &mut self,
        stop: &McpStop,
        transfer: impl Future<Output = T>,
    ) -> T {
        tokio::pin!(transfer);
        tokio::select! {
            biased;
            result = &mut transfer => return result,
            Some(signal) = self.receiver.recv() => self.received = Some(signal),
        }
        stop.request();
        transfer.await
    }

    /// Wait for a signal.
    pub(crate) async fn recv(&mut self) -> Result<Signal, SignalError> {
        self.receiver.recv().await.ok_or(SignalError::RouterStopped)
    }

    /// Wait for a signal, and return it as the reason why an operation ends.
    pub(crate) async fn interrupted(&mut self) -> SignalError {
        self.recv()
            .await
            .map_or_else(|error| error, SignalError::Received)
    }

    /// Let signals end the program again. One that came meanwhile, also at the
    /// very end, is the error.
    pub(crate) fn finish(mut self) -> Result<(), SignalError> {
        self.unregister();
        self.received
            .or_else(|| self.receiver.try_recv().ok())
            .map_or(Ok(()), |signal| Err(SignalError::Received(signal)))
    }

    fn unregister(&self) {
        drop(self.router.operation().take());
    }
}

impl Drop for CriticalSignalGuard {
    fn drop(&mut self) {
        self.unregister();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// For the tests that look at [`routed_signal`], which the process has once.
    pub(crate) static SIGNAL_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test]
    async fn ctrl_c_ends_only_what_is_watched_and_sigterm_the_session() -> TestResult {
        let _test_lock = SIGNAL_TEST_LOCK.lock().await;
        *routed_signal() = None;
        let signals = SignalRouter::default();
        let guard = signals.begin_critical()?;
        let mut interrupts = signals.watch();
        signals.route(Signal::Interrupt);
        interrupts.recv().await;
        assert_eq!(*routed_signal(), None, "an interrupted monitor goes on");
        signals.route(Signal::Terminate);
        let finished = guard.finish();
        let routed = routed_signal().take();
        assert!(
            matches!(finished, Err(SignalError::Received(Signal::Terminate))),
            "{finished:?}"
        );
        assert_eq!(routed, Some(Signal::Terminate), "the exit code names it");
        Ok(())
    }

    #[tokio::test]
    async fn after_the_monitor_ctrl_c_goes_to_the_operation_again() -> TestResult {
        let _test_lock = SIGNAL_TEST_LOCK.lock().await;
        *routed_signal() = None;
        let signals = SignalRouter::default();
        let mut guard = signals.begin_critical()?;
        drop(signals.watch());
        signals.route(Signal::Interrupt);
        let received = guard.recv().await;
        let routed = routed_signal().take();
        assert!(matches!(received, Ok(Signal::Interrupt)), "{received:?}");
        assert_eq!(routed, Some(Signal::Interrupt), "the exit code names it");
        Ok(())
    }

    #[tokio::test]
    async fn a_signal_at_the_very_end_of_an_operation_is_not_lost() -> TestResult {
        let _test_lock = SIGNAL_TEST_LOCK.lock().await;
        *routed_signal() = None;
        let signals = SignalRouter::default();
        let guard = signals.begin_critical()?;
        signals.route(Signal::Interrupt);
        let finish_error = guard
            .finish()
            .err()
            .ok_or("queued critical signal was lost during guard finish")?;
        let routed = routed_signal().take();
        assert_eq!(
            finish_error.to_string(),
            "interrupt signal received",
            "the failure names the signal"
        );
        assert_eq!(routed, Some(Signal::Interrupt), "the exit code names it");
        Ok(())
    }

    #[tokio::test]
    async fn the_first_of_many_signals_decides_the_exit_code() -> TestResult {
        let _test_lock = SIGNAL_TEST_LOCK.lock().await;
        *routed_signal() = None;
        let signals = SignalRouter::default();
        let guard = signals.begin_critical()?;
        signals.route(Signal::Interrupt);
        for _ in 0..1024 {
            signals.route(Signal::Terminate);
        }
        assert_eq!(
            guard.receiver.len(),
            1,
            "repeated signals must use bounded storage"
        );
        let finish = guard.finish();
        let routed = routed_signal().take();
        assert!(
            matches!(finish, Err(SignalError::Received(Signal::Interrupt))),
            "{finish:?}"
        );
        assert_eq!(
            routed,
            Some(Signal::Interrupt),
            "later signals must not overwrite the first one"
        );
        Ok(())
    }

    #[test]
    fn an_operation_takes_the_signals_alone_until_it_ends() -> TestResult {
        let signals = SignalRouter::default();
        let first = signals.begin_critical()?;
        let second = signals.begin_critical();
        assert!(
            matches!(second, Err(SignalError::OperationActive)),
            "{second:?}"
        );
        drop(first);
        signals.begin_critical()?.finish()?;
        Ok(())
    }
}
