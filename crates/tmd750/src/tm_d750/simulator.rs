//! A simulated radio for tests: its memory, a few commands, programming mode,
//! KISS mode, Terminal Mode, restarts and faults. A [`Computer`] is connected
//! to it.
//!
//! The computer and the radio share a clock. [`ControlHost::wait`] moves it,
//! and so does what takes time over Bluetooth.
//!
//! [`ControlHost::wait`]: crate::radio::readiness::ControlHost::wait

use std::collections::BTreeMap;
use std::ops::Range;
use std::time::Duration;

use tokio::time::Instant;

use crate::protocol::mcp::{ACK, HEADER_LEN, Header, HeaderCommand, NAK};
use crate::radio::Progress;
use crate::radio::programming::SESSION_IDLE_LIMIT;
use crate::radio::session::SessionStep;
use crate::transport::Interface;
use crate::types::Page;

pub(super) use computer::{Computer, PAIRED, port};

mod computer;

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
    /// Another program is connected there.
    PortBusy(Interface),
    /// This user may not open the port.
    PortForbidden,
    /// The computer does not reach the radio over Bluetooth.
    OutOfReach,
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
    /// The next request to read this page arrives as one to fill it.
    FillsOnRead(Page),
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
/// How long after a start the port of the panel is back. It gives no answer
/// yet.
const PANEL_IS_BACK: Duration = Duration::from_secs(3);
/// When the port of the panel sends back what it gets, and what it has got
/// since it is back. Before and after that it is silent.
pub(super) const PANEL_ECHOES: Range<Duration> = Duration::from_secs(8)..Duration::from_secs(9);
/// How long after a start the radio answers at the port of the panel.
const PANEL_ANSWERS: Duration = Duration::from_secs(11);
/// When the port of the panel goes away once more.
pub(super) const PANEL_IS_AWAY: Range<Duration> = Duration::from_secs(13)..Duration::from_secs(14);
/// How long after a start the radio takes a connection over Bluetooth.
const BLUETOOTH_IS_BACK: Duration = Duration::from_secs(22);
/// How long after a start the radio gives its first answer over Bluetooth.
pub(super) const BLUETOOTH_ANSWERS: Duration = Duration::from_secs(26);
/// How long after the end of a connection over Bluetooth the radio gives the
/// first answer on the next one.
pub(super) const BLUETOOTH_PAUSE: Duration = Duration::from_secs(5);
/// How long the computer tries to reach the radio over Bluetooth.
const CONNECTING: Duration = Duration::from_secs(20);
/// How long the computer holds on to a connection over Bluetooth that was only
/// dropped.
const BLUETOOTH_IS_LET_GO: Duration = Duration::from_millis(700);

/// The addresses of Menus 930, 980, 986, 673 and 650 in PM Off.
const BLUETOOTH: usize = 0x5_0535;
const USB_FUNCTION: usize = 0x5_0547;
const GATEWAY_INTERFACE: usize = 0x5_054D;
const DEVICE_NAME: usize = 0x5_0FD0;
const GATEWAY_MODE: usize = 0x5_1000;

/// How the test table stores USB Function Mass Storage.
pub(super) const MASS_STORAGE: u8 = 1;

/// The mode of the TNC in which a program has the packets.
pub(super) const KISS: u8 = 2;

/// The number of Terminal Mode, in Menu 650 and in the answer to `GW`.
const TERMINAL: u8 = 2;

/// The radio itself, which outlives every connection.
pub(super) struct Machine {
    pub(super) memory: Vec<u8>,
    pub(super) firmware: &'static str,
    /// DV Gateway Mode as the radio reports it. A start takes it from the memory,
    /// like the three below.
    pub(super) gateway: u8,
    /// Where the radio is a modem in Terminal Mode (Menu 986).
    modem_port: Interface,
    /// Whether the radio is a drive on USB.
    is_drive: bool,
    /// Whether Bluetooth is on.
    has_bluetooth: bool,
    /// The replies to readings that nothing else here answers.
    pub(super) readings: BTreeMap<&'static str, &'static str>,
    /// The mode of the TNC and its band (`TN`).
    pub(super) tnc: (u8, u8),
    /// Where the radio has the packets in KISS mode (Menu 984).
    pub(super) kiss_port: Interface,
    /// Where the data of the GPS receiver goes (Menu 982).
    pub(super) gps_port: Interface,
    /// What has come of a KISS frame. The radio keeps it without KISS mode, too.
    pub(super) frame: Option<Vec<u8>>,
    /// The serial number that the port of the panel reports. The others report
    /// `A1234567`.
    pub(super) panel_serial: &'static str,
    /// What the port of the panel has got while the radio starts, and has not sent
    /// back.
    unread: Vec<u8>,
    pub(super) fault: Option<Fault>,
    /// Each command and frame header the radio got. A connection that was opened
    /// stands here with `+`, and one that was closed with `-`.
    pub(super) heard: Vec<String>,
    pub(super) opens: usize,
    pub(super) closes: usize,
    /// What the computer calls the port of the main unit after the next start.
    pub(super) new_name: Option<&'static str>,
    /// The connections that were neither closed nor dropped.
    open: Vec<Port>,
    /// When the last connection over Bluetooth ended, for the radio and for the
    /// computer.
    bluetooth_ended: Option<Duration>,
    programming: Option<Programming>,
    /// The time on the clock of the test.
    now: Duration,
    /// When the radio started, if that was during the test.
    start: Option<Duration>,
    starts: usize,
}

