//! Tests of the relay of calls. None of them, nor of those in the modules
//! below, opens a port or a connection.

use dstar_gateway_core::slowdata::filler;
use dstar_gateway_core::{
    AMBE_SILENCE, Callsign, DSTAR_SYNC_BYTES, DstarHeader, Event, FrameSequence, HeaderFlag,
    HeaderFlags, Module, ProtocolKind, RelayRouting, SlowDataBlock, SlowDataTextMessage, StreamId,
    Suffix, VoiceEndReason, VoiceFrame,
};
use mmdvm::dstar::DstarEvent;

use super::calls::{Action, Calls, Part, Route};

mod callsign;
mod modem;
mod run;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const FIRST: StreamId = StreamId::new(0x1234).unwrap();
const SECOND: StreamId = StreamId::new(0x5678).unwrap();
const EVERYBODY: Callsign = Callsign::from_wire_bytes(*b"CQCQCQ  ");

/// N0CALL links from its module B to module C of a reflector.
fn route(protocol: ProtocolKind) -> Result<Route, Box<dyn std::error::Error>> {
    Ok(Route {
        protocol,
        ends: RelayRouting {
            operator: "N0CALL".parse()?,
            local_module: Module::B,
            reflector: "REF030".parse()?,
            reflector_module: Module::C,
        },
    })
}

fn linked() -> Result<Calls, Box<dyn std::error::Error>> {
    Ok(Calls::new(Some(route(ProtocolKind::DExtra)?)))
}

/// The header of W1AW/ID51 on this module of the reflector.
const fn station(module: [u8; 8]) -> DstarHeader {
    DstarHeader {
        flags: HeaderFlags::NONE,
        rpt2: Callsign::from_wire_bytes(module),
        rpt1: Callsign::from_wire_bytes(*b"W1AW   B"),
        ur_call: EVERYBODY,
        my_call: Callsign::from_wire_bytes(*b"W1AW    "),
        my_suffix: Suffix::from_wire_bytes(*b"ID51"),
    }
}

/// The header of a call that the radio makes.
fn radio(ur_call: Callsign) -> DstarHeader {
    DstarHeader {
        flags: HeaderFlags::NONE.with(HeaderFlag::Repeater, true),
        rpt2: Callsign::from_wire_bytes(*b"DIRECT  "),
        rpt1: Callsign::from_wire_bytes(*b"DIRECT  "),
        ur_call,
        my_call: Callsign::from_wire_bytes(*b"N0CALL  "),
        my_suffix: Suffix::from_wire_bytes(*b"D750"),
    }
}

const fn begins(stream_id: StreamId, header: DstarHeader) -> Event {
    Event::VoiceStart {
        stream_id,
        header,
        diagnostics: Vec::new(),
    }
}

/// A voice frame that is told apart by `voice`.
fn frame(number: u8, voice: u8) -> VoiceFrame {
    VoiceFrame {
        ambe: [voice; 9],
        slow_data: FrameSequence::new(number).map_or(DSTAR_SYNC_BYTES, filler),
    }
}

fn talks(stream_id: StreamId, seq: u8) -> Event {
    Event::VoiceFrame {
        stream_id,
        seq,
        frame: frame(seq, seq),
    }
}

const fn ends(stream_id: StreamId, reason: VoiceEndReason) -> Event {
    Event::VoiceEnd { stream_id, reason }
}

fn number(value: u8) -> Result<FrameSequence, Box<dyn std::error::Error>> {
    Ok(FrameSequence::new(value).ok_or("a frame number")?)
}

/// What the radio gets for the frame that [`talks`] makes.
fn voice(value: u8) -> Result<Part, Box<dyn std::error::Error>> {
    Ok(Part::Voice(number(value)?, frame(value, value)))
}

/// What the radio gets for a frame that is missing.
fn silence(value: u8) -> Result<Part, Box<dyn std::error::Error>> {
    let number = number(value)?;
    let frame = VoiceFrame {
        ambe: AMBE_SILENCE,
        slow_data: filler(number),
    };
    Ok(Part::Voice(number, frame))
}

fn end(value: u8) -> Result<Part, Box<dyn std::error::Error>> {
    Ok(Part::End(number(value)?))
}

