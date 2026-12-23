//! A connection that stops before every byte, and a way to drop a call at each
//! of these stops.

use std::collections::VecDeque;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::Poll;

use kenwood_transport::{Transport, TransportError};
use tokio::task::yield_now;

/// The far end of a [`Line`].
#[derive(Debug, Clone, Default)]
pub(crate) struct Modem(Arc<Mutex<Wire>>);

#[derive(Debug, Default)]
struct Wire {
    to_modem: Vec<u8>,
    from_modem: VecDeque<u8>,
}

impl Modem {
    pub(crate) fn line(&self) -> Line {
        Line(self.clone())
    }

    /// Everything that the modem has got.
    pub(crate) fn got(&self) -> Vec<u8> {
        self.wire().to_modem.clone()
    }

    pub(crate) fn says(&self, bytes: &[u8]) {
        self.wire().from_modem.extend(bytes);
    }

    fn wire(&self) -> MutexGuard<'_, Wire> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Carries one byte at a time and returns `Pending` once before each.
#[derive(Debug)]
pub(crate) struct Line(Modem);

impl Transport for Line {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        for byte in data {
            yield_now().await;
            self.0.wire().to_modem.push(*byte);
        }
        yield_now().await;
        Ok(())
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        loop {
            yield_now().await;
            let byte = self.0.wire().from_modem.pop_front();
            if let (Some(byte), Some(first)) = (byte, buf.first_mut()) {
                *first = byte;
                return Ok(1);
            }
        }
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        std::future::ready(Ok(()))
    }
}

/// Polls a call this many times and drops it. Returns its result if it was done
/// by then.
pub(crate) async fn poll_times<F: Future>(call: F, times: usize) -> Option<F::Output> {
    // Tokio lets a task do only so much before it has to return to the runtime.
    yield_now().await;
    let mut call = pin!(call);
    for _ in 0..times {
        let poll = std::future::poll_fn(|context| Poll::Ready(call.as_mut().poll(context))).await;
        if let Poll::Ready(output) = poll {
            return Some(output);
        }
    }
    None
}
