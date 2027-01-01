//! The radio as the modem of a D-STAR station: [`TmD750::run_terminal`] with
//! the crate `dstar-station`, and a reflector on this computer.

use std::net::{Ipv4Addr, SocketAddr};
use std::thread;
use std::time::{Duration, Instant};

use dstar_gateway::tokio_shell::{AsyncSession, Connector, LinkTarget, fresh_stream_id};
use dstar_gateway_core::slowdata::filler;
use dstar_gateway_core::{
    AMBE_SILENCE, Callsign, ClientProtocol, DstarHeader, Event, FrameSequence, Module,
    ProtocolKind, SlowDataBlock, SlowDataTextMessage, StreamId, Suffix, VoiceEndReason, VoiceFrame,
};
use dstar_gateway_server::{
    AllowAllAuthorizer, FrameRate, Reflector as Server, ReflectorConfig, ShutdownHandle,
};
use dstar_station::{DialedCommand, DstarStation, Reflector, StationConfig, StationEvent};
use kenwood_tmd750::error::ProtocolError;
use kenwood_tmd750::memory::gateway_destination::{GatewayDestination, GatewayDestinations};
use kenwood_tmd750::memory::rx_history::RxHistory;
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::tm_d750::RunError;
use kenwood_tmd750::types::{DvGatewayMode, TncMode};
use kenwood_tmd750::{Band, Error, Profile, Radio, Setting, TmD750};
use kenwood_transport::{StreamAdapter, Transport};
use mmdvm::dstar::{DstarEvent, DstarModem, DstarModemConfig};
use mmdvm::probe::probe_diagnostics;
use mmdvm::{AsyncModem, DstarConfiguration};
use tokio::net::UdpSocket;
use tokio::time::{sleep, timeout};

use super::aprs_settings::Vehicle;
use super::bluetooth::{Cable, Paired};
use super::lists;
use super::one_call::BothPorts;
use super::support::{
    Failure, Findings, TestResult, change_settings, differences, read_memory, switch_off_and_on,
    switch_on,
};
use crate::checks::dstar as checks;

/// How long a test waits for one thing, by the clock of the radio.
const PATIENCE: Duration = Duration::from_secs(120);
/// How long a test may take, by the clock of this computer.
const LIMIT: Duration = Duration::from_secs(600);
/// How long one voice frame lasts.
const FRAME: Duration = Duration::from_millis(20);
const REFLECTOR: &str = "XRF000";

/// Run a test, but not longer than [`LIMIT`].
///
/// The clock of a test stands still while something works and otherwise jumps
/// to the next time that something waits for. So no time limit of the test ends
/// one that hangs, and a packet between two sockets of this computer comes too
/// late. Here the clock goes on in steps that take some real time.
pub(crate) async fn in_time(test: impl Future<Output = TestResult>) -> TestResult {
    let began = Instant::now();
    let pace = tokio::spawn(async move {
        while began.elapsed() < LIMIT {
            sleep(Duration::from_millis(1)).await;
            thread::sleep(Duration::from_micros(100));
        }
    });
    tokio::select! {
        done = test => done,
        _ended = pace => Err(format!("this takes more than {LIMIT:?}").into()),
    }
}

/// A reflector on this computer. Each of its modules takes two stations.
struct Network {
    address: SocketAddr,
    shutdown: ShutdownHandle,
}

