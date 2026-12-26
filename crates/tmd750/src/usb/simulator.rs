//! A simulated radio for tests: its memory, a few commands, programming mode,
//! KISS mode and faults.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::future::{pending, ready};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kenwood_transport::Transport;
use tokio::time::Instant;

use super::*;
use crate::protocol::mcp::{ACK, HEADER_LEN, Header, HeaderCommand, NAK};
use crate::radio::{Progress, SESSION_IDLE_LIMIT};
use crate::status::fixture::READINGS;
use crate::transport::{KENWOOD_VID, TMD750_MAIN_PID, TMD750_PANEL_PID};
use crate::types::IMAGE_LENGTH;

/// What goes wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fault {
    /// The connection breaks after this many requests to write.
    BreakAfterWrites(usize),
    /// The radio does not take the exit, however often it comes.
    ExitUnanswered,
    /// The port does not come back after programming mode.
    PortStaysAway,
    /// The port does not open.
    PortBusy,
    /// Closing a connection fails.
    CloseFails,
    /// The radio changes a byte that this page holds between two reads.
    Changes(u32),
    /// The connection breaks when this page is read a second time.
    BreakOnSecondRead(u32),
    /// The radio refuses to read this page.
    Refuses(u32),
    /// The port vanishes when KISS mode begins.
    BreakEnteringKiss,
    /// The radio transmits, and refuses to change its TNC.
    Transmits,
}

/// The byte at the beginning and at the end of a KISS frame.
const DELIMITER: u8 = 0xC0;

/// The radio itself, which outlives every connection.
pub(super) struct Machine {
    pub(super) memory: Vec<u8>,
    pub(super) firmware: &'static str,
    pub(super) gateway: u8,
    /// The replies to readings that nothing else here answers.
    pub(super) readings: BTreeMap<&'static str, &'static str>,
    /// The mode of the TNC and its band (`TN`).
    pub(super) tnc: (u8, u8),
    /// The USB port that Menu 984 names, or `None` for Bluetooth.
    pub(super) kiss_port: Option<UsbRole>,
    /// What has come of a KISS frame. The radio keeps it without KISS mode, too.
    pub(super) frame: Option<Vec<u8>>,
    /// The serial number that the port of the panel reports. That of the main unit
    /// reports `A1234567`.
    pub(super) panel_serial: &'static str,
    pub(super) fault: Option<Fault>,
    /// Each command and frame header the radio got.
    pub(super) heard: Vec<String>,
    pub(super) opens: usize,
    pub(super) closes: usize,
    /// When programming mode began or the last bytes came in it.
    programming: Option<Instant>,
    /// Whether it waits for the confirmation of a page that it has sent.
    sent_page: bool,
    /// Whether it gave up programming mode, so that it ignores everything.
    gave_up: bool,
    present: bool,
}

impl Machine {
    /// The requests to write so far, one for each half of a page that changed.
    pub(super) fn writes(&self) -> usize {
        let written = self.heard.iter();
        written.filter(|line| line.starts_with(['W', 'Z'])).count()
    }

    /// Whether the read of the page at `address` that was just heard breaks the
    /// connection.
    fn breaks_on(&self, address: u32) -> bool {
        let read = format!("R {address:06X}");
        self.fault == Some(Fault::BreakOnSecondRead(address))
            && self.heard.iter().filter(|line| **line == read).count() > 1
    }

    /// The byte of the active profile at `address` of PM Off.
    fn setting(&mut self, address: usize) -> Option<&mut u8> {
        let profile = usize::from(self.memory.get(0x4_F009).copied()?);
        self.memory.get_mut(address + 0x2000 * profile)
    }

    /// Whether the port has the packets, and takes no commands.
    fn is_in_kiss_mode(&self, port: Option<UsbRole>) -> bool {
        self.tnc.0 == KISS && self.kiss_port == port
    }

    /// Take bytes in KISS mode. Every second delimiter ends a frame. A station
    /// repeats each packet, so it comes back.
    fn take_frames(&mut self, data: &[u8]) -> Vec<u8> {
        let mut heard = Vec::new();
        for byte in data {
            match &mut self.frame {
                None if *byte == DELIMITER => self.frame = Some(Vec::new()),
                None => {}
                Some(frame) if *byte != DELIMITER => frame.push(*byte),
                Some(_) => match self.frame.take().as_deref() {
                    Some([0xFF]) => self.tnc.0 = 0,
                    Some(frame @ [0, ..]) => {
                        heard.extend([&[DELIMITER], frame, &[DELIMITER]].concat());
                    }
                    _ => {}
                },
            }
        }
        heard
    }

