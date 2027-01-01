//! Rules of the client session. A rule that holds for every protocol is tested
//! with every protocol.

use std::time::{Duration, Instant};

use super::{
    ClientProtocol, ClientStateKind, Configured, DExtra, DPlus, DisconnectReason, Event, Session,
    SessionConfig, SessionCore, StateError, StateOperation, VoiceEndReason,
};
use crate::Driver;
use crate::codec::StreamEncoder;
use crate::diagnostic::Diagnostic;
use crate::header::{DstarHeader, HeaderFlags};
use crate::hosts::{HostDirectory, HostEntry, HostSource};
use crate::session::fixtures::{
    FIRST, FRAME, HEADER, LINK2_OF_ANOTHER, LINKS, Link, PEER, SECOND, ms, opening, stream,
    superframe,
};
use crate::types::{Callsign, FrameSequence, Module, ProtocolKind, StreamId};

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Built<T> = Result<T, Box<dyn std::error::Error>>;

const FIVE: FrameSequence = FrameSequence::new(5).unwrap();

/// Session that nobody has used yet.
fn new_core(link: &Link) -> Built<SessionCore> {
    Ok(SessionCore::new(SessionConfig {
        protocol: ClientProtocol::for_reflector(link.protocol, "DCS030".parse()?)?,
        callsign: "W1AW".parse()?,
        local_module: Module::B,
        reflector_module: Module::C,
        peer: PEER,
    }))
}

/// Session that can ask for the link.
fn ready(link: &Link) -> Built<SessionCore> {
    let mut core = new_core(link)?;
    if link.protocol == ProtocolKind::DPlus {
        core.attach_host_list(HostDirectory::new())?;
    }
    Ok(core)
}

/// Session that has sent its last request at `now`.
fn asked(link: &Link, now: Instant) -> Built<SessionCore> {
    let mut core = ready(link)?;
    core.enqueue_connect(now)?;
    let (_, earlier) = link.steps.split_last().ok_or("a link has a step")?;
    for (_, answer) in earlier {
        core.handle_input(now, PEER, answer)?;
    }
    drop(sent(&mut core));
    Ok(core)
}

/// Session whose link stands since `now`.
fn linked(link: &Link, now: Instant) -> Built<SessionCore> {
    let mut core = asked(link, now)?;
    let (_, answer) = link.steps.last().ok_or("a link has a step")?;
    core.handle_input(now, PEER, answer)?;
    drop(events(&mut core));
    Ok(core)
}

/// Session that has asked at `now` to end its link.
fn unlinking(link: &Link, now: Instant) -> Built<SessionCore> {
    let mut core = linked(link, now)?;
    core.enqueue_disconnect(now)?;
    drop(sent(&mut core));
    Ok(core)
}

/// Session whose link has ended.
fn closed(link: &Link, now: Instant) -> Built<SessionCore> {
    let mut core = unlinking(link, now)?;
    core.handle_input(now, PEER, link.unlinked)?;
    drop(events(&mut core));
    Ok(core)
}

fn sent(core: &mut SessionCore) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| core.pop_transmit())
        .map(|transmit| {
            assert_eq!(transmit.dst, PEER, "packets go to the reflector");
            transmit.payload
        })
        .collect()
}

fn events(core: &mut SessionCore) -> Vec<Event> {
    std::iter::from_fn(|| core.pop_event()).collect()
}

const fn started(stream_id: StreamId) -> Event {
    Event::VoiceStart {
        stream_id,
        header: HEADER,
        diagnostics: Vec::new(),
    }
}

const fn frame(stream_id: StreamId, seq: u8) -> Event {
    Event::VoiceFrame {
        stream_id,
        seq,
        frame: FRAME,
    }
}

/// The unlinks of a reflector that ends the link by itself.
const fn unlinks_of_the_reflector(protocol: ProtocolKind) -> &'static [&'static [u8]] {
    match protocol {
        ProtocolKind::DPlus => &[b"\x05\0\x18\0\0"],
        // They name the reflector with its module, the station, or nobody. The
        // own gateway of a station can have the same callsign.
        ProtocolKind::DExtra => &[
            b"XRF030  C \0",
            b"W1AW    C \0",
            b"W1AW    B \0",
            b"          \0",
        ],
        ProtocolKind::Dcs => &[
            b"DCS030  C \0W1AW    ",
            b"W1AW    C \0W1AW    ",
            b"W1AW    B\0DCS030  \0",
        ],
    }
}

/// The last time before `limit`, in milliseconds.
const fn just_before(limit: Duration) -> Duration {
    limit.saturating_sub(ms(1))
}

#[test]
fn a_link_takes_the_steps_of_its_protocol() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = ready(link)?;
        assert_eq!(core.next_deadline(), None, "{protocol}: nothing is due");
        core.enqueue_connect(now)?;
        for (request, answer) in link.steps {
            assert_eq!(sent(&mut core), [*request], "{protocol}: request");
            assert_eq!(
                (core.state_kind(), events(&mut core)),
                (ClientStateKind::Connecting, Vec::new()),
                "{protocol}: the link needs the answer"
            );
            core.handle_input(now, PEER, answer)?;
        }
        assert_eq!(
            (core.state_kind(), events(&mut core)),
            (
                ClientStateKind::Connected,
                vec![Event::Connected { peer: PEER }]
            ),
            "{protocol}: the link stands"
        );
        assert_eq!(sent(&mut core).len(), 0, "{protocol}: no other request");
    }
    Ok(())
}