impl Network {
    async fn start() -> Result<Self, Failure> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = socket.local_addr()?;
        let config = ReflectorConfig::builder()
            .callsign(REFLECTOR.parse()?)
            .modules([Module::A, Module::B])
            .bind(address)
            .disable(ProtocolKind::DPlus)
            .disable(ProtocolKind::Dcs)
            .max_clients_per_module(2)
            // These follow the real clock, and not that of the test.
            .keepalive_interval(Duration::from_millis(100))
            .keepalive_inactivity_timeout(Duration::from_secs(3_600))
            .tx_rate_limit_frames_per_sec(FrameRate::new(100_000.0)?)
            .build()?;
        let server =
            Server::new(config, AllowAllAuthorizer).with_socket(ProtocolKind::DExtra, socket);
        let shutdown = server.shutdown_handle();
        let _running = tokio::spawn(server.run());
        Ok(Self { address, shutdown })
    }

    /// Module A, for the module B of a station.
    fn module(&self) -> Result<Reflector, Failure> {
        let module: Reflector = format!("B:{REFLECTOR}A").parse()?;
        Ok(module.at(self.address.to_string().parse()?))
    }

    /// Link another station to module A.
    async fn link(&self, callsign: &str) -> Result<Person, Failure> {
        let target = LinkTarget {
            protocol: ClientProtocol::DExtra,
            endpoint: self.address.to_string().parse()?,
            callsign: callsign.parse()?,
            local_module: Module::B,
            reflector_module: Module::A,
        };
        let header = DstarHeader::for_relay(
            target.routing(REFLECTOR.parse()?),
            target.callsign.into(),
            Suffix::from_wire_bytes(*b"TEST"),
        );
        let session = Connector::new().connect(&target).await?.session;
        Ok(Person { session, header })
    }
}

/// Somebody else on module A.
struct Person {
    session: AsyncSession,
    /// The header of a call.
    header: DstarHeader,
}

impl Person {
    /// Begin a call, and talk for this many frames.
    async fn talk(&mut self, frames: usize) -> Result<(StreamId, FrameSequence), Failure> {
        let stream = fresh_stream_id();
        self.session.send_header(self.header, stream).await?;
        let mut number = FrameSequence::ZERO;
        for _ in 0..frames {
            sleep(FRAME).await;
            let frame = frame(number);
            self.session.send_voice(stream, number, frame).await?;
            number = number.next();
        }
        Ok((stream, number))
    }

    async fn end(&mut self, (stream, number): (StreamId, FrameSequence)) -> TestResult {
        Ok(self.session.send_eot(stream, number).await?)
    }

    /// The next call that comes from the reflector: its header, its frames, and
    /// how it ends.
    async fn hears(&mut self) -> Result<(DstarHeader, Vec<VoiceFrame>, VoiceEndReason), Failure> {
        let call = async {
            let mut begun = Err("no header");
            let mut frames = Vec::new();
            loop {
                match self.session.next_event().await.ok_or("no link")? {
                    Event::VoiceStart { header, .. } => begun = Ok(header),
                    Event::VoiceFrame { frame, .. } => frames.push(frame),
                    Event::VoiceEnd { reason, .. } => return Ok((begun?, frames, reason)),
                    _ => {}
                }
            }
        };
        timeout(PATIENCE, call).await?
    }
}

/// Silence without slow data.
const fn silence(number: FrameSequence) -> VoiceFrame {
    VoiceFrame {
        ambe: AMBE_SILENCE,
        slow_data: filler(number),
    }
}

/// Silence, and a part of the text `HELLO FROM W1AW`.
fn frame(number: FrameSequence) -> VoiceFrame {
    let text = SlowDataTextMessage::from_wire_bytes(*b"HELLO FROM W1AW     ");
    let parts = text.blocks().map(SlowDataBlock::fragments);
    let index = usize::from(number.get()).checked_sub(1);
    let part = index.and_then(|index| parts.as_flattened().get(index));
    let mut frame = silence(number);
    if let Some(part) = part {
        frame.slow_data = *part;
    }
    frame
}

/// A station of N0CALL that is linked to module A.
async fn linked(network: &Network) -> Result<DstarStation, Failure> {
    let station = DstarStation::new(StationConfig::new("N0CALL".parse()?));
    station.link(&network.module()?).await?;
    Ok(station)
}

async fn next(station: &DstarStation) -> Result<StationEvent, Failure> {
    Ok(timeout(PATIENCE, station.next_event()).await??)
}

