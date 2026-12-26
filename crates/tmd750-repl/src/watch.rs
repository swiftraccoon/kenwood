//! The `watch` command: print what the radio is doing, then every change.

use std::io;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};

use cli_console::{aeprintln, aprintln};
use kenwood_tmd750::{Error, LiveStatus, Radio, Status, StatusEvent};
use kenwood_transport::Transport;

use crate::{AppResult, CommandPolicy};

#[cfg(test)]
pub(crate) mod bench;
#[cfg(test)]
mod tests;

/// Whether a `watch` is running, which Ctrl-C then stops instead of the
/// session.
///
/// Ctrl-C reaches the whole process, so there is one of this for the process.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Which changes `watch` prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Watch {
    /// Every change but the signal strength, which moves for as long as a band
    /// receives something.
    WithoutSignal,
    /// Every change.
    All,
}

impl Watch {
    /// The line between the status and the first change.
    const fn introduction(self) -> &'static str {
        match self {
            Self::WithoutSignal => {
                "Printing changes until Ctrl-C; watch all adds the signal strength."
            }
            Self::All => "Printing changes until Ctrl-C, the signal strength included.",
        }
    }

    const fn prints(self, event: &StatusEvent) -> bool {
        matches!(self, Self::All) || !matches!(event, StatusEvent::Signal { .. })
    }
}

/// The connection failed while `watch` was running.
#[derive(Debug, thiserror::Error)]
#[error("the connection to the radio was lost")]
struct ConnectionLost {
    /// The reading that failed last.
    source: Option<Error>,
}

/// Print the status and then every change, until Ctrl-C.
///
/// Takes the connection, because a [`LiveStatus`] owns the one it reads, and
/// gives it back with the outcome. A value that cannot be read is reported and
/// the others go on; a lost connection is an error.
pub(crate) async fn run<T: Transport + 'static>(
    mut radio: Radio<T>,
    watch: Watch,
    policy: CommandPolicy<'_>,
) -> (Radio<T>, AppResult<()>) {
    let status = match read_status(&mut radio, policy).await {
        Ok(status) => status,
        Err(error) => return (radio, Err(error)),
    };
    aprintln!("{status}");
    aprintln!("{}", watch.introduction());

    let mut live = LiveStatus::new(radio, status);
    let running = Running::start(&RUNNING);
    let result = follow(&mut live, watch, tokio::signal::ctrl_c(), |change| {
        print(change);
        policy.boundary()
    })
    .await;
    drop(running);
    if result.is_ok() {
        aprintln!("Interrupted; no longer watching.");
    }
    (live.stop().await, result)
}

async fn read_status(
    radio: &mut Radio<impl Transport>,
    policy: CommandPolicy<'_>,
) -> AppResult<Status> {
    policy.boundary()?;
    let status = radio.read_status().await?;
    policy.boundary()?;
    Ok(status)
}

fn print(change: &Result<StatusEvent, Error>) {
    match change {
        Ok(event) => aprintln!("{event}"),
        Err(error) => aeprintln!("Could not read a value: {error}"),
    }
}

/// Give every change to `report` until `stop` completes, `report` fails or the
/// connection is lost.
async fn follow<T: Transport + 'static>(
    live: &mut LiveStatus<T>,
    watch: Watch,
    stop: impl Future<Output = io::Result<()>>,
    mut report: impl FnMut(&Result<StatusEvent, Error>) -> AppResult<()>,
) -> AppResult<()> {
    let mut stop = pin!(stop);
    let mut last_error = None;
    loop {
        let change = tokio::select! {
            biased;
            stopped = &mut stop => return Ok(stopped?),
            change = live.next() => change,
        };
        match change {
            Some(Ok(event)) if !watch.prints(&event) => {}
            Some(change) => {
                report(&change)?;
                last_error = change.err().or(last_error);
            }
            None => return Err(Box::new(ConnectionLost { source: last_error })),
        }
    }
}

/// Says that a `watch` is running until it is dropped.
struct Running<'a>(&'a AtomicBool);

impl<'a> Running<'a> {
    fn start(running: &'a AtomicBool) -> Self {
        running.store(true, Ordering::Relaxed);
        Self(running)
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// Wait for a Ctrl-C that is meant for the session, because no `watch` is
/// running.
///
/// The caller polls this before the session itself, as
/// `mcp::finish_on_interrupt` does. The same Ctrl-C stops the `watch`, which is
/// over after that.
pub(crate) async fn session_interrupt() -> io::Result<()> {
    interrupt_unless(&RUNNING, tokio::signal::ctrl_c).await
}

async fn interrupt_unless<F: Future<Output = io::Result<()>>>(
    running: &AtomicBool,
    ctrl_c: impl Fn() -> F,
) -> io::Result<()> {
    loop {
        ctrl_c().await?;
        if !running.load(Ordering::Relaxed) {
            return Ok(());
        }
    }
}
