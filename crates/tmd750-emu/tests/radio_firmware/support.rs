//! What the tests share: a radio, its memory, and a list of differences.

use std::fmt::{Debug, Display};
use std::sync::OnceLock;
use std::time::Duration;

use ax25_codec::Ax25Packet;
use kenwood_tmd750::memory::ChangedPage;
use kenwood_tmd750::radio::McpSession;
use kenwood_tmd750::types::Region;
use kenwood_tmd750::{
    Change, Configuration, McpCompareExchangeReport, PageReplacement, Radio, TmD750, regions,
};
use kenwood_transport::Transport;
use tmd750_emu::radio::{Connection, EmulatedHost, EmulatedRadio, Port};
use tmd750_fw::release::{FirmwareFile, FirmwareVersion, Part};

/// Why a test failed.
pub(crate) type Failure = Box<dyn std::error::Error + Send + Sync>;
/// What a test returns.
pub(crate) type TestResult = Result<(), Failure>;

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
pub(crate) async fn received(connection: &mut Connection) -> Result<Vec<u8>, Failure> {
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

/// The API with one call for each task, on a radio at a USB port.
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

/// What a test found. It goes through all its cases, so that one run shows
/// every difference.
#[derive(Debug, Default)]
pub(crate) struct Findings {
    checks: usize,
    differences: Vec<String>,
}

impl Findings {
    /// Check a condition.
    pub(crate) fn holds(&mut self, condition: bool, what: impl Display) {
        self.checks += 1;
        if !condition {
            self.differences.push(what.to_string());
        }
    }

    /// Check that a call succeeds, and take its result.
    pub(crate) fn value<T, E: Display>(
        &mut self,
        what: impl Display,
        result: Result<T, E>,
    ) -> Option<T> {
        self.checks += 1;
        result
            .inspect_err(|error| self.differences.push(format!("{what}: {error}")))
            .ok()
    }

    /// Check that a call succeeds with this result.
    pub(crate) fn equal<T: PartialEq + Debug, E: Display>(
        &mut self,
        what: impl Display,
        result: Result<T, E>,
        expected: &T,
    ) {
        if let Some(value) = self.value(&what, result)
            && value != *expected
        {
            self.differences
                .push(format!("{what}: {value:?} instead of {expected:?}"));
        }
    }

    /// Check that the radio refuses something.
    pub(crate) fn refused<T: Debug, E>(&mut self, what: impl Display, result: Result<T, E>) {
        self.checks += 1;
        if let Ok(value) = result {
            self.differences
                .push(format!("{what}: {value:?} instead of a refusal"));
        }
    }

    /// Fail when there are differences, or when nothing was checked.
    pub(crate) fn conclude(self) -> TestResult {
        assert!(
            self.differences.is_empty(),
            "{} of {} checks differ:\n{}",
            self.differences.len(),
            self.checks,
            self.differences.join("\n")
        );
        if self.checks == 0 {
            return Err("nothing was checked".into());
        }
        Ok(())
    }
}
