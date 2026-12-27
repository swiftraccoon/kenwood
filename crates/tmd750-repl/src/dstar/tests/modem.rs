//! Tests of what a modem gets, with one that is made up.

use std::collections::VecDeque;
use std::fmt::Display;
use std::future;
use std::io::Read;
use std::mem;
use std::time::Duration;

use dstar_gateway_core::Callsign;
use kenwood_transport::{StreamAdapter, Transport, TransportError};
use mmdvm::dstar::{DstarModem, DstarModemConfig};
use mmdvm::{AsyncModem, DstarConfiguration};
use tokio::sync::watch;
use tokio::time::timeout;

use super::{Action, Part, TestResult, end, radio, station, voice};
use crate::dstar::session::{Station, carry_out, talk};

/// How long a test waits for the modem.
const PATIENCE: Duration = Duration::from_secs(10);

/// A part of a call on its way to or from a modem.
fn bytes(part: Part) -> Vec<u8> {
    match part {
        Part::Header(header) => [&[0xE0, 44, 0x10][..], &header.encode()].concat(),
        Part::Voice(_number, frame) => [&[0xE0, 15, 0x11][..], &frame.to_bytes()].concat(),
        Part::End(_number) => vec![0xE0, 3, 0x13],
    }
}

/// A modem that answers as the radio does.
struct Modem {
    /// What it sends once D-STAR is on.
    call: Vec<u8>,
    /// What it sends now.
    output: VecDeque<u8>,
    /// The parts of calls that it got.
    got: watch::Sender<Vec<Vec<u8>>>,
}

impl Modem {
    /// A modem that sends this call, and the parts of calls that it gets.
    fn new(call: &[Part]) -> (Self, watch::Receiver<Vec<Vec<u8>>>) {
        let (got, parts) = watch::channel(Vec::new());
        let modem = Self {
            call: call.iter().copied().flat_map(bytes).collect(),
            output: VecDeque::new(),
            got,
        };
        (modem, parts)
    }

    /// Take one message.
    fn take(&mut self, message: &[u8]) {
        match *message {
            [_, _, 0x00, ..] => self.output.extend(b"\xE0\x13\x00\x01TM-D750 RTM1.00"),
            [_, _, 0x01, ..] => {
                let status = [0xE0, 10, 0x01, 1, 1, 0, 127, 0, 0, 0];
                self.output.extend(status);
            }
            [_, _, 0x02, ..] => self.output.extend([0xE0, 4, 0x70, 0x02]),
            [_, _, 0x03, ..] => {
                self.output.extend([0xE0, 4, 0x70, 0x03]);
                self.output.extend(mem::take(&mut self.call));
            }
            _ => self.got.send_modify(|parts| parts.push(message.to_vec())),
        }
    }
}

impl Transport for Modem {
    fn write(&mut self, data: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
        let mut rest = data;
        while let [0xE0, length, ..] = *rest
            && let Some((message @ [_, _, _, ..], next)) = rest.split_at_checked(length.into())
        {
            self.take(message);
            rest = next;
        }
        future::ready(Ok(()))
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        if self.output.is_empty() {
            // The next write ends this wait.
            future::pending::<()>().await;
        }
        self.output.read(buf).map_err(TransportError::Read)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        future::ready(Ok(()))
    }
}

#[tokio::test(start_paused = true)]
async fn the_modem_gets_every_part_of_a_call() -> TestResult {
    let (modem, mut got) = Modem::new(&[]);
    let modem = AsyncModem::spawn(StreamAdapter::new(modem));
    let config = DstarModemConfig::new("N0CALL")?;
    let configuration = DstarConfiguration::tm_d750_terminal();
    let modem = DstarModem::initialize(modem, config, configuration).await;
    let mut modem = modem.map_err(|(_modem, error)| error)?;
    let header = Part::Header(station(*b"N0CALL B"));
    let call = [header, voice(0)?, voice(1)?, end(2)?];
    let actions = call.map(Action::Radio).to_vec();
    carry_out(actions, &mut modem, None, &|_line| {}).await?;
    let parts = got.wait_for(|parts| parts.len() == call.len());
    let parts = timeout(PATIENCE, parts).await??.clone();
    assert_eq!(parts, call.map(bytes));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_echo_needs_no_reflector() -> TestResult {
    let echo = Callsign::from_wire_bytes(*b"       E");
    let mut call = vec![Part::Header(radio(echo))];
    for number in 0..5 {
        call.push(voice(number)?);
    }
    call.push(end(5)?);
    let (modem, mut got) = Modem::new(&call);
    let station = Station {
        modem: DstarModemConfig::new("N0CALL")?.with_echo(),
        reflector: None,
    };
    let (stopping, stop) = watch::channel(false);
    let lines = watch::Sender::new(Vec::new());
    let tell = |line: &dyn Display| {
        lines.send_modify(|lines: &mut Vec<String>| lines.push(line.to_string()));
    };
    let person = async {
        let repeated = got.wait_for(|parts| parts.len() == call.len());
        let is_complete = timeout(PATIENCE, repeated).await.is_ok();
        let _before = stopping.send_replace(true);
        is_complete
    };
    let (ended, is_complete) = tokio::join!(talk(modem, &station, None, &stop, &tell), person);
    ended?;
    assert!(is_complete, "only {:?}", got.borrow());
    let call: Vec<_> = call.into_iter().map(bytes).collect();
    assert_eq!(got.borrow().get(1..), call.get(1..), "all but the header");
    let expected = [
        "The radio is a D-STAR modem without a reflector.",
        "Type stop, or press Ctrl-C, to end this.",
        "The radio talks as N0CALL/D750 to the echo, which repeats it.",
        "N0CALL/D750 ended after 0.1 seconds.",
    ];
    assert_eq!(*lines.borrow(), expected);
    Ok(())
}
