//! The rules of the gateway.

use std::time::{Duration, Instant};

use aprs::{AprsFrameHeader, standard_path};
use aprs_is::{IGateError, IGateFormatError};
use aprs_station::{IGate, IGateRules, IGateRulesError, NotTransmitted};

use crate::{TestResult, parse};

const MINUTE: Duration = Duration::from_mins(1);

/// Rules for stations that are heard without a digipeater.
const RULES: IGateRules = IGateRules {
    max_digipeaters: 0,
    receiver_heard_within: MINUTE,
    sender_not_heard_for: MINUTE,
    receiver_not_online_for: MINUTE,
};

/// A message from the Internet to `N0TEST`.
const MESSAGE: &str = "W1AW>APZ001,TCPIP*,qAC,SRV::N0TEST   :Hello{123";

/// How it goes out.
const TRANSMITTED: &str =
    "N0CALL-7>APZ002,WIDE1-1,WIDE2-1:}W1AW>APZ001,TCPIP,N0CALL-7*::N0TEST   :Hello{123";

/// The header of a gateway whose program has the tocall `APZ002`.
pub(crate) fn header() -> TestResult<AprsFrameHeader> {
    let (address, tocall) = ("N0CALL-7".parse()?, "APZ002".parse()?);
    Ok(AprsFrameHeader::new(address, tocall, standard_path()))
}

fn gateway(rules: IGateRules) -> TestResult<IGate> {
    Ok(IGate::new(header()?, rules)?)
}

/// A gateway that has just heard `N0TEST` on the radio.
fn gateway_near_receiver(rules: IGateRules, now: Instant) -> TestResult<IGate> {
    let mut gateway = gateway(rules)?;
    hears(&mut gateway, "N0TEST>APZ001:>On the air", now)?;
    Ok(gateway)
}

fn hears(gateway: &mut IGate, packet: &str, now: Instant) -> TestResult {
    let _line = gateway.pass_to_internet(&parse(packet)?, now);
    Ok(())
}

/// What the gateway transmits for a line.
fn transmits(gateway: &mut IGate, line: &str, now: Instant) -> Result<String, NotTransmitted> {
    gateway
        .pass_to_radio(line, now)
        .map(|packet| packet.to_string())
}

#[test]
fn the_times_of_a_gateway_have_limits() -> TestResult {
    let hour = Duration::from_hours(1);
    let too_long = hour + Duration::from_nanos(1);
    let within = |time| IGateRules {
        receiver_heard_within: time,
        ..RULES
    };
    let cases = [
        (within(hour), None),
        (
            within(Duration::ZERO),
            Some(IGateRulesError::ReceiverHeardWithin(Duration::ZERO)),
        ),
        (
            within(too_long),
            Some(IGateRulesError::ReceiverHeardWithin(too_long)),
        ),
        (
            IGateRules {
                sender_not_heard_for: Duration::ZERO,
                ..RULES
            },
            Some(IGateRulesError::SenderNotHeardFor),
        ),
        (
            IGateRules {
                receiver_not_online_for: Duration::ZERO,
                ..RULES
            },
            Some(IGateRulesError::ReceiverNotOnlineFor),
        ),
    ];
    for (rules, error) in cases {
        let made = IGate::new(header()?, rules);
        assert_eq!(made.err(), error, "{rules:?}");
    }
    Ok(())
}