fn to_radio(actions: &[Action]) -> Vec<Part> {
    let parts = actions.iter().filter_map(|action| match action {
        Action::Radio(part) => Some(*part),
        _ => None,
    });
    parts.collect()
}

fn to_reflector(actions: &[Action]) -> Vec<Part> {
    let parts = actions.iter().filter_map(|action| match action {
        Action::Reflector(_, part) => Some(*part),
        _ => None,
    });
    parts.collect()
}

fn told(actions: &[Action]) -> Vec<String> {
    let lines = actions.iter().filter_map(|action| match action {
        Action::Tell(news) => Some(news.to_string()),
        _ => None,
    });
    lines.collect()
}

#[test]
fn a_call_on_the_reflector_reaches_the_radio() -> TestResult {
    let mut calls = linked()?;
    let begun = calls.on_reflector(&begins(FIRST, station(*b"REF030 C")));
    assert_eq!(told(&begun), ["W1AW/ID51 talks."]);
    assert_eq!(to_radio(&begun), [], "the header waits for the voice");

    let hotspot = Callsign::from_wire_bytes(*b"N0CALL B");
    let header = DstarHeader {
        flags: HeaderFlags::NONE.with(HeaderFlag::Repeater, true),
        rpt2: hotspot,
        rpt1: hotspot,
        ..station(*b"REF030 C")
    };
    assert_eq!(
        to_radio(&calls.on_reflector(&talks(FIRST, 0))),
        [Part::Header(header), voice(0)?]
    );
    assert_eq!(to_radio(&calls.on_reflector(&talks(FIRST, 1))), [voice(1)?]);

    let ended = calls.on_reflector(&ends(FIRST, VoiceEndReason::Eot));
    assert_eq!(to_radio(&ended), [end(2)?]);
    assert_eq!(told(&ended), ["W1AW/ID51 ended after 0.0 seconds."]);
    assert_eq!(calls.end(), [], "no call is left");
    Ok(())
}

#[test]
fn a_call_without_an_end_breaks_off() -> TestResult {
    let mut calls = linked()?;
    let _begun = calls.on_reflector(&begins(FIRST, station(*b"REF030 C")));
    for count in 0..50 {
        let _voice = calls.on_reflector(&talks(FIRST, count % 21));
    }
    let ended = calls.on_reflector(&ends(FIRST, VoiceEndReason::Inactivity));
    assert_eq!(to_radio(&ended), [end(8)?]);
    assert_eq!(told(&ended), ["W1AW/ID51 broke off after 1.0 seconds."]);
    Ok(())
}

#[test]
fn missing_frames_are_silent_and_late_ones_are_dropped() -> TestResult {
    let mut calls = linked()?;
    let _begun = calls.on_reflector(&begins(FIRST, station(*b"REF030 C")));
    let _first = calls.on_reflector(&talks(FIRST, 18));
    assert_eq!(
        to_radio(&calls.on_reflector(&talks(FIRST, 1))),
        [silence(19)?, silence(20)?, silence(0)?, voice(1)?],
        "the frame with the number 0 keeps its synchronization pattern"
    );
    assert_eq!(calls.on_reflector(&talks(FIRST, 20)), []);
    assert_eq!(to_radio(&calls.on_reflector(&talks(FIRST, 2))), [voice(2)?]);
    Ok(())
}

#[test]
fn a_new_call_ends_the_one_before() -> TestResult {
    let mut calls = linked()?;
    let _begun = calls.on_reflector(&begins(FIRST, station(*b"REF030 C")));
    let _voice = calls.on_reflector(&talks(FIRST, 0));
    let next = calls.on_reflector(&begins(SECOND, station(*b"REF030 C")));
    assert_eq!(to_radio(&next), [end(1)?]);
    assert_eq!(
        told(&next),
        ["W1AW/ID51 broke off after 0.0 seconds.", "W1AW/ID51 talks."]
    );
    assert_eq!(
        calls.on_reflector(&talks(FIRST, 1)),
        [],
        "frames of the old call are dropped"
    );
    assert_eq!(
        calls.on_reflector(&ends(FIRST, VoiceEndReason::Eot)),
        [],
        "and its end does not end the new one"
    );
    assert_eq!(to_radio(&calls.on_reflector(&talks(SECOND, 0))).len(), 2);
    Ok(())
}

