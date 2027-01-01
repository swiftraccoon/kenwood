//! A session on the screen, from the first picture until the radio is ready for
//! other programs.
//!
//! However it ends, with `q`, a signal or a failure, the program then waits for
//! the radio task. Meanwhile it shows what the radio is doing. It gives up only
//! when it has heard nothing of the radio for a minute, or for ten minutes
//! while the radio is in programming mode.

use std::fmt;
use std::mem::ManuallyDrop;
use std::time::Duration;

use cli_console::Signal;
use ratatui::Terminal;
use ratatui::backend::Backend;
use tokio::time::Instant;

use crate::app::{App, Message};
use crate::event::{EventHandler, KeyboardPanicked};
use crate::radio_task::RadioWorker;
use crate::radio_task::ending::{Stage, WorkerCompletion};
use crate::terminal::TerminalError;
use crate::ui;

/// Why something ended without a result.
pub(crate) type Failure = Box<dyn std::error::Error + Send + Sync>;

/// Longest time at the end without a message of the radio task. Each step of
/// the task has a shorter limit of its own, so this is for one that hangs.
const SILENCE_LIMIT: Duration = Duration::from_mins(1);

/// The same in programming mode. Nothing tells how far a write is, and one of
/// all channels takes about five minutes by Bluetooth.
const PROGRAMMING_LIMIT: Duration = Duration::from_mins(10);

/// An end that takes longer than this is explained on the screen.
const EXPLAIN_AFTER: Duration = Duration::from_millis(300);

/// Time between two pictures of the end if nothing happens.
const PICTURE_INTERVAL: Duration = Duration::from_secs(1);

/// Everything that failed until the end of a session. No failure hides
/// another one.
#[derive(Debug, Default)]
pub(crate) struct RunFailure {
    /// The terminal could not be drawn on or read any more.
    pub(crate) screen: Option<Failure>,
    pub(crate) keyboard: Option<KeyboardPanicked>,
    /// The radio task panicked.
    pub(crate) join: Option<tokio::task::JoinError>,
    /// The radio task said nothing for [`SILENCE_LIMIT`] or
    /// [`PROGRAMMING_LIMIT`].
    pub(crate) silent: bool,
    /// What is not as it should be at the radio.
    pub(crate) radio: Option<Box<WorkerCompletion>>,
    /// What could not be prepared or put back.
    pub(crate) terminal: Vec<TerminalError>,
}

impl RunFailure {
    pub(crate) const fn is_empty(&self) -> bool {
        self.screen.is_none()
            && self.keyboard.is_none()
            && self.join.is_none()
            && !self.silent
            && self.radio.is_none()
            && self.terminal.is_empty()
    }
}

/// One line for each part that failed.
impl fmt::Display for RunFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut lines = Vec::new();
        if let Some(error) = &self.screen {
            lines.push(format!("The screen failed: {error}"));
        }
        if let Some(error) = &self.keyboard {
            lines.push(error.to_string());
        }
        if let Some(error) = &self.join {
            lines.push(format!("The connection to the radio failed: {error}"));
        }
        if self.silent {
            lines.push("The radio did not answer, so the program ended without it.".to_owned());
        }
        if let Some(radio) = &self.radio {
            lines.push(radio.to_string());
        }
        lines.extend(self.terminal.iter().map(ToString::to_string));
        formatter.write_str(&lines.join("\n"))
    }
}

impl std::error::Error for RunFailure {}

/// How a session ended.
#[derive(Debug, Default)]
pub(crate) struct Ended {
    /// The signal that ended it, `None` after `q` or a failure.
    pub(crate) signal: Option<Signal>,
    /// What the user has not read on the screen and has to know.
    pub(crate) notes: Vec<String>,
    pub(crate) failure: RunFailure,
}

/// A signal that has come already.
pub(crate) async fn waiting(signals: &mut impl AsyncFnMut() -> Signal) -> Option<Signal> {
    tokio::select! {
        biased;
        signal = signals() => Some(signal),
        () = std::future::ready(()) => None,
    }
}

