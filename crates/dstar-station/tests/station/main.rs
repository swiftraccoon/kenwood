//! A whole station, with a reflector on this computer and a modem that is made
//! up.

use std::net::Ipv4Addr;
use std::time::Duration;

use dstar_gateway_core::{
    AMBE_SILENCE, Callsign, DstarHeader, FrameSequence, HeaderFlag, HeaderFlags, Module, SlowData,
    SlowDataCollector, Suffix,
};
use dstar_station::{
    DialedCommand, DstarStation, LinkState, NotLinked, Reflector, StationConfig, StationError,
    StationEvent,
};
use kenwood_transport::StreamAdapter;
use mmdvm::dstar::{DstarModem, DstarModemConfig};
use mmdvm::{AsyncModem, DstarConfiguration};
use tokio::net::UdpSocket;
use tokio::time::{pause, sleep, timeout};

use crate::modem::{Radio, radio};
use crate::network::{Network, speech};

mod modem;
mod network;

use thiserror as _;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// How long a test waits for something that has to come.
const PATIENCE: Duration = Duration::from_secs(20);

const EVERYBODY: [u8; 8] = *b"CQCQCQ  ";
const ECHO: [u8; 8] = *b"       E";
const TM_D750: &str = "TM-D750 RTM1.00";

fn config() -> TestResult<StationConfig> {
    Ok(StationConfig::new("N0CALL".parse()?))
}

/// Attach a TM-D750 to the station.
async fn attach(station: &DstarStation) -> TestResult<Radio> {
    let (modem, radio) = radio(TM_D750);
    station.attach(modem).await?;
    Ok(radio)
}

async fn next(station: &DstarStation) -> TestResult<StationEvent> {
    Ok(timeout(PATIENCE, station.next_event()).await??)
}

/// Check that these events come next.
async fn tells(station: &DstarStation, sentences: &[&str]) -> TestResult {
    for sentence in sentences {
        let event = next(station).await?;
        assert_eq!(event.to_string(), *sentence, "{event:?}");
    }
    Ok(())
}

/// The next event, which has to be a command.
async fn dialed(station: &DstarStation) -> TestResult<DialedCommand> {
    match next(station).await? {
        StationEvent::Dialed(command) => Ok(command),
        event => Err(format!("no command: {event}").into()),
    }
}

/// The header with which N0CALL's radio gets a call of `my_call`.
const fn for_the_radio(module: [u8; 8], my_call: [u8; 8]) -> DstarHeader {
    DstarHeader {
        flags: HeaderFlags::NONE.with(HeaderFlag::Repeater, true),
        rpt2: Callsign::from_wire_bytes(module),
        rpt1: Callsign::from_wire_bytes(module),
        ur_call: Callsign::from_wire_bytes(EVERYBODY),
        my_call: Callsign::from_wire_bytes(my_call),
        my_suffix: Suffix::EMPTY,
    }
}

#[tokio::test]
async fn calls_pass_in_both_directions() -> TestResult {
    let network = Network::start().await?;
    let mut w1aw = network.link("W1AW", Module::A).await?;
    let station = DstarStation::new(config()?);
    station.link(&network.module("B:XRF000A")?).await?;
    let mut radio = attach(&station).await?;

    let speech = speech(30);
    w1aw.talk(&speech).await?;
    let header = for_the_radio(*b"N0CALL B", *b"W1AW    ");
    assert_eq!(radio.hears().await?, (header, speech.clone()));
    let lines = ["W1AW talks.", "W1AW ended after 0.6 seconds."];
    tells(&station, &lines).await?;

    let _header = radio.call(EVERYBODY, &speech)?;
    let header = DstarHeader {
        my_call: Callsign::from_wire_bytes(*b"N0CALL  "),
        rpt1: Callsign::from_wire_bytes(*b"N0CALL B"),
        ..w1aw.header
    };
    assert_eq!(w1aw.hears().await?, (header, speech));
    let lines = [
        "The radio talks as N0CALL.",
        "N0CALL ended after 0.6 seconds.",
    ];
    tells(&station, &lines).await?;
    assert!(!radio.has_more(), "the radio does not hear itself");
    station.stop().await;
    assert!(radio.is_closed(), "the connection to the radio");
    Ok(())
}

#[tokio::test]
async fn the_echo_needs_no_reflector() -> TestResult {
    let station = DstarStation::new(config()?);
    let mut radio = attach(&station).await?;
    let speech = speech(5);
    let _header = radio.call(ECHO, &speech)?;
    let (_header, repeated) = radio.hears().await?;
    assert_eq!(repeated, speech);
    let lines = [
        "The radio talks as N0CALL to the echo, which repeats it.",
        "N0CALL ended after 0.1 seconds.",
    ];
    tells(&station, &lines).await
}

