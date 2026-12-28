//! What the tests share: a radio and its memory.

use std::convert::Infallible;
use std::io;
use std::sync::OnceLock;
use std::time::Duration;

use ax25_codec::Ax25Packet;
use kenwood_tmd750::memory::ChangedPage;
use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::radio::programming::{McpCompareExchangeReport, McpSession, PageReplacement};
use kenwood_tmd750::transport::Endpoint;
use kenwood_tmd750::types::Region;
use kenwood_tmd750::{Change, Configuration, Radio, TmD750};
use kenwood_transport::{Transport, TransportError};
use nmea_codec::RawSentence;
use tmd750_emu::radio::{Connection, EmulatedHost, EmulatedRadio, Port};
use tmd750_fw::release::{FirmwareFile, FirmwareVersion, Part};

pub(crate) use crate::checks::{Failure, Findings, TestResult};

/// The firmware of the main unit, read once for all tests.
fn image() -> Result<&'static [u8], Failure> {
    static IMAGE: OnceLock<Result<Vec<u8>, String>> = OnceLock::new();
    let image = IMAGE.get_or_init(|| read_image().map_err(|error| error.to_string()));
    image.as_deref().map_err(|error| error.as_str().into())
}

fn read_image() -> Result<Vec<u8>, Failure> {
    let (path, expected) = match (
        std::env::var_os("TMD750_V102_RELEASE"),
        std::env::var_os("TMD750_V103_DECK"),
    ) {
        (Some(path), None) => (path, FirmwareVersion::V102),
        (None, Some(path)) => (path, FirmwareVersion::V103),
        _ => return Err("set exactly one of TMD750_V102_RELEASE and TMD750_V103_DECK".into()),
    };
    let file = FirmwareFile::open(path)?;
    if file.version() != Some(expected) {
        return Err(format!("expected {expected}, found {:?}", file.version()).into());
    }
    Ok(file.read_part(Part::Deck)?)
}

/// Switch on a factory-new radio.
pub(crate) fn switch_on() -> Result<EmulatedRadio, Failure> {
    Ok(EmulatedRadio::power_on(image()?)?)
}

/// Switch a radio off and on again.
pub(crate) fn switch_off_and_on(emulated: EmulatedRadio) -> Result<EmulatedRadio, Failure> {
    Ok(EmulatedRadio::power_on_with(
        image()?,
        emulated.power_off()?,
    )?)
}

/// What a port sends within a fifth of a second.
pub(crate) async fn received<T: Transport>(connection: &mut T) -> Result<Vec<u8>, Failure> {
    let mut all = Vec::new();
    let mut buffer = [0; 256];
    while let Ok(length) =
        tokio::time::timeout(Duration::from_millis(200), connection.read(&mut buffer)).await
    {
        all.extend(buffer.iter().take(length?));
    }
    Ok(all)
}

/// A packet with this information, as it goes over the air.
pub(crate) fn packet(information: impl Into<Vec<u8>>) -> Result<Vec<u8>, Failure> {
    let mut text = b"W1AW-7>APK005,W1ABC-1*,WIDE2-1:".to_vec();
    text.extend(information.into());
    Ok(Ax25Packet::from_text(&text)?.to_bytes())
}

/// The emulated radio, for a connection over Bluetooth. It has no address, so
/// any is right.
pub(crate) fn paired() -> Result<Endpoint, Failure> {
    Ok(Endpoint::Bluetooth {
        address: "00:11:22:33:44:55".parse()?,
        channel: None,
    })
}

/// A port of a radio that has a serial number, by which [`TmD750`] knows that
/// two ports are of the same radio. The emulated radio has none, so this
/// answers for it.
#[derive(Debug)]
pub(crate) struct Numbered {
    port: Connection,
    /// What was not read of the answer.
    answer: &'static [u8],
}

impl Numbered {
    pub(crate) const fn new(port: Connection) -> Self {
        Self { port, answer: b"" }
    }
}

impl Transport for Numbered {
    fn uses_bluetooth(&self) -> bool {
        self.port.uses_bluetooth()
    }

    fn uses_usb_serial(&self) -> bool {
        self.port.uses_usb_serial()
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if data == b"AE\r" {
            self.answer = b"AE A1234567,K01\r";
            return Ok(());
        }
        self.port.write(data).await
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        if self.answer.is_empty() {
            return self.port.read(buf).await;
        }
        io::Read::read(&mut self.answer, buf).map_err(TransportError::Read)
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.port.close().await
    }
}

