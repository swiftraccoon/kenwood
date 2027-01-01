//! Rules of the server session. A rule that holds for every protocol is tested
//! with every protocol.

use std::time::Instant;

use super::{RejectReason, ServerEvent, ServerSessionCore, ServerStateKind, UnlinkReason};
use crate::codec::{DecodeError, Packet};
use crate::diagnostic::NullSink;
use crate::session::client::VoiceEndReason;
use crate::session::fixtures::{
    FIRST, FRAME, HEADER, LINK2_OF_ANOTHER, LINKS, Link, PEER, SECOND, ms, opening, stream,
    superframe,
};
use crate::types::{Callsign, FrameSequence, Module, ProtocolKind, StreamId};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const FIVE: FrameSequence = FrameSequence::new(5).unwrap();
const STATION: Callsign = Callsign::from_wire_bytes(*b"W1AW    ");

const LINKED: ServerEvent = ServerEvent::ClientLinked {
    peer: PEER,
    callsign: STATION,
    module: Module::C,
};

/// Session for a station that has not linked. Module C is the default.
const fn new_core(link: &Link) -> ServerSessionCore {
    ServerSessionCore::new(link.protocol, PEER, Module::C)
}

/// Reads `datagram` and passes it to the session.
fn take(core: &mut ServerSessionCore, now: Instant, datagram: &[u8]) -> Result<(), DecodeError> {
    let packet = Packet::decode(core.protocol_kind(), datagram, &mut NullSink)?;
    core.handle_packet(now, packet);
    Ok(())
}

/// Session with a linked station.
fn linked(link: &Link) -> Result<ServerSessionCore, DecodeError> {
    let mut core = new_core(link);
    for (request, _) in link.steps {
        take(&mut core, Instant::now(), request)?;
    }
    drop((sent(&mut core), events(&mut core)));
    Ok(core)
}

fn sent(core: &mut ServerSessionCore) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| core.pop_transmit())
        .map(|transmit| {
            assert_eq!(transmit.dst, PEER, "packets go to the station");
            transmit.payload
        })
        .collect()
}

fn events(core: &mut ServerSessionCore) -> Vec<ServerEvent> {
    std::iter::from_fn(|| core.pop_event()).collect()
}

/// Module of the linked station, and that of the reflector.
fn modules(core: &ServerSessionCore) -> (Option<Module>, Option<Module>) {
    (core.client_module(), core.reflector_module())
}

const fn started(stream_id: StreamId) -> ServerEvent {
    ServerEvent::ClientStreamStarted {
        peer: PEER,
        module: Module::C,
        stream_id,
        header: HEADER,
    }
}

const fn frame(stream_id: StreamId, seq: u8) -> ServerEvent {
    ServerEvent::ClientStreamFrame {
        peer: PEER,
        module: Module::C,
        stream_id,
        seq,
        frame: FRAME,
    }
}

const fn ended(stream_id: StreamId) -> ServerEvent {
    ServerEvent::ClientStreamEnded {
        peer: PEER,
        module: Module::C,
        stream_id,
        reason: VoiceEndReason::Eot,
    }
}

#[test]
fn a_station_links_in_the_steps_of_its_protocol() -> TestResult {
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = new_core(link);
        assert_eq!(
            (core.peer(), core.protocol_kind()),
            (PEER, protocol),
            "{protocol}: what the session was made for"
        );
        for (request, answer) in link.steps {
            assert_eq!(
                (core.state_kind(), modules(&core), events(&mut core)),
                (ServerStateKind::Unknown, (None, None), Vec::new()),
                "{protocol}: not linked yet"
            );
            assert_eq!(core.client_callsign(), None, "{protocol}: nobody yet");
            take(&mut core, Instant::now(), request)?;
            assert_eq!(sent(&mut core), [*answer], "{protocol}: answer");
        }
        // DPlus requests name no module of the station.
        let module = match protocol {
            ProtocolKind::DPlus => Module::C,
            ProtocolKind::DExtra | ProtocolKind::Dcs => Module::B,
        };
        assert_eq!(
            (core.state_kind(), modules(&core), events(&mut core)),
            (
                ServerStateKind::Linked,
                (Some(module), Some(Module::C)),
                vec![LINKED]
            ),
            "{protocol}: linked"
        );
        assert_eq!(core.client_callsign(), Some(STATION), "{protocol}: who");
    }
    Ok(())
}

