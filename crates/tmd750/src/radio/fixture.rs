//! A connection to a model of the radio, which answers each line when it comes.
//!
//! `MockTransport` plays a script: it cannot say what a radio does when a line
//! comes some milliseconds earlier or later. A [`Model`] can.

use std::collections::VecDeque;
use std::future::{pending, ready};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kenwood_transport::{Transport, TransportError};
use tokio::time::{Instant, sleep_until};

/// What a radio does with the lines that it gets.
pub(super) trait Model: Send {
    /// The answer to a line, both without the CR at the end, or `None` when there
    /// is none.
    fn answer(&mut self, line: &str) -> Option<String>;

    /// How long each answer takes.
    fn latency(&self) -> Duration {
        Duration::from_millis(8)
    }
}

/// A model that outlives its connections.
#[derive(Debug)]
pub(super) struct Modeled<M>(Arc<Mutex<M>>);

impl<M> Clone for Modeled<M> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<M> Modeled<M> {
    pub(super) fn new(model: M) -> Self {
        Self(Arc::new(Mutex::new(model)))
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, M> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A connection for commands.
    pub(super) fn connect(&self) -> Wire<M> {
        Wire {
            model: self.clone(),
            takes: None,
            answer: VecDeque::new(),
            arrives: Instant::now(),
        }
    }

    /// A connection whose bytes `takes` gets, and which answers nothing.
    pub(super) fn connect_for(&self, takes: fn(&mut M, &[u8])) -> Wire<M> {
        Wire {
            takes: Some(takes),
            ..self.connect()
        }
    }
}

/// A connection to a [`Modeled`] radio.
pub(super) struct Wire<M> {
    model: Modeled<M>,
    /// What gets the bytes, instead of [`Model::answer`].
    takes: Option<fn(&mut M, &[u8])>,
    answer: VecDeque<u8>,
    arrives: Instant,
}

impl<M> std::fmt::Debug for Wire<M> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Wire").finish_non_exhaustive()
    }
}

impl<M: Model> Transport for Wire<M> {
    fn write(&mut self, data: &[u8]) -> impl Future<Output = Result<(), TransportError>> + Send {
        if let Some(takes) = self.takes {
            takes(&mut self.model.lock(), data);
        } else {
            let line = String::from_utf8_lossy(data);
            let mut model = self.model.lock();
            let answer = model.answer(line.trim_end());
            self.arrives = Instant::now() + model.latency();
            drop(model);
            self.answer.extend(
                answer
                    .iter()
                    .flat_map(|answer| answer.bytes().chain(*b"\r")),
            );
        }
        ready(Ok(()))
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        if self.answer.is_empty() {
            return pending().await;
        }
        sleep_until(self.arrives).await;
        let count = buffer.len().min(self.answer.len());
        for (place, byte) in buffer.iter_mut().zip(self.answer.drain(..count)) {
            *place = byte;
        }
        Ok(count)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send {
        ready(Ok(()))
    }
}