#[test]
fn a_dplus_reflector_may_return_the_second_request() -> TestResult {
    let now = Instant::now();
    let [link, ..] = &LINKS;
    let mut core = asked(link, now)?;
    core.handle_input(now, PEER, LINK2_OF_ANOTHER)?;
    assert_eq!(
        core.state_kind(),
        ClientStateKind::Connecting,
        "the request of another station"
    );
    let (request, _) = link.steps.last().ok_or("a link has a step")?;
    core.handle_input(now, PEER, request)?;
    assert_eq!(core.state_kind(), ClientStateKind::Connected, "the own one");
    Ok(())
}

#[test]
fn a_refusal_closes_the_session() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        // An unknown word of DPlus, and a NAK that names no module.
        let other: &[u8] = match protocol {
            ProtocolKind::DPlus => b"\x08\xC0\x04\0FAIL",
            ProtocolKind::DExtra | ProtocolKind::Dcs => b"W1AW    B NAK\0",
        };
        for refusal in [link.refusal, other] {
            let mut core = asked(link, now)?;
            core.handle_input(now, PEER, refusal)?;
            let text = refusal.escape_ascii();
            assert_eq!(
                core.state_kind(),
                ClientStateKind::Closed,
                "{protocol}: {text}"
            );
            assert_eq!(
                events(&mut core),
                [Event::Disconnected {
                    reason: DisconnectReason::Rejected
                }],
                "{protocol}: {text}"
            );
            assert_eq!(core.next_deadline(), None, "{protocol}: {text}");
        }
    }
    Ok(())
}

#[test]
fn an_answer_to_another_request_does_not_count() -> TestResult {
    let now = Instant::now();
    for link in LINKS
        .iter()
        .filter(|link| link.protocol != ProtocolKind::DPlus)
    {
        let mut core = asked(link, now)?;
        for answer in [
            b"N0CALL  BCACK\0",
            b"W1AW    ACACK\0",
            b"W1AW    BDACK\0",
            b"N0CALL  BCNAK\0",
            b"W1AW    ACNAK\0",
            b"W1AW    BDNAK\0",
            b"N0CALL  B NAK\0",
        ] {
            core.handle_input(now, PEER, answer)?;
            assert_eq!(
                (core.state_kind(), events(&mut core)),
                (ClientStateKind::Connecting, Vec::new()),
                "{}: {}",
                link.protocol,
                answer.escape_ascii()
            );
        }
    }
    Ok(())
}

#[test]
fn a_request_without_an_answer_is_given_up() -> TestResult {
    let start = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let timeout = protocol.inactivity_timeout();
        let mut core = asked(link, start)?;
        core.handle_timeout(start + just_before(timeout));
        assert_eq!(core.state_kind(), ClientStateKind::Connecting, "{protocol}");
        core.handle_timeout(start + timeout);
        assert_eq!(core.state_kind(), ClientStateKind::Closed, "{protocol}");
        assert_eq!(
            events(&mut core),
            [Event::Disconnected {
                reason: DisconnectReason::KeepaliveInactivity
            }],
            "{protocol}"
        );
    }
    Ok(())
}

#[test]
fn a_request_is_repeated_until_it_is_answered() -> TestResult {
    let start = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let timeout = protocol.inactivity_timeout();
        let (request, _) = link.steps.first().ok_or("a link has a step")?;
        let mut core = ready(link)?;
        core.enqueue_connect(start)?;
        let mut now = start;
        let mut times = Vec::new();
        // More steps than any protocol needs.
        for _ in 0..100 {
            for packet in sent(&mut core) {
                assert_eq!(packet, *request, "{protocol}: request");
                times.push(now.duration_since(start).as_secs());
            }
            let Some(deadline) = core.next_deadline() else {
                break;
            };
            assert!(deadline > now, "{protocol}: a deadline passes once");
            now = deadline;
            core.handle_timeout(now);
        }
        let expected: Vec<u64> = [0, 1, 3, 7, 15, 31]
            .into_iter()
            .take_while(|time| *time < timeout.as_secs())
            .collect();
        assert_eq!(times, expected, "{protocol}: times of the requests");
        assert_eq!(now, start + timeout, "{protocol}: the station gives up");
    }
    Ok(())
}

#[test]
fn a_dplus_station_starts_again_when_the_second_answer_is_lost() -> TestResult {
    let start = Instant::now();
    let [link, ..] = &LINKS;
    let [(link1, link1_answer), (link2, link2_answer)] = link.steps else {
        return Err("a DPlus link has two steps".into());
    };
    let mut core = asked(link, start)?;
    core.handle_timeout(start + ms(1000));
    assert_eq!(sent(&mut core), [*link1], "the first request again");
    core.handle_input(start + ms(1050), PEER, link1_answer)?;
    assert_eq!(sent(&mut core), [*link2], "the second one again");
    core.handle_input(start + ms(1100), PEER, link2_answer)?;
    assert_eq!(core.state_kind(), ClientStateKind::Connected, "the link");

    // An answer to the first request does not prolong the wait for the link.
    let timeout = link.protocol.inactivity_timeout();
    let mut core = asked(link, start)?;
    core.handle_input(start + just_before(timeout), PEER, link1_answer)?;
    core.handle_timeout(start + timeout);
    assert_eq!(core.state_kind(), ClientStateKind::Closed, "given up");
    Ok(())
}