#[test]
fn a_repeated_request_is_answered_and_ends_nothing() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let stream = stream(protocol, FIRST);
        let mut core = linked(link)?;
        take(&mut core, now, &opening(stream))?;
        drop(events(&mut core));
        for (request, answer) in link.steps {
            take(&mut core, now, request)?;
            assert_eq!(sent(&mut core), [*answer], "{protocol}: answer");
        }
        assert_eq!(
            events(&mut core),
            [LINKED],
            "{protocol}: the last request reports the link again"
        );
        take(&mut core, now, &stream.encode_frame(FIVE, &FRAME))?;
        assert_eq!(
            events(&mut core),
            [frame(FIRST, 5)],
            "{protocol}: the stream goes on"
        );
    }
    Ok(())
}

/// The unlink of a station can get lost, and the station can begin anew with
/// other settings.
#[test]
fn a_request_for_another_link_replaces_the_first() -> TestResult {
    let now = Instant::now();
    let other = Callsign::from_wire_bytes(*b"N0CALL  ");
    // Another callsign, another module, and another module of the reflector.
    let changes = [
        (b"N0CALL  BC", other, Module::B, Module::C),
        (b"W1AW    AC", STATION, Module::A, Module::C),
        (b"W1AW    BD", STATION, Module::B, Module::D),
    ];
    for link in &LINKS {
        let protocol = link.protocol;
        let (first, _) = link.steps.first().ok_or("a link has a step")?;
        let requests = match protocol {
            // Its requests name no modules.
            ProtocolKind::DPlus => vec![(
                LINK2_OF_ANOTHER.to_vec(),
                b"\x08\xC0\x04\0OKRW".to_vec(),
                (other, Module::C, Module::C),
            )],
            ProtocolKind::DExtra | ProtocolKind::Dcs => changes
                .map(|(names, callsign, module, reflector_module)| {
                    let rest = first.get(names.len()..).unwrap_or_default();
                    let request = [names.as_slice(), rest].concat();
                    let answer = [names.as_slice(), b"ACK\0"].concat();
                    (request, answer, (callsign, module, reflector_module))
                })
                .to_vec(),
        };
        for (request, answer, (callsign, module, reflector_module)) in requests {
            let text = request.escape_ascii();
            let mut core = linked(link)?;
            take(&mut core, now, &opening(stream(protocol, FIRST)))?;
            drop(events(&mut core));

            take(&mut core, now, &request)?;
            assert_eq!(sent(&mut core), [answer], "{protocol}: answer to {text}");
            let expected = [
                ServerEvent::ClientUnlinked {
                    peer: PEER,
                    callsign: STATION,
                    module: Module::C,
                    reason: UnlinkReason::Replaced,
                },
                ServerEvent::ClientLinked {
                    peer: PEER,
                    callsign,
                    module: reflector_module,
                },
            ];
            assert_eq!(events(&mut core), expected, "{protocol}: {text}");
            assert_eq!(
                (core.client_callsign(), modules(&core), core.stream_id()),
                (Some(callsign), (Some(module), Some(reflector_module)), None),
                "{protocol}: {text}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_station_chooses_its_module_if_its_request_can_name_one() -> TestResult {
    for link in &LINKS {
        let mut core = ServerSessionCore::new(link.protocol, PEER, Module::D);
        for (request, _) in link.steps {
            take(&mut core, Instant::now(), request)?;
        }
        let expected = match link.protocol {
            ProtocolKind::DPlus => Module::D,
            ProtocolKind::DExtra | ProtocolKind::Dcs => Module::C,
        };
        assert_eq!(core.reflector_module(), Some(expected), "{}", link.protocol);
    }
    Ok(())
}

#[test]
fn the_second_dplus_request_counts_only_behind_the_first() -> TestResult {
    let [link, ..] = &LINKS;
    let mut core = new_core(link);
    let (request, _) = link.steps.last().ok_or("a link has a step")?;
    take(&mut core, Instant::now(), request)?;
    assert_eq!(
        (core.state_kind(), events(&mut core), sent(&mut core)),
        (ServerStateKind::Unknown, Vec::new(), Vec::new()),
        "the request is ignored"
    );
    Ok(())
}

#[test]
fn only_the_linked_station_gets_its_poll_back() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = new_core(link);
        take(&mut core, now, link.poll)?;
        assert_eq!(sent(&mut core).len(), 0, "{protocol}: before the link");

        let mut core = linked(link)?;
        take(&mut core, now, link.poll)?;
        assert_eq!(sent(&mut core), [link.poll], "{protocol}: the same bytes");
        let other: &[u8] = match protocol {
            // This poll names nobody.
            ProtocolKind::DPlus => continue,
            ProtocolKind::DExtra => b"N0CALL  \0",
            ProtocolKind::Dcs => b"N0CALL  \0DCS030  ",
        };
        take(&mut core, now, other)?;
        assert_eq!(sent(&mut core).len(), 0, "{protocol}: another station");
        assert_eq!(events(&mut core), [], "{protocol}: polls are not reported");
    }
    Ok(())
}

#[test]
fn a_session_ends_with_the_link_of_its_station() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = linked(link)?;
        let others: &[&[u8]] = match protocol {
            ProtocolKind::DPlus => &[],
            ProtocolKind::DExtra => &[b"N0CALL  B \0", b"W1AW    A \0"],
            ProtocolKind::Dcs => &[b"N0CALL  B \0DCS030  ", b"W1AW    A \0DCS030  "],
        };
        for other in others {
            take(&mut core, now, other)?;
            assert_eq!(
                (core.state_kind(), sent(&mut core).len()),
                (ServerStateKind::Linked, 0),
                "{protocol}: {} is not this station",
                other.escape_ascii()
            );
        }

        take(&mut core, now, link.unlink)?;
        assert_eq!(sent(&mut core), [link.unlinked], "{protocol}: answer");
        let unlinked = ServerEvent::ClientUnlinked {
            peer: PEER,
            callsign: STATION,
            module: Module::C,
            reason: UnlinkReason::Requested,
        };
        assert_eq!(events(&mut core), [unlinked], "{protocol}: event");

        let stream = stream(protocol, FIRST);
        let requests = link.steps.iter().map(|(request, _)| *request);
        for packet in requests.chain([link.poll, link.unlink, &opening(stream)]) {
            take(&mut core, now, packet)?;
        }
        assert_eq!(
            (core.state_kind(), events(&mut core), sent(&mut core)),
            (ServerStateKind::Closed, Vec::new(), Vec::new()),
            "{protocol}: a closed session ignores everything"
        );
    }
    Ok(())
}

