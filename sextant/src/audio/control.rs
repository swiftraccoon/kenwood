// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! What the audio thread and the other threads share beside the queue of
//! commands: reports for the window, requests to stop, and the end of the
//! thread.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use dstar_gateway_core::types::RoutingCallsign;

use super::AudioStatus;
use super::error::AudioError;

/// How many errors wait for the window.
const ERROR_CAPACITY: usize = 32;

/// The reports that wait for the window: the newest of each kind, and up to 32
/// errors. If more errors come, the oldest are dropped and counted.
#[derive(Debug, Clone, Default)]
pub(crate) struct AudioMailbox(Arc<Mutex<MailboxState>>);

#[derive(Debug, Default)]
struct MailboxState {
    latest: Vec<AudioStatus>,
    errors: VecDeque<AudioError>,
    lost_errors: u64,
}

impl AudioMailbox {
    /// Adds an error, or replaces the last report of the same kind.
    pub(super) fn send(&self, status: AudioStatus) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let AudioStatus::Error(error) = status {
            if state.errors.len() == ERROR_CAPACITY {
                let _oldest = state.errors.pop_front();
                state.lost_errors = state.lost_errors.saturating_add(1);
            }
            state.errors.push_back(error);
        } else {
            let kind = std::mem::discriminant(&status);
            if let Some(previous) = state
                .latest
                .iter_mut()
                .find(|item| std::mem::discriminant(*item) == kind)
            {
                *previous = status;
            } else {
                state.latest.push(status);
            }
        }
    }

    /// Takes everything: the reports, how many errors were dropped, and the
    /// other errors.
    pub(crate) fn drain(&self) -> Vec<AudioStatus> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut output = std::mem::take(&mut state.latest);
        let lost = std::mem::take(&mut state.lost_errors);
        if lost > 0 {
            output.push(AudioStatus::Error(AudioError::DiagnosticOverflow(lost)));
        }
        output.extend(state.errors.drain(..).map(AudioStatus::Error));
        output
    }
}

/// The requests to stop something, which need no place in the queue of
/// commands, and the callsign of the link.
#[derive(Debug, Default)]
pub(super) struct AudioControl {
    /// The thread has to end, or has ended.
    pub(super) shutdown: AtomicBool,
    identity: Mutex<Option<RoutingCallsign>>,
    /// Counts the requests to end a transmission.
    pub(super) stop_generation: AtomicU64,
    /// Counts the requests to end a recording.
    pub(super) recording_generation: AtomicU64,
    /// Counts the requests to end a playback.
    pub(super) playback_generation: AtomicU64,
}

impl AudioControl {
    /// The station that may transmit, or `None` without a link.
    pub(super) fn identity(&self) -> MutexGuard<'_, Option<RoutingCallsign>> {
        self.identity.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks the thread to end the transmission.
    pub(super) fn stop(&self) {
        let _previous = self.stop_generation.fetch_add(1, Ordering::AcqRel);
    }
}

/// The audio thread. Whoever has it must end it with [`Self::shutdown`].
#[derive(Debug)]
pub(crate) struct AudioWorkerOwner {
    pub(super) control: Arc<AudioControl>,
    pub(super) worker: JoinHandle<()>,
}

impl AudioWorkerOwner {
    /// Ends the thread and waits until its recording is saved and its devices
    /// are closed. A device or a disk that hangs keeps it waiting without a
    /// limit, so call it after the window has closed, and never from an
    /// asynchronous task.
    ///
    /// # Errors
    ///
    /// The thread has panicked.
    pub(crate) fn shutdown(self) -> std::thread::Result<()> {
        self.control.shutdown.store(true, Ordering::Release);
        self.worker.join()
    }
}

#[cfg(test)]
mod tests {
    use super::{AudioMailbox, ERROR_CAPACITY};
    use crate::audio::AudioStatus;
    use crate::audio::error::AudioError;

    #[test]
    fn shutdown_waits_for_the_end_of_the_thread() -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let control = Arc::new(super::AudioControl::default());
        let thread_control = Arc::clone(&control);
        let finished = Arc::new(AtomicBool::new(false));
        let thread_finished = Arc::clone(&finished);
        let worker = std::thread::spawn(move || {
            while !thread_control.shutdown.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            thread_finished.store(true, Ordering::Release);
        });
        let owner = super::AudioWorkerOwner { control, worker };
        owner.shutdown().map_err(|_| "audio test worker panicked")?;
        assert!(finished.load(Ordering::Acquire), "the thread has ended");
        Ok(())
    }

    #[test]
    fn the_newest_report_and_the_newest_errors_wait_and_the_others_are_counted() {
        let mailbox = AudioMailbox::default();
        for _ in 0..1000 {
            mailbox.send(AudioStatus::Recording(true));
            mailbox.send(AudioStatus::Error(AudioError::QueueFull));
        }
        let reports = mailbox.drain();
        assert_eq!(
            reports.len(),
            ERROR_CAPACITY + 2,
            "one report, the errors, and the number of those that were dropped"
        );
        assert!(
            reports.iter().any(|item| matches!(
                item,
                AudioStatus::Error(AudioError::DiagnosticOverflow(968))
            )),
            "{reports:?}"
        );
        assert!(mailbox.drain().is_empty(), "each report comes once");
    }
}