/// Check that the station tells this next.
async fn tells(station: &DstarStation, sentences: &[&str]) -> TestResult {
    for sentence in sentences {
        let event = next(station).await?;
        assert_eq!(event.to_string(), *sentence, "{event:?}");
    }
    Ok(())
}

/// Wait until the radio reports band A as busy, or as no longer busy.
async fn band_a_is<T: Transport>(busy: bool, commands: &mut Radio<T>) -> TestResult {
    let change = async {
        while commands.get_busy(Band::A).await? != busy {
            sleep(FRAME).await;
        }
        Ok(())
    };
    timeout(PATIENCE, change).await?
}

/// The stations that the radio lists as received, each with its last text.
async fn listed<H: ControlHost>(radio: &mut TmD750<H>) -> Result<Vec<String>, Failure> {
    let calls = RxHistory::read(&radio.read_memory(&RxHistory::regions()).await?)?;
    let lines = calls
        .iter()
        .map(|call| format!("{}: {}", call.my_callsign(), call.message()));
    Ok(lines.collect())
}

/// Menu 600, with the position in both forms that a D-STAR radio can send.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn calls_are_listed_with_their_positions() -> TestResult {
    let test = async {
        let files = tempfile::tempdir()?;
        let mut radio = BothPorts::main_unit_of(&switch_on()?).await?;
        let mut findings = Findings::default();
        checks::calls_are_listed_with_their_positions(&mut radio, files.path(), &mut findings)
            .await?;
        findings.conclude()
    };
    in_time(Box::pin(test)).await
}

/// The link is made before the radio starts again, and lasts.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_call_on_a_reflector_is_heard_on_the_radio() -> TestResult {
    let test = async {
        let files = tempfile::tempdir()?;
        let emulated = switch_on()?;
        let before = read_memory(&emulated).await?;
        let mut radio = BothPorts::main_unit_of(&emulated).await?;
        let network = Network::start().await?;
        let mut w1aw = network.link("W1AW").await?;
        let station = linked(&network).await?;

        let stop = radio.stop_handle();
        let run = radio.run_terminal(files.path().join("before.d750"), async |terminal| {
            assert!(terminal.lacks_callsign, "Menu 651 of a new radio");
            station.attach(terminal.modem).await?;
            assert!(network.link("K1ZZ").await.is_err(), "both places are taken");
            let mut commands = terminal.radio.connect().await?;
            let sent = commands.transmit_for(Band::A, FRAME).await;
            assert!(
                matches!(
                    sent,
                    Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
                ),
                "without a callsign: {sent:?}"
            );
            band_a_is(false, &mut commands).await?;
            let call = w1aw.talk(60).await?;
            band_a_is(true, &mut commands).await?;
            w1aw.end(call).await?;
            let sentences = [
                "W1AW/TEST talks.",
                "W1AW/TEST sends the text: HELLO FROM W1AW",
                "W1AW/TEST ended after 1.2 seconds.",
            ];
            tells(&station, &sentences).await?;
            band_a_is(false, &mut commands).await?;

            let _call = w1aw.talk(20).await?;
            band_a_is(true, &mut commands).await?;
            stop.stop();
            // The program ends here, in the middle of a call.
            std::future::pending().await
        });
        run.await?;
        station.stop().await;
        let _its_place_is_free = network.link("K1ZZ").await?;
        assert_eq!(radio.read_status().await?.gateway(), DvGatewayMode::Off);
        let listed = listed(&mut radio).await?;
        assert_eq!(listed, ["W1AW: HELLO FROM W1AW"], "the call");
        drop(radio);
        let differences = differences(&before, &read_memory(&emulated).await?)?;
        assert_eq!(differences, Vec::<String>::new(), "the rest is as before");
        Ok(())
    };
    in_time(Box::pin(test)).await
}

