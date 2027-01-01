//! D-STAR calls between the radio and this computer (Terminal Mode).
//!
//! PTT never reaches the transmitter. TX Inhibit (Menu 110) has to be off,
//! because the radio does not send the computer a call otherwise. So the radio
//! stores that together with Terminal Mode, and turns both back together: it
//! never starts with one of them alone. In this mode, PTT on band A calls the
//! computer. Band B is where the radio cannot transmit. Should somebody tune
//! it, both bands have low power.

use std::convert::Infallible;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dstar_gateway_core::{
    AMBE_SILENCE, Callsign, DstarHeader, HeaderFlags, SlowDataBlock, SlowDataTextMessage, Suffix,
    VoiceFrame,
};
use dstar_station::{Destination, DstarStation, StationConfig, StationEvent};
use kenwood_tmd750::memory::gateway_destination::{GatewayDestination, GatewayDestinations};
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::tm_d750::Terminal;
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::types::{DvGatewayMode, Frequency, PowerLevel, SelectableMode, Tuning};
use kenwood_tmd750::{Band, Configuration, Radio, Setting};
use kenwood_transport::{StreamAdapter, Transport};
use mmdvm::dstar::{DstarModem, DstarModemConfig};
use mmdvm::{AsyncModem, DstarConfiguration};
use tokio::time::{interval, sleep};

use super::commands::BANDS;
use super::person::{Guide, Person, Sitting, fill};
use super::person_parts::Part;
use super::person_steps::Step;
use super::{Failure, TestResult, tasks};

/// The callsign of the radio and of the station that this computer is.
const OWN: &str = "N0CALL";

/// Where band B is, in Hz: in the air band.
const RECEIVE_ONLY: u32 = 118_000_000;

/// How long one voice frame lasts.
const FRAME: Duration = Duration::from_millis(20);

/// How many frames one call to the radio has: ten seconds.
const FRAMES: usize = 500;

/// How long the radio rests between two calls, and how long the end of its own
/// call may take.
const REST: Duration = Duration::from_secs(1);

/// The shortest call with PTT that counts.
const SHORTEST: Duration = Duration::from_millis(500);

/// Make the radio a modem at the USB port that the program does not use, and
/// let PTT call the computer.
pub(crate) async fn begin<H: ControlHost>(sitting: &mut Sitting<'_, H>) -> TestResult {
    let mut radio = sitting.connect().await?;
    tasks::prepare(&mut radio).await?;
    for band in BANDS {
        radio.set_power_level(band, PowerLevel::Low).await?;
    }
    let air_band = Tuning::new(Frequency::new(RECEIVE_ONLY)?, SelectableMode::Am);
    let _record = radio.tune(Band::B, &air_band).await?;
    radio.close().await?;
    let modem = match sitting.radio().await?.endpoint().interface() {
        Some(Interface::PanelUsb) => Interface::MainUnitUsb,
        _ => Interface::PanelUsb,
    };
    sitting.change(move |memory| store(memory, modem)).await
}

/// Turn both back in one session, and check that the radio is no modem.
///
/// # Errors
///
/// Returns an error when it still is one.
pub(crate) async fn end<H: ControlHost>(sitting: &mut Sitting<'_, H>) -> TestResult {
    let both = |memory: &mut Configuration| {
        memory.change_settings([
            Setting::DvGatewayMode.to("Off")?,
            Setting::TxInhibit.to("On")?,
        ])?;
        Ok(())
    };
    sitting.change(both).await?;
    let mut radio = sitting.connect().await?;
    let mode = radio.get_dv_gateway_mode().await?;
    radio.close().await?;
    match mode {
        DvGatewayMode::Off => Ok(()),
        mode => Err(format!("DV Gateway Mode is {mode} after the calls").into()),
    }
}

/// Store the destination and the callsign for the calls, and Terminal Mode
/// together with TX Inhibit.
fn store(memory: &mut Configuration, modem: Interface) -> TestResult {
    fill(memory)?;
    let profile = memory.active_profile()?;
    let mut destinations = GatewayDestinations::read(memory, profile)?;
    destinations.set_reflector_terminal(&GatewayDestination::UseReflector);
    destinations.store(memory)?;
    memory.change_settings([
        Setting::DvGatewayMyCallsign.to("Callsign 1")?,
        Setting::DvGatewayMyCallsign1.to(OWN)?,
        Setting::DvGatewayInterface.to(modem)?,
        Setting::DvGatewayMode
            .to("Terminal Mode")?
            .allow_disconnect(),
        Setting::TxInhibit.to("Off")?.allow_transmit(),
    ])?;
    Ok(())
}

/// Check that PTT calls the computer on band A, and transmits nothing on band
/// B.
///
/// # Errors
///
/// Returns an error when the radio is no modem, or when it could transmit on
/// band B.
async fn ptt_is_safe<T: Transport>(radio: &mut Radio<T>) -> TestResult {
    let mode = radio.get_dv_gateway_mode().await?;
    let frequency = radio.get_frequency(Band::B).await?;
    if mode != DvGatewayMode::Terminal || Band::B.transmits(frequency) {
        return Err(
            format!("PTT could transmit: DV Gateway Mode {mode}, band B at {frequency}").into(),
        );
    }
    Ok(())
}

/// The display names a station that calls through the computer, a call with PTT
/// reaches the computer, and the speaker plays the echo. After a run that ends
/// early the radio is still a modem: the caller puts everything back.
pub(crate) async fn the_computer_is_called<H: ControlHost, P: Person>(
    sitting: &mut Sitting<'_, H>,
    guide: &mut Guide<'_, P>,
) {
    let set_up = async || begin(sitting).await;
    if guide.prepares(set_up).await.is_none() {
        return;
    }

    let file = sitting.file();
    let ended = match sitting.radio().await {
        Ok(radio) => {
            let run = radio.run_terminal(file, async |terminal| calls(terminal, guide).await);
            run.await.map_err(Failure::from)
        }
        Err(error) => Err(error),
    };
    if let Err(error) = ended {
        guide.fails(error);
    }
    let _is_off = guide.prepares(async || end(sitting).await).await;
}

