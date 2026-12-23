//! Calls of a station that are dropped at every point where they can stop.
//!
//! The station uses a real link, whose connection stops before every byte.

use std::time::{Duration, Instant};

use aprs_station::{AprsStation, IGate, IGateRules, StationConfig, StationEvent};
use ax25_codec::Ax25Packet;
use kiss_link::KissLink;
use kiss_tnc::KissFrame;

use crate::line::{Line, Modem, poll_times};
use crate::{TestResult, config, fill_in, igate, parse};

type LineStation = AprsStation<KissLink<Line>>;

fn wire(packet: &Ax25Packet) -> Vec<u8> {
    KissFrame::data(packet.to_bytes()).to_bytes()
}

/// One thing that a station does.
struct Case {
    name: &'static str,
    config: StationConfig,
    /// What comes from the radio.
    heard: Vec<&'static str>,
    /// What the program sends.
    start: fn(&mut LineStation) -> TestResult,
    /// What goes to the radio.
    sent: Vec<&'static str>,
    /// How many events there are, after that of each packet.
    events: usize,
}

fn cases() -> TestResult<Vec<Case>> {
    let message = Case {
        name: "message",
        config: config()?,
        heard: vec![],
        start: |station| {
            let _id = station.queue_message(&"W1AW-3".parse()?, &"Hi".parse()?)?;
            Ok(())
        },
        sent: vec!["N0CALL-7>APZ001,WIDE1-1,WIDE2-1::W1AW-3   :Hi{1"],
        events: 1,
    };
    let acknowledgement = Case {
        name: "acknowledgement",
        config: config()?,
        heard: vec!["W1AW-3>APZ001::N0CALL-7 :Hi{42"],
        start: |_| Ok(()),
        sent: vec!["N0CALL-7>APZ001,WIDE1-1,WIDE2-1::W1AW-3   :ack42"],
        events: 1,
    };
    let relay = Case {
        name: "relay",
        config: StationConfig {
            digipeater: Some(fill_in()?),
            ..config()?
        },
        heard: vec!["W1AW-3>APZ001,WIDE1-1:>Hi", "W1AW-3>APZ001,WIDE1-1:>Ho"],
        start: |_| Ok(()),
        sent: vec!["W1AW-3>APZ001,N0CALL-7*:>Hi", "W1AW-3>APZ001,N0CALL-7*:>Ho"],
        events: 2,
    };
    let gateway = Case {
        name: "packet from the Internet",
        config: config()?,
        heard: vec![],
        start: |station| {
            let minutes = Duration::from_mins(10);
            let rules = IGateRules {
                max_digipeaters: 1,
                receiver_heard_within: minutes,
                sender_not_heard_for: minutes,
                receiver_not_online_for: minutes,
            };
            let mut gateway = IGate::new(igate::header()?, rules)?;
            let now = Instant::now();
            let _line = gateway.pass_to_internet(&parse("W1AW-3>APZ001:>Hi")?, now)?;
            let line = "N0TEST>APZ001,TCPIP*,qAC,T2TEST::W1AW-3   :Hi{7";
            Ok(station.queue_packet(gateway.pass_to_radio(line, now)?)?)
        },
        sent: vec![
            "N0CALL-7>APZ002,WIDE1-1,WIDE2-1:}N0TEST>APZ001,TCPIP,N0CALL-7*::W1AW-3   :Hi{7",
        ],
        events: 0,
    };
    let everything = Case {
        name: "everything together",
        config: StationConfig {
            digipeater: Some(fill_in()?),
            ..config()?
        },
        heard: vec![
            "W1AW-3>APZ001,WIDE1-1::N0CALL-7 :Hi{42",
            "W1AW-4>APZ001:>Hi",
        ],
        start: |station| {
            station.queue_packet(parse("N0CALL-7>APZ001:>one")?)?;
            let _id = station.queue_message(&"W1AW-3".parse()?, &"Hi".parse()?)?;
            station.queue_packet(parse("N0CALL-7>APZ001:>two")?)?;
            Ok(())
        },
        sent: vec![
            "N0CALL-7>APZ001:>one",
            "N0CALL-7>APZ001:>two",
            "N0CALL-7>APZ001,WIDE1-1,WIDE2-1::W1AW-3   :Hi{1",
            "W1AW-3>APZ001,N0CALL-7*::N0CALL-7 :Hi{42",
            "N0CALL-7>APZ001,WIDE1-1,WIDE2-1::W1AW-3   :ack42",
        ],
        events: 3,
    };
    Ok(vec![message, acknowledgement, relay, gateway, everything])
}

/// Runs a case with calls that are dropped after this many polls.
async fn run(case: &Case, polls: usize) -> TestResult {
    let name = format!("{} with {polls} polls", case.name);
    let modem = Modem::default();
    let mut station = AprsStation::new(KissLink::new(modem.line()), case.config.clone());
    let heard: Vec<_> = case
        .heard
        .iter()
        .map(|text| parse(text))
        .collect::<Result<_, _>>()?;
    for packet in &heard {
        modem.says(&wire(packet));
    }
    (case.start)(&mut station)?;

    let sent: Vec<_> = case
        .sent
        .iter()
        .map(|text| parse(text))
        .collect::<Result<_, _>>()?;
    let sent: Vec<u8> = sent.iter().flat_map(wire).collect();
    let mut packets = Vec::new();
    let mut others = Vec::new();
    // Each call moves at least one byte. When all is done, a few more calls show
    // that nothing follows.
    let bytes = sent.len() + heard.iter().flat_map(wire).count();
    let mut more_calls = 10;
    for _ in 0..bytes * 3 {
        match poll_times(station.next_event(), polls).await {
            Some(Ok(StationEvent::PacketReceived { packet, .. })) => packets.push(packet),
            Some(event) => others.push(event?),
            None => {}
        }
        let is_done = packets.len() >= heard.len()
            && others.len() >= case.events
            && modem.got().len() >= sent.len();
        if is_done {
            more_calls -= 1;
        }
        if more_calls == 0 {
            break;
        }
    }
    assert_eq!(packets, heard, "{name}: every packet once");
    assert_eq!(others.len(), case.events, "{name}: {others:?}");
    assert_eq!(
        String::from_utf8_lossy(&modem.got()),
        String::from_utf8_lossy(&sent),
        "{name}: every frame whole, once and in order"
    );
    Ok(())
}

#[tokio::test]
async fn nothing_is_lost_or_sent_twice_when_every_call_is_dropped() -> TestResult {
    for case in cases()? {
        // A call with one poll never reads: the connection stops before the byte.
        for polls in 2..=12 {
            run(&case, polls).await?;
        }
        run(&case, 10_000).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_message_counts_as_sent_when_the_modem_has_all_of_it() -> TestResult {
    let modem = Modem::default();
    let mut station = AprsStation::new(KissLink::new(modem.line()), config()?);
    let _id = station.queue_message(&"W1AW-3".parse()?, &"Hi".parse()?)?;
    let message = wire(&parse("N0CALL-7>APZ001,WIDE1-1,WIDE2-1::W1AW-3   :Hi{1")?);
    loop {
        // The connection stops once more behind the last byte.
        let before = modem.got();
        let event = poll_times(station.next_event(), 1).await.transpose()?;
        match event {
            Some(StationEvent::MessageSent { times: 1, .. }) => {
                assert_eq!(before, message, "the modem had it before the event");
                return Ok(());
            }
            Some(other) => return Err(format!("{other:?}").into()),
            None => assert!(message.starts_with(&modem.got()), "a part of the message"),
        }
    }
}
