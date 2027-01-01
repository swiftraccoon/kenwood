//! The signals that ask a program on the Tokio runtime to end.

use std::io;

#[cfg(windows)]
use tokio::signal::windows;
#[cfg(unix)]
use tokio::signal::{unix, unix::SignalKind};

use crate::Signal;

/// The system does not hand over a signal.
#[derive(Debug, thiserror::Error)]
#[error("cannot wait for Ctrl-C: {0}")]
pub struct SignalError(#[source] io::Error);

/// Ctrl-C, SIGTERM and, if wanted, SIGHUP. Windows has Ctrl-C, Ctrl-Break and,
/// if wanted, the closing of the console.
///
/// Once this exists, none of its signals ends the process any more, and one
/// that comes while nobody waits is kept for the next [`Self::recv`]. So make
/// it once, before the work that must not be cut off, and keep it until the
/// end.
///
/// ```
/// use cli_console::aprintln;
/// use cli_console::signals::EndSignals;
///
/// # async fn record() {}
/// # async fn save() {}
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut signals = EndSignals::new()?;
/// tokio::select! {
///     () = record() => {}
///     signal = signals.recv() => aprintln!("Ends after the signal {signal}"),
/// }
/// // Another Ctrl-C does not cut this off.
/// save().await;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct EndSignals {
    #[cfg(unix)]
    interrupt: unix::Signal,
    #[cfg(unix)]
    terminate: unix::Signal,
    #[cfg(unix)]
    hangup: Option<unix::Signal>,
    #[cfg(windows)]
    interrupt: windows::CtrlC,
    #[cfg(windows)]
    stop: windows::CtrlBreak,
    #[cfg(windows)]
    close: Option<windows::CtrlClose>,
}

impl EndSignals {
    /// Take Ctrl-C and SIGTERM, with which launchd and systemd stop a service.
    ///
    /// SIGHUP still ends the process, unless it was started with `nohup`.
    ///
    /// # Errors
    ///
    /// Returns an error if the system refuses that.
    ///
    /// # Panics
    ///
    /// Panics outside of a Tokio runtime, and in one without I/O.
    pub fn new() -> Result<Self, SignalError> {
        Ok(Self {
            #[cfg(unix)]
            interrupt: unix::signal(SignalKind::interrupt()).map_err(SignalError)?,
            #[cfg(unix)]
            terminate: unix::signal(SignalKind::terminate()).map_err(SignalError)?,
            #[cfg(unix)]
            hangup: None,
            #[cfg(windows)]
            interrupt: windows::ctrl_c().map_err(SignalError)?,
            #[cfg(windows)]
            stop: windows::ctrl_break().map_err(SignalError)?,
            #[cfg(windows)]
            close: None,
        })
    }

    /// Take these and SIGHUP, which a program gets when its terminal is closed.
    /// Windows ends a program a few seconds after its console was closed.
    ///
    /// This is for a program that somebody uses in a terminal and that has
    /// something to put back, such as the mode of a radio. A service takes
    /// [`Self::new`], because this one also takes the SIGHUP that `nohup` keeps
    /// away from it.
    ///
    /// # Errors
    ///
    /// Returns an error if the system refuses that.
    ///
    /// # Panics
    ///
    /// Panics outside of a Tokio runtime, and in one without I/O.
    pub fn with_hangup() -> Result<Self, SignalError> {
        Ok(Self {
            #[cfg(unix)]
            hangup: Some(unix::signal(SignalKind::hangup()).map_err(SignalError)?),
            #[cfg(windows)]
            close: Some(windows::ctrl_close().map_err(SignalError)?),
            ..Self::new()?
        })
    }

    /// Wait for a signal. None is lost if this is cancelled.
    #[cfg(unix)]
    pub async fn recv(&mut self) -> Signal {
        let hangup = async {
            match &mut self.hangup {
                Some(hangup) => hangup.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = self.interrupt.recv() => Signal::Interrupt,
            _ = self.terminate.recv() => Signal::Terminate,
            _ = hangup => Signal::Hangup,
        }
    }

    /// Wait for a signal. None is lost if this is cancelled.
    #[cfg(windows)]
    pub async fn recv(&mut self) -> Signal {
        let close = async {
            match &mut self.close {
                Some(close) => close.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = self.interrupt.recv() => Signal::Interrupt,
            _ = self.stop.recv() => Signal::Interrupt,
            _ = close => Signal::Hangup,
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::testing::raise;

    #[tokio::test]
    async fn a_signal_is_kept_until_somebody_waits() -> Result<(), Box<dyn std::error::Error>> {
        type Take = fn() -> Result<EndSignals, SignalError>;
        const LIMIT: Duration = Duration::from_secs(10);

        let cases: [(Signal, Take); 5] = [
            (Signal::Terminate, EndSignals::new),
            (Signal::Interrupt, EndSignals::new),
            (Signal::Terminate, EndSignals::with_hangup),
            (Signal::Interrupt, EndSignals::with_hangup),
            (Signal::Hangup, EndSignals::with_hangup),
        ];
        for (signal, take) in cases {
            let mut waiting = take()?;
            let mut busy = take()?;
            raise(signal)?;

            let received = tokio::time::timeout(LIMIT, waiting.recv()).await?;
            assert_eq!(received, signal, "the one that waited");
            // The signal has come, so there is nothing to wait for.
            let received = tokio::time::timeout(Duration::ZERO, busy.recv()).await?;
            assert_eq!(received, signal, "the one that was busy");
        }
        Ok(())
    }
}
