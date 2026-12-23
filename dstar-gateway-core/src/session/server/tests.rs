//! Rules of the server session. A rule that holds for every protocol is tested
//! with every protocol.

use std::time::Instant;

use super::{ServerEvent, ServerSessionCore, ServerStateKind};
use crate::codec::{DecodeError, Packet};
use crate::diagnostic::NullSink;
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

/// Session of module C for a station that has not linked.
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

const fn started(stream_id: StreamId) -> ServerEvent {
    ServerEvent::ClientStreamStarted {
        peer: PEER,
        stream_id,
        header: HEADER,
    }
}

const fn frame(stream_id: StreamId, seq: u8) -> ServerEvent {
    ServerEvent::ClientStreamFrame {
        peer: PEER,
        stream_id,
        seq,
        frame: FRAME,
    }
}

const fn ended(stream_id: StreamId, seq: u8) -> ServerEvent {
    ServerEvent::ClientStreamEnded {
        peer: PEER,
        stream_id,
        seq,
    }
}

#[test]
fn a_station_links_in_the_steps_of_its_protocol() -> TestResult {
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = new_core(link);
        assert_eq!(
            (core.peer(), core.protocol_kind(), core.reflector_module()),
            (PEER, protocol, Module::C),
            "{protocol}: what the session was made for"
        );
        for (request, answer) in link.steps {
            assert_eq!(
                (
                    core.state_kind(),
                    core.client_callsign(),
                    core.client_module(),
                    events(&mut core)
                ),
                (ServerStateKind::Unknown, None, None, Vec::new()),
                "{protocol}: not linked yet"
            );
            take(&mut core, Instant::now(), request)?;
            assert_eq!(sent(&mut core), [*answer], "{protocol}: answer");
        }
        // DPlus requests name no module of the station.
        let module = match protocol {
            ProtocolKind::DPlus => Module::C,
            ProtocolKind::DExtra | ProtocolKind::Dcs => Module::B,
        };
        assert_eq!(
            (
                core.state_kind(),
                core.client_callsign(),
                core.client_module(),
                events(&mut core)
            ),
            (
                ServerStateKind::Linked,
                Some(STATION),
                Some(module),
                vec![LINKED]
            ),
            "{protocol}: linked"
        );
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

#[test]
fn a_linked_station_keeps_its_callsign_and_module() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = linked(link)?;
        let station = (core.client_callsign(), core.client_module());
        let (first, _) = link.steps.first().ok_or("a link has a step")?;
        // Another callsign, another module, and another module of the reflector.
        let requests = [b"N0CALL  BC\0", b"W1AW    AC\0", b"W1AW    BD\0"].map(|start| {
            let mut request = first.to_vec();
            for (place, byte) in request.iter_mut().zip(start) {
                *place = *byte;
            }
            request
        });
        let (requests, answer): (&[Vec<u8>], &[&[u8]]) = match protocol {
            ProtocolKind::DPlus => (&[LINK2_OF_ANOTHER.to_vec()], &[b"\x08\xC0\x04\0BUSY"]),
            ProtocolKind::DExtra | ProtocolKind::Dcs => (&requests, &[]),
        };
        for request in requests {
            take(&mut core, now, request)?;
            let text = request.escape_ascii();
            assert_eq!(sent(&mut core), answer, "{protocol}: answer to {text}");
            assert_eq!(events(&mut core), [], "{protocol}: {text}");
            assert_eq!(
                (core.client_callsign(), core.client_module()),
                station,
                "{protocol}: {text}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_request_for_another_module_links_nobody() -> TestResult {
    // DPlus requests name no module of the reflector.
    for link in LINKS
        .iter()
        .filter(|link| link.protocol != ProtocolKind::DPlus)
    {
        let mut core = ServerSessionCore::new(link.protocol, PEER, Module::D);
        for (request, _) in link.steps {
            take(&mut core, Instant::now(), request)?;
        }
        assert_eq!(
            (core.state_kind(), events(&mut core), sent(&mut core)),
            (ServerStateKind::Unknown, Vec::new(), Vec::new()),
            "{}: the station asks for module C, not D",
            link.protocol
        );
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
        let answer: &[&[u8]] = match protocol {
            ProtocolKind::DExtra => &[],
            ProtocolKind::DPlus | ProtocolKind::Dcs => &[link.unlinked],
        };
        assert_eq!(sent(&mut core), answer, "{protocol}: answer");
        assert_eq!(
            events(&mut core),
            [ServerEvent::ClientUnlinked { peer: PEER }],
            "{protocol}: event"
        );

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
fn packets_that_only_a_reflector_sends_are_ignored() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let (_, accepted) = link.steps.last().ok_or("a link has a step")?;
        for (mut core, state) in [
            (new_core(link), ServerStateKind::Unknown),
            (linked(link)?, ServerStateKind::Linked),
        ] {
            for answer in [*accepted, link.refusal] {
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
            if let Some(header) = stream.encode_header() {
                take(&mut core, now, &header)?;
            }
            for number in superframe() {
                take(&mut core, now, &stream.encode_frame(number, &FRAME))?;
                expected.push(frame(FIRST, number.get()));
            }
        }
        assert_eq!(
            core.state_kind(),
            ServerStateKind::Streaming,
            "{protocol}: the stream runs"
        );
        take(&mut core, now, &stream.encode_end(FIVE))?;
        expected.push(ended(FIRST, 0x45));
        assert_eq!(events(&mut core), expected, "{protocol}: stream");
        assert_eq!(
            core.state_kind(),
            ServerStateKind::Linked,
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
        assert_eq!(events(&mut core), [], "{protocol}: the first stream counts");

        // Its end was lost.
        take(&mut core, start + ms(500), &opening(second))?;
        assert_eq!(
            core.pop_event(),
            Some(started(SECOND)),
            "{protocol}: the second stream replaces it"
        );
        drop(events(&mut core));
        take(&mut core, start + ms(500), &first.encode_end(FIVE))?;
        assert_eq!(events(&mut core), [], "{protocol}: the first one is over");
        take(&mut core, start + ms(500), &second.encode_end(FIVE))?;
        assert_eq!(
            events(&mut core),
            [ended(SECOND, 0x45)],
            "{protocol}: end of the second stream"
        );
    }
    Ok(())
}
