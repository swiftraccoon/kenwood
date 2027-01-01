//! A simulated radio for tests, which answers readings from a list. A test
//! changes the list as an operator changes the radio.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::future::{pending, ready};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kenwood_transport::{Transport, TransportError};
use tokio::time::Instant;

use super::LiveStatus;
use crate::error::Error;
use crate::radio::Radio;

/// Every reading with its reply. Band A is on a VFO and has the PTT; band B is
/// on a memory channel in DV and has the controls.
pub(crate) const READINGS: [(&str, &str); 30] = [
    ("ID", "ID TM-D750"),
    ("FV", "FV 1.02"),
    ("TY", "TY K,2,1"),
    (
        "FO 0",
        "FO 0,0145190000,0000600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00",
    ),
    ("VM 0", "VM 0,0"),
    ("MR 0", "N"),
    ("BY 0", "BY 0,0"),
    ("SM 0", "SM 0,0"),
    ("PC 0", "PC 0,0"),
    ("SQ 0", "SQ 0,7"),
    ("AG 0", "AG 0,040"),
    ("RA 0", "RA 0,0"),
    (
        "FO 1",
        "FO 1,0446000000,0000000000,6,6,1,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00",
    ),
    ("VM 1", "VM 1,1"),
    ("MR 1", "MR 021"),
    ("BY 1", "BY 1,1"),
    ("SM 1", "SM 1,9"),
    ("PC 1", "PC 1,2"),
    ("SQ 1", "SQ 1,31"),
    ("AG 1", "AG 1,000"),
    ("RA 1", "RA 1,1"),
    ("BC", "BC 1,0"),
    ("DL", "DL 0"),
    ("TN", "TN 1,0"),
    ("PT", "PT 2"),
    ("VX", "VX 0"),
    ("GW", "GW 0"),
    ("GP", "GP 1,0"),
    ("BT", "BT 1"),
    ("SD 0", "SD 0,1"),
];

/// The simulated radio, which outlives every connection to it.
#[derive(Clone)]
pub(crate) struct Bench(Arc<Mutex<Machine>>);

struct Machine {
    /// The replies to each command. The last one is given again and again.
    replies: BTreeMap<String, VecDeque<String>>,
    /// Each command with the time since the start.
    heard: Vec<(Duration, String)>,
    started: Instant,
    /// How long each piece of a reply takes.
    delay: Duration,
    /// How many bytes arrive in one piece.
    piece: usize,
    /// What the radio sends by itself, and when.
    unprompted: VecDeque<(Instant, String)>,
    plugged_in: bool,
}

impl Machine {
    /// Take a command. The result is the reply, and when its first piece arrives.
    fn hear(&mut self, data: &[u8]) -> Result<(String, Instant), TransportError> {
        if !self.plugged_in {
            return Err(TransportError::Write(unplugged()));
        }
        let command = String::from_utf8_lossy(data).trim_end().to_owned();
        let reply = self.answer(&command).map(|reply| reply + "\r");
        self.heard.push((self.started.elapsed(), command));
        Ok((reply.unwrap_or_default(), Instant::now() + self.delay))
    }

    /// How many bytes arrive now, and when the next ones do.
    fn deliver(&self) -> Result<(usize, Instant), TransportError> {
        if self.plugged_in {
            Ok((self.piece, Instant::now() + self.delay))
        } else {
            Err(TransportError::Read(unplugged()))
        }
    }

    /// What the radio sends by itself until `time`.
    fn unprompted_until(&mut self, time: Instant) -> String {
        let mut lines = String::new();
        while let Some((_, line)) = self.unprompted.pop_front_if(|(sent, _)| *sent <= time) {
            lines.push_str(&line);
        }
        lines
    }

    /// What it answers, or nothing. A command that is no reading sets the value.
    fn answer(&mut self, command: &str) -> Option<String> {
        if let Some(replies) = self.replies.get_mut(command) {
            let last = replies.len() == 1;
            return if last {
                replies.front().cloned()
            } else {
                replies.pop_front()
            };
        }
        let (reading, _value) = command.rsplit_once([' ', ','])?;
        let replies = self.replies.get_mut(reading)?;
        *replies = VecDeque::from([command.to_owned()]);
        Some(command.to_owned())
    }
}

impl Bench {
    /// A radio that answers [`READINGS`], one millisecond after each command.
    pub(crate) fn new() -> Self {
        let replies = READINGS.into_iter().map(|(command, reply)| {
            let replies = VecDeque::from([reply.to_owned()]);
            (command.to_owned(), replies)
        });
        Self(Arc::new(Mutex::new(Machine {
            replies: replies.collect(),
            heard: Vec::new(),
            started: Instant::now(),
            delay: Duration::from_millis(1),
            piece: usize::MAX,
            unprompted: VecDeque::new(),
            plugged_in: true,
        })))
    }