#[test]
fn a_line_for_the_internet_says_whether_a_message_can_go_back() -> TestResult {
    let now = Instant::now();
    let address: ax25_codec::Ax25Address = "N0CALL-7".parse()?;
    let mut both = gateway(IGateRules {
        max_digipeaters: 1,
        ..RULES
    })?;
    let mut receive_only = IGate::receive_only(address);
    for (packet, expected) in [
        ("W1AW>APZ001,WIDE1-1:>Near", "W1AW>APZ001,WIDE1-1,qAR,"),
        ("W1AW>APZ001,WIDE1-1*:>Near", "W1AW>APZ001,WIDE1-1*,qAR,"),
        (
            "W1AW>APZ001,N0TEST*,WIDE2*:>Far",
            "W1AW>APZ001,N0TEST*,WIDE2*,qAO,",
        ),
    ] {
        let packet = parse(packet)?;
        let line = both.pass_to_internet(&packet, now)?;
        let line = String::from_utf8_lossy(line.as_bytes()).into_owned();
        assert!(line.starts_with(expected), "{line}");
        let line = receive_only.pass_to_internet(&packet, now)?;
        let line = String::from_utf8_lossy(line.as_bytes()).into_owned();
        assert!(line.contains(",qAO,N0CALL-7:"), "{line}");
    }
    Ok(())
}

#[test]
fn the_rules_of_the_network_keep_a_packet_off_the_internet() -> TestResult {
    let mut gateway = gateway(RULES)?;
    let packet = parse("W1AW>APZ001,NOGATE:>Stay here")?;
    let line = gateway.pass_to_internet(&packet, Instant::now());
    assert!(
        matches!(
            line,
            Err(IGateFormatError::GatingRefused(
                IGateError::PathBlocksGating
            ))
        ),
        "{line:?}"
    );
    Ok(())
}

#[test]
fn a_message_goes_out_inside_of_a_packet_of_the_gateway() -> TestResult {
    let now = Instant::now();
    let with_line_end = format!("{MESSAGE}\r\n");
    for line in [MESSAGE, &with_line_end] {
        let mut gateway = gateway_near_receiver(RULES, now)?;
        assert_eq!(transmits(&mut gateway, line, now)?, TRANSMITTED, "{line}");
    }
    Ok(())
}

#[test]
fn a_message_that_is_no_ascii_goes_out_with_its_bytes() -> TestResult {
    let now = Instant::now();
    // The text is valid UTF-8 in the first message, and not in the second one.
    for text in [b"\xC3\xBCber".as_slice(), b"\xC1\x82"] {
        let line = [b"W1AW>APZ001,qAC,SRV::N0TEST   :", text].concat();
        let mut gateway = gateway_near_receiver(RULES, now)?;
        let packet = gateway.pass_to_radio(&line, now)?;
        let information = [b"}W1AW>APZ001,TCPIP,N0CALL-7*::N0TEST   :", text].concat();
        assert_eq!(packet.information(), information, "{text:02X?}");
    }
    Ok(())
}

#[test]
fn the_names_in_a_packet_from_the_internet_stay_as_they_are() -> TestResult {
    let now = Instant::now();
    for (source, destination) in [
        ("N0CALL-WX", "APRS"),
        ("n0call-ts", "apz001"),
        ("GATEWAY9", "APZ001"),
        ("W1AW", "N0CALL-TS"),
    ] {
        let mut gateway = gateway_near_receiver(RULES, now)?;
        for information in [":N0TEST   :Hello{123", "!4903.50N/07201.75W-Test"] {
            let line = format!("{source}>{destination},TCPIP*,qAC,SRV:{information}");
            assert_eq!(
                transmits(&mut gateway, &line, now)?,
                format!(
                    "N0CALL-7>APZ002,WIDE1-1,WIDE2-1:\
                     }}{source}>{destination},TCPIP,N0CALL-7*:{information}"
                ),
                "{line}"
            );
        }
    }
    Ok(())
}

