//! A simulated radio for tests: its memory, a few commands, programming mode,
//! KISS mode, Terminal Mode, restarts and faults.
//!
//! The computer and the radio share a clock that only [`ControlHost::wait`] moves.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::future::{pending, ready};
use std::io;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kenwood_transport::{Transport, TransportError};
use tokio::time::Instant;

use super::*;
use crate::protocol::mcp::{ACK, HEADER_LEN, Header, HeaderCommand, NAK};
use crate::radio::readiness::{CLOSE_BUDGET, CloseFailure, close_within};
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
    /// The radio takes the exit, and the confirmation is lost.
    ExitUnconfirmed,
    /// No port comes back after programming mode.
    PortStaysAway,
    /// Another program has this port open.
    PortBusy(UsbRole),
    /// This user may not open the port.
    PortForbidden,
    /// Closing the first connection fails.
    CloseFails,
    /// The computer cannot finish its own work on a closed connection.
    HostFails,
    /// The radio changes a byte that this page holds between two reads.
    Changes(u32),
    /// The radio confirms a write of this page, and keeps what it holds.
    Forgets(u32),
    /// The connection breaks when this page is read for the time with this number.
    BreakOnRead(u32, usize),
    /// The radio refuses to read this page.
    Refuses(u32),
    /// The port vanishes when KISS mode begins.
    BreakEnteringKiss,
    /// The radio transmits, and refuses to change its TNC and to be reset.
    Transmits,
    /// The radio gives no answer to a reset, and does nothing.
    IgnoresReset,
    /// In Terminal Mode the radio answers nothing at the port of the modem.
    SilentModem,
}

/// The byte at the beginning and at the end of a KISS frame.
const DELIMITER: u8 = 0xC0;

/// How long after a start of the radio the port of the main unit is back. The
/// radio answers there at once.
pub(super) const MAIN_UNIT_IS_BACK: Duration = Duration::from_secs(10);
/// How long after a start the port of the panel is back. It gives no answer yet.
const PANEL_IS_BACK: Duration = Duration::from_secs(3);
/// How long after a start the radio answers at the port of the panel.
const PANEL_ANSWERS: Duration = Duration::from_secs(11);
/// When the port of the panel goes away once more.
const PANEL_IS_AWAY: Range<Duration> = Duration::from_secs(13)..Duration::from_secs(14);

/// The addresses of Menus 980, 986 and 650 in PM Off.
const USB_FUNCTION: usize = 0x5_0547;
const GATEWAY_INTERFACE: usize = 0x5_054D;
const GATEWAY_MODE: usize = 0x5_1000;

/// How the test table stores USB Function Mass Storage.
pub(super) const MASS_STORAGE: u8 = 1;

/// The mode of the TNC in which a program has the packets.
pub(super) const KISS: u8 = 2;

/// The number of Terminal Mode, in Menu 650 and in the answer to `GW`.
const TERMINAL: u8 = 2;

/// What the GPS receiver reports, once for each question for the sentences.
const POSITION: &str = "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47\r\n\
    $GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A\r\n";

/// The radio itself, which outlives every connection.
pub(super) struct Machine {
    pub(super) memory: Vec<u8>,
    pub(super) firmware: &'static str,
    /// DV Gateway Mode as the radio reports it. A start takes it from the memory,
    /// like the two below.
    pub(super) gateway: u8,
    /// The USB port that Menu 986 names, or `None` for Bluetooth.
    modem_port: Option<UsbRole>,
    /// Whether the radio is a drive.
    is_drive: bool,
    /// The replies to readings that nothing else here answers.
    pub(super) readings: BTreeMap<&'static str, &'static str>,
    /// The mode of the TNC and its band (`TN`).
    pub(super) tnc: (u8, u8),
    /// The USB port that Menu 984 names, or `None` for Bluetooth.
    pub(super) kiss_port: Option<UsbRole>,
    /// The USB port that Menu 982 names, or `None` for Bluetooth. The data of the
    /// GPS receiver goes there.
    pub(super) gps_port: Option<UsbRole>,
    /// What has come of a KISS frame. The radio keeps it without KISS mode, too.
    pub(super) frame: Option<Vec<u8>>,
    /// The serial number that the port of the panel reports. That of the main unit
    /// reports `A1234567`.
    pub(super) panel_serial: &'static str,
    pub(super) fault: Option<Fault>,
    /// Each command and frame header the radio got. A port that was opened stands
    /// here with `+`, and one that was closed with `-`.
    pub(super) heard: Vec<String>,
    pub(super) opens: usize,
    pub(super) closes: usize,
    /// What the computer calls the port of the main unit after the next start.
    pub(super) new_name: Option<&'static str>,
    /// The connections that were not dropped.
    open: Vec<Port>,
    /// When programming mode began or the last bytes came in it, on tokio's clock
    /// and on that of the test.
    programming: Option<(Instant, Duration)>,
    /// Whether it waits for the confirmation of a page that it has sent.
    sent_page: bool,
    /// Whether it gave up programming mode, so that it ignores everything.
    gave_up: bool,
    /// The time on the clock of the test.
    now: Duration,
    /// When the radio started, if that was during the test.
    start: Option<Duration>,
    starts: usize,
}