#[test]
fn the_radio_gets_nothing_while_it_talks() -> TestResult {
    let mut calls = linked()?;
    let _begun = calls.on_reflector(&begins(FIRST, station(*b"REF030 C")));
    let first = calls.on_reflector(&talks(FIRST, 0));
    let spoken = calls.on_radio(&DstarEvent::VoiceStart(radio(EVERYBODY)));
    assert_eq!(to_radio(&spoken), [end(1)?], "the call is cut off");
    assert_eq!(to_radio(&calls.on_reflector(&talks(FIRST, 1))), []);

    let _ended = calls.on_radio(&DstarEvent::VoiceEnd);
    let again = to_radio(&calls.on_reflector(&talks(FIRST, 2)));
    assert_eq!(
        again,
        [*to_radio(&first).first().ok_or("a header")?, voice(2)?],
        "the rest of the call begins with its header"
    );
    Ok(())
}

#[test]
fn a_call_of_the_radio_goes_to_the_reflector() -> TestResult {
    let mut calls = linked()?;
    let begun = calls.on_radio(&DstarEvent::VoiceStart(radio(EVERYBODY)));
    assert_eq!(told(&begun), ["The radio talks as N0CALL/D750."]);
    assert_eq!(
        to_reflector(&begun),
        [Part::Header(DstarHeader {
            flags: HeaderFlags::NONE,
            rpt2: Callsign::from_wire_bytes(*b"REF030 C"),
            rpt1: Callsign::from_wire_bytes(*b"N0CALL B"),
            ..radio(EVERYBODY)
        })]
    );

    let mut sent = Vec::new();
    for count in 0..23 {
        let frame = frame(count % 21, count);
        sent.extend(to_reflector(&calls.on_radio(&DstarEvent::VoiceData(frame))));
    }
    let numbers = sent.iter().filter_map(|part| match part {
        Part::Voice(number, _) => Some(number.get()),
        _ => None,
    });
    assert!(numbers.eq((0..21).chain([0, 1])), "{sent:?}");

    let ended = calls.on_radio(&DstarEvent::VoiceEnd);
    assert_eq!(to_reflector(&ended), [end(2)?]);
    assert_eq!(told(&ended), ["N0CALL/D750 ended after 0.5 seconds."]);
    Ok(())
}

#[test]
fn the_synchronization_pattern_begins_the_numbers_again() -> TestResult {
    let mut calls = linked()?;
    let _begun = calls.on_radio(&DstarEvent::VoiceStart(radio(EVERYBODY)));
    for number in 0..5 {
        let _voice = calls.on_radio(&DstarEvent::VoiceData(frame(number, 0)));
    }
    let next = calls.on_radio(&DstarEvent::VoiceData(frame(0, 7)));
    assert_eq!(
        to_reflector(&next),
        [Part::Voice(FrameSequence::ZERO, frame(0, 7))]
    );
    Ok(())
}

#[test]
fn only_calls_to_everybody_go_to_the_reflector() -> TestResult {
    let mut calls = linked()?;
    for (ur_call, line) in [
        (
            *b"       E",
            "The radio talks as N0CALL/D750 to the echo, which repeats it.",
        ),
        (
            *b"REF030CL",
            "The radio calls REF030CL as N0CALL/D750. Only calls to CQCQCQ go to the reflector.",
        ),
        (
            *b"W1AW    ",
            "The radio calls W1AW as N0CALL/D750. Only calls to CQCQCQ go to the reflector.",
        ),
    ] {
        let header = radio(Callsign::from_wire_bytes(ur_call));
        let mut actions = calls.on_radio(&DstarEvent::VoiceStart(header));
        assert_eq!(told(&actions), [line]);
        actions.extend(calls.on_radio(&DstarEvent::VoiceData(frame(0, 0))));
        actions.extend(calls.on_radio(&DstarEvent::VoiceEnd));
        assert_eq!(to_reflector(&actions), [], "{line}");
    }
    Ok(())
}