/// Show the session on the terminal that `open` prepares, until the user, a
/// signal or a failure ends it. Then wait until the radio is ready for other
/// programs. If a signal has come already, the terminal is not opened.
///
/// Signals and keys that come during the wait change nothing.
pub(crate) async fn run<B>(
    app: &mut App,
    events: &mut EventHandler,
    worker: Option<RadioWorker>,
    open: impl FnOnce(&mut EventHandler) -> Result<Terminal<B>, RunFailure>,
    signals: &mut impl AsyncFnMut() -> Signal,
) -> Ended
where
    B: Backend<Error: Send + Sync + 'static>,
{
    let mut ended = Ended {
        signal: waiting(signals).await,
        ..Ended::default()
    };
    let mut terminal = None;
    if ended.signal.is_none() {
        match open(events) {
            Ok(opened) => {
                let screen = terminal.insert(opened);
                match show(app, events, worker.as_ref(), screen, signals).await {
                    Ok(signal) => ended.signal = signal,
                    Err(error) => ended.failure.screen = Some(error),
                }
            }
            Err(failure) => ended.failure = failure,
        }
    }
    if let Some(worker) = worker {
        finish(app, events, worker, terminal.as_mut(), signals, &mut ended).await;
    }
    // What the task read or wrote last belongs into the stored copy, too.
    while let Some(message) = events.next_result() {
        ended.notes.extend(app.update_unseen(message));
    }
    ended.notes.extend(app.own_aprs_note());
    if let Some(mut terminal) = terminal
        && terminal.show_cursor().is_err()
    {
        // The terminal is gone. When Ratatui drops it, it uses `eprintln!`, which
        // then panics.
        let _gone = ManuallyDrop::new(terminal);
    }
    ended
}

/// Show what happens. Returns the signal that ended it, `None` if the user or
/// the radio task did.
async fn show<B>(
    app: &mut App,
    events: &mut EventHandler,
    worker: Option<&RadioWorker>,
    terminal: &mut Terminal<B>,
    signals: &mut impl AsyncFnMut() -> Signal,
) -> Result<Option<Signal>, Failure>
where
    B: Backend<Error: Send + Sync + 'static>,
{
    let mut redraw = true;
    while !app.should_quit && !worker.is_some_and(RadioWorker::is_finished) {
        if redraw {
            let _frame = terminal.draw(|frame| ui::render(app, frame))?;
        }
        let message = tokio::select! {
            biased;
            signal = signals() => return Ok(Some(signal)),
            message = events.next() => message,
        };
        redraw = match message {
            Message::TerminalFailure(error) => return Err(error.into()),
            message => app.update(message),
        };
    }
    Ok(None)
}

/// Wait until the radio task has ended, and show what the radio does meanwhile.
async fn finish<B>(
    app: &mut App,
    events: &mut EventHandler,
    mut worker: RadioWorker,
    mut terminal: Option<&mut Terminal<B>>,
    signals: &mut impl AsyncFnMut() -> Signal,
    ended: &mut Ended,
) where
    B: Backend,
{
    worker.request_stop();
    let mut heard = Instant::now();
    let mut next_picture = heard + EXPLAIN_AFTER;
    loop {
        let message = tokio::select! {
            biased;
            result = worker.shutdown() => {
                match result {
                    Ok(completion) if completion.is_clean() => {}
                    Ok(completion) => ended.failure.radio = Some(Box::new(completion)),
                    Err(error) => {
                        ended.failure.join = Some(error);
                        ended.failure.radio = Some(Box::new(worker.give_up()));
                    }
                }
                return;
            }
            _signal = signals() => continue,
            message = events.next() => message,
        };
        let now = Instant::now();
        match message {
            Message::Tick | Message::Key(_) | Message::Quit | Message::TerminalFailure(_) => {}
            Message::Resized => next_picture = next_picture.min(now),
            message => {
                heard = now;
                ended.notes.extend(app.update_unseen(message));
            }
        }
        let limit = match worker.stage() {
            Stage::Programming => PROGRAMMING_LIMIT,
            Stage::Commands | Stage::Kiss => SILENCE_LIMIT,
        };
        if now.duration_since(heard) >= limit {
            ended.failure.silent = true;
            ended.failure.radio = Some(Box::new(worker.give_up()));
            return;
        }
        if now >= next_picture
            && let Some(screen) = &mut terminal
        {
            next_picture = now + PICTURE_INTERVAL;
            let stage = worker.stage();
            let drawn = screen.draw(|frame| ui::ending::render(app, stage, frame));
            if drawn.is_err() {
                // The terminal was closed. The radio needs its end all the same.
                terminal = None;
            }
        }
    }
}

#[cfg(test)]
mod tests;
