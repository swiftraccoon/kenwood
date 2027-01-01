//! A radio for tests that follows a script on the paused clock.

use std::collections::VecDeque;
use std::future::{pending, ready};
use std::io;
use std::time::Duration;

use kenwood_transport::{Transport, TransportError};
use tokio::time::{Instant, sleep_until};

/// A request and the answers to it, all by their names.
///
/// The answers are divided by spaces, and each begins with the milliseconds
/// after which it comes: `20:page 25:06`. A request with a `*` behind its name
/// may come any number of times.
pub(super) type Step = (&'static str, &'static str);

/// In place of the answers: the connection does not take the request, so that
/// its write never ends.
pub(super) const STUCK: &str = "stuck";

/// A connection to a radio that expects the requests of a script, in their
/// order.
///
/// Another request is an error that says which one was expected. The answers
/// arrive by their time, also when a later request is answered before. An
/// answer without a byte ends the connection.
#[derive(Debug)]
pub(super) struct Script {
    /// The bytes that belong to a name.
    bytes: fn(&str) -> Vec<u8>,
    steps: VecDeque<Step>,
    /// What is on its way to the program, the first to arrive in front.
    coming: VecDeque<(Instant, Vec<u8>)>,
}

impl Script {
    pub(super) fn new(bytes: fn(&str) -> Vec<u8>, steps: &[Step]) -> Self {
        Self {
            bytes,
            steps: steps.iter().copied().collect(),
            coming: VecDeque::new(),
        }
    }

    /// The steps that are left, without those that may come any number of times.
    pub(super) fn left(&self) -> Vec<Step> {
        let mut left: Vec<Step> = self.steps.iter().copied().collect();
        left.retain(|(request, _)| !request.ends_with('*'));
        left
    }

    /// The answers to `request`, which the script has to expect now.
    fn answers_to(&mut self, request: &[u8]) -> Result<&'static str, TransportError> {
        let mut expected = Vec::new();
        while let Some((name, answers)) = self.steps.front().copied() {
            let repeated = name.strip_suffix('*');
            if (self.bytes)(repeated.unwrap_or(name)) == request {
                if repeated.is_none() {
                    let _taken = self.steps.pop_front();
                }
                return Ok(answers);
            }
            expected.push(name);
            if repeated.is_none() {
                break;
            }
            let _over = self.steps.pop_front();
        }
        Err(TransportError::Write(io::Error::other(format!(
            "expected {expected:?}, got {}",
            request.escape_ascii()
        ))))
    }

    /// Send `answers` to the program, each after its time.
    fn send(&mut self, answers: &str) {
        for answer in answers.split_whitespace() {
            let (delay, name) = answer
                .split_once(':')
                .and_then(|(delay, name)| Some((delay.parse().ok()?, name)))
                .unwrap_or_else(|| unreachable!("{answer} has a time and a name"));
            let due = Instant::now() + Duration::from_millis(delay);
            let place = self.coming.partition_point(|(other, _)| *other <= due);
            self.coming.insert(place, (due, (self.bytes)(name)));
        }
    }
}

impl Transport for Script {
    async fn write(&mut self, request: &[u8]) -> Result<(), TransportError> {
        let answers = self.answers_to(request)?;
        if answers == STUCK {
            return pending().await;
        }
        self.send(answers);
        Ok(())
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        let Some((due, _)) = self.coming.front() else {
            return pending().await;
        };
        sleep_until(*due).await;
        let Some((due, mut bytes)) = self.coming.pop_front() else {
            return Ok(0);
        };
        let arrived = bytes.len().min(buffer.len());
        for (place, byte) in buffer.iter_mut().zip(bytes.drain(..arrived)) {
            *place = byte;
        }
        if !bytes.is_empty() {
            self.coming.push_front((due, bytes));
        }
        Ok(arrived)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        ready(Ok(()))
    }
}
