//! Tests of the rules for calls. Nothing is sent here.

use dstar_gateway_core::slowdata::filler;
use dstar_gateway_core::{
    AMBE_SILENCE, Callsign, DSTAR_SYNC_BYTES, DstarHeader, Event, FrameSequence, HeaderFlag,
    HeaderFlags, Module, RelayRouting, SlowData, SlowDataBlock, SlowDataCollector,
    SlowDataTextMessage, StreamId, Suffix, VoiceEndReason, VoiceFrame,
};
use mmdvm::dstar::DstarEvent;

use super::{Action, Calls, Part};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const FIRST: StreamId = StreamId::new(0x1234).unwrap();
const SECOND: StreamId = StreamId::new(0x5678).unwrap();
const EVERYBODY: Callsign = Callsign::from_wire_bytes(*b"CQCQCQ  ");

/// N0CALL links from its module B to module C of a reflector.
fn routing() -> Result<RelayRouting, Box<dyn std::error::Error>> {
    Ok(RelayRouting {
        operator: "N0CALL".parse()?,
        local_module: Module::B,
        reflector: "REF030".parse()?,
        reflector_module: Module::C,
    })
}

/// A radio without a link.
fn unlinked() -> Result<Calls, Box<dyn std::error::Error>> {
    let mut calls = Calls::new("N0CALL".parse()?);
    let actions = calls.attach();
    assert!(actions.is_empty(), "{actions:?}");
    Ok(calls)
}

fn linked() -> Result<Calls, Box<dyn std::error::Error>> {
    let mut calls = unlinked()?;
    calls.link(routing()?);
    Ok(calls)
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
        Action::Tell(event) => Some(event.to_string()),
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
    assert!(calls.detach().is_empty(), "no call is left");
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
    let late = calls.on_reflector(&talks(FIRST, 20));
    assert!(late.is_empty(), "{late:?}");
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
    let old = calls.on_reflector(&talks(FIRST, 1));
    assert!(old.is_empty(), "a frame of the old call: {old:?}");
    let old = calls.on_reflector(&ends(FIRST, VoiceEndReason::Eot));
    assert!(old.is_empty(), "the end of the old call: {old:?}");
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

/// The radio calls this destination, and says a frame.
fn call(calls: &mut Calls, ur_call: [u8; 8]) -> Vec<Action> {
    let header = radio(Callsign::from_wire_bytes(ur_call));
    let mut actions = calls.on_radio(&DstarEvent::VoiceStart(header));
    actions.extend(calls.on_radio(&DstarEvent::VoiceData(frame(0, 0))));
    actions.extend(calls.on_radio(&DstarEvent::VoiceEnd));
    actions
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
            *b"W1AW    ",
            "The radio calls W1AW as N0CALL/D750. Only calls to CQCQCQ go to the reflector.",
        ),
    ] {
        let actions = call(&mut calls, ur_call);
        assert_eq!(
            told(&actions),
            [line, "N0CALL/D750 ended after 0.0 seconds."]
        );
        assert_eq!(to_reflector(&actions), [], "{line}");
    }
    Ok(())
}

#[test]
fn of_a_command_only_the_command_is_told() -> TestResult {
    let mut calls = linked()?;
    for (ur_call, line) in [
        (*b"REF030CL", "The radio asks for a link to REF030C."),
        (*b"XLX307DL", "The radio asks for a link to XLX307D."),
        (
            *b"       L",
            "The radio asks for the reflector that the program has linked.",
        ),
        (*b"       U", "The radio asks to end the link."),
        (*b"       I", "The radio asks what is linked."),
    ] {
        let actions = call(&mut calls, ur_call);
        assert_eq!(told(&actions), [line]);
        assert_eq!(to_reflector(&actions), [], "{line}");
    }
    Ok(())
}

#[test]
fn without_a_reflector_nobody_hears_the_radio() -> TestResult {
    let mut calls = unlinked()?;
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
    Ok(())
}