#[test]
fn a_station_polls_until_the_reflector_counts_as_gone() -> TestResult {
    let start = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let timeout = protocol.inactivity_timeout();
        let mut core = linked(link, start)?;
        let mut now = start;
        let mut polls = Vec::new();
        // More steps than any protocol needs.
        for _ in 0..100 {
            let Some(deadline) = core.next_deadline() else {
                break;
            };
            assert!(deadline > now, "{protocol}: a deadline passes once");
            now = deadline;
            core.handle_timeout(now);
            for packet in sent(&mut core) {
                assert_eq!(packet, link.poll, "{protocol}: poll");
                polls.push(now.duration_since(start));
            }
        }
        let interval = protocol.poll_interval();
        let expected: Vec<Duration> = (1..100)
            .map(|count| interval * count)
            .take_while(|time| *time < timeout)
            .collect();
        assert_eq!(polls, expected, "{protocol}: times of the polls");
        assert_eq!(now, start + timeout, "{protocol}: end of the link");
        assert_eq!(
            events(&mut core),
            [Event::Disconnected {
                reason: DisconnectReason::KeepaliveInactivity
            }],
            "{protocol}: reason of the end"
        );
    }
    Ok(())
}

#[test]
fn polls_and_voice_of_the_reflector_keep_the_link() -> TestResult {
    let start = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let timeout = protocol.inactivity_timeout();
        let late = start + just_before(timeout);
        let voice = opening(stream(protocol, FIRST));
        let mut signs = vec![(PEER, link.poll, true), (PEER, voice.as_slice(), true)];
        if protocol == ProtocolKind::Dcs {
            signs.push((PEER, b"DCS030 C W1AW   BB\x0A\0  ", true));
        }
        // An unknown packet, and a poll of somebody else.
        let mut other = PEER;
        other.set_port(9);
        signs.extend([(PEER, [0; 10].as_slice(), false), (other, link.poll, false)]);

        for (sender, sign, keeps) in signs {
            let mut core = linked(link, start)?;
            core.handle_input(late, sender, sign)?;
            core.handle_timeout(start + timeout);
            assert_eq!(
                core.state_kind() == ClientStateKind::Connected,
                keeps,
                "{protocol}: {} from {sender}",
                sign.escape_ascii()
            );
        }
    }
    Ok(())
}

#[test]
fn a_keepalive_of_the_reflector_is_reported() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let mut core = linked(link, now)?;
        core.handle_input(now, PEER, link.poll)?;
        assert_eq!(
            events(&mut core),
            [Event::Keepalive { peer: PEER }],
            "{}: answer to a poll",
            link.protocol
        );
        assert_eq!(sent(&mut core).len(), 0, "{}: no answer", link.protocol);
    }
    Ok(())
}

#[test]
fn a_datagram_without_meaning_changes_nothing() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = linked(link, now)?;
        let deadline = core.next_deadline();
        let answers = link.steps.iter().map(|(_, answer)| *answer);
        // The last ones are answers for a link that this station had before.
        let earlier: &[&[u8]] = match protocol {
            ProtocolKind::DPlus => &[link.refusal],
            ProtocolKind::DExtra | ProtocolKind::Dcs => &[link.refusal, link.unlinked],
        };
        for datagram in [&[][..], &[0; 10], &[0xFF; 4], &[0x42; 37], &[0; 600]]
            .into_iter()
            .chain(answers)
            .chain(earlier.iter().copied())
        {
            core.handle_input(now + ms(20), PEER, datagram)?;
            let text = datagram.escape_ascii();
            assert_eq!(
                (core.state_kind(), core.next_deadline()),
                (ClientStateKind::Connected, deadline),
                "{protocol}: {text}"
            );
            assert_eq!(events(&mut core), [], "{protocol}: {text}");
            assert_eq!(sent(&mut core).len(), 0, "{protocol}: {text}");
        }
        core.handle_input(now, PEER, &opening(stream(protocol, FIRST)))?;
        assert_eq!(
            core.pop_event(),
            Some(started(FIRST)),
            "{protocol}: voice is still heard"
        );
    }
    Ok(())
}

#[test]
fn polls_and_voice_count_only_on_a_link() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let stream = stream(link.protocol, FIRST);
        for mut core in [
            new_core(link)?,
            ready(link)?,
            asked(link, now)?,
            unlinking(link, now)?,
            closed(link, now)?,
        ] {
            let before = (core.state_kind(), core.next_deadline());
            for packet in [
                link.poll,
                &opening(stream),
                &stream.encode_frame(FIVE, &FRAME),
                &stream.encode_end(FIVE),
            ] {
                core.handle_input(now + ms(20), PEER, packet)?;
            }
            let after = (core.state_kind(), core.next_deadline());
            assert_eq!(after, before, "{}: state and deadline", link.protocol);
            assert_eq!(events(&mut core), [], "{}: {before:?}", link.protocol);
        }
    }
    Ok(())
}