#[test]
fn only_messages_to_stations_near_the_gateway_go_out() -> TestResult {
    let now = Instant::now();
    let mut gateway = gateway_near_receiver(RULES, now)?;
    hears(
        &mut gateway,
        "BLN1>APZ001:>A station with the name of a bulletin",
        now,
    )?;
    for (line, reason) in [
        (
            "W1AW>APZ001,TCPIP*,qAC,SRV::N0TEST-9 :Hello{123",
            NotTransmitted::ReceiverNotNear,
        ),
        (
            "W1AW>APZ001,TCPIP*,qAC,SRV::N0CALL-7 :Hello{123",
            NotTransmitted::ForThisGateway,
        ),
        (
            "W1AW>APZ001,TCPIP*,qAC,SRV::NWS-WARN :AR_ASHLEY,{S9JbA",
            NotTransmitted::NoMessage,
        ),
        (
            "W1AW>APZ001,TCPIP*,qAC,SRV::BLN1     :Meeting tonight",
            NotTransmitted::NoMessage,
        ),
        (
            "W1AW>APZ001,TCPIP*,qAC,SRV:!4903.50N/07201.75W-Test",
            NotTransmitted::NoMessage,
        ),
        (
            "W1AW>APZ001,TCPIP*,qAC,SRV:>On the air",
            NotTransmitted::NoMessage,
        ),
        (
            "W1AW>APZ001,TCPIP*,qAC,SRV:?APRS?",
            NotTransmitted::NoMessage,
        ),
    ] {
        assert_eq!(transmits(&mut gateway, line, now), Err(reason), "{line}");
    }
    Ok(())
}

#[test]
fn a_receive_only_gateway_transmits_nothing() -> TestResult {
    let now = Instant::now();
    let mut gateway = IGate::receive_only("N0CALL-7".parse()?);
    hears(&mut gateway, "N0TEST>APZ001:>On the air", now)?;
    assert_eq!(
        transmits(&mut gateway, MESSAGE, now),
        Err(NotTransmitted::ReceiveOnly),
        "a message that another gateway would transmit"
    );
    Ok(())
}

#[test]
fn a_path_can_forbid_to_transmit_a_message() -> TestResult {
    let now = Instant::now();
    let mut gateway = gateway_near_receiver(RULES, now)?;
    for line in [
        "N0CALL>APRS,TCPXX*,qAX,SRV::N0TEST   :Hello{123",
        "W1AW>APZ001,NOGATE-1*::N0TEST   :Hello{123",
        "W1AW>APZ001,RFONLY-AA::N0TEST   :Hello{123",
    ] {
        assert_eq!(
            transmits(&mut gateway, line, now),
            Err(NotTransmitted::PathForbidsIt),
            "{line}"
        );
    }
    Ok(())
}

#[test]
fn a_receiver_behind_too_many_digipeaters_gets_no_message() -> TestResult {
    let now = Instant::now();
    let mut gateway = gateway(IGateRules {
        max_digipeaters: 1,
        ..RULES
    })?;
    let far = "N0TEST>APZ001,WIDE1-1*,WIDE2-1*,WIDE3-1:>Two digipeaters";
    hears(&mut gateway, far, now)?;
    assert_eq!(
        transmits(&mut gateway, MESSAGE, now),
        Err(NotTransmitted::ReceiverNotNear),
        "two digipeaters"
    );
    let from_far = "N0TEST>APZ001,qAR,SRV::W1AW-3   :Hello{1";
    hears(&mut gateway, "W1AW-3>APZ001:>On the air", now)?;
    assert_eq!(
        transmits(&mut gateway, from_far, now),
        Err(NotTransmitted::SenderOnRadio),
        "the far station is on the radio itself"
    );
    let near = "N0TEST>APZ001,WIDE1-1*,WIDE3-1:>One digipeater";
    hears(&mut gateway, near, now)?;
    assert_eq!(
        transmits(&mut gateway, MESSAGE, now)?,
        TRANSMITTED,
        "one digipeater"
    );
    Ok(())
}