/// A port, and how often it has gone away before it was opened.
type Port = (Option<UsbRole>, usize);

impl Machine {
    /// The requests to write so far, one for each half of a page that changed.
    pub(super) fn writes(&self) -> usize {
        let written = self.heard.iter();
        written.filter(|line| line.starts_with(['W', 'Z'])).count()
    }

    /// Whether the radio is in programming mode.
    pub(super) const fn is_programmed(&self) -> bool {
        self.programming.is_some()
    }

    /// Let `time` pass on the clock of the test.
    pub(super) fn pass(&mut self, time: Duration) {
        self.now += time;
    }

    /// Turn the radio off and on.
    pub(super) fn restart(&mut self) {
        self.programming = None;
        self.gave_up = false;
        self.start = Some(self.now);
        self.starts += 1;
        self.take_settings();
    }

    /// Reset the radio. All but a VFO reset turn the DV gateway off, which is all
    /// that they erase here.
    fn reset(&mut self, is_of_vfo: bool) {
        if !is_of_vfo {
            self.set_gateway(0);
        }
        self.restart();
    }

    /// Take from the memory what the radio takes when it starts.
    fn take_settings(&mut self) {
        self.gateway = self.setting(GATEWAY_MODE);
        self.modem_port = match self.setting(GATEWAY_INTERFACE) {
            0 => Some(UsbRole::MainUnit),
            1 => Some(UsbRole::OperationPanel),
            _ => None,
        };
        self.is_drive = self.setting(USB_FUNCTION) == MASS_STORAGE;
    }

    /// Set DV Gateway Mode in the memory and in the radio.
    pub(super) fn set_gateway(&mut self, mode: u8) {
        if let Some(byte) = self.setting_mut(GATEWAY_MODE) {
            *byte = mode;
        }
        self.gateway = mode;
    }

    /// The byte of the active profile at `address` of PM Off.
    fn setting(&self, address: usize) -> u8 {
        let byte = |address| self.memory.get(address).copied().unwrap_or_default();
        byte(address + 0x2000 * usize::from(byte(0x4_F009)))
    }

    fn setting_mut(&mut self, address: usize) -> Option<&mut u8> {
        let profile = usize::from(self.memory.get(0x4_F009).copied()?);
        self.memory.get_mut(address + 0x2000 * profile)
    }

    /// The time since the radio started, if that was during the test.
    fn age(&self) -> Option<Duration> {
        self.start.map(|start| self.now.saturating_sub(start))
    }

    /// Whether the computer has this port.
    fn has(&self, port: Option<UsbRole>) -> bool {
        let Some(age) = self.age() else {
            return true;
        };
        let is_there = if port == Some(UsbRole::OperationPanel) {
            age >= PANEL_IS_BACK && !PANEL_IS_AWAY.contains(&age)
        } else {
            age >= MAIN_UNIT_IS_BACK
        };
        is_there && self.fault != Some(Fault::PortStaysAway) && !self.is_drive
    }