/// All calls, while the radio is a modem.
async fn calls<H: ControlHost, P: Person>(
    terminal: Terminal<'_, H>,
    guide: &mut Guide<'_, P>,
) -> TestResult {
    let mut commands = terminal.radio.connect().await?;
    ptt_is_safe(&mut commands).await?;
    let modem = AsyncModem::spawn(StreamAdapter::new(terminal.modem));
    let config = DstarModemConfig::new(OWN)?.with_echo();
    let radio = DstarConfiguration::tm_d750_terminal();
    let started = DstarModem::initialize(modem, config, radio).await;
    let mut modem = started.map_err(|(_modem, error)| error)?;

    let call_the_radio = async |guide: &mut Guide<'_, P>| {
        let is_answered = AtomicBool::new(false);
        let ask = async {
            let answer = guide.confirms(&Step::CallShown).await;
            is_answered.store(true, Ordering::Relaxed);
            answer
        };
        let (answer, sent) = tokio::join!(ask, call_until(&mut modem, &is_answered));
        sent.and(answer)
    };
    guide.part(Part::CallToRadio, call_the_radio).await;

    let station = DstarStation::new(StationConfig::new(OWN.parse()?));
    station.attach_modem(modem).await?;
    let call_the_computer = async |guide: &mut Guide<'_, P>| {
        ptt_is_safe(&mut commands).await?;
        let calls = calls_during(&station, guide.asks(&Step::Talk)).await?;
        let came = calls.iter().any(|(to, lasted)| {
            matches!(to, Destination::NoReflector | Destination::Reflector) && *lasted >= SHORTEST
        });
        guide.holds(came, format!("no call came, only {calls:?}"));
        Ok(())
    };
    guide.part(Part::CallFromRadio, call_the_computer).await;

    let call_the_echo = async |guide: &mut Guide<'_, P>| {
        guide.asks(&Step::ChooseEcho).await?;
        ptt_is_safe(&mut commands).await?;
        let mut is_heard = false;
        let ask = async {
            is_heard = guide.sees(&Step::Echo).await?;
            Ok(())
        };
        let calls = calls_during(&station, ask).await?;
        let came = calls.iter().any(|(to, _)| matches!(to, Destination::Echo));
        guide.holds(came, format!("no call for the echo came, only {calls:?}"));
        guide.holds(is_heard, "the echo was not heard");
        Ok(())
    };
    guide.part(Part::Echo, call_the_echo).await;
    station.stop().await;
    Ok(())
}

/// Call the radio as W1AW, again and again, until the question is answered.
async fn call_until<S: mmdvm::Transport + 'static>(
    modem: &mut DstarModem<S>,
    is_answered: &AtomicBool,
) -> TestResult {
    let direct = Callsign::from_wire_bytes(*b"DIRECT  ");
    let header = DstarHeader {
        flags: HeaderFlags::NONE,
        rpt2: direct,
        rpt1: direct,
        ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
        my_call: Callsign::from_wire_bytes(*b"W1AW    "),
        my_suffix: Suffix::from_wire_bytes(*b"TEST"),
    };
    let text: SlowDataTextMessage = "made up".parse()?;
    let text = text.blocks().into_iter().flat_map(SlowDataBlock::fragments);
    let text: Vec<_> = text.collect();
    let is_answered = || is_answered.load(Ordering::Relaxed);
    while !is_answered() {
        modem.send_header(&header).await?;
        let mut clock = interval(FRAME);
        let mut text = text.iter().cycle();
        for frame in 0..FRAMES {
            if is_answered() {
                break;
            }
            read_until(modem, clock.tick()).await?;
            // The first of 21 frames has the synchronization in place of the text.
            let slow_data = (frame % 21 != 0).then(|| text.next()).flatten();
            let frame = slow_data.map_or(VoiceFrame::silence(), |slow_data| VoiceFrame {
                ambe: AMBE_SILENCE,
                slow_data: *slow_data,
            });
            modem.send_voice(&frame).await?;
        }
        modem.send_eot().await?;
        read_until(modem, sleep(REST)).await?;
    }
    Ok(())
}

/// Read what the modem tells until `end`. Nobody needs it, but the modem keeps
/// only the last events.
async fn read_until<S: mmdvm::Transport + 'static, T>(
    modem: &mut DstarModem<S>,
    end: impl Future<Output = T>,
) -> TestResult {
    let mut end = pin!(end);
    loop {
        tokio::select! {
            biased;
            _end = &mut end => return Ok(()),
            event = modem.next_event() => {
                let _event = event?;
            }
        }
    }
}

/// To whom the radio talks while `act` goes on, and for how long.
async fn calls_during(
    station: &DstarStation,
    act: impl Future<Output = TestResult>,
) -> Result<Vec<(Destination, Duration)>, Failure> {
    let mut calls = Vec::new();
    let mut destination = None;
    let mut listen = async || -> Result<Infallible, Failure> {
        loop {
            match station.next_event().await? {
                StationEvent::RadioTalks { to, .. } => destination = Some(to),
                StationEvent::Ended { lasted, .. } => {
                    calls.extend(destination.take().map(|to| (to, lasted)));
                }
                _other => {}
            }
        }
    };
    let act = async || -> TestResult {
        act.await?;
        sleep(REST).await;
        Ok(())
    };
    tokio::select! {
        done = act() => done?,
        failed = listen() => match failed? {},
    }
    Ok(calls)
}