#[test]
fn a_station_that_unlinks_waits_for_the_confirmation() -> TestResult {
    let start = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let mut talking = linked(link, start)?;
        talking.handle_input(start, PEER, &opening(stream(protocol, FIRST)))?;
        drop(events(&mut talking));
        for mut core in [asked(link, start)?, talking] {
            let now = start + ms(500);
            let repeat = now + ms(1000);
            core.enqueue_disconnect(now)?;
            assert_eq!(
                sent(&mut core),
                vec![link.unlink; link.unlink_copies],
                "{protocol}: request"
            );

            // Answers to the request for the link can come late.
            let answers = link.steps.iter().map(|(_, answer)| *answer);
            let foreign: &[u8] = b"N0CALL  B NAK\0";
            for answer in answers.chain([link.refusal, foreign]) {
                core.handle_input(now, PEER, answer)?;
                assert_eq!(
                    (core.state_kind(), core.next_deadline()),
                    (ClientStateKind::Disconnecting, Some(repeat)),
                    "{protocol}: {}",
                    answer.escape_ascii()
                );
            }
            core.handle_input(now, PEER, link.unlinked)?;
            assert_eq!(
                (core.state_kind(), core.next_deadline()),
                (ClientStateKind::Closed, None),
                "{protocol}: the reflector confirmed the end"
            );
            assert_eq!(
                events(&mut core),
                [Event::Disconnected {
                    reason: DisconnectReason::UnlinkAcked
                }],
                "{protocol}: the only event"
            );
        }
    }
    Ok(())
}

#[test]
fn a_reflector_that_unlinks_ends_the_link_at_once() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        for unlink in unlinks_of_the_reflector(protocol) {
            let mut talking = linked(link, now)?;
            talking.handle_input(now, PEER, &opening(stream(protocol, FIRST)))?;
            drop(events(&mut talking));
            for mut core in [linked(link, now)?, talking] {
                core.handle_input(now, PEER, unlink)?;
                let text = unlink.escape_ascii();
                let reason = DisconnectReason::EndedByReflector;
                assert_eq!(
                    (core.state_kind(), core.next_deadline()),
                    (ClientStateKind::Closed, None),
                    "{protocol}: {text}"
                );
                assert_eq!(core.disconnect_reason(), Some(reason), "{protocol}: {text}");
                assert_eq!(
                    events(&mut core),
                    [Event::Disconnected { reason }],
                    "{protocol}: the only event after {text}"
                );
                assert_eq!(sent(&mut core).len(), 0, "{protocol}: answer to {text}");
            }
        }
    }
    Ok(())
}

#[test]
fn an_unlink_of_another_link_changes_nothing() -> TestResult {
    let now = Instant::now();
    let [_, dextra, dcs] = &LINKS;
    for (link, unlink) in [
        // Two other modules of the reflector, and one that is neither that of
        // the station nor that of its own gateway.
        (dextra, b"XRF030  D \0".as_slice()),
        (dextra, b"XRF030  B \0"),
        (dextra, b"W1AW    D \0"),
        (dcs, b"DCS030  D \0W1AW    "),
        (dcs, b"DCS030  B \0W1AW    "),
        (dcs, b"W1AW    D \0W1AW    "),
        (dcs, b"W1AW    D\0DCS030  \0"),
    ] {
        for mut core in [linked(link, now)?, unlinking(link, now)?] {
            let before = (core.state_kind(), core.next_deadline());
            core.handle_input(now, PEER, unlink)?;
            let after = (core.state_kind(), core.next_deadline());
            let text = unlink.escape_ascii();
            assert_eq!(after, before, "{}: {text}", link.protocol);
            assert_eq!(events(&mut core), [], "{}: {text}", link.protocol);
        }
    }
    Ok(())
}

#[test]
fn an_unlink_of_the_reflector_before_the_link_stands_is_ignored() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        for unlink in unlinks_of_the_reflector(protocol) {
            let mut core = asked(link, now)?;
            core.handle_input(now, PEER, unlink)?;
            let text = unlink.escape_ascii();
            assert_eq!(
                (core.state_kind(), events(&mut core)),
                (ClientStateKind::Connecting, Vec::new()),
                "{protocol}: {text}"
            );
            let (_, answer) = link.steps.last().ok_or("a link has a step")?;
            core.handle_input(now, PEER, answer)?;
            assert_eq!(
                core.state_kind(),
                ClientStateKind::Connected,
                "{protocol}: the answer behind {text}"
            );
        }
    }
    Ok(())
}

#[test]
fn an_unlink_of_the_reflector_confirms_the_one_of_the_station() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        for unlink in unlinks_of_the_reflector(protocol) {
            let mut core = unlinking(link, now)?;
            core.handle_input(now, PEER, unlink)?;
            assert_eq!(
                events(&mut core),
                [Event::Disconnected {
                    reason: DisconnectReason::UnlinkAcked
                }],
                "{protocol}: {}",
                unlink.escape_ascii()
            );
        }
    }
    Ok(())
}