/// The main unit gets silence in place of what the microphone hears.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_call_of_the_radio_reaches_the_reflector() -> TestResult {
    let test = async {
        let files = tempfile::tempdir()?;
        let emulated = switch_on()?;
        let callsign = Setting::DvGatewayMyCallsign1.to("K1ZZ")?;
        change_settings(&emulated, [callsign]).await?;
        let mut radio = BothPorts::main_unit_of(&emulated).await?;
        let network = Network::start().await?;
        let mut w1aw = network.link("W1AW").await?;
        let station = linked(&network).await?;

        let run = radio.run_terminal(files.path().join("before.d750"), async |terminal| {
            assert!(!terminal.lacks_callsign, "Menu 651 has one");
            station.attach(terminal.modem).await?;
            let mut commands = terminal.radio.connect().await?;
            let (sent, heard) = tokio::join!(
                commands.transmit_for(Band::A, Duration::from_secs(1)),
                w1aw.hears()
            );
            sent?;
            let (header, frames, reason) = heard?;
            let expected = DstarHeader {
                my_call: Callsign::from_wire_bytes(*b"K1ZZ    "),
                my_suffix: Suffix::EMPTY,
                rpt1: Callsign::from_wire_bytes(*b"N0CALL B"),
                ..w1aw.header
            };
            assert_eq!(header, expected, "to everybody on the module");
            let mut number = FrameSequence::ZERO;
            for frame in &frames {
                assert_eq!(*frame, silence(number), "frame {number}");
                number = number.next();
            }
            assert!((45..=50).contains(&frames.len()), "{} frames", frames.len());
            assert_eq!(reason, VoiceEndReason::Eot, "a clean end");
            let lasted = FRAME.saturating_mul(u32::try_from(frames.len())?);
            let ended = format!("K1ZZ ended after {:.1} seconds.", lasted.as_secs_f64());
            tells(&station, &["The radio talks as K1ZZ.", &ended]).await
        });
        run.await?;
        assert_eq!(radio.read_status().await?.gateway(), DvGatewayMode::Off);
        Ok(())
    };
    in_time(Box::pin(test)).await
}

/// The first command is dialed at the radio, and the others are followed as if
/// they had been. Each answer is a short call. The radio lists a station with
/// the text of its last call.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_command_dialed_at_the_radio_is_followed_and_answered() -> TestResult {
    let test = async {
        let files = tempfile::tempdir()?;
        let emulated = switch_on()?;
        let callsign = Setting::DvGatewayMyCallsign1.to("K1ZZ")?;
        change_settings(&emulated, [callsign]).await?;
        let before = read_memory(&emulated).await?;
        let _dialed = lists::write(&emulated, &before, |memory| {
            let mut destinations = GatewayDestinations::read(memory, Profile::PmOff)?;
            destinations.set_reflector_terminal(&"XRF000B".parse()?);
            Ok::<_, Failure>(destinations.store(memory)?)
        })
        .await?;
        let mut radio = BothPorts::main_unit_of(&emulated).await?;
        let network = Network::start().await?;
        let station = linked(&network).await?;

        let run = radio.run_terminal(files.path().join("before.d750"), async |terminal| {
            station.attach(terminal.modem).await?;
            let mut commands = terminal.radio.connect().await?;
            commands.transmit_for(Band::A, FRAME * 10).await?;
            let event = next(&station).await?;
            let StationEvent::Dialed(command) = event else {
                return Err(format!("this is no command: {event}").into());
            };
            for (command, state) in [
                (command, "Linked to XRF000B."),
                (DialedCommand::AskState, "Linked to XRF000B."),
                (DialedCommand::LinkOwn, "Linked to B:XRF000A."),
                (DialedCommand::Unlink, "No reflector is linked."),
            ] {
                let followed = station.follow(&command).await?;
                assert_eq!(followed.to_string(), state, "{command}");
                band_a_is(true, &mut commands).await?;
                band_a_is(false, &mut commands).await?;
            }
            Ok(())
        });
        run.await?;
        let listed = listed(&mut radio).await?;
        assert_eq!(listed, ["N0CALL: No reflector linked"], "the last answer");
        Ok(())
    };
    in_time(Box::pin(test)).await
}