/// The slow data of a text, and what follows it.
fn text_frames(text: &str) -> Result<Vec<VoiceFrame>, Box<dyn std::error::Error>> {
    let text: SlowDataTextMessage = text.parse()?;
    let blocks = text.blocks().into_iter().flat_map(SlowDataBlock::fragments);
    let mut fragments = std::iter::once(DSTAR_SYNC_BYTES).chain(blocks);
    let mut frames = Vec::new();
    for value in 0..21 {
        frames.push(VoiceFrame {
            ambe: AMBE_SILENCE,
            slow_data: fragments.next().unwrap_or(filler(number(value)?)),
        });
    }
    Ok(frames)
}

#[test]
fn a_text_is_told_once() -> TestResult {
    let mut calls = linked()?;
    let _begun = calls.on_reflector(&begins(FIRST, station(*b"REF030 C")));
    let mut lines = Vec::new();
    for text in ["Hello from W1AW", "Hello from W1AW", "73"] {
        for (seq, frame) in (0..21).zip(text_frames(text)?) {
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
fn a_radio_that_goes_ends_both_calls() -> TestResult {
    let mut calls = linked()?;
    let _spoken = calls.on_radio(&DstarEvent::VoiceStart(radio(EVERYBODY)));
    let ended = calls.detach();
    assert_eq!(to_reflector(&ended), [end(0)?]);

    let _attached = calls.attach();
    let _begun = calls.on_reflector(&begins(FIRST, station(*b"REF030 C")));
    let _voice = calls.on_reflector(&talks(FIRST, 0));
    let ended = calls.detach();
    assert_eq!(to_radio(&ended), [end(1)?]);
    assert_eq!(told(&ended), ["W1AW/ID51 broke off after 0.0 seconds."]);
    let again = calls.detach();
    assert!(again.is_empty(), "{again:?}");
    Ok(())
}

#[test]
fn a_radio_that_comes_later_hears_the_rest_of_a_call() -> TestResult {
    let mut calls = Calls::new("N0CALL".parse()?);
    calls.link(routing()?);
    let mut unheard = calls.on_reflector(&begins(FIRST, station(*b"REF030 C")));
    for (seq, frame) in (0..21).zip(text_frames("Hello from W1AW")?) {
        unheard.extend(calls.on_reflector(&Event::VoiceFrame {
            stream_id: FIRST,
            seq,
            frame,
        }));
    }
    assert!(unheard.is_empty(), "nobody is there: {unheard:?}");

    assert_eq!(told(&calls.attach()), ["W1AW/ID51 talks."]);
    let heard = to_radio(&calls.on_reflector(&talks(FIRST, 0)));
    assert!(
        matches!(heard.as_slice(), [Part::Header(_), Part::Voice(..)]),
        "{heard:?}"
    );
    let ended = calls.on_reflector(&ends(FIRST, VoiceEndReason::Eot));
    assert_eq!(told(&ended), ["W1AW/ID51 ended after 0.4 seconds."]);
    Ok(())
}

#[test]
fn a_link_that_ends_ends_the_calls_there() -> TestResult {
    let mut calls = linked()?;
    let _begun = calls.on_reflector(&begins(FIRST, station(*b"REF030 C")));
    let _voice = calls.on_reflector(&talks(FIRST, 0));
    let ended = calls.unlink();
    assert_eq!(to_radio(&ended), [end(1)?]);
    assert_eq!(told(&ended), ["W1AW/ID51 broke off after 0.0 seconds."]);

    calls.link(routing()?);
    let _spoken = calls.on_radio(&DstarEvent::VoiceStart(radio(EVERYBODY)));
    let _voice = calls.on_radio(&DstarEvent::VoiceData(frame(0, 0)));
    let ended = calls.unlink();
    assert_eq!(to_reflector(&ended), [end(1)?]);
    assert_eq!(told(&ended), [""; 0], "the radio goes on talking");
    calls.link(routing()?);
    let voice = calls.on_radio(&DstarEvent::VoiceData(frame(1, 0)));
    assert!(
        voice.is_empty(),
        "the next link has no header of it: {voice:?}"
    );
    assert_eq!(
        told(&calls.on_radio(&DstarEvent::VoiceEnd)),
        ["N0CALL/D750 ended after 0.0 seconds."]
    );
    Ok(())
}

/// The header and the text of a call that the radio gets, which has a
/// beginning, 21 frames and an end.
fn read_answer(
    parts: &[Part],
) -> Result<(DstarHeader, SlowDataTextMessage), Box<dyn std::error::Error>> {
    let [Part::Header(header), frames @ .., Part::End(last)] = parts else {
        return Err(format!("no call: {parts:?}").into());
    };
    assert_eq!((frames.len(), last.get()), (21, 0));
    let mut slow_data = SlowDataCollector::new();
    let mut text = None;
    for (part, value) in frames.iter().zip(0..) {
        let Part::Voice(number, frame) = part else {
            return Err(format!("no voice: {part:?}").into());
        };
        assert_eq!((number.get(), frame.ambe), (value, AMBE_SILENCE));
        for received in slow_data.push(*number, frame.slow_data) {
            if let SlowData::Text(received) = received? {
                text = Some(received);
            }
        }
    }
    Ok((*header, text.ok_or("no text")?))
}

#[test]
fn an_answer_is_a_call_with_a_text() -> TestResult {
    let mut calls = linked()?;
    let answer = to_radio(&calls.answer("Linked to B:REF030C".parse()?));
    let (header, text) = read_answer(&answer)?;
    assert_eq!(text.text()?, "Linked to B:REF030C");
    let hotspot = Callsign::from_wire_bytes(*b"N0CALL B");
    let expected = DstarHeader {
        flags: HeaderFlags::NONE.with(HeaderFlag::Repeater, true),
        rpt2: hotspot,
        rpt1: hotspot,
        ur_call: EVERYBODY,
        my_call: Callsign::from_wire_bytes(*b"N0CALL  "),
        my_suffix: Suffix::EMPTY,
    };
    assert_eq!(header, expected);
    Ok(())
}

#[test]
fn an_answer_waits_until_the_radio_has_stopped() -> TestResult {
    let mut calls = linked()?;
    let _asked = calls.on_radio(&DstarEvent::VoiceStart(radio(EVERYBODY)));
    let early = calls.answer("first".parse()?);
    assert!(early.is_empty(), "{early:?}");
    let early = calls.answer("second".parse()?);
    assert!(early.is_empty(), "{early:?}");
    let ended = calls.on_radio(&DstarEvent::VoiceEnd);
    let (_header, text) = read_answer(&to_radio(&ended))?;
    assert_eq!(
        text.text()?,
        "second",
        "the older one is of no use any more"
    );

    let ended = call(&mut calls, *b"CQCQCQ  ");
    assert_eq!(to_radio(&ended), [], "it is said once");
    Ok(())
}

#[test]
fn an_answer_interrupts_a_call_on_the_reflector() -> TestResult {
    let mut calls = linked()?;
    let _begun = calls.on_reflector(&begins(FIRST, station(*b"REF030 C")));
    let first = to_radio(&calls.on_reflector(&talks(FIRST, 0)));
    let parts = to_radio(&calls.answer("No reflector linked".parse()?));
    let [cut, answer @ ..] = parts.as_slice() else {
        return Err("no answer".into());
    };
    assert_eq!(*cut, end(1)?);
    let _read = read_answer(answer)?;
    assert_eq!(
        to_radio(&calls.on_reflector(&talks(FIRST, 1))),
        [*first.first().ok_or("a header")?, voice(1)?],
        "the call goes on with its header"
    );
    Ok(())
}

#[test]
fn without_a_radio_nobody_gets_an_answer() -> TestResult {
    let mut calls = Calls::new("N0CALL".parse()?);
    let mut actions = calls.answer("No reflector linked".parse()?);
    actions.extend(calls.attach());
    actions.extend(call(&mut calls, *b"       U"));
    assert_eq!(to_radio(&actions), []);
    Ok(())
}

#[test]
fn a_call_that_is_too_long_for_the_echo_is_told() -> TestResult {
    let aborted = DstarEvent::EchoRecordingAborted { frame_limit: 3000 };
    assert_eq!(
        told(&unlinked()?.on_radio(&aborted)),
        ["The echo repeats no call of more than 60 seconds."]
    );
    Ok(())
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