/// A GPS receiver that sends its data once a second, without end.
pub(crate) async fn gps_receiver(emulated: &EmulatedRadio) -> Result<Infallible, Failure> {
    loop {
        for body in [
            "GNGGA,120000.000,4807.0380,N,01131.0000,E,1,08,0.9,545.4,M,46.9,M,,",
            "GNRMC,120000.000,A,4807.0380,N,01131.0000,E,022.4,084.4,010126,,,A",
        ] {
            emulated.receive_gps_sentence(RawSentence::new(body)?.as_str())?;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// The API with one call for each task, at the USB port of the panel.
pub(crate) async fn find_radio(emulated: &EmulatedRadio) -> Result<TmD750<EmulatedHost>, Failure> {
    // The port appears when the radio has started.
    drop(emulated.connect(Port::PanelUsb).await?);
    Ok(TmD750::find_with(emulated.host())?)
}

/// Change settings of a radio, which starts again after that.
pub(crate) async fn change_settings(
    emulated: &EmulatedRadio,
    changes: impl IntoIterator<Item = Change>,
) -> TestResult {
    let files = tempfile::tempdir()?;
    let mut radio = find_radio(emulated).await?;
    let _report = radio
        .change_settings(files.path().join("before.d750"), changes)
        .await?;
    Ok(())
}

/// Open a port of a radio, and let the library identify it.
pub(crate) async fn connect(
    emulated: &EmulatedRadio,
    port: Port,
) -> Result<Radio<Connection>, Failure> {
    let mut radio = Radio::new(emulated.connect(port).await?);
    let identity = radio.identify().await?;
    assert!(
        identity.is_write_target(),
        "the library cannot write to {identity}"
    );
    Ok(radio)
}

/// A factory-new radio at its USB port.
pub(crate) async fn new_radio() -> Result<Radio<Connection>, Failure> {
    connect(&switch_on()?, Port::PanelUsb).await
}

/// From the end of a programming session until the ports have vanished.
pub(crate) const PORTS_VANISH: Duration = Duration::from_secs(1);

/// What the library reads and writes, pictures left out.
pub(crate) fn stored_regions() -> Vec<Region> {
    let standard = regions::menu_regions();
    standard
        .into_iter()
        .chain(regions::POSITION_MEMORY)
        .collect()
}

/// Read the memory in a programming session of its own.
pub(crate) async fn read_memory(emulated: &EmulatedRadio) -> Result<Configuration, Failure> {
    let mut radio = connect(emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let memory = session
        .read_regions(&stored_regions(), |_progress| async {})
        .await?;
    session.exit().await?;
    drop(radio);
    tokio::time::sleep(PORTS_VANISH).await;
    Ok(memory)
}

/// Write pages in a session. A new radio has nothing that has to be saved
/// before.
pub(crate) async fn write<T: Transport>(
    session: &mut McpSession<'_, T>,
    pages: &[PageReplacement],
) -> Result<McpCompareExchangeReport, kenwood_tmd750::Error> {
    session
        .compare_exchange_pages(pages, |_page| async { Ok(()) }, |_progress| async {})
        .await
}

/// Write pages in a programming session of its own, and read the memory after
/// the radio has started again.
pub(crate) async fn write_memory(
    emulated: &EmulatedRadio,
    pages: &[PageReplacement],
) -> Result<Configuration, Failure> {
    let mut radio = connect(emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let _report = write(&mut session, pages).await?;
    session.exit().await?;
    drop(radio);
    tokio::time::sleep(PORTS_VANISH).await;
    read_memory(emulated).await
}

/// The bytes that are not as expected, a text for each.
pub(crate) fn differences(
    expected: &Configuration,
    found: &Configuration,
) -> Result<Vec<String>, Failure> {
    let difference = expected.diff(found)?;
    let bytes = difference.pages().iter().flat_map(ChangedPage::changes);
    Ok(bytes
        .map(|byte| {
            let address = byte.address().as_u32();
            format!(
                "{address:x}: {:02x} not {:02x}",
                byte.after(),
                byte.before()
            )
        })
        .collect())
}

/// Makes a test of each check, on a radio of its own.
macro_rules! run_on {
    ($radio:expr => $module:ident::{ $($check:ident),+ $(,)? }) => { $(
        #[tokio::test(start_paused = true)]
        #[ignore = "requires a TM-D750 deck image"]
        async fn $check() -> $crate::support::TestResult {
            let mut radio = $radio.await?;
            let mut findings = $crate::support::Findings::default();
            $module::$check(&mut radio, &mut findings).await?;
            findings.conclude()
        }
    )+ };
}
pub(crate) use run_on;