#[test]
fn each_rule_has_its_own_time() -> TestResult {
    let short = Duration::from_secs(10);
    let start = Instant::now();
    let just_before = start + Duration::from_nanos(9_999_999_999);
    let on_the_air = ["N0TEST>APZ001:>On the air"];
    let sender_too = ["N0TEST>APZ001:>On the air", "W1AW>APZ001:>On the air"];
    let online = "N0TEST>APZ001,TCPIP*,qAC,SRV:>On the Internet";
    let cases = [
        (
            IGateRules {
                receiver_heard_within: short,
                ..RULES
            },
            on_the_air.as_slice(),
            None,
            // Goes out, and then not any more.
            [None, Some(NotTransmitted::ReceiverNotNear)],
        ),
        (
            IGateRules {
                sender_not_heard_for: short,
                ..RULES
            },
            sender_too.as_slice(),
            None,
            [Some(NotTransmitted::SenderOnRadio), None],
        ),
        (
            IGateRules {
                receiver_not_online_for: short,
                ..RULES
            },
            on_the_air.as_slice(),
            Some(online),
            [Some(NotTransmitted::ReceiverOnline), None],
        ),
    ];
    for (rules, heard, line, expected) in cases {
        let mut gateway = gateway(rules)?;
        for packet in heard {
            hears(&mut gateway, packet, start)?;
        }
        if let Some(line) = line {
            let result = transmits(&mut gateway, line, start);
            assert_eq!(result, Err(NotTransmitted::NoMessage), "{line}");
        }
        for (now, expected) in [just_before, start + short].into_iter().zip(expected) {
            assert_eq!(
                transmits(&mut gateway, MESSAGE, now).err(),
                expected,
                "{rules:?} after {:?}",
                now.duration_since(start)
            );
        }
    }
    Ok(())
}

#[test]
fn a_station_that_transmits_packets_from_the_internet_is_a_gateway() -> TestResult {
    let now = Instant::now();
    for (source, information, is_gateway) in [
        ("IGATE-1", "}W1AW>APZ001,TCPIP,N0CALL*:>text", true),
        ("IGATE-2", "}W1AW>APZ001,WIDE1-1,tcpxx-1*:>text", true),
        ("IGATE-3", "}N0CALL-WX>APRS,TCPIP*:", true),
        ("RELAY-1", "}W1AW>TCPIP,WIDE1-1*:>text", false),
        ("RELAY-2", "}TCPIP>APRS:>text", false),
        ("RELAY-3", "}W1AW>APZ001,TCPIPX*:>text", false),
        ("RELAY-4", "}W1AW>APZ001,TCPIP*", false),
        ("RELAY-5", "W1AW>APZ001,TCPIP*:>text", false),
        ("RELAY-6", "", false),
    ] {
        let mut gateway = gateway_near_receiver(RULES, now)?;
        hears(&mut gateway, &format!("{source}>APRS:{information}"), now)?;
        let to = format!("W1AW>APZ001,TCPIP*,qAC,SRV::{source:9}:Hello{{1");
        assert_eq!(
            transmits(&mut gateway, &to, now).err(),
            is_gateway.then_some(NotTransmitted::ReceiverOnline),
            "to {source} {information}"
        );
        let from = format!("{source}>APZ001,qAR,SRV::N0TEST   :Hello{{1");
        assert_eq!(
            transmits(&mut gateway, &from, now).err(),
            (!is_gateway).then_some(NotTransmitted::SenderOnRadio),
            "from {source} {information}"
        );
    }
    Ok(())
}

#[test]
fn an_acknowledgement_goes_by_the_rules_of_a_message() -> TestResult {
    let now = Instant::now();
    let mut gateway = gateway_near_receiver(RULES, now)?;
    let ack = "W1AW>APZ001,TCPIP*,qAC,SRV::N0TEST   :ack123";
    assert_eq!(
        transmits(&mut gateway, ack, now)?,
        "N0CALL-7>APZ002,WIDE1-1,WIDE2-1:}W1AW>APZ001,TCPIP,N0CALL-7*::N0TEST   :ack123",
        "to a station near the gateway"
    );
    let online = "N0TEST>APZ001,TCPIP*,qAC,SRV:>On the Internet";
    let _refused = transmits(&mut gateway, online, now);
    assert_eq!(
        transmits(&mut gateway, ack, now),
        Err(NotTransmitted::ReceiverOnline),
        "to one on the Internet"
    );
    Ok(())
}

