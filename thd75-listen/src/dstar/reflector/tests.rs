//! Events of a `DPlus` client without a socket.

use super::*;
use crate::dstar::tests::{header, voice};
use cli_console::accessibility::check_output;
use dstar_gateway::auth::AuthPhase;
use dstar_gateway_core::codec::{Link2Result, StreamEncoder, dplus};
use dstar_gateway_core::hosts::HostDirectory;
use dstar_gateway_core::{Callsign, DisconnectReason, ProtocolKind, SessionConfig, SessionCore};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Instant;

const PEER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 20001);
const REF: Callsign = Callsign::from_wire_bytes(*b"REF030 C");

#[test]
fn explicit_peers_and_status() -> Result<(), Failure> {
    assert_eq!(
        endpoint("ref.example:20001")?.to_string(),
        "ref.example:20001",
        "name and port"
    );
    for value in ["ref.example", "ref.example:0", "user@host:20001"] {
        let refused = endpoint(value).err().ok_or("invalid peer accepted")?;
        check_output(&refused.to_string())?;
    }
    let status = listening(Module::D);
    assert_eq!(status, "Listening on reflector module D.");
    check_output(&status)?;
    let warning = without_login(&AuthError::Timeout {
        elapsed: Duration::from_secs(10),
        phase: AuthPhase::Connect,
    });
    check_output(&warning)?;
    Ok(())
}

fn start(stream_id: StreamId, route: Callsign) -> Event {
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

fn data(stream_id: StreamId, seq: u8) -> Event {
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
    assert_ne!(first, next, "the decoder forgot the frame before");
    assert_eq!(stream.receiver.losses, 0);
    assert_eq!(stream.consume(&data(sid, 3))?, Some(first));
    assert!(stream.consume(&data(sid, 2))?.is_none(), "late frame");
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
        callsign: "W1AW".parse()?,
        local_module: Module::B,
        reflector_module: Module::C,
        peer: PEER,
    });
    core.attach_host_list(HostDirectory::new())?;
    core.enqueue_connect(now)?;
    let _link1 = core.pop_transmit().ok_or("missing first link packet")?;
    core.handle_input(now, PEER, &dplus::LINK1)?;
    let _link2 = core.pop_transmit().ok_or("missing second link packet")?;
    core.handle_input(now, PEER, &dplus::encode_link2_reply(Link2Result::Accept))?;
    assert!(
        matches!(core.pop_event(), Some(Event::Connected { peer: PEER })),
        "handshake did not complete"
    );
    Ok(core)
}

#[test]
fn reflector_wire_downlink_plays_exact_pcm_without_return_audio() -> Result<(), Failure> {
    let now = Instant::now();
    let mut core = connected(now)?;
    let mut stream = Downlink::new(Module::C);
    let sent = StreamEncoder {
        protocol: ProtocolKind::DPlus,
        stream_id: StreamId::new(17).ok_or("valid stream ID")?,
        header: DstarHeader {
            rpt1: REF,
            ..header()
        },
    };
    for packet in [
        sent.encode_header().ok_or("header packet")?,
        sent.encode_frame(FrameSequence::ZERO, &voice()),
        sent.encode_end(FrameSequence::ZERO.next()),
    ] {
        core.handle_input(now, PEER, &packet)?;
    }
    let mut actual = Vec::new();
    while let Some(event) = core.pop_event() {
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
    assert!(core.pop_transmit().is_none(), "unexpected return traffic");
    Ok(())
}