/// A program stores the destination of each profile, and the station hears what
/// PTT calls then.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn ptt_calls_the_stored_destination() -> TestResult {
    let test = async {
        let files = tempfile::tempdir()?;
        let mut radio = BothPorts::main_unit_of(&switch_on()?).await?;
        for (profile, destination, told) in [
            (
                Profile::PmOff,
                "REF030C".parse()?,
                "The radio asks for a link to REF030C.",
            ),
            (
                Profile::Pm1,
                GatewayDestination::Unlink,
                "The radio asks to end the link.",
            ),
            (
                Profile::Pm2,
                GatewayDestination::EchoTest,
                "The radio talks as K1ZZ to the echo, which repeats it.",
            ),
            (
                Profile::Pm3,
                GatewayDestination::ReflectorInfo,
                "The radio asks what is linked.",
            ),
            (
                Profile::Pm4,
                GatewayDestination::Callsign("W1AW".parse()?),
                "The radio calls W1AW as K1ZZ. Only calls to CQCQCQ go to the reflector.",
            ),
            (
                Profile::Pm5,
                GatewayDestination::UseReflector,
                "The radio talks as K1ZZ. No reflector is linked, so nobody hears it.",
            ),
        ] {
            let backup = |name: &str| files.path().join(format!("{name}-{profile}.d750"));
            let _report = radio
                .change_memory(backup("destination"), move |memory| {
                    memory.change_settings([
                        Setting::ActiveProfile.to(profile)?,
                        Setting::DvGatewayMyCallsign1
                            .to("K1ZZ")?
                            .in_profile(profile),
                    ])?;
                    let mut destinations = GatewayDestinations::read(memory, profile)?;
                    destinations.set_reflector_terminal(&destination);
                    Ok(destinations.store(memory)?)
                })
                .await?;
            let station = DstarStation::new(StationConfig::new("N0CALL".parse()?));
            let run = radio.run_terminal(backup("terminal"), async |terminal| {
                station.attach(terminal.modem).await?;
                let mut commands = terminal.radio.connect().await?;
                commands.transmit_for(Band::A, FRAME * 10).await?;
                let event = next(&station).await?;
                assert_eq!(event.to_string(), told, "{profile}: {event:?}");
                Ok(())
            });
            run.await?;
        }
        Ok(())
    };
    in_time(Box::pin(test)).await
}

/// The radio stays the modem when the link is lost. An error of the program
/// sets it back.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_lost_link_can_be_made_again() -> TestResult {
    let test = async {
        let files = tempfile::tempdir()?;
        let mut radio = BothPorts::main_unit_of(&switch_on()?).await?;
        let network = Network::start().await?;
        let station = linked(&network).await?;
        let run = radio.run_terminal(files.path().join("before.d750"), async |terminal| {
            station.attach(terminal.modem).await?;
            network.shutdown.shutdown();
            let lost = "The link to B:XRF000A has ended: nothing came from the reflector for too \
                        long.";
            tells(&station, &[lost]).await?;

            let network = Network::start().await?;
            let mut w1aw = network.link("W1AW").await?;
            station.link(&network.module()?).await?;
            let mut commands = terminal.radio.connect().await?;
            let _call = w1aw.talk(20).await?;
            band_a_is(true, &mut commands).await?;
            Err("the program has failed".into())
        });
        let ended = run.await;
        assert!(matches!(&ended, Err(RunError::Program(_))), "{ended:?}");
        assert_eq!(radio.read_status().await?.gateway(), DvGatewayMode::Off);
        Ok(())
    };
    in_time(Box::pin(test)).await
}

