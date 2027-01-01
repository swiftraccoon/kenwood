//! A simulated radio for tests: its memory, a few commands, programming mode,
//! KISS mode, Terminal Mode, D-STAR data mode, restarts and faults. A
//! [`Computer`] is connected to it.
//!
//! The computer and the radio share a clock. [`ControlHost::wait`] moves it,
//! and so does what takes time over Bluetooth.
//!
//! [`ControlHost::wait`]: crate::radio::readiness::ControlHost::wait

use std::collections::BTreeMap;
use std::ops::Range;
use std::time::Duration;

use tokio::time::Instant;

use crate::protocol::mcp::{ACK, HEADER_LEN, Header, HeaderCommand, NAK, regions};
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
    /// The radio carries out this command, and the connection breaks before the
    /// answer comes.
    BreakOnCommand(&'static str),
    /// The connection breaks before the radio confirms programming mode.
    BreakOnEntry,
    /// The radio does not take the exit, however often it comes.
    ExitUnanswered,
    /// The radio takes the exit, and the confirmation is lost.
    ExitUnconfirmed,
    /// The connection has broken before the exit is written.
    BreakOnExit,
    /// The exit is written, and the connection breaks before that gets to the
    /// radio.
    ExitLost,
    /// No port comes back after programming mode.
    PortStaysAway,
    /// The computer goes on listing the ports while the radio starts again.
    PortsStayListed,
    /// The port of the main unit is back [`MAIN_UNIT_IS_LATE`] after a start.
    MainUnitComesLate,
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
    /// The radio transmits, and refuses every change until it gets `RX`.
    Transmits,
    /// The same while someone holds PTT, so `RX` does not end it.
    TransmitsWithPtt,
    /// The radio refuses a reset, because it has begun to transmit.
    RefusesReset,
    /// The radio ignores this many resets, and answers other commands.
    IgnoresResets(usize),
    /// The radio answers nothing until it starts again, once it has got a reset,
    /// which it has when this is true.
    SilentAfterReset(bool),
    /// In Terminal Mode the radio answers nothing at the port of the modem.
    SilentModem,
    /// Another radio is there from the connection with this number on.
    ReplacedAt(usize),
}

/// The byte at the beginning and at the end of a KISS frame.
const DELIMITER: u8 = 0xC0;

/// How long after a start of the radio the port of the main unit is back. The
/// radio answers there at once.
pub(super) const MAIN_UNIT_IS_BACK: Duration = Duration::from_secs(10);
/// The same for a computer that takes long to list it. The panel answers long
/// before that.
const MAIN_UNIT_IS_LATE: Duration = Duration::from_secs(45);
/// How long after a start the port of the panel is back. It gives no answer
/// yet.
pub(super) const PANEL_IS_BACK: Duration = Duration::from_secs(3);
/// When the port of the panel sends back what it gets, and what it has got
/// since it is back. Before and after that it is silent.
pub(super) const PANEL_ECHOES: Range<Duration> = Duration::from_secs(8)..Duration::from_secs(9);
/// How long after a start the radio answers at the port of the panel.
const PANEL_ANSWERS: Duration = Duration::from_secs(11);
/// When the port of the panel goes away once more.
pub(super) const PANEL_IS_AWAY: Range<Duration> = Duration::from_secs(13)..Duration::from_secs(14);
/// How long after a start the panel has set up its clock.
const CLOCK_IS_SET_UP: Duration = Duration::from_secs(20);
/// How long after a start the computer takes the radio for still connected over
/// Bluetooth. A connection that is opened before that fails then.
const OLD_LINK_STANDS: Duration = Duration::from_millis(5_300);
/// How long after a start the radio takes a connection over Bluetooth.
const BLUETOOTH_IS_BACK: Duration = Duration::from_secs(22);
/// How long after a start the radio gives its first answer over Bluetooth.
pub(super) const BLUETOOTH_ANSWERS: Duration = Duration::from_secs(24);
/// How long after the end of a connection over Bluetooth the radio gives the
/// first answer on the next one.
pub(super) const BLUETOOTH_PAUSE: Duration = Duration::from_secs(5);
/// How long the computer tries to reach the radio over Bluetooth.
const CONNECTING: Duration = Duration::from_secs(15);
/// How long the computer holds on to a connection over Bluetooth that was only
/// dropped.
const BLUETOOTH_IS_LET_GO: Duration = Duration::from_millis(700);