#[test]
fn a_reflector_that_confirms_nothing_is_left_after_two_seconds() -> TestResult {
    let start = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = unlinking(link, start)?;
        core.handle_timeout(start + ms(999));
        assert_eq!(sent(&mut core).len(), 0, "{protocol}: too early");
        core.handle_timeout(start + ms(1000));
        assert_eq!(
            sent(&mut core),
            vec![link.unlink; link.unlink_copies],
            "{protocol}: the request again"
        );
        assert_eq!(
            core.next_deadline(),
            Some(start + ms(2000)),
            "{protocol}: the end of the wait"
        );
        core.handle_timeout(start + ms(1999));
        assert_eq!(
            core.state_kind(),
            ClientStateKind::Disconnecting,
            "{protocol}: the wait goes on"
        );
        core.handle_timeout(start + ms(2000));
        assert_eq!(core.state_kind(), ClientStateKind::Closed, "{protocol}");
        assert_eq!(sent(&mut core).len(), 0, "{protocol}: no third request");
        assert_eq!(
            events(&mut core),
            [Event::Disconnected {
                reason: DisconnectReason::DisconnectTimeout
            }],
            "{protocol}: reason of the end"
        );
    }
    Ok(())
}

#[test]
fn a_session_knows_why_it_has_ended_before_the_event_is_read() -> TestResult {
    let start = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = linked(link, start)?;
        assert_eq!(
            core.disconnect_reason(),
            None,
            "{protocol}: the link stands"
        );
        core.handle_timeout(start + protocol.inactivity_timeout());
        assert_eq!(
            core.disconnect_reason(),
            Some(DisconnectReason::KeepaliveInactivity),
            "{protocol}: the reflector was silent"
        );
    }
    Ok(())
}

#[test]
fn an_operation_out_of_turn_is_refused_and_changes_nothing() -> TestResult {
    use StateOperation::{AttachHostList, Connect, Disconnect, SendEot, SendHeader, SendVoice};

    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let first = match protocol {
            ProtocolKind::DPlus => AttachHostList,
            ProtocolKind::DExtra | ProtocolKind::Dcs => Connect,
        };
        for (mut core, allowed) in [
            (new_core(link)?, vec![first]),
            (ready(link)?, vec![Connect]),
            (asked(link, now)?, vec![Disconnect]),
            (
                linked(link, now)?,
                vec![Disconnect, SendHeader, SendVoice, SendEot],
            ),
            (unlinking(link, now)?, vec![]),
            (closed(link, now)?, vec![]),
        ] {
            let state = core.state_kind();
            for operation in [
                AttachHostList,
                Connect,
                Disconnect,
                SendHeader,
                SendVoice,
                SendEot,
            ] {
                if allowed.contains(&operation) {
                    continue;
                }
                let result = match operation {
                    AttachHostList => core.attach_host_list(HostDirectory::new()),
                    Connect => core.enqueue_connect(now),
                    Disconnect => core.enqueue_disconnect(now),
                    SendHeader => core.enqueue_send_header(&HEADER, FIRST),
                    SendVoice => core.enqueue_send_voice(FIRST, FIVE, &FRAME),
                    _ => core.enqueue_send_eot(FIRST, FIVE),
                };
                assert_eq!(
                    result,
                    Err(StateError::WrongState {
                        operation,
                        state,
                        protocol
                    }),
                    "{protocol}: {operation} in {state:?}"
                );
                assert_eq!(core.state_kind(), state, "{protocol}: {operation}");
                assert_eq!(sent(&mut core).len(), 0, "{protocol}: {operation}");
            }
        }
    }
    Ok(())
}

/// The last time that the clock can represent, to the second.
fn end_of_the_clock() -> Instant {
    let mut end = Instant::now();
    for bit in (0..64).rev() {
        if let Some(later) = end.checked_add(Duration::from_secs(1 << bit)) {
            end = later;
        }
    }
    end
}

#[test]
fn a_deadline_beyond_the_clock_is_refused_or_closes_the_session() -> TestResult {
    let now = Instant::now();
    let end = end_of_the_clock();
    let refused = Err(StateError::DeadlineOverflow);
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = ready(link)?;
        let state = core.state_kind();
        assert_eq!(core.enqueue_connect(end), refused, "{protocol}: connect");
        assert_eq!(core.state_kind(), state, "{protocol}: no step");
        assert_eq!(sent(&mut core).len(), 0, "{protocol}: no request");

        let mut core = linked(link, now)?;
        assert_eq!(core.enqueue_disconnect(end), refused, "{protocol}: unlink");
        assert_eq!(
            core.handle_input(end, PEER, link.poll),
            refused,
            "{protocol}: poll"
        );
        assert_eq!(core.state_kind(), ClientStateKind::Connected, "{protocol}");
        core.enqueue_send_header(&HEADER, FIRST)?;
        core.handle_timeout(end);
        core.handle_timeout(end);
        assert_eq!(
            (core.state_kind(), core.next_deadline()),
            (ClientStateKind::Closed, None),
            "{protocol}: the session is over"
        );
        assert_eq!(sent(&mut core).len(), 0, "{protocol}: nothing is sent");
        assert_eq!(
            events(&mut core),
            [Event::Disconnected {
                reason: DisconnectReason::ClockRange
            }],
            "{protocol}: the end is reported once"
        );
    }
    Ok(())
}