#[tokio::test]
async fn the_echo_can_be_off() -> TestResult {
    let station = DstarStation::new(StationConfig {
        echo: false,
        ..config()?
    });
    let radio = attach(&station).await?;
    let _header = radio.call(ECHO, &speech(5))?;
    let _talks = next(&station).await?;
    let _ended = next(&station).await?;
    sleep(Duration::from_millis(200)).await;
    assert!(!radio.has_more(), "nothing comes back");
    Ok(())
}

#[tokio::test]
async fn a_link_lasts_while_radios_come_and_go() -> TestResult {
    let network = Network::start().await?;
    let mut w1aw = network.link("W1AW", Module::A).await?;
    let station = DstarStation::new(config()?);
    let reflector = network.module("XRF000A")?;
    station.link(&reflector).await?;
    // Nobody hears these, and nothing is told of them. They are more than a link
    // has room for.
    for _ in 0..4 {
        w1aw.talk(&speech(100)).await?;
        sleep(Duration::from_millis(100)).await;
    }

    for _ in 0..2 {
        let mut radio = attach(&station).await?;
        w1aw.talk(&speech(5)).await?;
        let (_header, heard) = radio.hears().await?;
        assert_eq!(heard.len(), 5);
        let lines = ["W1AW talks.", "W1AW ended after 0.1 seconds."];
        tells(&station, &lines).await?;
        station.detach().await?;
        assert!(radio.is_closed(), "the connection to the radio");
        assert_eq!(
            station.link_state(),
            LinkState::Linked(reflector.clone()),
            "the link stays"
        );
    }
    station.detach().await?;
    Ok(())
}

#[tokio::test]
async fn the_link_can_change_at_any_time() -> TestResult {
    let network = Network::start().await?;
    let mut w1aw = network.link("W1AW", Module::A).await?;
    let mut k1zz = network.link("K1ZZ", Module::B).await?;
    let station = DstarStation::new(config()?);
    let mut radio = attach(&station).await?;
    assert_eq!(station.link_state(), LinkState::NotLinked);

    station.link(&network.module("XRF000A")?).await?;
    // The program waits for events meanwhile.
    let lines = ["K1ZZ talks.", "K1ZZ ended after 0.1 seconds."];
    let waiting = tells(&station, &lines);
    let changing = async {
        // It has given the address of this reflector already.
        station.link(&"XRF000B".parse()?).await?;
        w1aw.talk(&speech(5)).await?;
        k1zz.talk(&speech(5)).await
    };
    let ((), ()) = tokio::try_join!(waiting, changing)?;
    let header = for_the_radio(*b"N0CALL B", *b"K1ZZ    ");
    assert_eq!(radio.hears().await?, (header, speech(5)));

    station.unlink().await;
    station.unlink().await;
    assert_eq!(station.link_state(), LinkState::NotLinked);
    let _header = radio.call(EVERYBODY, &speech(5))?;
    let lines = ["The radio talks as N0CALL. No reflector is linked, so nobody hears it."];
    tells(&station, &lines).await
}

