//! Scripted `DPlus` client events. No sockets or live radio are needed.

use super::*;
use crate::dstar::tests::{header, voice};
use dstar_gateway_core::codec::dplus;
use dstar_gateway_core::{Callsign, ClientProtocol, DisconnectReason, SessionConfig, SessionCore};
use std::net::{IpAddr, Ipv4Addr};

const PEER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 20001);
const REF: Callsign = Callsign::from_wire_bytes(*b"REF030 C");

#[test]
fn explicit_peers_and_status() -> Result<(), Failure> {
    for value in [
        "ref.example:20001",
        "localhost:5",
        "192.0.2.1:1",
        "[::1]:65535",
    ] {
        assert_eq!(Peer::new(value)?.0, value);
    }
    for value in [
        "ref.example",
        ":1",
        "host:",
        "host:0",
        "host:65536",
        "bad\nhost:2",
        "user@host:20001",
        ".bad:1",
        "a..b:1",
        "host-:1",
        "[::1]:0",
        "192.0.2.1:0",
    ] {
        assert!(Peer::new(value).is_err(), "accepted invalid peer {value:?}");
    }
    let status = listening(Module::D);
    assert_eq!(status, "Listening on reflector module D.");
    thd75_repl::lint::check_output(&status)?;
    Ok(())
}

fn start(stream_id: StreamId, route: Callsign) -> Event<DPlus> {
    Event::VoiceStart {
        stream_id,
        header: DstarHeader {
            rpt1: Callsign::from_wire_bytes(*b"W1AW   C"),
            rpt2: route,
            ..header()
        },
        diagnostics: Vec::new(),
    }
}

fn data(stream_id: StreamId, seq: u8) -> Event<DPlus> {
    Event::VoiceFrame {
        stream_id,
        seq,
        frame: voice(),
    }
}

#[test]
fn downlink_isolates_module_stream_and_call_boundaries() -> Result<(), Failure> {
    let mut stream = Downlink::new(Module::C);
    let sid = StreamId::new(34).ok_or("valid stream ID")?;
    let other = StreamId::new(42).ok_or("valid stream ID")?;
    for route in [*b"REF030 D", *b"W1AW   C", *b"REF0XX C", *b"REF030CC"] {
        let _header = stream.consume(&start(sid, Callsign::from_wire_bytes(route)))?;
        assert!(
            stream.consume(&data(sid, 0))?.is_none(),
            "accepted {route:?}"
        );
    }
    assert_eq!(stream.receiver.filtered, 4);
    let _header = stream.consume(&start(sid, REF))?;
    assert_eq!(stream.receiver.filtered, 4);
    assert!(stream.consume(&data(other, 0))?.is_none(), "mixed streams");
    let _end = stream.consume(&Event::VoiceEnd {
        stream_id: other,
        reason: VoiceEndReason::Eot,
    })?;
    let _voice = stream
        .consume(&data(sid, 1))?
        .ok_or("other end closed call")?;
    let _end = stream.consume(&Event::VoiceEnd {
        stream_id: sid,
        reason: VoiceEndReason::Inactivity,
    })?;
    assert!(
        stream.consume(&data(sid, 2))?.is_none(),
        "played after inactivity"
    );
    assert_eq!(
        (
            stream.receiver.calls,
            stream.receiver.frames,
            stream.receiver.losses
        ),
        (1, 1, 1)
    );
    let closed = stream.consume(&Event::Disconnected {
        reason: DisconnectReason::KeepaliveInactivity,
    });
    assert!(closed.is_err(), "unexpected disconnect hidden");
    Ok(())
}

