//! A simulated radio for tests, which a test changes as an operator changes a
//! radio.

use std::collections::{BTreeMap, VecDeque};
use std::future::{pending, ready};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use kenwood_transport::{MockTransport, Transport, TransportError};

/// One command and its reply in each line, separated by a tab: the identity,
/// then what `status` reads in the order it reads it, and at the end the mode
/// of band A.
const REPLIES: &str = include_str!("../../tests/fixtures/radio.tsv");

fn replies() -> impl Iterator<Item = (&'static str, &'static str)> {
    REPLIES.lines().filter_map(|line| line.split_once('\t'))
}

/// Expect everything that `status` reads after the identity.
pub(crate) fn expect_status(script: &mut MockTransport) {
    let readings = replies()
        .skip_while(|(command, _reply)| *command != "VM 0")
        .take_while(|(command, _reply)| *command != "MD 0");
    for (command, reply) in readings {
        script.expect(
            format!("{command}\r").as_bytes(),
            format!("{reply}\r").as_bytes(),
        );
    }
}

/// The radio, which outlives every connection to it.
#[derive(Clone)]
pub(crate) struct Bench(Arc<Mutex<Machine>>);

struct Machine {
    replies: BTreeMap<String, String>,
    plugged_in: bool,
}

impl Bench {
    pub(crate) fn new() -> Self {
        let replies = replies().map(|(command, reply)| (command.to_owned(), reply.to_owned()));
        Self(Arc::new(Mutex::new(Machine {
            replies: replies.collect(),
            plugged_in: true,
        })))
    }

    fn machine(&self) -> MutexGuard<'_, Machine> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answer `command` with `reply` from now on.
    pub(crate) fn show(&self, command: &str, reply: &str) {
        let _before = self
            .machine()
            .replies
            .insert(command.to_owned(), reply.to_owned());
    }

    pub(crate) fn unplug(&self) {
        self.machine().plugged_in = false;
    }

    /// A new connection.
    pub(crate) fn connect(&self) -> Wire {
        Wire {
            bench: self.clone(),
            reply: VecDeque::new(),
        }
    }
}

/// One connection to the simulated radio.
pub(crate) struct Wire {
    bench: Bench,
    /// What the radio sent and nobody has read yet.
    reply: VecDeque<u8>,
}

impl Wire {
    fn hear(&mut self, data: &[u8]) -> Result<(), TransportError> {
        assert!(
            self.reply.is_empty(),
            "a command was sent before the last reply was read"
        );
        let machine = self.bench.machine();
        if !machine.plugged_in {
            return Err(TransportError::Write(io::ErrorKind::BrokenPipe.into()));
        }
        let command = String::from_utf8_lossy(data);
        let reply = machine.replies.get(command.trim_end()).cloned();
        drop(machine);
        self.reply.extend(reply.into_iter().flat_map(|reply| {
            let mut bytes = reply.into_bytes();
            bytes.push(b'\r');
            bytes
        }));
        Ok(())
    }
}

impl Transport for Wire {
    fn write(&mut self, data: &[u8]) -> impl Future<Output = Result<(), TransportError>> + Send {
        ready(self.hear(data))
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        if self.reply.is_empty() {
            pending::<()>().await;
        }
        let count = buffer.len().min(self.reply.len());
        for (place, byte) in buffer.iter_mut().zip(self.reply.drain(..count)) {
            *place = byte;
        }
        Ok(count)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send {
        ready(Ok(()))
    }
}