/// `ircDDBGateway` ends its requests with a zero and expects no answer.
#[test]
fn a_dextra_reflector_confirms_the_end_as_the_link_request_asked() -> TestResult {
    let now = Instant::now();
    let confirmed: &[&[u8]] = &[b"DISCONNECTED"];
    for (request, unlink, answer) in [
        (b"W1AW    BC\x0B", b"W1AW    B \0", confirmed),
        (b"W1AW    BC\0", b"W1AW    B \0", &[]),
        // Another reflector gets its request back.
        (b"XRF001  BC\0", b"XRF001  B \0", &[b"XRF001  B \0"]),
        (b"XRF001  BC\x0B", b"XRF001  B \0", confirmed),
        (b"XLX001  BC\0", b"XLX001  B \0", &[]),
    ] {
        let text = request.escape_ascii();
        let mut core = ServerSessionCore::new(ProtocolKind::DExtra, PEER, Module::C);
        take(&mut core, now, request)?;
        assert_eq!(sent(&mut core).len(), 1, "{text}: accepted");
        take(&mut core, now, unlink)?;
        assert_eq!(sent(&mut core), answer, "{text}: answer to the unlink");
        assert_eq!(core.state_kind(), ServerStateKind::Closed, "{text}");
    }
    Ok(())
}

#[test]
fn a_station_that_never_linked_cannot_unlink() -> TestResult {
    for link in &LINKS {
        let mut core = new_core(link);
        take(&mut core, Instant::now(), link.unlink)?;
        assert_eq!(
            (core.state_kind(), events(&mut core), sent(&mut core)),
            (ServerStateKind::Unknown, Vec::new(), Vec::new()),
            "{}: the request is ignored",
            link.protocol
        );
    }
    Ok(())
}

#[test]
fn a_dplus_station_that_gives_up_half_way_was_never_linked() -> TestResult {
    let [link, ..] = &LINKS;
    let mut core = new_core(link);
    let (request, answer) = link.steps.first().ok_or("a link has a step")?;
    take(&mut core, Instant::now(), request)?;
    take(&mut core, Instant::now(), link.unlink)?;
    assert_eq!(
        sent(&mut core),
        [*answer, link.unlinked],
        "both are answered"
    );
    assert_eq!(
        (core.state_kind(), events(&mut core)),
        (ServerStateKind::Closed, Vec::new()),
        "the session is over, and nobody unlinked"
    );
    Ok(())
}

#[test]
fn packets_that_only_a_reflector_sends_are_ignored() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let (_, accepted) = link.steps.last().ok_or("a link has a step")?;
        let mut answers = vec![*accepted, link.refusal];
        match protocol {
            // A DPlus reflector returns the request of the station.
            ProtocolKind::DPlus => {}
            // The other one names nobody. `xlxd` ends a link with it.
            ProtocolKind::DExtra => answers.extend([link.unlinked, b"          \0"]),
            ProtocolKind::Dcs => answers.push(link.unlinked),
        }
        for (mut core, state) in [
            (new_core(link), ServerStateKind::Unknown),
            (linked(link)?, ServerStateKind::Linked),
        ] {
            for answer in &answers {
                take(&mut core, now, answer)?;
                assert_eq!(
                    (core.state_kind(), events(&mut core), sent(&mut core)),
                    (state, Vec::new(), Vec::new()),
                    "{protocol}: {}",
                    answer.escape_ascii()
                );
            }
        }
    }
    Ok(())
}