    fn machine(&self) -> MutexGuard<'_, Machine> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answer `command` with `replies` from now on, one after the other.
    pub(crate) fn show<const N: usize>(&self, command: &str, replies: [&str; N]) {
        let replies = replies.into_iter().map(str::to_owned).collect();
        let _before = self.machine().replies.insert(command.to_owned(), replies);
    }

    /// Give no answer to `command`.
    pub(crate) fn ignore(&self, command: &str) {
        let _before = self.machine().replies.remove(command);
    }

    /// Deliver replies in pieces of `piece` bytes, each after `delay`.
    pub(crate) fn deliver(&self, delay: Duration, piece: usize) {
        let mut machine = self.machine();
        machine.delay = delay;
        machine.piece = piece;
    }

    /// Let the radio send `line` by itself when `delay` has passed, which is no
    /// sooner than the line before it.
    pub(crate) fn send_after(&self, delay: Duration, line: &str) {
        let line = (Instant::now() + delay, format!("{line}\r\n"));
        self.machine().unprompted.push_back(line);
    }

    pub(crate) fn unplug(&self) {
        self.machine().plugged_in = false;
    }

    /// The commands since the last call, each with its time.
    pub(crate) fn heard_at(&self) -> Vec<(Duration, String)> {
        std::mem::take(&mut self.machine().heard)
    }

    /// The commands since the last call.
    pub(crate) fn heard(&self) -> Vec<String> {
        let heard = self.heard_at().into_iter();
        heard.map(|(_time, command)| command).collect()
    }

    /// A new connection.
    pub(crate) fn connect(&self) -> Radio<Wire> {
        Radio::new(Wire {
            bench: self.clone(),
            sent: VecDeque::new(),
            arrives: Instant::now(),
            is_reply: false,
        })
    }

    /// Follow the radio on a new connection.
    pub(crate) async fn watch(&self) -> Result<LiveStatus<Wire>, Error> {
        let live = self.connect().watch().await?;
        let _commands = self.heard();
        Ok(live)
    }
}

/// One connection to the simulated radio.
pub(crate) struct Wire {
    bench: Bench,
    /// What the radio sent and nobody has read yet.
    sent: VecDeque<u8>,
    /// When the next piece of it arrives.
    arrives: Instant,
    /// Whether a reply is a part of it.
    is_reply: bool,
}

impl fmt::Debug for Wire {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Wire").finish_non_exhaustive()
    }
}

fn unplugged() -> io::Error {
    io::ErrorKind::BrokenPipe.into()
}

impl Wire {
    fn send(&mut self, data: &[u8]) -> Result<(), TransportError> {
        // These follow a command that is not answered soon.
        let is_question = matches!(data, b"ID\r" | b"TY\r");
        assert!(
            self.sent.is_empty() || !self.is_reply || is_question,
            "a command was sent before the last reply was read"
        );
        let mut machine = self.bench.machine();
        let (reply, arrives) = machine.hear(data)?;
        let first = machine.unprompted_until(arrives);
        drop(machine);
        self.sent.extend((first + &reply).bytes());
        self.is_reply = true;
        self.arrives = arrives;
        Ok(())
    }

    /// Wait until the radio sends something by itself.
    async fn wait_for_unprompted(&mut self) {
        let next = self.bench.machine().unprompted.front().map(|line| line.0);
        let Some(time) = next else {
            return pending().await;
        };
        tokio::time::sleep_until(time).await;
        let lines = self.bench.machine().unprompted_until(time);
        self.sent.extend(lines.bytes());
        self.is_reply = false;
        self.arrives = time;
    }

    fn receive(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        let (piece, next) = self.bench.machine().deliver()?;
        let count = buffer.len().min(piece).min(self.sent.len());
        for (place, byte) in buffer.iter_mut().zip(self.sent.drain(..count)) {
            *place = byte;
        }
        self.arrives = next;
        Ok(count)
    }
}

impl Transport for Wire {
    fn write(&mut self, data: &[u8]) -> impl Future<Output = Result<(), TransportError>> + Send {
        ready(self.send(data))
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        if self.sent.is_empty() && self.bench.machine().plugged_in {
            self.wait_for_unprompted().await;
        }
        tokio::time::sleep_until(self.arrives).await;
        self.receive(buffer)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send {
        ready(Ok(()))
    }
}