#[test]
fn the_next_position_of_the_sender_follows_a_message() -> TestResult {
    let now = Instant::now();
    let position = "W1AW>APZ001,TCPIP*,qAC,SRV:!4903.50N/07201.75W-Test";
    let mut gateway = gateway_near_receiver(RULES, now)?;
    assert_eq!(
        transmits(&mut gateway, MESSAGE, now)?,
        TRANSMITTED,
        "message"
    );
    assert_eq!(
        transmits(&mut gateway, position, now)?,
        "N0CALL-7>APZ002,WIDE1-1,WIDE2-1:}W1AW>APZ001,TCPIP,N0CALL-7*:!4903.50N/07201.75W-Test",
        "the first position"
    );
    assert_eq!(
        transmits(&mut gateway, position, now),
        Err(NotTransmitted::NoMessage),
        "the second position"
    );

    let _message = gateway.pass_to_radio(MESSAGE, now)?;
    assert_eq!(
        transmits(&mut gateway, position, now + MINUTE),
        Err(NotTransmitted::ReceiverNotNear),
        "the receiver has gone"
    );
    Ok(())
}

#[test]
fn a_position_whose_path_forbids_it_does_not_follow_a_message() -> TestResult {
    let now = Instant::now();
    for path in ["NOGATE-1*", "RFONLY-AA", "TCPXX*", "qAX", "qAZ"] {
        let mut gateway = gateway_near_receiver(RULES, now)?;
        let _message = gateway.pass_to_radio(MESSAGE, now)?;
        let position = format!("W1AW>APZ001,{path}:!4903.50N/07201.75W-Test");
        assert_eq!(
            transmits(&mut gateway, &position, now),
            Err(NotTransmitted::PathForbidsIt),
            "{path}"
        );
        let allowed = "W1AW>APZ001,TCPIP*,qAC,SRV:!4903.50N/07201.75W-Test";
        assert_eq!(
            transmits(&mut gateway, allowed, now),
            Err(NotTransmitted::NoMessage),
            "{path}: it was the next one all the same"
        );
    }
    Ok(())
}

#[test]
fn a_line_that_cannot_be_read_says_why() -> TestResult {
    let now = Instant::now();
    let mut gateway = gateway_near_receiver(RULES, now)?;
    for line in [
        b"# T2TEST comment of the server".as_slice(),
        b"W1AW>APZ001,qAC,SRV::N0TEST   :hello\r\nEVIL>APRS:forged\r\n",
        "W1AW>APZ001,qAC,S\u{c9}RV::N0TEST   :hello".as_bytes(),
        b"W1AW>APZ001,qAC,SR\x01V::N0TEST   :hello",
        b"W1AW>APZ001,WIDE1-ABC::N0TEST   :hello",
    ] {
        let result = gateway.pass_to_radio(line, now);
        assert!(
            matches!(result, Err(NotTransmitted::NoPacket(_))),
            "{result:?}"
        );
    }
    for line in [
        "W1AW>APZ001,qAC,SRV::SHORT:message",
        "W1AW>APZ001,qAC,SRV:!4903.50N",
    ] {
        let result = gateway.pass_to_radio(line, now);
        assert!(
            matches!(result, Err(NotTransmitted::Unreadable(_))),
            "{result:?}"
        );
    }
    Ok(())
}

#[test]
fn a_packet_of_the_gateway_has_at_most_256_bytes() -> TestResult {
    let now = Instant::now();
    let around = "}W1AW>APZ001,TCPIP,N0CALL-7*:".len();
    let position = "!4903.50N/07201.75W-";
    for (length, error) in [(256, None), (257, Some(NotTransmitted::TooLong(257)))] {
        let mut gateway = gateway_near_receiver(RULES, now)?;
        let _message = gateway.pass_to_radio(MESSAGE, now)?;
        let comment = "x".repeat(length - around - position.len());
        let line = format!("W1AW>APZ001,TCPIP*,qAC,SRV:{position}{comment}");
        let result = gateway.pass_to_radio(line, now);
        if let Ok(packet) = &result {
            assert_eq!(packet.information().len(), length, "bytes of information");
        }
        assert_eq!(result.err(), error, "{length} bytes");
    }
    Ok(())
}