#[test]
fn a_stream_is_reported_once_however_often_its_header_comes() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = linked(link)?;
        let stream = stream(protocol, FIRST);
        let mut expected = vec![started(FIRST)];
        for _ in 0..3 {
            for header in stream.encode_start() {
                take(&mut core, now, &header)?;
            }
            for number in superframe() {
                take(&mut core, now, &stream.encode_frame(number, &FRAME))?;
                expected.push(frame(FIRST, number.get()));
            }
        }
        assert_eq!(
            (core.state_kind(), core.stream_id()),
            (ServerStateKind::Streaming, Some(FIRST)),
            "{protocol}: the stream runs"
        );
        take(&mut core, now, &stream.encode_end(FIVE))?;
        expected.push(ended(FIRST));
        assert_eq!(events(&mut core), expected, "{protocol}: stream");
        assert_eq!(
            (core.state_kind(), core.stream_id()),
            (ServerStateKind::Linked, None),
            "{protocol}: the stream has ended"
        );
        assert_eq!(sent(&mut core).len(), 0, "{protocol}: voice has no answer");
    }
    Ok(())
}

#[test]
fn voice_counts_only_behind_a_complete_link() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let stream = stream(protocol, FIRST);
        let mut core = new_core(link);
        let (_, earlier) = link.steps.split_last().ok_or("a link has a step")?;
        for (request, _) in earlier {
            take(&mut core, now, request)?;
        }
        for packet in [
            opening(stream),
            stream.encode_frame(FIVE, &FRAME),
            stream.encode_end(FIVE),
        ] {
            take(&mut core, now, &packet)?;
        }
        assert_eq!(
            (core.state_kind(), events(&mut core)),
            (ServerStateKind::Unknown, Vec::new()),
            "{protocol}: voice is ignored"
        );
    }
    Ok(())
}

#[test]
fn only_dcs_shows_a_stream_whose_first_packets_were_lost() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let stream = stream(protocol, FIRST);
        let mut core = linked(link)?;
        take(&mut core, now, &stream.encode_end(FIVE))?;
        assert_eq!(events(&mut core), [], "{protocol}: an end starts nothing");
        take(&mut core, now, &stream.encode_frame(FIVE, &FRAME))?;
        let expected = match protocol {
            ProtocolKind::Dcs => vec![started(FIRST), frame(FIRST, 5)],
            ProtocolKind::DPlus | ProtocolKind::DExtra => vec![],
        };
        assert_eq!(events(&mut core), expected, "{protocol}: frame");
    }
    Ok(())
}

#[test]
fn a_station_talks_in_one_stream_at_a_time() -> TestResult {
    let start = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let [first, second] = [FIRST, SECOND].map(|id| stream(protocol, id));
        let mut core = linked(link)?;
        take(&mut core, start, &opening(first))?;
        drop(events(&mut core));
        for packet in [
            opening(second),
            second.encode_frame(FIVE, &FRAME),
            second.encode_end(FIVE),
        ] {
            take(&mut core, start + ms(499), &packet)?;
        }
        assert_eq!(
            (events(&mut core), core.stream_id()),
            (Vec::new(), Some(FIRST)),
            "{protocol}: the first stream counts"
        );

        // Its end was lost.
        take(&mut core, start + ms(500), &opening(second))?;
        assert_eq!(
            (core.pop_event(), core.stream_id()),
            (Some(started(SECOND)), Some(SECOND)),
            "{protocol}: the second stream replaces it"
        );
        drop(events(&mut core));
        take(&mut core, start + ms(500), &first.encode_end(FIVE))?;
        assert_eq!(events(&mut core), [], "{protocol}: the first one is over");
        take(&mut core, start + ms(500), &second.encode_end(FIVE))?;
        assert_eq!(
            events(&mut core),
            [ended(SECOND)],
            "{protocol}: end of the second stream"
        );
    }
    Ok(())
}

#[test]
fn a_refusal_prints_the_words_of_the_program() {
    for (reason, words) in [
        (
            RejectReason::Banned {
                reason: "it sends noise".to_owned(),
            },
            "it sends noise",
        ),
        (
            RejectReason::Custom {
                code: 7,
                message: "closed for today".to_owned(),
            },
            "closed for today (code 7)",
        ),
        (RejectReason::Busy, "the reflector is full"),
        (RejectReason::MaxClients, "the module is full"),
        (
            RejectReason::UnknownModule,
            "the reflector has no such module",
        ),
    ] {
        assert_eq!(reason.to_string(), words, "{reason:?}");
    }
}