/// Where PM Off has the control band, whether the display shows it alone, and
/// the PTT band.
const CONTROL_BAND: usize = 0x5_0195;
const ONE_BAND_SHOWN: usize = 0x5_0196;
const PTT_BAND: usize = 0x5_140A;

/// Where the whole radio has whether D-STAR data mode is on.
const DATA_MODE: usize = 0x1A22;

/// The addresses of Menus 930, 980, 985, 986, 673 and 650 in PM Off.
const BLUETOOTH: usize = 0x5_0535;
const USB_FUNCTION: usize = 0x5_0547;
const DATA_INTERFACE: usize = 0x5_054B;
const GATEWAY_INTERFACE: usize = 0x5_054D;
const DEVICE_NAME: usize = 0x5_0FD0;
const GATEWAY_MODE: usize = 0x5_1000;

/// Those of Menus 950 and 951.
const TIME_ZONE: usize = 0x5_053E;
const NTP_AUTO_CORRECTION: usize = 0x5_1807;

/// That of Menu 710.
const WLAN: usize = 0x5_144C;

/// How many frames come in programming mode until the panel crashes, when WLAN
/// was on at the beginning. To read a page takes two.
const PANEL_CRASHES_AFTER: usize = 200;
/// How many come until the main unit has missed the panel for so long that it
/// does not start again at the end. The whole memory can be read before that.
const PANEL_IS_MISSED_AFTER: usize = 2_400;

/// How the test table stores USB Function Mass Storage.
pub(super) const MASS_STORAGE: u8 = 1;

/// The mode of the TNC in which a program has the packets.
pub(super) const KISS: u8 = 2;

/// The number of Terminal Mode, in Menu 650 and in the answer to `GW`.
const TERMINAL: u8 = 2;

/// How many changes the radio refuses after it has got D-STAR data.
pub(super) const REFUSALS: usize = 3;

/// How D-STAR data blocks the radio when it comes as the band begins to receive
/// a call. A start of the radio ends that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Blocking {
    /// The next data blocks it.
    Next,
    /// It has done so. The data does not go out, and the radio refuses every
    /// change.
    Begun,
    /// The radio got an `RX` since, and answers nothing.
    Silent,
}

/// The port that Menu 985 or 986 names with this number.
const fn named(number: u8) -> Interface {
    match number {
        0 => Interface::MainUnitUsb,
        1 => Interface::PanelUsb,
        _ => Interface::Bluetooth,
    }
}

/// Whether this ends programming mode.
fn is_exit(data: &[u8]) -> bool {
    matches!(data, b"E" | b"E\r")
}

/// Whether this line has a new value, or resets the radio.
fn is_change(line: &str) -> bool {
    let changes = [
        "BC ", "BT ", "DL ", "GP ", "PC 0,", "PC 1,", "SQ 0,", "SR ", "TN ", "VD ", "VG ",
    ];
    changes.iter().any(|change| line.starts_with(change))
}

