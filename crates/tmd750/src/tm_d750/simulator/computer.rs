//! The computer that the simulated radio is connected to.

use std::collections::VecDeque;
use std::fmt;
use std::future::{pending, ready};
use std::io;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kenwood_transport::{Transport, TransportError};

use super::{BLUETOOTH_IS_LET_GO, Fault, Machine, Port};
use crate::protocol::mcp::EXIT;
use crate::radio::readiness::{CLOSE_BUDGET, CloseFailure, ControlHost, close_within};
use crate::settings::Settings;
use crate::status::fixture::READINGS;
use crate::transport::{
    Endpoint, Interface, KENWOOD_VID, SerialCandidate, TMD750_MAIN_PID, TMD750_PANEL_PID,
};
use crate::types::IMAGE_LENGTH;

/// The address of the radio that is paired with every computer here.
pub(in crate::tm_d750) const PAIRED: &str = "00-11-22-33-44-55";

/// What the GPS receiver reports, once for each question for the sentences.
const POSITION: &str = "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47\r\n\
    $GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A\r\n";

/// One open connection to the simulated radio.
pub(in crate::tm_d750) struct Link {
    machine: Arc<Mutex<Machine>>,
    port: Port,
    /// What has come of a command line.
    line: Vec<u8>,
    replies: VecDeque<u8>,
    /// Whether the radio left the last request without an answer, or the port has
    /// gone away. The connection is broken then.
    broken: bool,
    is_closed: bool,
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
            self.replies.extend(machine.echo(data));
            return;
        }
        // Programming mode takes what comes at any port.
        let is_programmed = machine.is_programmed();
        if !machine.hands_on_from(port) {
            return;
        }
        if !is_programmed && machine.is_modem(port) {
            if data == [0xE0, 3, 0] && machine.fault != Some(Fault::SilentModem) {
                let version = machine.modem_version();
                let length = u8::try_from(version.len() + 4).unwrap_or(u8::MAX);
                self.replies.extend([0xE0, length, 0, 1]);
                self.replies.extend(version);
            }
            return;
        }
        if !is_programmed && machine.is_in_kiss_mode(port) {
            self.replies.extend(machine.take_frames(data));
            return;
        }
        if !is_programmed && machine.is_in_data_mode(port) {
            machine.take_data(data);
            return;
        }
        let answer = if is_programmed {
            machine.answer(data)
        } else {
            self.line.extend(data);
            if self.line.last() != Some(&b'\r') {
                return;
            }
            let line = std::mem::take(&mut self.line);
            if line == b"AE\r" && port == Interface::PanelUsb {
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

    /// Take the D-STAR data that the radio has received, if it has it here. When
    /// the port has gone away meanwhile, the connection is broken.
    fn take_received_data(&mut self) {
        let (port, departures) = self.port;
        let mut machine = lock(&self.machine);
        if !machine.is_in_data_mode(port) {
            return;
        }
        let has_gone = machine.departures(port) != departures;
        let received = if has_gone {
            Vec::new()
        } else {
            std::mem::take(&mut machine.data_received)
        };
        drop(machine);
        self.broken |= has_gone;
        self.replies.extend(received);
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

    /// Wait as long as the radio holds its answer back.
    async fn wait_for_answer(&self) {
        let held = lock(&self.machine).holds_back(self.port.0);
        if !held.is_zero() {
            pass(&self.machine, held).await;
        }
    }

    /// Let go of the port, unless that is done. Bluetooth is free after `later`.
    fn end(&mut self, later: Duration) {
        if std::mem::replace(&mut self.is_closed, true) {
            return;
        }
        let mut machine = lock(&self.machine);
        let port = self.port;
        machine.open.retain(|open| *open != port);
        if port.0 == Interface::Bluetooth {
            machine.bluetooth_ended = Some(machine.now + later);
        }
    }
}

impl Transport for Link {
    fn uses_bluetooth(&self) -> bool {
        self.port.0 == Interface::Bluetooth
    }

    fn write(&mut self, data: &[u8]) -> impl Future<Output = Result<(), TransportError>> + Send {
        let is_exit = data == [EXIT];
        let fault = lock(&self.machine).fault.filter(|_| is_exit);
        self.broken |= fault == Some(Fault::BreakOnExit);
        ready(if self.broken {
            Err(TransportError::Write(io::ErrorKind::BrokenPipe.into()))
        } else {
            if fault == Some(Fault::ExitLost) {
                self.broken = true;
            } else {
                self.send(data);
            }
            Ok(())
        })
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        // The answer takes a moment, so a call can go on beside its session.
        tokio::task::yield_now().await;
        self.take_received_data();
        let quiet = self.replies.is_empty() && !self.broken;
        if quiet || lock(&self.machine).has_given_up() {
            pending::<()>().await;
        }
        self.wait_for_answer().await;
        self.receive(buffer)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send {
        if self.is_closed {
            return ready(Ok(()));
        }
        self.end(Duration::ZERO);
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
        self.end(BLUETOOTH_IS_LET_GO);
    }
}

/// How [`Machine::heard`] calls a port.
const fn name(port: Interface) -> &'static str {
    match port {
        Interface::MainUnitUsb => "main unit",
        Interface::PanelUsb => "panel",
        Interface::Bluetooth => "bluetooth",
    }
}

/// The computer that the simulated radio is connected to. A clone has the same
/// radio.
#[derive(Clone)]
pub(in crate::tm_d750) struct Computer {
    machine: Arc<Mutex<Machine>>,
    pub(in crate::tm_d750) ports: Vec<SerialCandidate>,
    /// The other radios that are connected, each with its own ports.
    pub(in crate::tm_d750) others: Vec<Self>,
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
pub(in crate::tm_d750) fn port(path: &str, panel: bool) -> SerialCandidate {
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
    /// its memory, connected by its main unit and paired.
    pub(in crate::tm_d750) fn with(settings: &Settings) -> Self {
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
            modem_port: Interface::PanelUsb,
            data_port: None,
            hides_band_a: false,
            is_drive: false,
            has_bluetooth: false,
            // The memory answers these.
            readings: READINGS
                .into_iter()
                .filter(|(name, _)| !["BC", "BT", "DL"].contains(name))
                .chain([
                    ("AE", "AE A1234567,K01"),
                    ("DC 1", "DC 1,W1AW,D750"),
                    ("DS", "DS 1"),
                    ("GP", "GP 1,1"),
                    ("GS", "GS 1,0,0,0,1,0"),
                    ("MD 0", "MD 0,0"),
                    ("MD 1", "MD 1,1"),
                ])
                .collect(),
            tnc: (1, 0),
            kiss_port: Interface::MainUnitUsb,
            gps_port: Interface::MainUnitUsb,
            frame: None,
            data_sent: Vec::new(),
            refusals: 0,
            blocking: None,
            data_received: Vec::new(),
            panel_serial: "A1234567",
            unread: Vec::new(),
            fault: None,
            heard: Vec::new(),
            opens: 0,
            closes: 0,
            unreached: 0,
            new_name: None,
            open: Vec::new(),
            bluetooth_ended: None,
            clock: None,
            programming: None,
            now: Duration::ZERO,
            start: None,
            starts: 0,
        };
        machine.take_settings();
        Self {
            machine: Arc::new(Mutex::new(machine)),
            ports: vec![port("/dev/cu.usbmodem101", false)],
            others: Vec::new(),
        }
    }

    pub(in crate::tm_d750) fn machine(&self) -> MutexGuard<'_, Machine> {
        lock(&self.machine)
    }

    /// The ports of the first radio that are there now.
    fn listed(&self) -> Vec<SerialCandidate> {
        let as_listed = |port: &SerialCandidate| {
            let Some(interface) = port.interface() else {
                return Some(port.clone());
            };
            let name = self.machine().name_of(interface);
            self.machine().has(interface).then(|| SerialCandidate {
                path: name.unwrap_or(&port.path).to_owned(),
                ..port.clone()
            })
        };
        self.ports.iter().filter_map(as_listed).collect()
    }

    /// Open a port of the first radio.
    async fn open_own(&self, endpoint: &Endpoint) -> Result<Link, TransportError> {
        let refused = |kind: io::ErrorKind| TransportError::Open {
            path: endpoint.to_string(),
            source: kind.into(),
        };
        let is_there = match endpoint {
            Endpoint::Serial(port) => self.listed().contains(port),
            Endpoint::Bluetooth { address, .. } => address.as_str() == PAIRED,
        };
        let interface = endpoint.interface().filter(|_| is_there);
        let interface = interface.ok_or_else(|| refused(io::ErrorKind::NotFound))?;
        let port = (interface, self.machine().departures(interface));
        if self.machine().is_in_use(port) {
            return Err(match endpoint {
                // As the system does it: a port in use looks like one that is not there.
                Endpoint::Serial(_) => refused(io::ErrorKind::NotFound),
                Endpoint::Bluetooth { .. } => TransportError::BluetoothHelper {
                    context: "starting the helper".to_owned(),
                    source: io::ErrorKind::WouldBlock.into(),
                },
            });
        }
        if self.machine().fault == Some(Fault::PortForbidden) {
            return Err(refused(io::ErrorKind::PermissionDenied));
        }
        if interface == Interface::Bluetooth {
            let (time, is_reached) = self.machine().connecting();
            pass(&self.machine, time).await;
            if !is_reached {
                self.machine().unreached += 1;
                return Err(match endpoint {
                    Endpoint::Serial(_) => refused(io::ErrorKind::Other),
                    Endpoint::Bluetooth { .. } => {
                        TransportError::RfcommConnect(io::ErrorKind::HostUnreachable.into())
                    }
                });
            }
        }
        let mut machine = self.machine();
        machine.opens += 1;
        if machine.fault == Some(Fault::ReplacedAt(machine.opens)) {
            machine.replace();
        }
        machine.heard.push(format!("+ {}", name(interface)));
        machine.open.push(port);
        drop(machine);
        Ok(Link {
            machine: Arc::clone(&self.machine),
            port,
            line: Vec::new(),
            replies: VecDeque::new(),
            broken: false,
            is_closed: false,
        })
    }
}

fn lock(machine: &Mutex<Machine>) -> MutexGuard<'_, Machine> {
    machine.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Wait for `time`, which passes on the clock of the test, too.
async fn pass(machine: &Mutex<Machine>, time: Duration) {
    tokio::time::sleep(time).await;
    lock(machine).pass(time);
}

impl ControlHost for Computer {
    type Connection = Link;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        let others = self.others.iter().flat_map(Self::listed);
        Ok(self.listed().into_iter().chain(others).collect())
    }

    async fn open(
        &mut self,
        endpoint: &Endpoint,
        _baud: NonZeroU32,
    ) -> Result<Link, TransportError> {
        let is_there = |radio: &&Self| {
            let port = endpoint.serial();
            port.is_some_and(|port| radio.listed().contains(port))
        };
        let radio = self.others.iter().find(is_there).unwrap_or(self);
        radio.open_own(endpoint).await
    }

    fn now(&self) -> Duration {
        self.machine().now
    }

    async fn wait(&mut self, duration: Duration) {
        self.machine().now += duration;
        for other in &self.others {
            other.machine().now += duration;
        }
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