    /// Answer what one write brought. The answer is empty when the connection
    /// breaks, and there is none when the radio ignores everything.
    fn answer(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let Some(last) = self.programming else {
            let line = String::from_utf8_lossy(data).trim_end().to_owned();
            let reply = self.command(&line);
            self.heard.push(line);
            return Some(reply);
        };
        self.programming = Some(Instant::now());
        self.gave_up |= last.elapsed() > SESSION_IDLE_LIMIT;
        if self.gave_up {
            return None;
        }
        if data != [ACK] {
            let heard = match data.split_first_chunk::<HEADER_LEN>() {
                Some(([command, high, middle, low, _], _)) => {
                    let command = char::from(*command);
                    format!("{command} {high:02X}{middle:02X}{low:02X}")
                }
                None => String::from_utf8_lossy(data).into_owned(),
            };
            self.heard.push(heard);
        }
        if data == b"E" && self.fault == Some(Fault::ExitUnanswered) {
            return None;
        }
        Some(self.frame(data).unwrap_or_default())
    }

    /// Answer one command line without its carriage return.
    fn command(&mut self, line: &str) -> Vec<u8> {
        let reply = match line {
            "ID" => "ID TM-D750".to_owned(),
            "FV" => format!("FV {}", self.firmware),
            "TY" => "TY K,2,1".to_owned(),
            "GW" => format!("GW {}", self.gateway),
            "TN 2,0" | "TN 2,1" if self.fault == Some(Fault::BreakEnteringKiss) => {
                return Vec::new();
            }
            _ if line.starts_with("TN ") && self.fault == Some(Fault::Transmits) => "N".to_owned(),
            _ if line.starts_with("TN") => {
                if let [b'T', b'N', b' ', mode, b',', band] = line.as_bytes() {
                    self.tnc = (mode - b'0', band - b'0');
                }
                format!("TN {},{}", self.tnc.0, self.tnc.1)
            }
            "0M PROGRAM" => {
                self.programming = Some(Instant::now());
                "0M".to_owned()
            }
            _ => match (line.split_at_checked(2), line.get(3..)) {
                (Some((name @ ("VG" | "VD"), _)), value) => {
                    let address = if name == "VG" { 0x5_0516 } else { 0x5_0517 };
                    let new = value.and_then(|value| value.parse().ok());
                    let stored = self.setting(address);
                    stored.map_or_else(
                        || "?".to_owned(),
                        |stored| {
                            *stored = new.unwrap_or(*stored);
                            format!("{name} {stored}")
                        },
                    )
                }
                _ => self.readings.get(line).copied().unwrap_or("?").to_owned(),
            },
        };
        format!("{reply}\r").into_bytes()
    }

    /// Answer one frame, or `None` when the connection breaks.
    fn frame(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        if frame == [ACK] {
            let confirms = std::mem::take(&mut self.sent_page);
            return Some(vec![if confirms { ACK } else { NAK }]);
        }
        if frame == b"E" {
            self.programming = None;
            self.present = self.fault != Some(Fault::PortStaysAway)
                && self.setting(0x5_0547).copied() != Some(MASS_STORAGE);
            return Some(vec![ACK]);
        }
        let (header, data) = frame.split_first_chunk::<HEADER_LEN>()?;
        let header = Header::decode(header).ok()?;
        let start = header.page().address().as_usize();
        let page = start..start + header.page().len();
        match header.command() {
            HeaderCommand::Read if self.breaks_on(header.page().address().as_u32()) => None,
            HeaderCommand::Read
                if self.fault == Some(Fault::Refuses(header.page().address().as_u32())) =>
            {
                Some(vec![NAK])
            }
            HeaderCommand::Read => {
                let mut reply = Header::write_request(header.page()).to_vec();
                reply.extend_from_slice(self.memory.get(page)?);
                if self.fault == Some(Fault::Changes(header.page().address().as_u32())) {
                    let first = self.memory.get_mut(start)?;
                    *first = first.wrapping_add(1);
                }
                self.sent_page = true;
                Some(reply)
            }
            HeaderCommand::Write | HeaderCommand::Fill => {
                if self.fault == Some(Fault::BreakAfterWrites(self.writes() - 1)) {
                    return None;
                }
                let place = self.memory.get_mut(page)?;
                match data {
                    [byte] => place.fill(*byte),
                    _ => place.copy_from_slice(data),
                }
                Some(vec![ACK])
            }
        }
    }
}

/// How the test table stores USB Function Mass Storage.
pub(super) const MASS_STORAGE: u8 = 1;

/// The mode of the TNC in which a program has the packets.
pub(super) const KISS: u8 = 2;

/// One open port of the simulated radio.
pub(super) struct Link {
    machine: Arc<Mutex<Machine>>,
    port: Option<UsbRole>,
    /// What has come of a command line.
    line: Vec<u8>,
    replies: VecDeque<u8>,
    /// Whether the radio left the last request without an answer. The connection is
    /// broken then.
    broken: bool,
}

impl fmt::Debug for Link {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Link").finish_non_exhaustive()
    }
}

impl Link {
    /// Give the radio `data` and keep what it answers.
    fn send(&mut self, data: &[u8]) {
        let mut machine = lock(&self.machine);
        if machine.is_in_kiss_mode(self.port) {
            self.replies.extend(machine.take_frames(data));
            return;
        }
        let answer = if machine.programming.is_some() {
            machine.answer(data)
        } else {
            self.line.extend(data);
            if self.line.last() != Some(&b'\r') {
                return;
            }
            let line = std::mem::take(&mut self.line);
            if line == b"AE\r" && self.port == Some(UsbRole::OperationPanel) {
                Some(format!("AE {},K01\r", machine.panel_serial).into_bytes())
            } else {
                machine.answer(&line)
            }
        };
        drop(machine);
        if let Some(answer) = answer {
            self.replies.extend(answer);
            self.broken = self.replies.is_empty();
        }
    }

