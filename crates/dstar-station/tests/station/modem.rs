//! A modem that is made up. The test plays the radio behind it.

use std::collections::VecDeque;
use std::future;
use std::io::{self, Read};
use std::time::Duration;

use dstar_gateway_core::{Callsign, DstarHeader, HeaderFlags, Suffix, VoiceFrame};
use kenwood_transport::{Transport, TransportError};
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep, timeout};

use crate::{PATIENCE, TestResult};

/// The messages for the beginning, a frame and the end of a call, without what
/// follows these three bytes.
const HEADER: [u8; 3] = [0xE0, 44, 0x10];
const VOICE: [u8; 3] = [0xE0, 15, 0x11];
const END: [u8; 3] = [0xE0, 3, 0x13];

/// How long the connection takes to close.
const CLOSING: Duration = Duration::from_millis(50);

/// What came over the connection so far.
#[derive(Default)]
struct Received {
    /// The calls, message by message.
    parts: Vec<Vec<u8>>,
    /// Whether the modem was configured.
    is_configured: bool,
    is_closing: bool,
    is_closed: bool,
}

/// The connection to the modem.
pub(crate) struct Modem {
    name: &'static [u8],
    /// What it sends now.
    output: VecDeque<u8>,
    says: mpsc::UnboundedReceiver<Vec<u8>>,
    received: watch::Sender<Received>,
}

/// The radio behind the modem.
pub(crate) struct Radio {
    /// `None` when the radio is off.
    says: Option<mpsc::UnboundedSender<Vec<u8>>>,
    received: watch::Receiver<Received>,
    /// How many of the messages the test has read.
    read: usize,
}

/// A radio whose modem has this name.
pub(crate) fn radio(name: &'static str) -> (Modem, Radio) {
    let (says, heard) = mpsc::unbounded_channel();
    let (sender, received) = watch::channel(Received::default());
    let modem = Modem {
        name: name.as_bytes(),
        output: VecDeque::new(),
        says: heard,
        received: sender,
    };
    let radio = Radio {
        says: Some(says),
        received,
        read: 0,
    };
    (modem, radio)
}

impl Radio {
    /// Call this destination as N0CALL.
    pub(crate) fn call(&self, ur_call: [u8; 8], frames: &[VoiceFrame]) -> TestResult<DstarHeader> {
        let direct = Callsign::from_wire_bytes(*b"DIRECT  ");
        let header = DstarHeader {
            flags: HeaderFlags::NONE,
            rpt2: direct,
            rpt1: direct,
            ur_call: Callsign::from_wire_bytes(ur_call),
            my_call: Callsign::from_wire_bytes(*b"N0CALL  "),
            my_suffix: Suffix::EMPTY,
        };
        let says = self.says.as_ref().ok_or("the radio is off")?;
        says.send([&HEADER[..], &header.encode()].concat())?;
        for frame in frames {
            says.send([&VOICE[..], &frame.to_bytes()].concat())?;
        }
        says.send(END.to_vec())?;
        Ok(header)
    }

    /// The header and the frames of the next call that the radio gets.
    pub(crate) async fn hears(&mut self) -> TestResult<(DstarHeader, Vec<VoiceFrame>)> {
        let read = self.read;
        let ended = self
            .received
            .wait_for(|received| received.parts.iter().skip(read).any(|part| *part == END));
        let received = timeout(PATIENCE, ended).await??;
        let mut parts = received.parts.iter().skip(read);
        let mut call = parts.by_ref().take_while(|part| **part != END);
        let header = call.next().and_then(|part| part.strip_prefix(&HEADER));
        let header = DstarHeader::decode(header.ok_or("no header")?.try_into()?);
        let mut frames = Vec::new();
        for part in call {
            let frame = part.strip_prefix(&VOICE).ok_or("no voice")?;
            frames.push(VoiceFrame::from_bytes(frame.try_into()?));
        }
        self.read = received.parts.len().saturating_sub(parts.len());
        drop(received);
        Ok((header, frames))
    }

    /// Switch the radio off. The connection fails then.
    pub(crate) fn switch_off(&mut self) {
        self.says = None;
    }

    /// Wait until the station closes the connection, which is not done yet then.
    pub(crate) async fn is_closing(&mut self) -> TestResult {
        let closing = self.received.wait_for(|received| received.is_closing);
        drop(timeout(PATIENCE, closing).await??);
        assert!(!self.is_closed(), "it takes a moment");
        Ok(())
    }

    /// Wait until the station has closed the connection.
    pub(crate) async fn is_let_go(&mut self) -> TestResult {
        let closed = self.received.wait_for(|received| received.is_closed);
        drop(timeout(PATIENCE, closed).await??);
        Ok(())
    }

    /// Whether the radio has got something that the test has not read.
    pub(crate) fn has_more(&self) -> bool {
        self.received.borrow().parts.len() > self.read
    }

    pub(crate) fn is_configured(&self) -> bool {
        self.received.borrow().is_configured
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.received.borrow().is_closed
    }
}

impl Modem {
    /// Take one message, and answer it.
    fn take(&mut self, message: &[u8]) {
        match *message {
            [_, _, 0x00, ..] => {
                let length = u8::try_from(self.name.len()).map_or(u8::MAX, |length| length + 4);
                self.output.extend([0xE0, length, 0x00, 0x01]);
                self.output.extend(self.name);
            }
            [_, _, 0x01, ..] => {
                let status = [0xE0, 10, 0x01, 1, 1, 0, 127, 0, 0, 0];
                self.output.extend(status);
            }
            [_, _, 0x02, ..] => {
                self.received
                    .send_modify(|received| received.is_configured = true);
                self.output.extend([0xE0, 4, 0x70, 0x02]);
            }
            [_, _, 0x03, ..] => self.output.extend([0xE0, 4, 0x70, 0x03]),
            _ => self
                .received
                .send_modify(|received| received.parts.push(message.to_vec())),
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
            // The next write ends this wait, too.
            let said = self.says.recv().await;
            let off = || TransportError::Read(io::ErrorKind::BrokenPipe.into());
            self.output.extend(said.ok_or_else(off)?);
        }
        self.output.read(buf).map_err(TransportError::Read)
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.received
            .send_modify(|received| received.is_closing = true);
        sleep(CLOSING).await;
        self.received
            .send_modify(|received| received.is_closed = true);
        Ok(())
    }
}