/// The radio itself, which outlives every connection.
pub(super) struct Machine {
    pub(super) memory: Vec<u8>,
    pub(super) firmware: &'static str,
    /// DV Gateway Mode as the radio reports it. A start takes it from the memory,
    /// like the five below.
    pub(super) gateway: u8,
    /// Where the radio is a modem in Terminal Mode (Menu 986).
    modem_port: Interface,
    /// Where it has the data in D-STAR data mode (Menu 985), when that is on.
    data_port: Option<Interface>,
    /// Whether the radio has started with band B alone on the display. It is no
    /// modem then, although it reports Terminal Mode.
    hides_band_a: bool,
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
    /// The D-STAR data that it has got to transmit.
    pub(super) data_sent: Vec<u8>,
    /// How many changes it still refuses because it transmits that.
    refusals: usize,
    /// What such data does that comes as the band begins to receive a call.
    pub(super) blocking: Option<Blocking>,
    /// The D-STAR data of another station, until a computer reads it.
    pub(super) data_received: Vec<u8>,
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
    /// How often the computer did not reach the radio over Bluetooth.
    pub(super) unreached: usize,
    /// What the computer calls the port of the main unit after the next start.
    pub(super) new_name: Option<&'static str>,
    /// The connections that were neither closed nor dropped.
    open: Vec<Port>,
    /// When the last connection over Bluetooth ended, for the radio and for the
    /// computer.
    bluetooth_ended: Option<Duration>,
    /// The time zone and NTP Auto Correction as the radio has started with them,
    /// until the panel has set up its clock and stores them once more.
    clock: Option<[u8; 2]>,
    programming: Option<Programming>,
    /// The time on the clock of the test.
    now: Duration,
    /// When the radio started, if that was during the test.
    start: Option<Duration>,
    pub(super) starts: usize,
}

/// A way to the radio, and how often it has gone away before it was opened.
type Port = (Interface, usize);

/// Programming mode.
struct Programming {
    /// When it began, on tokio's clock.
    begun: Instant,
    /// When it began or the last bytes came, on tokio's clock and on that of the
    /// test.
    last: (Instant, Duration),
    /// Whether the radio waits for the confirmation of a page that it has sent.
    sent_page: bool,
    /// Whether the radio has waited too long, so that it ignores everything.
    gave_up: bool,
    /// Whether WLAN was on when it began.
    has_wlan: bool,
    /// How many frames have come so far.
    frames: usize,
}

impl Programming {
    /// Whether the operation panel has crashed.
    const fn has_no_panel(&self) -> bool {
        self.has_wlan && self.frames > PANEL_CRASHES_AFTER
    }
}

/// Whether this frame is about a start-up picture, which the panel keeps.
fn is_about_a_picture(frame: &[u8]) -> bool {
    let header = frame.first_chunk();
    let header = header.and_then(|header| Header::decode(header).ok());
    header.is_some_and(|header| regions::STARTUP_BITMAP.contains(header.page().address()))
}

impl Machine {
    /// Put another radio with the same memory in the place of this one.
    pub(super) fn replace(&mut self) {
        self.panel_serial = "B7654321";
        let _before = self.readings.insert("AE", "AE B7654321,K01");
    }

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

    /// Take note of a frame that comes at this port, and return whether it gets to
    /// the main unit. The other two ports belong to the panel, which can have
    /// crashed.
    fn hands_on_from(&mut self, port: Interface) -> bool {
        self.programming.as_mut().is_none_or(|mode| {
            mode.frames += 1;
            port == Interface::MainUnitUsb || !mode.has_no_panel()
        })
    }

    /// Let `time` pass on the clock of the test.
    pub(super) fn pass(&mut self, time: Duration) {
        self.now += time;
    }

    /// Turn the radio off and on.
    pub(super) fn restart(&mut self) {
        self.programming = None;
        self.fault = self
            .fault
            .filter(|fault| *fault != Fault::SilentAfterReset(true));
        self.unread.clear();
        self.refusals = 0;
        self.blocking = None;
        self.start = Some(self.now);
        self.starts += 1;
        let clock = [TIME_ZONE, NTP_AUTO_CORRECTION].map(|address| self.setting(address));
        self.clock = (clock[1] == 1).then_some(clock);
        self.take_settings();
    }

    /// Let the panel store what it has set up its clock with, unless that is done.
    fn store_clock(&mut self) {
        if let Some([time_zone, ntp]) = self.clock.take() {
            self.set(TIME_ZONE, time_zone);
            self.set(NTP_AUTO_CORRECTION, ntp);
        }
    }

    /// Reset the radio. All but a VFO reset turn the DV gateway and Bluetooth off,
    /// which is all that they erase here.
    fn reset(&mut self, is_of_vfo: bool) {
        if !is_of_vfo {
            self.set_gateway(0);
            self.set(BLUETOOTH, 0);
        }
        self.restart();
    }