#[test]
fn without_a_reflector_nobody_hears_the_radio() {
    let mut calls = Calls::new(None);
    let mut actions = calls.on_radio(&DstarEvent::VoiceStart(radio(EVERYBODY)));
    actions.extend(calls.on_radio(&DstarEvent::VoiceData(frame(0, 0))));
    actions.extend(calls.on_radio(&DstarEvent::VoiceLost));
    assert_eq!(to_reflector(&actions), []);
    assert_eq!(
        told(&actions),
        [
            "The radio talks as N0CALL/D750. No reflector is linked, so nobody hears it.",
            "N0CALL/D750 broke off after 0.0 seconds.",
        ]
    );
}

#[test]
fn a_text_is_told_once() -> TestResult {
    let mut calls = linked()?;
    let _begun = calls.on_reflector(&begins(FIRST, station(*b"REF030 C")));
    let mut lines = Vec::new();
    for text in ["Hello from W1AW", "Hello from W1AW", "73"] {
        let text: SlowDataTextMessage = text.parse()?;
        let blocks = text.blocks().into_iter().flat_map(SlowDataBlock::fragments);
        let mut fragments = std::iter::once(DSTAR_SYNC_BYTES).chain(blocks);
        for seq in 0..21 {
            let frame = VoiceFrame {
                ambe: AMBE_SILENCE,
                slow_data: fragments.next().unwrap_or(filler(number(seq)?)),
            };
            lines.extend(told(&calls.on_reflector(&Event::VoiceFrame {
                stream_id: FIRST,
                seq,
                frame,
            })));
        }
    }
    assert_eq!(
        lines,
        [
            "W1AW/ID51 sends the text: Hello from W1AW",
            "W1AW/ID51 sends the text: 73",
        ]
    );
    Ok(())
}

#[test]
fn the_end_of_the_program_ends_both_calls() -> TestResult {
    let mut calls = linked()?;
    let _spoken = calls.on_radio(&DstarEvent::VoiceStart(radio(EVERYBODY)));
    let ended = calls.end();
    assert_eq!(to_reflector(&ended), [end(0)?]);

    let _begun = calls.on_reflector(&begins(FIRST, station(*b"REF030 C")));
    let _voice = calls.on_reflector(&talks(FIRST, 0));
    let ended = calls.end();
    assert_eq!(to_radio(&ended), [end(1)?]);
    assert_eq!(calls.end(), []);
    Ok(())
}

#[test]
fn a_ref_link_carries_the_calls_of_its_module_only() -> TestResult {
    let other = station(*b"REF030 A");
    let mut calls = Calls::new(Some(route(ProtocolKind::DPlus)?));
    let mut actions = calls.on_reflector(&begins(FIRST, other));
    actions.extend(calls.on_reflector(&talks(FIRST, 0)));
    actions.extend(calls.on_reflector(&ends(FIRST, VoiceEndReason::Eot)));
    assert_eq!(actions, [], "a call on module A");

    let through_rpt1 = DstarHeader {
        rpt1: Callsign::from_wire_bytes(*b"REF030 C"),
        ..other
    };
    for header in [station(*b"REF030 C"), through_rpt1] {
        let begun = calls.on_reflector(&begins(FIRST, header));
        assert!(told(&begun).contains(&"W1AW/ID51 talks.".to_owned()));
    }

    // The other protocols send one module only, under any name.
    let begun = linked()?.on_reflector(&begins(FIRST, other));
    assert_eq!(told(&begun), ["W1AW/ID51 talks."]);
    Ok(())
}

#[test]
fn a_call_that_is_too_long_for_the_echo_is_told() {
    let aborted = DstarEvent::EchoRecordingAborted { frame_limit: 3000 };
    assert_eq!(
        told(&Calls::new(None).on_radio(&aborted)),
        ["The echo repeats no call of more than 60 seconds."]
    );
}

#[test]
fn a_station_without_a_callsign_or_a_suffix_has_a_name() -> TestResult {
    let mut calls = linked()?;
    for (my_call, my_suffix, line) in [
        (*b"W1AW    ", *b"    ", "W1AW talks."),
        (
            *b"        ",
            *b"    ",
            "a station without a callsign talks.",
        ),
    ] {
        let header = DstarHeader {
            my_call: Callsign::from_wire_bytes(my_call),
            my_suffix: Suffix::from_wire_bytes(my_suffix),
            ..station(*b"REF030 C")
        };
        let begun = told(&calls.on_reflector(&begins(FIRST, header)));
        assert_eq!(begun.last().map(String::as_str), Some(line));
    }
    Ok(())
}
