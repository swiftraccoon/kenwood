//! What is left when a modem task has ended.

use std::fmt;

use crate::ShellError;

use super::Event;

/// What was not sent and not read when a modem task ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShutdownSummary {
    pub(crate) dropped_frames: Option<usize>,
    pub(crate) events: Vec<Event>,
    pub(crate) skipped_events: u64,
}

impl ShutdownSummary {
    /// Return how many queued frames were not sent, or `None` if the task
    /// panicked or was stopped, so that nobody knows.
    ///
    /// A frame whose write failed is not counted; a part of it may have arrived.
    #[must_use]
    pub const fn dropped_frames(&self) -> Option<usize> {
        self.dropped_frames
    }

    /// Return the events that were not read, the oldest first. There are at most
    /// 256.
    #[must_use]
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// Return how many older events are missing in [`Self::events`], because more
    /// than 256 were not read.
    #[must_use]
    pub const fn skipped_events(&self) -> u64 {
        self.skipped_events
    }
}

/// The stream of a modem task that has ended, with a [`ShutdownSummary`].
pub struct ModemShutdown<T> {
    pub(crate) transport: T,
    pub(crate) summary: ShutdownSummary,
}

impl<T> ModemShutdown<T> {
    /// Return what was not sent and not read.
    #[must_use]
    pub const fn summary(&self) -> &ShutdownSummary {
        &self.summary
    }

    /// Return the stream, without the summary.
    ///
    /// For a `kenwood_transport::StreamAdapter`, its method `shutdown_and_recover`
    /// then gives back the connection.
    #[must_use]
    pub fn into_transport(self) -> T {
        self.transport
    }

    /// Return the stream and the summary.
    #[must_use]
    pub fn into_parts(self) -> (T, ShutdownSummary) {
        (self.transport, self.summary)
    }
}

impl<T> fmt::Debug for ModemShutdown<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ModemShutdown")
            .field("summary", &self.summary)
            .finish_non_exhaustive()
    }
}

/// Why a modem task lost its stream, with a [`ShutdownSummary`].
#[derive(Debug, thiserror::Error)]
#[error("MMDVM shutdown failed: {error}")]
pub struct ShutdownFailure {
    #[source]
    pub(crate) error: ShellError,
    pub(crate) summary: ShutdownSummary,
}

impl ShutdownFailure {
    /// Return the error that ended the task.
    #[must_use]
    pub const fn error(&self) -> &ShellError {
        &self.error
    }

    /// Return what was not sent and not read.
    #[must_use]
    pub const fn summary(&self) -> &ShutdownSummary {
        &self.summary
    }
}

/// How the modem task ended. The handle adds the unread events.
pub(crate) struct TaskCompletion<T> {
    pub(crate) transport: Result<T, ShellError>,
    pub(crate) dropped_frames: usize,
}