/// The reflector has room for two stations on a module.
#[tokio::test]
async fn a_station_that_ends_leaves_its_place() -> TestResult {
    let network = Network::start().await?;
    let mut w1aw = network.link("W1AW", Module::A).await?;
    let reflector = network.module("XRF000A")?;
    let station = DstarStation::new(config()?);
    station.link(&reflector).await?;
    let refused = network.link("K1ZZ", Module::A).await;
    assert!(refused.is_err(), "both places are taken");
    station.stop().await;

    let station = DstarStation::new(config()?);
    station.link(&reflector).await?;
    let mut radio = attach(&station).await?;
    w1aw.talk(&speech(1)).await?;
    let _heard = radio.hears().await?;
    // A station that is dropped ends in the background.
    drop(station);
    let its_place = async {
        while network.link("K1ZZ", Module::A).await.is_err() {
            sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(PATIENCE, its_place).await?;
    radio.is_let_go().await
}

#[tokio::test]
async fn a_reflector_that_falls_silent_is_told() -> TestResult {
    let network = Network::start().await?;
    let station = DstarStation::new(config()?);
    let reflector = network.module("XRF000A")?;
    station.link(&reflector).await?;
    let mut radio = attach(&station).await?;
    network.switch_off();
    // From now on the clock jumps to the next time for which something waits.
    pause();
    let event = timeout(Duration::from_secs(300), station.next_event()).await??;
    assert_eq!(
        event.to_string(),
        "The link to XRF000A has ended: nothing came from the reflector for too long."
    );
    let StationEvent::LinkLost {
        reflector: lost, ..
    } = event
    else {
        return Err("another event".into());
    };
    assert_eq!(lost, reflector, "with its address, for another link");
    assert_eq!(station.link_state(), LinkState::NotLinked);

    let again = station.link(&lost).await;
    assert!(matches!(again, Err(NotLinked::Failed { .. })), "{again:?}");
    // The radio goes on all the same.
    let _header = radio.call(ECHO, &speech(5))?;
    let _heard = radio.hears().await?;
    Ok(())
}

/// The text of the next call that the radio gets, which has no voice.
async fn said(radio: &mut Radio) -> TestResult<String> {
    let (header, frames) = radio.hears().await?;
    assert_eq!(header.my_call.to_string(), "N0CALL", "the station itself");
    assert!(
        frames.iter().all(|frame| frame.ambe == AMBE_SILENCE),
        "{frames:?}"
    );
    let mut collector = SlowDataCollector::new();
    let mut number = FrameSequence::ZERO;
    for frame in frames {
        for received in collector.push(number, frame.slow_data) {
            if let SlowData::Text(text) = received? {
                return Ok(text.to_string());
            }
        }
        number = number.next();
    }
    Err("no text".into())
}

#[tokio::test]
async fn a_dialed_command_is_followed_and_answered() -> TestResult {
    let network = Network::start().await?;
    let station = DstarStation::new(config()?);
    let mut radio = attach(&station).await?;
    station.link(&network.module("XRF000A")?).await?;

    for (ur_call, linked, answer) in [
        (*b"XRF000BL", Some("XRF000B"), "Linked to XRF000B"),
        (*b"       I", Some("XRF000B"), "Linked to XRF000B"),
        (*b"       L", Some("XRF000A"), "Linked to XRF000A"),
        (*b"       U", None, "No reflector linked"),
        (*b"       I", None, "No reflector linked"),
    ] {
        let _header = radio.call(ur_call, &speech(5))?;
        let command = dialed(&station).await?;
        let state = station.follow(&command).await?;
        assert_eq!(state, station.link_state());
        let name = match &state {
            LinkState::Linked(reflector) => Some(reflector.to_string()),
            LinkState::NotLinked => None,
        };
        assert_eq!(name.as_deref(), linked, "{command}");
        assert_eq!(said(&mut radio).await?, answer, "{command}");
    }
    Ok(())
}

#[tokio::test]
async fn a_command_without_an_address_changes_nothing() -> TestResult {
    let network = Network::start().await?;
    let station = DstarStation::new(config()?);
    let mut radio = attach(&station).await?;

    let _header = radio.call(*b"       L", &[])?;
    let command = dialed(&station).await?;
    let followed = station.follow(&command).await;
    assert!(
        matches!(followed, Err(NotLinked::NoneNamed)),
        "{followed:?}"
    );
    assert_eq!(said(&mut radio).await?, "No reflector to link");

    let reflector = network.module("XRF000A")?;
    station.link(&reflector).await?;
    let _header = radio.call(*b"XRF999CL", &[])?;
    let command = dialed(&station).await?;
    let followed = station.follow(&command).await;
    let Err(NotLinked::NoAddress(unknown)) = &followed else {
        return Err(format!("{followed:?}").into());
    };
    assert_eq!(unknown.to_string(), "XRF999C");
    assert_eq!(said(&mut radio).await?, "XRF999C: no address");
    assert_eq!(station.link_state(), LinkState::Linked(reflector));
    Ok(())
}

#[tokio::test]
async fn a_link_that_is_given_up_is_none() -> TestResult {
    let network = Network::start().await?;
    let reflector = network.module("XRF000A")?;
    // Nothing answers here. It takes five seconds to find that out.
    let silent = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let address = silent.local_addr()?.to_string().parse()?;
    let without_answer = "XRF001A".parse::<Reflector>()?.at(address);

    let station = DstarStation::new(config()?);
    for patience in [Duration::ZERO, Duration::from_millis(50)] {
        let given_up = timeout(patience, station.link(&without_answer)).await;
        assert!(given_up.is_err(), "{given_up:?}");
        // The next one does not wait for that.
        timeout(Duration::from_secs(3), station.link(&reflector)).await??;
        assert_eq!(station.link_state(), LinkState::Linked(reflector.clone()));
    }
    Ok(())
}

#[tokio::test]
async fn a_radio_that_fails_can_come_back() -> TestResult {
    let network = Network::start().await?;
    let mut w1aw = network.link("W1AW", Module::A).await?;
    let station = DstarStation::new(config()?);
    let reflector = network.module("XRF000A")?;
    station.link(&reflector).await?;
    let mut radio = attach(&station).await?;
    radio.switch_off();
    let failed = timeout(PATIENCE, station.next_event()).await?;
    assert!(matches!(failed, Err(StationError::Modem(_))), "{failed:?}");
    assert!(radio.is_closed(), "its connection is free then");
    assert_eq!(station.link_state(), LinkState::Linked(reflector));

    let mut radio = attach(&station).await?;
    w1aw.talk(&speech(5)).await?;
    let _heard = radio.hears().await?;
    let lines = ["W1AW talks.", "W1AW ended after 0.1 seconds."];
    tells(&station, &lines).await
}

#[tokio::test]
async fn only_the_present_radio_is_of_interest() -> TestResult {
    let station = DstarStation::new(config()?);
    for is_detached in [false, true] {
        let mut gone = attach(&station).await?;
        gone.switch_off();
        gone.is_let_go().await?;
        if is_detached {
            station.detach().await?;
        }
        let radio = attach(&station).await?;
        let _header = radio.call(ECHO, &[])?;
        let lines = [
            "The radio talks as N0CALL to the echo, which repeats it.",
            "N0CALL ended after 0.0 seconds.",
        ];
        tells(&station, &lines).await?;
    }
    Ok(())
}

/// The port of a radio can be opened again as soon as the station has let go of
/// it.
#[tokio::test]
async fn a_connection_that_is_closing_is_waited_for() -> TestResult {
    for ends in [false, true] {
        let station = DstarStation::new(config()?);
        let mut radio = attach(&station).await?;
        radio.switch_off();
        radio.is_closing().await?;
        if ends {
            station.stop().await;
        } else {
            station.detach().await?;
        }
        assert!(radio.is_closed(), "the end of the station: {ends}");
    }
    Ok(())
}

#[tokio::test]
async fn both_kenwood_radios_are_known() -> TestResult {
    let station = DstarStation::new(config()?);
    for (name, is_known) in [
        (TM_D750, true),
        ("TH-D75 RTM1.00", true),
        ("MMDVM 20200101", false),
    ] {
        let (modem, radio) = radio(name);
        let attached = station.attach(modem).await;
        let is_refused = matches!(attached, Err(StationError::UnknownModem));
        assert_eq!(!is_refused, is_known, "{name}: {attached:?}");
        assert_eq!(radio.is_configured(), is_known, "{name}");
        assert_eq!(radio.is_closed(), !is_known, "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn a_program_can_bring_its_own_modem() -> TestResult {
    let station = DstarStation::new(StationConfig {
        echo: false,
        ..config()?
    });
    let (modem, mut radio) = radio(TM_D750);
    let modem = DstarModem::initialize(
        AsyncModem::spawn(StreamAdapter::new(modem)),
        DstarModemConfig::new("N0CALL")?.with_echo(),
        DstarConfiguration::tm_d750_terminal(),
    );
    let modem = modem.await.map_err(|(_modem, error)| error)?;
    station.attach_modem(modem).await?;
    let _header = radio.call(ECHO, &speech(5))?;
    let (_header, repeated) = radio.hears().await?;
    assert_eq!(repeated.len(), 5, "its own echo counts");
    let _talks = next(&station).await?;
    station.stop().await;
    Ok(())
}

#[tokio::test]
async fn events_that_nobody_takes_are_counted() -> TestResult {
    let station = DstarStation::new(config()?);
    let mut radio = attach(&station).await?;
    // Two events each, and 256 have room.
    for _ in 0..200 {
        let _header = radio.call(EVERYBODY, &[])?;
    }
    let _header = radio.call(ECHO, &speech(1))?;
    let _all_are_through = radio.hears().await?;
    for _ in 0..256 {
        let _event = next(&station).await?;
    }
    let _header = radio.call(EVERYBODY, &[])?;
    let lines = [
        "146 events were lost, because the program was too slow.",
        "The radio talks as N0CALL. No reflector is linked, so nobody hears it.",
        "N0CALL ended after 0.0 seconds.",
    ];
    tells(&station, &lines).await
}
