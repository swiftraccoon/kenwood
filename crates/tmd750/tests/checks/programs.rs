//! Two programs use the radio, each at a port of its own. In every check,
//! `radio` and `other` are two ports of the same radio.

use std::path::Path;
use std::time::Duration;

use kenwood_tmd750::radio::DEFAULT_TIMEOUT;
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::tm_d750::{Failure as CallFailure, Written};
use kenwood_tmd750::types::{
    CatMemoryChannelRecord, DvGatewayMode, Frequency, MemoryChannelAddress, SquelchLevel,
    StepCount, StepDirection, StepSize, TncMode, TncState,
};
use kenwood_tmd750::{Band, Error, Setting, StatusEvent, TmD750};
use kenwood_transport::Transport;
use mmdvm::probe::probe_version;
use tokio::time::{sleep, timeout};

use super::records::plain;
use super::steps::on;
use super::tasks::{interface, is_reported, prepare};
use super::tuning::fm;
use super::{Failure, Findings, TestResult};

/// The other one has the packets while this one sends commands, takes its port
/// back for commands, and sees what this one changes. Programming mode needs
/// its port, too.
pub(crate) async fn two_programs_use_the_radio<H: ControlHost, O: ControlHost>(
    radio: &mut TmD750<H>,
    other: &mut TmD750<O>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    // The report has nothing to undo when the radio holds that already.
    let port = Setting::KissInterface.to(interface(other)?.menu_value())?;
    let report = radio
        .change_settings(folder.join("two programs.d750"), [port.clone()])
        .await?;
    let _identity = other.wait_until_ready(Duration::from_secs(60)).await?;
    let mut commands = radio.connect().await?;
    prepare(&mut commands).await?;

    commands.start_kiss_on_other_port(Band::A).await?;
    let tnc = |mode| TncState {
        mode,
        data_band: Band::A,
    };
    let state = commands.get_tnc_mode().await;
    findings.equal("packets there", state, &tnc(TncMode::Kiss));
    let tuned = commands.tune(Band::A, &fm(145_500_000)?).await;
    let _record = findings.value("commands here", tuned);

    let mut live = other.watch().await?;
    let state = commands.get_tnc_mode().await;
    findings.equal("commands there", state, &tnc(TncMode::Off));
    let (band, to) = (Band::A, Frequency::new(146_940_000)?);
    let from = live.status().band(band).frequency();
    commands.set_frequency(band, to).await?;
    let expected = StatusEvent::Frequency { band, from, to };
    is_reported(&mut live, &expected, findings).await;
    commands.close().await?;

    let refused = radio
        .change_settings(folder.join("refused.d750"), [port])
        .await;
    let is_refused = refused.as_ref().is_err_and(|error| {
        matches!(error.failure(), CallFailure::OtherPortInUse { .. })
            && error.written() == Written::Nothing
    });
    findings.holds(is_refused, format!("both ports: {refused:?}"));
    live.stop().await.close().await?;
    let _undone = radio
        .change_settings(folder.join("one program.d750"), report.undo())
        .await?;
    Ok(())
}

/// Lines that the radio does not know.
const UNKNOWN: [&[u8]; 2] = [b"\0ID\r", b"XX\r"];

/// The radio has answered a line within this time, but for some seconds after a
/// start. Then an answer can take up to about a second.
const ANSWERED: Duration = Duration::from_millis(200);

/// What a port sends until it has been silent for the time [`ANSWERED`]. It can
/// take the time `first` to begin.
async fn received<T: Transport>(port: &mut T, first: Duration) -> Result<Vec<u8>, Failure> {
    let mut all = Vec::new();
    let mut buffer = [0; 64];
    let mut patience = first;
    while let Ok(length) = timeout(patience, port.read(&mut buffer)).await {
        let length = length?;
        if length == 0 {
            return Err("the connection has ended".into());
        }
        all.extend(buffer.iter().take(length));
        patience = ANSWERED;
    }
    Ok(all)
}

/// Let the other program send a line. After the time [`ANSWERED`], the `?` for
/// it waits for the next command here. Without a pause, it can come after that
/// was sent.
async fn disturb<T: Transport>(there: &mut T, line: &[u8], pause: Duration) -> TestResult {
    there.write(line).await?;
    sleep(pause).await;
    Ok(())
}

