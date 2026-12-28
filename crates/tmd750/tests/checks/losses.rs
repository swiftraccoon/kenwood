//! A programming session in which messages are lost.

use std::num::NonZeroU32;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use kenwood_tmd750::Radio;
use kenwood_tmd750::protocol::mcp::{ACK, EXIT, READ, WRITE, regions};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::radio::readiness::{ControlHost, await_settled, verify_readiness};
use kenwood_tmd750::transport::{DEFAULT_BAUD, Endpoint};
use kenwood_tmd750::types::Address;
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
        self.lock().take_if(|loss| {
            let (Loss::Message(start) | Loss::Answer(start)) = *loss;
            message.starts_with(&[start])
        })
    }
}

/// A connection that loses what its [`Next`] says.
#[derive(Debug)]
struct Lossy<T> {
    connection: T,
    next: Next,
    /// Whether everything that arrives is lost, until the next message goes out.
    is_deaf: bool,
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
        if matches!(loss, Some(Loss::Message(_))) {
            return Ok(());
        }
        self.connection.write(data).await
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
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
        let mut radio = Radio::new(Lossy {
            connection: host.open(endpoint, DEFAULT_BAUD).await?,
            next: next.clone(),
            is_deaf: false,
        });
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