#[test]
fn a_stream_is_sent_in_the_packets_of_its_protocol() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let stream = stream(link.protocol, FIRST);
        let mut core = linked(link, now)?;
        core.enqueue_send_header(&HEADER, FIRST)?;
        core.enqueue_send_voice(FIRST, FrameSequence::ZERO, &FRAME)?;
        core.enqueue_send_voice(FIRST, FIVE, &FRAME)?;
        core.enqueue_send_eot(FIRST, FIVE.next())?;
        // DCS has no packet for the header.
        let headers = std::iter::repeat_n(stream.encode_header(), 5);
        let mut expected: Vec<Vec<u8>> = headers.flatten().collect();
        expected.extend([
            stream.encode_frame(FrameSequence::ZERO, &FRAME),
            stream.encode_frame(FIVE, &FRAME),
            stream.encode_end(FIVE.next()),
        ]);
        assert_eq!(sent(&mut core), expected, "{}: packets", link.protocol);
    }
    Ok(())
}

#[test]
fn voice_needs_the_header_of_its_stream() -> TestResult {
    let now = Instant::now();
    let refused = |stream_id| Err(StateError::StreamNotStarted { stream_id });
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = linked(link, now)?;
        let check = |core: &mut SessionCore, stream_id, when: &str| {
            assert_eq!(
                core.enqueue_send_voice(stream_id, FIVE, &FRAME),
                refused(stream_id),
                "{protocol}: frame {when}"
            );
            assert_eq!(
                core.enqueue_send_eot(stream_id, FIVE),
                refused(stream_id),
                "{protocol}: end {when}"
            );
            assert_eq!(sent(core).len(), 0, "{protocol}: nothing is sent {when}");
        };
        check(&mut core, FIRST, "without a header");

        core.enqueue_send_header(&HEADER, FIRST)?;
        drop(sent(&mut core));
        check(&mut core, SECOND, "of another stream");
        core.enqueue_send_voice(FIRST, FIVE, &FRAME)?;
        core.enqueue_send_eot(FIRST, FIVE)?;
        drop(sent(&mut core));
        check(&mut core, FIRST, "after the end");

        core.enqueue_send_header(&HEADER, FIRST)?;
        core.enqueue_send_header(&HEADER, SECOND)?;
        drop(sent(&mut core));
        check(&mut core, FIRST, "of a stream that another replaced");
        core.enqueue_send_voice(SECOND, FIVE, &FRAME)?;
    }
    Ok(())
}

/// Reflectors send the header five times and may repeat it in the stream, and
/// `DCS` has it in every packet.
#[test]
fn a_stream_is_reported_once_however_often_its_header_comes() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let mut core = linked(link, now)?;
        let stream = stream(link.protocol, FIRST);
        let mut expected = vec![started(FIRST)];
        for _ in 0..3 {
            for header in stream.encode_start() {
                core.handle_input(now, PEER, &header)?;
            }
            for number in superframe() {
                core.handle_input(now, PEER, &stream.encode_frame(number, &FRAME))?;
                expected.push(frame(FIRST, number.get()));
            }
        }
        core.handle_input(now, PEER, &stream.encode_end(FrameSequence::ZERO))?;
        expected.push(Event::VoiceEnd {
            stream_id: FIRST,
            reason: VoiceEndReason::Eot,
        });
        assert_eq!(events(&mut core), expected, "{}: stream", link.protocol);
    }
    Ok(())
}

#[test]
fn only_dcs_shows_a_stream_whose_first_packets_were_lost() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = linked(link, now)?;
        let stream = stream(protocol, FIRST);
        core.handle_input(now, PEER, &stream.encode_end(FIVE))?;
        assert_eq!(events(&mut core), [], "{protocol}: an end starts nothing");
        core.handle_input(now, PEER, &stream.encode_frame(FIVE, &FRAME))?;
        let expected = match protocol {
            ProtocolKind::Dcs => vec![started(FIRST), frame(FIRST, 5)],
            ProtocolKind::DPlus | ProtocolKind::DExtra => vec![],
        };
        assert_eq!(events(&mut core), expected, "{protocol}: frame");
    }
    Ok(())
}

#[test]
fn a_second_stream_is_heard_when_the_first_is_silent() -> TestResult {
    let start = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = linked(link, start)?;
        let [first, second] = [FIRST, SECOND].map(|id| stream(protocol, id));
        core.handle_input(start, PEER, &opening(first))?;
        drop(events(&mut core));
        for packet in [
            opening(second),
            second.encode_frame(FIVE, &FRAME),
            second.encode_end(FIVE),
        ] {
            core.handle_input(start + ms(499), PEER, &packet)?;
        }
        assert_eq!(events(&mut core), [], "{protocol}: the first stream counts");

        core.handle_input(start + ms(500), PEER, &opening(second))?;
        let reported = events(&mut core);
        assert_eq!(
            reported.get(..2),
            Some(
                [
                    Event::VoiceEnd {
                        stream_id: FIRST,
                        reason: VoiceEndReason::Inactivity,
                    },
                    started(SECOND),
                ]
                .as_slice()
            ),
            "{protocol}: the second stream replaces it"
        );
    }
    Ok(())
}