/// The `?` for a line that the radio does not know goes to the port that used a
/// known command last, where another program can take it for its own. A call of
/// the library there gets its own answer, and makes a step only once.
pub(crate) async fn a_line_of_another_program_changes_no_answer<H: ControlHost, O: ControlHost>(
    radio: &mut TmD750<H>,
    other: &mut TmD750<O>,
    findings: &mut Findings,
) -> TestResult {
    let mut there = other.connect().await?.into_transport();
    let mut here = radio.connect().await?.into_transport();
    for line in UNKNOWN {
        here.write(b"ID\r").await?;
        let identity = received(&mut here, DEFAULT_TIMEOUT).await?;
        there.write(line).await?;
        let answers = [
            identity,
            received(&mut here, DEFAULT_TIMEOUT).await?,
            received(&mut there, ANSWERED).await?,
        ];
        let is_right = answers.each_ref().map(Vec::as_slice) == [b"ID TM-D750\r", &b"?\r"[..], b""];
        let answers = answers.map(|answer| answer.escape_ascii().to_string());
        findings.holds(is_right, format!("{}: {answers:?}", line.escape_ascii()));
    }
    here.close().await?;

    let mut commands = radio.connect().await?;
    prepare(&mut commands).await?;
    let start = fm(145_000_000)?.step(StepSize::Hz5000);
    let level = SquelchLevel::new(9)?;
    let address = MemoryChannelAddress::regular(7)?;
    let record = CatMemoryChannelRecord::from_channel(plain(146_000_000)?, false);
    let pauses = |line| [(line, ANSWERED), (line, Duration::ZERO)];
    for (line, pause) in UNKNOWN.into_iter().flat_map(pauses) {
        let when = if pause.is_zero() {
            "right"
        } else {
            "some time"
        };
        let what = |call: &str| format!("{call} {when} after {}", line.escape_ascii());
        let _record = commands.tune(Band::A, &start).await?;
        disturb(&mut there, line, pause).await?;
        let frequency = commands.get_frequency(Band::A).await;
        findings.equal(what("reading"), frequency, &start.frequency);

        disturb(&mut there, line, pause).await?;
        let set = commands.set_squelch(Band::A, level).await;
        let _done = findings.value(what("setting"), set);
        let found = commands.get_squelch(Band::A).await;
        findings.equal(what("the setting"), found, &level);

        disturb(&mut there, line, pause).await?;
        let stored = commands.write_memory_channel(address, record.clone());
        findings.equal(what("storing a channel"), stored.await, &record);
        disturb(&mut there, line, pause).await?;
        let cleared = commands.clear_memory_channel(address).await;
        let _done = findings.value(what("clearing it"), cleared);
        let channel = commands.get_memory_channel(address).await;
        findings.equal(what("the channel"), channel, &None);

        disturb(&mut there, line, pause).await?;
        let above = on(start.frequency.as_hz() + 5_000)?;
        let stepped = commands
            .step(Band::A, StepDirection::Up, StepCount::ONE)
            .await;
        findings.equal(what("a step"), stepped, &above);
        let frequency = commands.get_frequency(Band::A).await;
        findings.equal(what("the frequency"), frequency, &above.frequency);
    }
    commands.close().await?;
    there.close().await?;
    Ok(())
}

/// The port of `other` becomes the modem of Terminal Mode. A program that looks
/// for a radio there learns that, and the modem goes on.
pub(crate) async fn the_port_of_a_modem_is_named<H: ControlHost, O: ControlHost>(
    radio: &mut TmD750<H>,
    other: &mut TmD750<O>,
    folder: &Path,
    findings: &mut Findings,
) -> TestResult {
    let (modem, started) = radio.start_terminal(folder.join("radio.d750")).await?;
    drop(modem);
    for attempt in 1..=2 {
        let refused = other.read_status().await;
        let is_named = refused.as_ref().is_err_and(|error| {
            matches!(error.failure(), CallFailure::Radio(Error::ModemOnThisPort))
        });
        findings.holds(is_named, format!("attempt {attempt}: {refused:?}"));

        let file = folder.join(format!("modem {attempt}.d750"));
        let (mut modem, again) = radio.start_terminal(file).await?;
        findings.holds(again.changed().is_empty(), &again);
        let version = probe_version(&mut modem, Duration::from_secs(2)).await;
        let description = version.map(|version| version.description().to_owned());
        let expected = "TM-D750 RTM1.00".to_owned();
        findings.equal(format!("attempt {attempt}"), description, &expected);
    }
    let _undone = radio
        .change_settings(folder.join("terminal.d750"), started.undo())
        .await?;
    let gateway = radio.read_status().await?.gateway();
    findings.holds(gateway == DvGatewayMode::Off, format!("{gateway:?}"));
    Ok(())
}