    /// The name of this port, if it is not the one of [`Computer::ports`].
    fn name_of(&self, port: Option<UsbRole>) -> Option<&'static str> {
        let is_renamed = self.start.is_some() && port == Some(UsbRole::MainUnit);
        self.new_name.filter(|_| is_renamed)
    }

    /// How often this port has gone away. Its connections end then.
    fn departures(&self, port: Option<UsbRole>) -> usize {
        let is_panel = port == Some(UsbRole::OperationPanel);
        let once_more = is_panel && self.age() >= Some(PANEL_IS_AWAY.start);
        2 * self.starts + usize::from(once_more)
    }

    /// Whether the radio has started so far that it answers at this port.
    fn has_started(&self, port: Option<UsbRole>) -> bool {
        port != Some(UsbRole::OperationPanel) || self.age().is_none_or(|age| age >= PANEL_ANSWERS)
    }

    /// Whether the radio is a modem at this port, and takes no commands.
    fn is_modem(&self, port: Option<UsbRole>) -> bool {
        self.gateway == TERMINAL && self.modem_port.is_some() && self.modem_port == port
    }

    /// Whether the read of the page at `address` that was just heard breaks the
    /// connection.
    fn breaks_on(&self, address: u32) -> bool {
        let read = format!("R {address:06X}");
        let reads = self.heard.iter().filter(|line| **line == read).count();
        self.fault == Some(Fault::BreakOnRead(address, reads))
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
        let Some((last, then)) = self.programming else {
            let line = String::from_utf8_lossy(data).trim_end().to_owned();
            let is_ignored = self.fault == Some(Fault::IgnoresReset) && line.starts_with("SR ");
            let reply = (!is_ignored).then(|| self.command(&line));
            self.heard.push(line);
            return reply;
        };
        let silence = last.elapsed() + self.now.saturating_sub(then);
        self.programming = Some((Instant::now(), self.now));
        self.gave_up |= silence > SESSION_IDLE_LIMIT;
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
            _ if self.fault == Some(Fault::Transmits)
                && (line.starts_with("TN ") || line.starts_with("SR ")) =>
            {
                "N".to_owned()
            }
            "GP 1,0" | "GP 1,1" => {
                let now = if line == "GP 1,0" { "GP 1,0" } else { "GP 1,1" };
                let _before = self.readings.insert("GP", now);
                now.to_owned()
            }
            "SR 0" | "SR 1" | "SR 2" => {
                self.reset(line == "SR 0");
                return Vec::new();
            }
            _ if line.starts_with("TN") => {
                if let [b'T', b'N', b' ', mode, b',', band] = line.as_bytes() {
                    self.tnc = (mode - b'0', band - b'0');
                }
                format!("TN {},{}", self.tnc.0, self.tnc.1)
            }
            "0M PROGRAM" => {
                self.programming = Some((Instant::now(), self.now));
                "0M".to_owned()
            }
            _ => match (line.split_at_checked(2), line.get(3..)) {
                (Some((name @ ("VG" | "VD"), _)), value) => {
                    let address = if name == "VG" { 0x5_0516 } else { 0x5_0517 };
                    let new = value.and_then(|value| value.parse().ok());
                    let stored = self.setting_mut(address);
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
            self.restart();
            return (self.fault != Some(Fault::ExitUnconfirmed)).then(|| vec![ACK]);
        }
        let (header, data) = frame.split_first_chunk::<HEADER_LEN>()?;
        let header = Header::decode(header).ok()?;
        let address = header.page().address().as_u32();
        let start = header.page().address().as_usize();
        let page = start..start + header.page().len();
        match header.command() {
            HeaderCommand::Read if self.breaks_on(address) => None,
            HeaderCommand::Read if self.fault == Some(Fault::Refuses(address)) => Some(vec![NAK]),
            HeaderCommand::Read => {
                let mut reply = Header::write_request(header.page()).to_vec();
                reply.extend_from_slice(self.memory.get(page)?);
                if self.fault == Some(Fault::Changes(address)) {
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
                if self.fault != Some(Fault::Forgets(address)) {
                    let place = self.memory.get_mut(page)?;
                    match data {
                        [byte] => place.fill(*byte),
                        _ => place.copy_from_slice(data),
                    }
                }
                Some(vec![ACK])
            }
        }
    }
}

/// One open port of the simulated radio.
pub(super) struct Link {
    machine: Arc<Mutex<Machine>>,
    port: Port,
    /// What has come of a command line.
    line: Vec<u8>,
    replies: VecDeque<u8>,
    /// Whether the radio left the last request without an answer, or the port has
    /// gone away. The connection is broken then.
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
        let (port, departures) = self.port;
        if machine.departures(port) != departures {
            self.broken = true;
            return;
        }
        if !machine.has_started(port) {
            return;
        }
        if machine.is_modem(port) {
            if data == [0xE0, 3, 0] && machine.fault != Some(Fault::SilentModem) {
                self.replies.extend([0xE0, 19, 0, 1]);
                self.replies.extend(b"TM-D750 RTM1.00");
            }
            return;
        }
        if machine.is_in_kiss_mode(port) {
            self.replies.extend(machine.take_frames(data));
            return;
        }
        let answer = if machine.is_programmed() {
            machine.answer(data)
        } else {
            self.line.extend(data);
            if self.line.last() != Some(&b'\r') {
                return;
            }
            let line = std::mem::take(&mut self.line);
            if line == b"AE\r" && port == Some(UsbRole::OperationPanel) {
                Some(format!("AE {},K01\r", machine.panel_serial).into_bytes())
            } else {
                let mut answer = machine.answer(&line);
                if let Some(answer) = &mut answer
                    && line == b"GS\r"
                    && machine.gps_port == port
                {
                    answer.extend(POSITION.as_bytes());
                }
                answer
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
        // The answer takes a moment, so a call can go on beside its session.
        tokio::task::yield_now().await;
        let quiet = self.replies.is_empty() && !self.broken;
        if quiet || lock(&self.machine).gave_up {
            pending::<()>().await;
        }
        self.receive(buffer)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send {
        let mut machine = lock(&self.machine);
        machine.closes += 1;
        machine.heard.push(format!("- {}", name(self.port.0)));
        ready(
            if machine.fault == Some(Fault::CloseFails) && machine.closes == 1 {
                Err(TransportError::Disconnected(
                    io::ErrorKind::BrokenPipe.into(),
                ))
            } else {
                Ok(())
            },
        )
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let mut machine = lock(&self.machine);
        let port = self.port;
        machine.open.retain(|open| *open != port);
    }
}

/// How [`Machine::heard`] calls a port.
const fn name(port: Option<UsbRole>) -> &'static str {
    match port {
        Some(UsbRole::OperationPanel) => "panel",
        _ => "main unit",
    }
}

/// The computer that the simulated radio is connected to. A clone has the same
/// radio.
#[derive(Clone)]
pub(super) struct Computer {
    machine: Arc<Mutex<Machine>>,
    pub(super) ports: Vec<SerialCandidate>,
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
        let mut machine = Machine {
            memory,
            firmware: "1.02",
            gateway: 0,
            modem_port: None,
            is_drive: false,
            readings: READINGS
                .into_iter()
                .chain([
                    ("AE", "AE A1234567,K01"),
                    ("GP", "GP 1,1"),
                    ("GS", "GS 1,0,0,0,1,0"),
                ])
                .collect(),
            tnc: (1, 0),
            kiss_port: Some(UsbRole::MainUnit),
            gps_port: Some(UsbRole::MainUnit),
            frame: None,
            panel_serial: "A1234567",
            fault: None,
            heard: Vec::new(),
            opens: 0,
            closes: 0,
            new_name: None,
            open: Vec::new(),
            programming: None,
            sent_page: false,
            gave_up: false,
            now: Duration::ZERO,
            start: None,
            starts: 0,
        };
        machine.take_settings();
        Self {
            machine: Arc::new(Mutex::new(machine)),
            ports: vec![port("/dev/cu.usbmodem101", false)],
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
        let as_listed = |port: &SerialCandidate| {
            let role = port.usb_role();
            let name = self.machine().name_of(role);
            self.machine().has(role).then(|| SerialCandidate {
                path: name.unwrap_or(&port.path).to_owned(),
                ..port.clone()
            })
        };
        Ok(self.ports.iter().filter_map(as_listed).collect())
    }

    fn open(
        &mut self,
        endpoint: &SerialCandidate,
        _baud: NonZeroU32,
    ) -> Result<Link, TransportError> {
        let is_there = self.enumerate()?.contains(endpoint);
        let mut machine = self.machine();
        let role = endpoint.usb_role();
        let port = (role, machine.departures(role));
        let refused = |kind: io::ErrorKind| TransportError::Open {
            path: endpoint.path.clone(),
            source: kind.into(),
        };
        // As the system does it: a port in use looks like one that is not there.
        if !is_there
            || machine.open.contains(&port)
            || role.is_some_and(|role| machine.fault == Some(Fault::PortBusy(role)))
        {
            return Err(refused(io::ErrorKind::NotFound));
        }
        if machine.fault == Some(Fault::PortForbidden) {
            return Err(refused(io::ErrorKind::PermissionDenied));
        }
        machine.opens += 1;
        machine.heard.push(format!("+ {}", name(role)));
        machine.open.push(port);
        drop(machine);
        Ok(Link {
            machine: Arc::clone(&self.machine),
            port,
            line: Vec::new(),
            replies: VecDeque::new(),
            broken: false,
        })
    }

    fn now(&self) -> Duration {
        self.machine().now
    }

    async fn wait(&mut self, duration: Duration) {
        self.machine().now += duration;
        tokio::task::yield_now().await;
    }

    async fn close(&mut self, connection: Link) -> Result<(), CloseFailure> {
        close_within(connection, CLOSE_BUDGET).await?;
        if self.machine().fault == Some(Fault::HostFails) {
            return Err(CloseFailure::Host("the record was not written".into()));
        }
        Ok(())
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