/// A `DPlus` reflector sends the calls of all its modules to every station.
#[test]
fn a_call_on_another_module_of_a_dplus_reflector_hides_none() -> TestResult {
    let [link, ..] = &LINKS;
    let now = Instant::now();
    let mut core = linked(link, now)?;
    let here = stream(ProtocolKind::DPlus, FIRST);
    let elsewhere = StreamEncoder {
        header: DstarHeader {
            rpt2: Callsign::from_wire_bytes(*b"REF030 A"),
            ..HEADER
        },
        ..stream(ProtocolKind::DPlus, SECOND)
    };
    // The other call begins first and goes on longer.
    core.handle_input(now, PEER, &opening(elsewhere))?;
    core.handle_input(now, PEER, &opening(here))?;
    for number in superframe() {
        for stream in [elsewhere, here] {
            core.handle_input(now, PEER, &stream.encode_frame(number, &FRAME))?;
        }
    }
    core.handle_input(now, PEER, &here.encode_end(FIVE))?;
    core.handle_input(now, PEER, &elsewhere.encode_end(FIVE))?;

    let mut expected = vec![started(FIRST)];
    expected.extend(superframe().map(|number| frame(FIRST, number.get())));
    expected.push(Event::VoiceEnd {
        stream_id: FIRST,
        reason: VoiceEndReason::Eot,
    });
    assert_eq!(events(&mut core), expected);
    Ok(())
}

#[test]
fn the_repeaters_of_a_dplus_call_tell_its_module() -> TestResult {
    let [link, ..] = &LINKS;
    let now = Instant::now();
    for (rpt1, rpt2, is_here) in [
        (*b"W1AW   B", *b"REF030 C", true),
        (*b"REF030 C", *b"REF030 G", true),
        (*b"REF030 G", *b"REF030 C", true),
        (*b"W1AW   B", *b"XRF030 C", true),
        (*b"W1AW   B", *b"REF030 A", false),
        (*b"REF030 G", *b"REF030 A", false),
        (*b"W1AW   C", *b"REF030 A", false),
        (*b"W1AW   C", *b"DIRECT  ", false),
        (*b"REF030\xFFC", [0xFF; 8], false),
    ] {
        let stream = StreamEncoder {
            header: DstarHeader {
                rpt1: Callsign::from_wire_bytes(rpt1),
                rpt2: Callsign::from_wire_bytes(rpt2),
                ..HEADER
            },
            ..stream(ProtocolKind::DPlus, FIRST)
        };
        let mut core = linked(link, now)?;
        core.handle_input(now, PEER, &opening(stream))?;
        let repeaters = (rpt1.escape_ascii(), rpt2.escape_ascii());
        assert_eq!(
            events(&mut core).len(),
            usize::from(is_here),
            "{repeaters:?}"
        );
    }
    Ok(())
}

/// The other protocols send the calls of the linked module and no others,
/// whatever their headers say.
#[test]
fn other_protocols_need_no_module_in_the_header() -> TestResult {
    let now = Instant::now();
    let [_dplus, others @ ..] = &LINKS;
    for link in others {
        let header = DstarHeader {
            rpt2: Callsign::from_wire_bytes(*b"DIRECT  "),
            ..HEADER
        };
        let stream = StreamEncoder {
            header,
            ..stream(link.protocol, FIRST)
        };
        let mut core = linked(link, now)?;
        core.handle_input(now, PEER, &opening(stream))?;
        assert!(
            matches!(core.pop_event(), Some(Event::VoiceStart { header: received, .. })
                if received == header),
            "{}",
            link.protocol
        );
    }
    Ok(())
}

#[test]
fn a_stream_without_an_end_is_over_after_two_seconds() -> TestResult {
    let start = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let mut core = linked(link, start)?;
        let stream = stream(protocol, FIRST);
        core.handle_input(start, PEER, &opening(stream))?;
        core.handle_input(start + ms(80), PEER, &stream.encode_frame(FIVE, &FRAME))?;
        drop(events(&mut core));

        let mut end = None;
        // A DPlus station polls twice before.
        for _ in 0..3 {
            let now = core.next_deadline().ok_or("a link has a deadline")?;
            core.handle_timeout(now);
            if let Some(event) = core.pop_event() {
                end = Some((now, event));
                break;
            }
        }
        assert_eq!(
            end,
            Some((
                start + ms(2080),
                Event::VoiceEnd {
                    stream_id: FIRST,
                    reason: VoiceEndReason::Inactivity,
                }
            )),
            "{protocol}: two seconds after the last frame"
        );
    }
    Ok(())
}