    /// Take from the memory what the radio takes when it starts.
    fn take_settings(&mut self) {
        self.gateway = self.setting(GATEWAY_MODE);
        self.modem_port = named(self.setting(GATEWAY_INTERFACE));
        let has_data = self.memory.get(DATA_MODE) == Some(&1);
        self.data_port = has_data.then(|| named(self.setting(DATA_INTERFACE)));
        self.hides_band_a = self.shows_band_b_alone();
        self.is_drive = self.setting(USB_FUNCTION) == MASS_STORAGE;
        self.has_bluetooth = self.setting(BLUETOOTH) != 0;
    }

    fn shows_band_b_alone(&self) -> bool {
        self.setting(CONTROL_BAND) == 1 && self.setting(ONE_BAND_SHOWN) == 1
    }

    /// The answer to `BC`: the control band and the PTT band.
    fn bands(&self) -> String {
        let stored = [CONTROL_BAND, PTT_BAND].map(|address| self.setting(address));
        let reading = self.readings.get("BC").map(|reading| (*reading).to_owned());
        reading.unwrap_or_else(|| format!("BC {},{}", stored[0], stored[1]))
    }

    /// Set DV Gateway Mode in the memory and in the radio.
    pub(super) fn set_gateway(&mut self, mode: u8) {
        self.set(GATEWAY_MODE, mode);
        self.gateway = mode;
    }