    /// Take what fits into `buffer`, at least one byte.
    fn receive(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        if self.replies.is_empty() {
            return Err(TransportError::Read(io::ErrorKind::BrokenPipe.into()));
        }
        let count = buffer.len().min(self.replies.len());
        for (place, byte) in buffer.iter_mut().zip(self.replies.drain(..count)) {
            *place = byte;
        }
        Ok(count)
    }
}

impl Transport for Link {
    fn write(&mut self, data: &[u8]) -> impl Future<Output = Result<(), TransportError>> + Send {
        self.send(data);
        ready(Ok(()))
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        let quiet = self.replies.is_empty() && !self.broken;
        if quiet || lock(&self.machine).gave_up {
            pending::<()>().await;
        }
        self.receive(buffer)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send {
        let mut machine = lock(&self.machine);
        machine.closes += 1;
        ready(if machine.fault == Some(Fault::CloseFails) {
            Err(TransportError::Disconnected(
                io::ErrorKind::BrokenPipe.into(),
            ))
        } else {
            Ok(())
        })
    }
}

/// The computer that the simulated radio is connected to.
pub(super) struct Computer {
    pub(super) machine: Arc<Mutex<Machine>>,
    pub(super) ports: Vec<SerialCandidate>,
    pub(super) elapsed: Duration,
}

impl fmt::Debug for Computer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Computer")
            .field("ports", &self.ports)
            .finish_non_exhaustive()
    }
}

/// A USB port of the main unit, or of the panel.
pub(super) fn port(path: &str, panel: bool) -> SerialCandidate {
    SerialCandidate {
        path: path.to_owned(),
        vid: Some(KENWOOD_VID),
        pid: Some(if panel {
            TMD750_PANEL_PID
        } else {
            TMD750_MAIN_PID
        }),
    }
}

impl Computer {
    /// A computer with a radio that holds `settings` and `0xFF` in the rest of
    /// its memory, connected by its main unit.
    pub(super) fn with(settings: &Settings) -> Self {
        let mut memory = vec![0xFF; IMAGE_LENGTH];
        for (page, bytes) in settings.configuration().pages() {
            let start = page.address().as_usize();
            if let Some(place) = memory.get_mut(start..start + page.len()) {
                place.copy_from_slice(bytes);
            }
        }
        Self {
            machine: Arc::new(Mutex::new(Machine {
                memory,
                firmware: "1.02",
                gateway: 0,
                readings: READINGS
                    .into_iter()
                    .chain([("AE", "AE A1234567,K01")])
                    .collect(),
                tnc: (1, 0),
                kiss_port: Some(UsbRole::MainUnit),
                frame: None,
                panel_serial: "A1234567",
                fault: None,
                heard: Vec::new(),
                opens: 0,
                closes: 0,
                programming: None,
                sent_page: false,
                gave_up: false,
                present: true,
            })),
            ports: vec![port("/dev/cu.usbmodem101", false)],
            elapsed: Duration::ZERO,
        }
    }

    pub(super) fn machine(&self) -> MutexGuard<'_, Machine> {
        lock(&self.machine)
    }
}

fn lock(machine: &Mutex<Machine>) -> MutexGuard<'_, Machine> {
    machine.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ControlHost for Computer {
    type Connection = Link;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        let present = self.machine().present;
        Ok(if present {
            self.ports.clone()
        } else {
            Vec::new()
        })
    }

    fn open(
        &mut self,
        endpoint: &SerialCandidate,
        _baud: NonZeroU32,
    ) -> Result<Link, TransportError> {
        let mut machine = self.machine();
        machine.opens += 1;
        if machine.fault == Some(Fault::PortBusy) {
            return Err(TransportError::Open {
                path: endpoint.path.clone(),
                source: io::ErrorKind::ResourceBusy.into(),
            });
        }
        drop(machine);
        Ok(Link {
            machine: Arc::clone(&self.machine),
            port: endpoint.usb_role(),
            line: Vec::new(),
            replies: VecDeque::new(),
            broken: false,
        })
    }

    fn now(&self) -> Duration {
        self.elapsed
    }

    async fn wait(&mut self, duration: Duration) {
        self.elapsed += duration;
    }
}

/// The steps of a session that reads `pages` and writes `written`.
pub(super) fn steps(pages: usize, saved: bool, written: usize) -> Vec<SessionStep> {
    let of = |total: usize| (1..=total).map(move |done| Progress { done, total });
    let mut steps: Vec<SessionStep> = of(pages).map(SessionStep::Reading).collect();
    steps.extend(saved.then_some(SessionStep::SavingBackup));
    steps.extend(of(written).map(SessionStep::Writing));
    steps.push(SessionStep::Restarting);
    steps
}