/// Terminal Mode stays on in a radio that is switched off, and the next run
/// finds it on.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_radio_that_is_switched_off_keeps_the_mode() -> TestResult {
    let test = async {
        let files = tempfile::tempdir()?;
        let emulated = switch_on()?;
        let mut radio = BothPorts::main_unit_of(&emulated).await?;
        let network = Network::start().await?;
        let station = linked(&network).await?;
        let mut again = None;
        let run = radio.run_terminal(files.path().join("before.d750"), async |terminal| {
            station.attach(terminal.modem).await?;
            again = Some(switch_off_and_on(emulated)?);
            Err(next(&station).await.map_or_else(
                |failed| failed,
                |event| format!("the modem has failed, and not: {event}").into(),
            ))
        });
        let error = run.await.err().ok_or("the radio was switched off")?;
        let text = error.to_string();
        assert!(
            matches!(
                &error,
                RunError::NotPutBack {
                    before: Some(_),
                    ..
                }
            ),
            "{text}"
        );
        assert!(text.starts_with("the modem failed: "), "{text}");
        let advice = "set these at the radio: Menu 650 DV Gateway Mode in PM Off: Off";
        assert!(text.ends_with(advice), "{text}");
        drop(radio);

        let mut radio = BothPorts::main_unit_of(&again.ok_or("the radio is on again")?).await?;
        let run = radio.run_terminal(files.path().join("again.d750"), async |mut terminal| {
            assert_eq!(terminal.report.changed(), [], "it is a modem already");
            is_the_modem(&mut terminal.modem).await
        });
        run.await?;
        let gateway = radio.read_status().await?.gateway();
        assert_eq!(gateway, DvGatewayMode::Terminal, "it stays one");
        Ok(())
    };
    in_time(Box::pin(test)).await
}

/// Check what the modem of the radio says it is.
async fn is_the_modem(modem: &mut impl Transport) -> TestResult {
    let answer = probe_diagnostics(modem, Duration::from_secs(2)).await?;
    let version = &answer.version;
    assert_eq!(version.description(), "TM-D750 RTM1.00", "{version:?}");
    assert_eq!(version.protocol().get(), 1, "{version:?}");
    let status = answer.status?;
    assert_eq!(status.mode.to_string(), "D-STAR", "{status:?}");
    assert_eq!(status.dstar_space, 127, "it has room for that many frames");
    Ok(())
}

/// Make the radio a modem, ask what it is, and set the radio back.
async fn probe<H: ControlHost>(radio: &mut TmD750<H>) -> TestResult {
    let files = tempfile::tempdir()?;
    let run = radio.run_terminal(files.path().join("before.d750"), async |mut terminal| {
        is_the_modem(&mut terminal.modem).await
    });
    run.await?;
    let gateway = radio.read_status().await?.gateway();
    assert_eq!(gateway, DvGatewayMode::Off, "it is off again");
    Ok(())
}

/// The modem says what it is by the name of Menu 673. A radio with another name
/// is a TM-D750 as long as the program runs.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_probe_leaves_no_trace() -> TestResult {
    let test = async {
        let emulated = switch_on()?;
        let renamed = Setting::DvGatewayDeviceName.to("SHACK")?;
        change_settings(&emulated, [renamed]).await?;
        let before = read_memory(&emulated).await?;
        let mut radio = BothPorts::main_unit_of(&emulated).await?;
        probe(&mut radio).await?;
        drop(radio);
        let differences = differences(&before, &read_memory(&emulated).await?)?;
        assert_eq!(differences, Vec::<String>::new(), "as before");
        Ok(())
    };
    in_time(Box::pin(test)).await
}

/// Start the modem of the radio, without a station.
pub(crate) async fn start<T: Transport + Unpin + 'static>(
    connection: T,
) -> Result<DstarModem<StreamAdapter<T>>, Failure> {
    let modem = AsyncModem::spawn(StreamAdapter::new(connection));
    let station = DstarModemConfig::new("N0CALL")?;
    let radio = DstarConfiguration::tm_d750_terminal();
    let started = DstarModem::initialize(modem, station, radio).await;
    Ok(started.map_err(|(_modem, error)| error)?)
}