/// A way to the radio, and how often it has gone away before it was opened.
type Port = (Interface, usize);

/// Programming mode.
struct Programming {
    /// When it began or the last bytes came, on tokio's clock and on that of the
    /// test.
    last: (Instant, Duration),
    /// Whether the radio waits for the confirmation of a page that it has sent.
    sent_page: bool,
    /// Whether the radio has waited too long, so that it ignores everything.
    gave_up: bool,
}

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

    /// Whether the radio has waited in programming mode for too long.
    fn has_given_up(&self) -> bool {
        self.programming.as_ref().is_some_and(|mode| mode.gave_up)
    }

    /// Let `time` pass on the clock of the test.
    pub(super) fn pass(&mut self, time: Duration) {
        self.now += time;
    }

    /// Turn the radio off and on.
    pub(super) fn restart(&mut self) {
        self.programming = None;
        self.unread.clear();
        self.start = Some(self.now);
        self.starts += 1;
        self.take_settings();
    }

    /// Reset the radio. All but a VFO reset turn the DV gateway and Bluetooth off,
    /// which is all that they erase here.
    fn reset(&mut self, is_of_vfo: bool) {
        if !is_of_vfo {
            self.set_gateway(0);
            if let Some(byte) = self.setting_mut(BLUETOOTH) {
                *byte = 0;
            }
        }
        self.restart();
    }

    /// Take from the memory what the radio takes when it starts.
    fn take_settings(&mut self) {
        self.gateway = self.setting(GATEWAY_MODE);
        self.modem_port = match self.setting(GATEWAY_INTERFACE) {
            0 => Interface::MainUnitUsb,
            1 => Interface::PanelUsb,
            _ => Interface::Bluetooth,
        };
        self.is_drive = self.setting(USB_FUNCTION) == MASS_STORAGE;
        self.has_bluetooth = self.setting(BLUETOOTH) != 0;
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

    /// Whether the computer has this port. It keeps one for Bluetooth, whether the
    /// radio is there or not.
    fn has(&self, port: Interface) -> bool {
        if port == Interface::Bluetooth {
            return true;
        }
        let Some(age) = self.age() else {
            return !self.is_drive;
        };
        let is_there = if port == Interface::PanelUsb {
            age >= PANEL_IS_BACK && !PANEL_IS_AWAY.contains(&age)
        } else {
            age >= MAIN_UNIT_IS_BACK
        };
        is_there && self.fault != Some(Fault::PortStaysAway) && !self.is_drive
    }

    /// The name of this port, if it is not the one of [`Computer::ports`].
    fn name_of(&self, port: Interface) -> Option<&'static str> {
        let is_renamed = self.start.is_some() && port == Interface::MainUnitUsb;
        self.new_name.filter(|_| is_renamed)
    }

    /// How often this port has gone away. Its connections end then.
    fn departures(&self, port: Interface) -> usize {
        let is_panel = port == Interface::PanelUsb;
        let once_more = is_panel && self.age() >= Some(PANEL_IS_AWAY.start);
        2 * self.starts + usize::from(once_more)
    }

    /// Whether another connection keeps this one from being opened.
    fn is_in_use(&self, port: Port) -> bool {
        let is_let_go = port.0 != Interface::Bluetooth || self.bluetooth_ended <= Some(self.now);
        self.open.contains(&port) || !is_let_go || self.fault == Some(Fault::PortBusy(port.0))
    }

    /// How long the computer tries to reach the radio over Bluetooth, and whether
    /// it does.
    fn connecting(&self) -> (Duration, bool) {
        let age = self.age().unwrap_or(BLUETOOTH_IS_BACK);
        let missing = BLUETOOTH_IS_BACK.saturating_sub(age);
        let is_there = self.has_bluetooth && self.fault != Some(Fault::OutOfReach);
        if is_there && missing <= CONNECTING {
            (missing, true)
        } else {
            (CONNECTING, false)
        }
    }

    /// How long the radio still holds back what it answers at this port.
    fn holds_back(&self, port: Interface) -> Duration {
        if port != Interface::Bluetooth {
            return Duration::ZERO;
        }
        let after_start = self.start.map(|start| start + BLUETOOTH_ANSWERS);
        let after_last = self.bluetooth_ended.map(|ended| ended + BLUETOOTH_PAUSE);
        let answers = after_start.max(after_last).unwrap_or_default();
        answers.saturating_sub(self.now)
    }

    /// Whether the radio has started so far that it answers at this port.
    fn has_started(&self, port: Interface) -> bool {
        port != Interface::PanelUsb || self.age().is_none_or(|age| age >= PANEL_ANSWERS)
    }

    /// What the port of the panel sends when it gets `data` before the radio
    /// answers.
    fn echo(&mut self, data: &[u8]) -> Vec<u8> {
        self.unread.extend(data);
        if self.age().is_none_or(|age| !PANEL_ECHOES.contains(&age)) {
            return Vec::new();
        }
        let as_shown = |byte| match byte {
            b'\r' => vec![b'\r', b'\n'],
            byte => vec![byte],
        };
        self.unread.drain(..).flat_map(as_shown).collect()
    }

    /// Whether the radio is a modem at this port, and takes no commands.
    fn is_modem(&self, port: Interface) -> bool {
        self.gateway == TERMINAL && self.modem_port == port
    }

    /// What the modem answers when it is asked for its version: the name of Menu
    /// 673. Only the name of a new radio gets a version.
    fn modem_version(&self) -> Vec<u8> {
        let name = (DEVICE_NAME..DEVICE_NAME + 16).map(|address| self.setting(address));
        let mut version: Vec<u8> = name.take_while(|byte| *byte != 0).collect();
        if version == b"TM-D750" {
            version.extend(b" RTM1.00");
        }
        version
    }

    /// Whether the read of the page at `address` that was just heard breaks the
    /// connection.
    fn breaks_on(&self, address: u32) -> bool {
        let read = format!("R {address:06X}");
        let reads = self.heard.iter().filter(|line| **line == read).count();
        self.fault == Some(Fault::BreakOnRead(address, reads))
    }

    /// Whether the port has the packets, and takes no commands.
    fn is_in_kiss_mode(&self, port: Interface) -> bool {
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
        let Some(mode) = &mut self.programming else {
            let line = String::from_utf8_lossy(data).trim_end().to_owned();
            let is_ignored = self.fault == Some(Fault::IgnoresReset) && line.starts_with("SR ");
            let reply = (!is_ignored).then(|| self.command(&line));
            self.heard.push(line);
            return reply;
        };
        let (last, then) = std::mem::replace(&mut mode.last, (Instant::now(), self.now));
        let silence = last.elapsed() + self.now.saturating_sub(then);
        mode.gave_up |= silence > SESSION_IDLE_LIMIT;
        if mode.gave_up {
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
        if let Some(Fault::FillsOnRead(page)) = self.fault
            && data == Header::read_request(page)
        {
            // The radio waits for the byte, takes the next lone ACK for it and confirms
            // it.
            mode.sent_page = true;
            self.fault = None;
            let bytes = page.address().as_usize()..page.address().as_usize() + page.len();
            if let Some(held) = self.memory.get_mut(bytes) {
                held.fill(ACK);
            }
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
                self.programming = Some(Programming {
                    last: (Instant::now(), self.now),
                    sent_page: false,
                    gave_up: false,
                });
                "0M".to_owned()
            }
            _ => {
                let (name, value) = line.split_once(' ').unwrap_or((line, ""));
                let address = match name {
                    "VG" => Some(0x5_0516),
                    "VD" => Some(0x5_0517),
                    "BT" if !self.readings.contains_key("BT") => Some(BLUETOOTH),
                    _ => None,
                };
                match address.and_then(|address| self.setting_mut(address)) {
                    Some(stored) => {
                        *stored = value.parse().unwrap_or(*stored);
                        let reply = format!("{name} {stored}");
                        self.has_bluetooth = self.setting(BLUETOOTH) != 0;
                        reply
                    }
                    None => self.readings.get(line).copied().unwrap_or("?").to_owned(),
                }
            }
        };
        format!("{reply}\r").into_bytes()
    }

    /// Answer one frame, or `None` when the connection breaks.
    fn frame(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        if frame == [ACK] {
            let confirms = std::mem::take(&mut self.programming.as_mut()?.sent_page);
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
                self.programming.as_mut()?.sent_page = true;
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

/// The steps of a session that reads `pages` and writes `written`.
pub(super) fn steps(pages: usize, saved: bool, written: usize) -> Vec<SessionStep> {
    let of = |total: usize| (1..=total).map(move |done| Progress { done, total });
    let mut steps: Vec<SessionStep> = of(pages).map(SessionStep::Reading).collect();
    steps.extend(saved.then_some(SessionStep::SavingBackup));
    steps.extend(of(written).map(SessionStep::Writing));
    steps.push(SessionStep::Restarting);
    steps
}