#[test]
fn a_stream_starts_with_the_findings_about_its_header() -> TestResult {
    let now = Instant::now();
    for link in &LINKS {
        let protocol = link.protocol;
        let first_flag = match protocol {
            ProtocolKind::DPlus => 17,
            ProtocolKind::DExtra => 15,
            ProtocolKind::Dcs => 4,
        };
        let mut packet = opening(stream(protocol, FIRST));
        *packet.get_mut(first_flag).ok_or("no flags")? = 0x40;
        let mut core = linked(link, now)?;
        core.handle_input(now, PEER, &packet)?;
        let Some(Event::VoiceStart { diagnostics, .. }) = core.pop_event() else {
            return Err(format!("{protocol}: no stream").into());
        };
        assert_eq!(
            diagnostics,
            [Diagnostic::HeaderFlagsNonZero {
                protocol,
                flags: HeaderFlags::from_bytes([0x40, 0, 0]),
            }],
            "{protocol}: the flags are not zero"
        );
    }
    Ok(())
}

// ── The session with its state in the type ────────────────────

fn configured() -> Built<Session<DExtra, Configured>> {
    Ok(Session::<DExtra, Configured>::builder()
        .callsign("W1AW".parse()?)
        .local_module(Module::B)
        .reflector_module(Module::C)
        .peer(PEER)
        .build())
}

#[test]
fn the_type_follows_the_link() -> TestResult {
    let now = Instant::now();
    let not_yet = |state| StateError::WrongState {
        operation: StateOperation::Promote,
        state,
        protocol: ProtocolKind::DExtra,
    };
    let session = configured()?;
    assert_eq!(session.peer(), PEER, "address of the reflector");
    assert_eq!(
        session.callsign().text(),
        Ok("W1AW"),
        "callsign of the station"
    );

    let waiting = session.connect(now)?;
    let failed = waiting.promote().err().ok_or("there is no link yet")?;
    assert_eq!(
        failed.error,
        not_yet(ClientStateKind::Connecting),
        "the reflector has not answered"
    );
    let mut waiting = failed.session;
    waiting.handle_input(now, PEER, b"W1AW    BCACK\0")?;
    assert_eq!(
        waiting.poll_event(),
        Some(Event::Connected { peer: PEER }),
        "the reflector accepted"
    );

    let mut session = waiting.promote()?;
    session.send_header(&HEADER, FIRST)?;
    session.send_voice(FIRST, FrameSequence::ZERO, &FRAME)?;
    session.send_eot(FIRST, FrameSequence::ZERO.next())?;
    let lengths: Vec<usize> = std::iter::from_fn(|| session.poll_transmit())
        .map(|transmit| transmit.payload.len())
        .collect();
    assert_eq!(
        lengths,
        [11, 56, 56, 56, 56, 56, 27, 27],
        "request, copies of the header, frame and end"
    );
    assert_eq!(
        session.poll_timeout(),
        Some(now + ProtocolKind::DExtra.poll_interval()),
        "the next poll"
    );

    let leaving = session.disconnect(now)?;
    let failed = leaving.promote().err().ok_or("the link stands")?;
    assert_eq!(
        failed.error,
        not_yet(ClientStateKind::Disconnecting),
        "the reflector has not confirmed"
    );
    let mut leaving = failed.session;
    leaving.handle_input(now, PEER, b"DISCONNECTED")?;
    let session = leaving.promote()?;
    assert_eq!(session.state_kind(), ClientStateKind::Closed, "the end");
    Ok(())
}

#[test]
fn a_session_can_be_ahead_of_its_type() -> TestResult {
    let now = Instant::now();
    let refused = |state| {
        Err(StateError::WrongState {
            operation: StateOperation::SendHeader,
            state,
            protocol: ProtocolKind::DExtra,
        })
    };
    let mut waiting = configured()?.connect(now)?;
    waiting.handle_input(now, PEER, b"W1AW    BCACK\0")?;
    let mut session = waiting.promote()?;
    session.disconnect_in_place(now)?;
    assert_eq!(
        session.send_header(&HEADER, FIRST),
        refused(ClientStateKind::Disconnecting),
        "the station ended the link"
    );
    session.handle_timeout(now + ms(2000));
    assert_eq!(
        session.send_header(&HEADER, FIRST),
        refused(ClientStateKind::Closed),
        "the wait for the confirmation is over"
    );
    let failed = session.disconnect(now).err().ok_or("the link has ended")?;
    assert_eq!(
        failed.session.state_kind(),
        ClientStateKind::Closed,
        "the session comes back"
    );
    Ok(())
}

#[test]
fn a_dplus_session_keeps_the_answer_of_the_login_server() -> TestResult {
    let mut hosts = HostDirectory::new();
    hosts.insert(HostEntry {
        name: "REF001".parse()?,
        protocol: ProtocolKind::DPlus,
        endpoint: "192.0.2.1:20001".parse()?,
        source: HostSource::DPlusAuth,
    });
    let session = Session::<DPlus, Configured>::builder()
        .callsign("W1AW".parse()?)
        .local_module(Module::B)
        .reflector_module(Module::C)
        .peer(PEER)
        .build()
        .authenticate(hosts.clone())?;
    assert_eq!(session.host_list(), &hosts, "the listed reflectors");
    let session = session.connect(Instant::now())?;
    assert_eq!(
        session.state_kind(),
        ClientStateKind::Connecting,
        "a login is all that DPlus needs"
    );
    Ok(())
}