/// Wait for the next call of the radio, and return its header.
pub(crate) async fn next_call<T: Transport + Unpin + 'static>(
    modem: &mut DstarModem<StreamAdapter<T>>,
) -> Result<DstarHeader, Failure> {
    loop {
        if let Some(DstarEvent::VoiceStart(header)) = modem.next_event().await? {
            return Ok(header);
        }
    }
}

/// The radio refuses every change during a call to the modem, like while it
/// transmits, but no transmitter is on. So programming mode begins, and ends
/// the call.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_session_begins_during_a_call_to_the_modem() -> TestResult {
    let test = async {
        let files = tempfile::tempdir()?;
        let emulated = switch_on()?;
        let callsign = Setting::DvGatewayMyCallsign1.to("K1ZZ")?;
        change_settings(&emulated, [callsign]).await?;
        let mut radio = BothPorts::main_unit_of(&emulated).await?;
        let backup = files.path().join("before.d750");
        let (modem, _report) = radio.start_terminal(backup).await?;
        let mut modem = start(modem).await?;
        let mut commands = radio.connect().await?;
        commands.transmit(Band::A).await?;
        let _header = timeout(PATIENCE, next_call(&mut modem)).await??;
        let delay = commands.get_vox_delay().await?;
        assert!(commands.set_vox_delay(delay).await.is_err(), "in the call");
        assert!(!emulated.is_transmitting()?, "nothing is on the air");

        let session = commands.enter_mcp().await?;
        assert!(!emulated.is_transmitting()?, "in programming mode");
        session.exit().await?;
        drop((commands, modem));
        let status = radio.read_status().await?;
        assert_eq!(status.gateway(), DvGatewayMode::Terminal, "{status}");
        let mut commands = radio.connect().await?;
        commands.set_vox_delay(delay).await?;
        Ok(())
    };
    in_time(Box::pin(test)).await
}

/// Menus 671 and 672 are stored, but not sent.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_call_names_no_repeater() -> TestResult {
    let test = async {
        let files = tempfile::tempdir()?;
        let emulated = switch_on()?;
        let changes = [
            Setting::DvGatewayMyCallsign1.to("K1ZZ")?,
            Setting::DvGatewayRpt1.to("W1AW   B")?,
            Setting::DvGatewayRpt2.to("W1AW   G")?,
        ];
        change_settings(&emulated, changes).await?;
        let mut radio = BothPorts::main_unit_of(&emulated).await?;
        let run = radio.run_terminal(files.path().join("before.d750"), async |terminal| {
            let mut modem = start(terminal.modem).await?;
            let mut commands = terminal.radio.connect().await?;
            commands.transmit_for(Band::A, FRAME * 10).await?;
            let header = timeout(PATIENCE, next_call(&mut modem)).await??;
            let direct = Callsign::from_wire_bytes(*b"DIRECT  ");
            assert_eq!([header.rpt1, header.rpt2], [direct; 2], "{header:?}");
            Ok(())
        });
        Ok(run.await?)
    };
    in_time(Box::pin(test)).await
}

