//! A programming session in which messages are lost, or the connection breaks.

use std::io;
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kenwood_tmd750::protocol::mcp::{ACK, EXIT, READ, WRITE, regions};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::radio::readiness::{
    CloseFailure, ControlHost, ControlStage, await_settled, verify_readiness,
};
use kenwood_tmd750::tm_d750::Written;
use kenwood_tmd750::transport::{DEFAULT_BAUD, Endpoint, Interface, SerialCandidate};
use kenwood_tmd750::types::Address;
use kenwood_tmd750::{Radio, Setting, TmD750};
use kenwood_transport::{Transport, TransportError};

use super::{Findings, TestResult};

/// The page with the names of the channels 512 to 527.
const NAMES: u32 = 0x1_2000;

/// The first byte of the request for programming mode.
const ENTRY: u8 = b'0';

/// What is lost. The byte is the first one of a message to the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Loss {
    /// The message does not get to the radio.
    Message(u8),
    /// The radio gets the message, but its answer does not arrive.
    Answer(u8),
    /// The connection breaks before the message is written.
    ConnectionBefore(u8),
    /// The connection breaks with the message in it: it was written, and does not
    /// get to the radio.
    ConnectionWith(u8),
    /// The connection breaks when the radio has got the message.
    ConnectionAfter(u8),
}

impl Loss {
    const fn first_byte(self) -> u8 {
        match self {
            Self::Message(byte)
            | Self::Answer(byte)
            | Self::ConnectionBefore(byte)
            | Self::ConnectionWith(byte)
            | Self::ConnectionAfter(byte) => byte,
        }
    }
}

/// What a connection loses next. This is empty again when it has happened.
#[derive(Debug, Clone, Default)]
struct Next(Arc<Mutex<Option<Loss>>>);

impl Next {
    fn lock(&self) -> MutexGuard<'_, Option<Loss>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lose this next, and return its name. The loss before must have happened.
    fn lose(&self, loss: Loss, findings: &mut Findings) -> String {
        let before = self.lock().replace(loss);
        findings.holds(before.is_none(), format!("{before:?} did not happen"));
        format!("{loss:?}")
    }

    /// Take the loss that happens to this message.
    fn take_for(&self, message: &[u8]) -> Option<Loss> {
        self.lock()
            .take_if(|loss| message.starts_with(&[loss.first_byte()]))
    }
}

/// A connection that loses what its [`Next`] says.
#[derive(Debug)]
struct Lossy<T> {
    connection: T,
    next: Next,
    /// Whether everything that arrives is lost, until the next message goes out.
    is_deaf: bool,
    is_broken: bool,
}

impl<T> Lossy<T> {
    const fn new(connection: T, next: Next) -> Self {
        Self {
            connection,
            next,
            is_deaf: false,
            is_broken: false,
        }
    }
}

impl<T: Transport> Transport for Lossy<T> {
    fn uses_bluetooth(&self) -> bool {
        self.connection.uses_bluetooth()
    }

    fn uses_usb_serial(&self) -> bool {
        self.connection.uses_usb_serial()
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        let loss = self.next.take_for(data);
        self.is_deaf = matches!(loss, Some(Loss::Answer(_)));
        self.is_broken |= matches!(loss, Some(Loss::ConnectionBefore(_)));
        if self.is_broken {
            return Err(TransportError::Write(io::ErrorKind::BrokenPipe.into()));
        }
        self.is_broken = matches!(
            loss,
            Some(Loss::ConnectionWith(_) | Loss::ConnectionAfter(_))
        );
        if matches!(loss, Some(Loss::Message(_) | Loss::ConnectionWith(_))) {
            return Ok(());
        }
        self.connection.write(data).await
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        if self.is_broken {
            return Err(TransportError::Read(io::ErrorKind::BrokenPipe.into()));
        }
        loop {
            let length = self.connection.read(buf).await?;
            if length == 0 || !self.is_deaf {
                return Ok(length);
            }
        }
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.connection.close().await
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        self.connection.set_baud_rate(baud)
    }
}

/// A computer whose connection at one interface of the radio loses what its
/// [`Next`] says.
#[derive(Debug)]
struct LossyHost<H> {
    host: H,
    interface: Option<Interface>,
    next: Next,
}

impl<H: ControlHost + Send> ControlHost for LossyHost<H> {
    type Connection = Lossy<H::Connection>;

    fn enumerate(&mut self) -> Result<Vec<SerialCandidate>, TransportError> {
        self.host.enumerate()
    }

    async fn open(
        &mut self,
        endpoint: &Endpoint,
        baud: NonZeroU32,
    ) -> Result<Self::Connection, TransportError> {
        let next = if endpoint.interface() == self.interface {
            self.next.clone()
        } else {
            Next::default()
        };
        let connection = self.host.open(endpoint, baud).await?;
        Ok(Lossy::new(connection, next))
    }

    fn now(&self) -> Duration {
        self.host.now()
    }

    fn wait(&mut self, duration: Duration) -> impl Future<Output = ()> + Send {
        self.host.wait(duration)
    }

    fn close(
        &mut self,
        connection: Self::Connection,
    ) -> impl Future<Output = Result<(), CloseFailure>> + Send {
        self.host.close(connection.connection)
    }