#[test]
fn sequence_wrap_duplicate_gap_and_invalid_index_reset_history() -> Result<(), Failure> {
    let sid = StreamId::new(34).ok_or("valid stream ID")?;
    let mut stream = Downlink::new(Module::C);
    let _header = stream.consume(&start(sid, REF))?;
    let first = stream
        .consume(&data(sid, 20))?
        .ok_or("missing first frame")?;
    assert!(
        stream.consume(&data(sid, 20))?.is_none(),
        "duplicate reached speaker"
    );
    let next = stream
        .consume(&data(sid, 0))?
        .ok_or("missing wrapped frame")?;
    assert_ne!(first, next, "decoder did not retain history across wrap");
    assert_eq!(stream.receiver.losses, 0);
    assert_eq!(stream.consume(&data(sid, 3))?, Some(first));
    assert_eq!(stream.receiver.losses, 1);
    assert!(
        stream.consume(&data(sid, 21))?.is_none(),
        "invalid sequence"
    );
    assert!(stream.consume(&data(sid, 4))?.is_none(), "orphan voice");
    assert_eq!((stream.receiver.frames, stream.receiver.losses), (3, 2));
    Ok(())
}

fn connected(now: Instant) -> Result<SessionCore, Failure> {
    let mut core = SessionCore::new(SessionConfig {
        protocol: ClientProtocol::DPlus,
        callsign: RoutingCallsign::new("W1AW")?,
        local_module: Module::B,
        reflector_module: Module::C,
        peer: PEER,
    });
    core.attach_host_list(dplus::HostList::new())?;
    core.enqueue_connect(now)?;
    let _link1 = core.pop_transmit(now).ok_or("missing first link packet")?;
    let mut reply = [0; 16];
    let len = dplus::encode_link1_ack(&mut reply)?;
    core.handle_input(now, PEER, reply.get(..len).ok_or("link one")?)?;
    let _link2 = core.pop_transmit(now).ok_or("missing second link packet")?;
    let len = dplus::encode_link2_reply(&mut reply, dplus::Link2Result::Accept)?;
    core.handle_input(now, PEER, reply.get(..len).ok_or("link two")?)?;
    assert!(
        matches!(
            core.pop_event::<DPlus>(),
            Some(Event::Connected { peer: PEER })
        ),
        "handshake did not complete"
    );
    Ok(core)
}

#[test]
fn reflector_wire_downlink_plays_exact_pcm_without_return_audio() -> Result<(), Failure> {
    let now = Instant::now();
    let mut core = connected(now)?;
    let mut stream = Downlink::new(Module::C);
    let sid = StreamId::new(17).ok_or("valid stream ID")?;
    let header = DstarHeader {
        rpt1: REF,
        ..header()
    };
    let mut bytes = [0; 64];
    let len = dplus::encode_voice_header(&mut bytes, sid, &header)?;
    core.handle_input(now, PEER, bytes.get(..len).ok_or("header")?)?;
    let len = dplus::encode_voice_data(&mut bytes, sid, FrameSequence::ZERO, &voice())?;
    core.handle_input(now, PEER, bytes.get(..len).ok_or("voice")?)?;
    let len = dplus::encode_voice_eot(&mut bytes, sid, FrameSequence::ZERO.next())?;
    core.handle_input(now, PEER, bytes.get(..len).ok_or("EOT")?)?;
    let mut actual = Vec::new();
    while let Some(event) = core.pop_event::<DPlus>() {
        if let Some(audio) = stream.consume(&event)? {
            actual.extend_from_slice(&audio);
        }
    }
    let expected: Vec<_> = AmbeDecoder::new()
        .decode_frame(&voice().ambe)
        .into_iter()
        .flat_map(i16::to_le_bytes)
        .collect();
    assert!(
        actual.iter().any(|&value| value != 0),
        "downlink decoded to silence"
    );
    assert_eq!(actual, expected);
    assert_eq!(
        (
            stream.receiver.calls,
            stream.receiver.frames,
            stream.receiver.losses
        ),
        (1, 1, 0)
    );
    assert!(stream.active.is_none(), "EOT did not close the stream");
    assert!(
        core.pop_transmit(now).is_none(),
        "unexpected return traffic"
    );
    Ok(())
}