/// Menu 632, as its description says: after 12 seconds the radio calls
/// everybody on the reflector by itself, but only while Menu 630 is On.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_position_is_sent_without_ptt() -> TestResult {
    let test = async {
        let files = tempfile::tempdir()?;
        for (position, is_sent) in [("On", true), ("Off", false)] {
            let emulated = switch_on()?;
            let changes = [
                Setting::DvGatewayMyCallsign1.to("K1ZZ")?,
                Setting::DvGpsInfoInFrame.to(position)?,
                Setting::DvGpsAutoTx.to("0.2 min")?.allow_transmit(),
            ];
            change_settings(&emulated, changes).await?;
            let mut radio = BothPorts::main_unit_of(&emulated).await?;
            let mut vehicle = Vehicle::of(emulated);
            let backup = files.path().join(format!("{position}.d750"));
            let run = radio.run_terminal(backup, async |terminal| {
                let mut modem = start(terminal.modem).await?;
                let call = timeout(Duration::from_secs(20), next_call(&mut modem));
                let (driven, call) = tokio::join!(vehicle.drive(100, 20), call);
                let _beacons = driven?;
                assert_eq!(call.is_ok(), is_sent, "{position}: {call:?}");
                if let Ok(header) = call {
                    let header = header?;
                    let everybody = Callsign::from_wire_bytes(*b"CQCQCQ  ");
                    assert_eq!(header.ur_call, everybody, "{header:?}");
                }
                Ok(())
            });
            run.await?;
        }
        Ok(())
    };
    in_time(Box::pin(test)).await
}

/// The commands go over Bluetooth, and the port of the panel becomes the modem.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_paired_radio_needs_one_cable() -> TestResult {
    let test = async {
        let mut radio = Paired::with(&switch_on()?, Cable::Panel).await?;
        probe(&mut radio).await
    };
    in_time(Box::pin(test)).await
}

/// Terminal Mode was on at the port of the main unit, which has no cable here.
/// After the run the modem is there again.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_modem_at_another_port_goes_back_there() -> TestResult {
    let test = async {
        let files = tempfile::tempdir()?;
        let emulated = switch_on()?;
        let changes = [
            Setting::Bluetooth.to("On")?,
            Setting::DvGatewayInterface.to("USB (Main Unit)")?,
            Setting::DvGatewayMode
                .to("Terminal Mode")?
                .allow_disconnect(),
        ];
        change_settings(&emulated, changes).await?;
        let before = read_memory(&emulated).await?;
        let mut radio = Paired::with(&emulated, Cable::Panel).await?;
        let run = radio.run_terminal(files.path().join("before.d750"), async |mut terminal| {
            is_the_modem(&mut terminal.modem).await
        });
        run.await?;
        let gateway = radio.read_status().await?.gateway();
        assert_eq!(gateway, DvGatewayMode::Terminal, "it is on again");
        drop(radio);
        let differences = differences(&before, &read_memory(&emulated).await?)?;
        assert_eq!(differences, Vec::<String>::new(), "as before");
        Ok(())
    };
    in_time(Box::pin(test)).await
}

/// The radio turns off a TNC on band A in this mode, and leaves it off. One on
/// band B goes on. After the run both are as before.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn an_aprs_station_is_one_again() -> TestResult {
    let test = async {
        let files = tempfile::tempdir()?;
        let emulated = switch_on()?;
        for (band, menu, meanwhile) in [
            (Band::A, "A Band", TncMode::Off),
            (Band::B, "B Band", TncMode::Aprs),
        ] {
            let changes = [
                Setting::AprsDataBand.to(menu)?,
                Setting::TncMode.to("APRS")?.allow_transmit(),
            ];
            change_settings(&emulated, changes).await?;
            let before = read_memory(&emulated).await?;
            let mut radio = BothPorts::main_unit_of(&emulated).await?;
            let backup = files.path().join(format!("{band}.d750"));
            let run = radio.run_terminal(backup, async |mut terminal| {
                is_the_modem(&mut terminal.modem).await?;
                let tnc = terminal.radio.read_status().await?.tnc();
                assert_eq!((tnc.mode, tnc.data_band), (meanwhile, band), "{tnc}");
                Ok(())
            });
            run.await?;
            let tnc = radio.read_status().await?.tnc();
            assert_eq!((tnc.mode, tnc.data_band), (TncMode::Aprs, band), "{tnc}");
            drop(radio);
            let differences = differences(&before, &read_memory(&emulated).await?)?;
            assert_eq!(differences, Vec::<String>::new(), "band {band}");
        }
        Ok(())
    };
    in_time(Box::pin(test)).await
}