    fn stage(&mut self, stage: ControlStage) {
        self.host.stage(stage);
    }
}

/// A connection that breaks costs one call. The radio leaves programming mode
/// at its other USB port, and the next call works although nobody has turned
/// it off and on.
///
/// This needs that port. Beep Volume (Menu 921) is another one afterwards.
pub(crate) async fn a_break_costs_one_call<H: ControlHost + Send>(
    host: H,
    endpoint: Endpoint,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let next = Next::default();
    let host = LossyHost {
        host,
        interface: endpoint.interface(),
        next: next.clone(),
    };
    let mut radio = TmD750::with_host(host, endpoint);
    let volume = Setting::BeepVolume;
    let mut held = radio.read_setting(volume).await?;
    for (number, loss) in [
        Loss::ConnectionBefore(READ),
        Loss::ConnectionBefore(ACK),
        Loss::ConnectionBefore(WRITE),
        Loss::ConnectionAfter(WRITE),
        Loss::ConnectionBefore(EXIT),
        Loss::ConnectionWith(EXIT),
        Loss::ConnectionAfter(EXIT),
    ]
    .into_iter()
    .enumerate()
    {
        let new = if held == "Level 3" {
            "Level 4"
        } else {
            "Level 3"
        };
        let what = next.lose(loss, findings);
        let backup = folder.join(format!("break-{number}.d750"));
        let changed = radio.change_settings(backup, [volume.to(new)?]).await;
        let (written, may_be_stuck, text) = match changed {
            Ok(report) => (Written::Everything, false, report.to_string()),
            Err(error) => (
                error.written(),
                error.needs_power_cycle(),
                error.to_string(),
            ),
        };
        let expected = match loss.first_byte() {
            WRITE => Written::Partly,
            EXIT => Written::Everything,
            _ => Written::Nothing,
        };
        let is_right = written == expected && !may_be_stuck;
        findings.holds(is_right, format!("{what}: {text}"));

        let now = radio.read_setting(volume).await?;
        let is_stored = loss.first_byte() == EXIT || loss == Loss::ConnectionAfter(WRITE);
        let holds = if is_stored { new } else { held.as_str() };
        findings.holds(now == holds, format!("{what}: the radio holds {now}"));
        held = now;
    }
    findings.holds(next.lock().is_none(), "the last loss did not happen");
    Ok(())
}

/// A session goes on when a message is lost on its way to the radio, or the
/// answer to it: at the entry, while it reads and writes a page, and at the
/// exit.
///
/// The names of the channels 512 to 527 are others meanwhile. The radio starts
/// again twice.
pub(crate) async fn a_session_survives_losses<H: ControlHost>(
    host: &mut H,
    endpoint: &Endpoint,
    findings: &mut Findings,
) -> TestResult {
    let cancelled = AtomicBool::new(false);
    for exit in [Loss::Message(EXIT), Loss::Answer(EXIT)] {
        if let Some(port) = endpoint.serial() {
            let settled = await_settled(host, port, &cancelled).await;
            findings.holds(settled.settled(), format!("the port: {settled:?}"));
        }
        let next = Next::default();
        let connection = host.open(endpoint, DEFAULT_BAUD).await?;
        let mut radio = Radio::new(Lossy::new(connection, next.clone()));
        let identity = radio.identify().await?;
        change_a_page(&mut radio, &next, exit, findings).await?;
        findings.holds(next.lock().is_none(), "the last loss did not happen");
        // The port can be gone already.
        let _closed = host.close(radio.into_transport().connection).await;

        let returned =
            verify_readiness(host, endpoint, DEFAULT_BAUD, &identity, None, &cancelled).await;
        findings.holds(returned.succeeded(), format!("{exit:?}: {returned:?}"));
    }
    Ok(())
}

/// Read the page [`NAMES`], change it twice and put it back, in a session that
/// ends with the loss `exit`.
async fn change_a_page<T: Transport>(
    radio: &mut Radio<Lossy<T>>,
    next: &Next,
    exit: Loss,
    findings: &mut Findings,
) -> TestResult {
    let page = regions::writable_page_for(Address::new(NAMES)?).ok_or("no such page")?;
    let _entry = next.lose(Loss::Answer(ENTRY), findings);
    let mut session = radio.enter_mcp().await?;
    let held = session.read_page(page).await?;
    for loss in [
        Loss::Message(READ),
        Loss::Answer(READ),
        Loss::Message(ACK),
        Loss::Answer(ACK),
    ] {
        let what = next.lose(loss, findings);
        findings.equal(what, session.read_page(page).await, &held);
    }

    let mut stored = held.clone();
    for (loss, new) in [
        (Loss::Message(WRITE), vec![b'X'; page.len()]),
        (Loss::Answer(WRITE), vec![b'Y'; page.len()]),
        (Loss::Answer(WRITE), held),
    ] {
        let what = next.lose(loss, findings);
        let change = PageReplacement::new(page, &stored, &new)?;
        let report = session
            .compare_exchange_pages(&[change], |_page| async { Ok(()) }, |_progress| async {})
            .await;
        let verified = report.map(|report| report.verified_pages);
        findings.equal(what, verified, &vec![page]);
        stored = new;
    }

    let what = next.lose(exit, findings);
    let _ended = findings.value(what, session.exit().await);
    Ok(())
}