    /// Show the control band alone, as somebody at the radio can.
    pub(super) fn show_one_band(&mut self) {
        self.set(ONE_BAND_SHOWN, 1);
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

    /// Store `value` there.
    fn set(&mut self, address: usize, value: u8) {
        if let Some(byte) = self.setting_mut(address) {
            *byte = value;
        }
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
        let is_there = match self.fault {
            Some(Fault::PortStaysAway) => false,
            Some(Fault::PortsStayListed) => true,
            _ if port == Interface::PanelUsb => {
                age >= PANEL_IS_BACK && !PANEL_IS_AWAY.contains(&age)
            }
            Some(Fault::MainUnitComesLate) => age >= MAIN_UNIT_IS_LATE,
            _ => age >= MAIN_UNIT_IS_BACK,
        };
        is_there && !self.is_drive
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
        if age < OLD_LINK_STANDS {
            return (OLD_LINK_STANDS.saturating_sub(age), false);
        }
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
        self.gateway == TERMINAL && !self.hides_band_a && self.modem_port == port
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

    /// Whether the port has the data of D-STAR data mode, and takes no commands.
    /// This needs a band in DV.
    fn is_in_data_mode(&self, port: Interface) -> bool {
        let is_in_dv = [("MD 0", "MD 0,1"), ("MD 1", "MD 1,1")]
            .into_iter()
            .any(|(band, in_dv)| self.readings.get(band) == Some(&in_dv));
        self.data_port == Some(port) && is_in_dv
    }

    /// Take D-STAR data, and transmit it for a while, unless it blocks the radio.
    fn take_data(&mut self, data: &[u8]) {
        if self.blocking == Some(Blocking::Next) {
            self.blocking = Some(Blocking::Begun);
            return;
        }
        self.data_sent.extend(data);
        self.refusals = REFUSALS;
    }

    /// Whether the radio refuses what this line is to change: any change while it
    /// transmits, and in DV Gateway Mode the squelch level while band A is the
    /// control band, and to show a band A that was hidden since it has started.
    fn refuses(&mut self, line: &str) -> bool {
        if is_change(line) && self.refusals > 0 {
            self.refusals -= 1;
            return true;
        }
        if is_change(line) && self.blocking == Some(Blocking::Begun) {
            return true;
        }
        let transmits = matches!(self.fault, Some(Fault::Transmits | Fault::TransmitsWithPtt));
        let is_used_by_gateway = self.gateway != 0 && self.bands().starts_with("BC 0,");
        let was_hidden = self.gateway != 0 && !self.hides_band_a && self.shows_band_b_alone();
        (transmits && is_change(line))
            || (is_used_by_gateway && line.starts_with("SQ 0,"))
            || (was_hidden && (line.starts_with("BC 0,") || line == "DL 0"))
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
        let session = self.programming.as_ref();
        let in_session = session.map_or(Duration::ZERO, |mode| mode.begun.elapsed());
        if self
            .age()
            .is_some_and(|age| age + in_session >= CLOCK_IS_SET_UP)
        {
            self.store_clock();
        }
        let Some(mode) = &mut self.programming else {
            let line = String::from_utf8_lossy(data).trim_end().to_owned();
            let is_reset = line.starts_with("SR ");
            if line == "RX" && self.blocking == Some(Blocking::Begun) {
                self.blocking = Some(Blocking::Silent);
            }
            let is_silent = self.blocking == Some(Blocking::Silent);
            let is_ignored = is_silent
                || match &mut self.fault {
                    Some(Fault::IgnoresResets(left)) if is_reset && *left > 0 => {
                        *left -= 1;
                        true
                    }
                    Some(Fault::SilentAfterReset(has_come)) => {
                        *has_come |= is_reset;
                        *has_come
                    }
                    _ => false,
                };
            let reply = (!is_ignored).then(|| self.command(&line));
            let is_the_last =
                |fault: &mut Fault| matches!(fault, Fault::BreakOnCommand(last) if *last == line);
            let breaks = self.fault.take_if(is_the_last);
            self.heard.push(line);
            return breaks.map_or(reply, |_fault| Some(Vec::new()));
        };
        let (last, then) = std::mem::replace(&mut mode.last, (Instant::now(), self.now));
        let silence = last.elapsed() + self.now.saturating_sub(then);
        mode.gave_up |= silence > SESSION_IDLE_LIMIT;
        // The main unit waits for the panel without an end.
        mode.gave_up |= mode.has_no_panel() && is_about_a_picture(data);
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
        if is_exit(data) && self.fault == Some(Fault::ExitUnanswered) {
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
            _ if self.refuses(line) => "N".to_owned(),
            "RX" => {
                self.fault = self.fault.filter(|fault| *fault != Fault::Transmits);
                // The radio answers when its data is out.
                self.refusals = 0;
                "RX".to_owned()
            }
            "SR 0" | "SR 1" | "SR 2" if self.fault == Some(Fault::RefusesReset) => "N".to_owned(),
            "SQ 0" if !self.readings.contains_key("SQ 0") => "SQ 0,7".to_owned(),
            _ if ["SQ 0,", "PC 0,", "PC 1,"]
                .iter()
                .any(|set| line.starts_with(set)) =>
            {
                line.to_owned()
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
            _ if line.starts_with("BC") => {
                if let [b'B', b'C', b' ', control, b',', ptt] = line.as_bytes() {
                    self.set(CONTROL_BAND, control - b'0');
                    self.set(PTT_BAND, ptt - b'0');
                }
                self.bands()
            }
            "0M PROGRAM" => {
                self.programming = Some(Programming {
                    begun: Instant::now(),
                    last: (Instant::now(), self.now),
                    sent_page: false,
                    gave_up: false,
                    has_wlan: self.setting(WLAN) == 1,
                    frames: 0,
                });
                if self.fault == Some(Fault::BreakOnEntry) {
                    return Vec::new();
                }
                "0M".to_owned()
            }
            _ => {
                let (name, value) = line.split_once(' ').unwrap_or((line, ""));
                let address = match name {
                    "VG" => Some(0x5_0516),
                    "VD" => Some(0x5_0517),
                    "BT" if !self.readings.contains_key("BT") => Some(BLUETOOTH),
                    "DL" if !self.readings.contains_key("DL") => Some(ONE_BAND_SHOWN),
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
        if is_exit(frame) {
            let mode = self.programming.as_mut()?;
            if mode.has_wlan && mode.frames > PANEL_IS_MISSED_AFTER {
                mode.gave_up = true;
                return Some(vec![ACK]);
            }
            // Without a wait, the panel is ready at the worst moment here.
            self.store_clock();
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
