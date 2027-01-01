//! The blocking session with reflectors on this computer.

use super::*;
use dstar_gateway_core::codec::StreamEncoder;
use dstar_gateway_core::{Callsign, DExtra, HeaderFlags, Module, ProtocolKind, Suffix};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

const STREAM: StreamId = StreamId::new(0x1234).unwrap();

const fn stream() -> StreamEncoder {
    StreamEncoder {
        protocol: ProtocolKind::DExtra,
        stream_id: STREAM,
        header: DstarHeader {
            flags: HeaderFlags::NONE,
            rpt2: Callsign::from_wire_bytes(*b"XRF030 G"),
            rpt1: Callsign::from_wire_bytes(*b"XRF030 C"),
            ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
            my_call: Callsign::from_wire_bytes(*b"W1AW    "),
            my_suffix: Suffix::EMPTY,
        },
    }
}

/// A client that linked at `now`, and the socket of its reflector.
fn connected_at(
    now: Instant,
) -> Result<(BlockingSession<DExtra>, UdpSocket), Box<dyn std::error::Error + Send + Sync>> {
    let peer = UdpSocket::bind("127.0.0.1:0")?;
    peer.set_read_timeout(Some(Duration::from_secs(1)))?;
    let socket = UdpSocket::bind("127.0.0.1:0")?;
    let mut session = Session::<DExtra, _>::builder()
        .callsign("W1AW".parse()?)
        .local_module(Module::B)
        .reflector_module(Module::C)
        .peer(peer.local_addr()?)
        .build()
        .connect(now)?;
    let _link = session.poll_transmit().ok_or("missing LINK")?;
    session.handle_input(now, peer.local_addr()?, b"W1AW    BCACK\0")?;
    let session = session.promote()?;
    Ok((BlockingSession::new(session, socket)?, peer))
}

#[test]
fn queued_events_precede_reads_and_idle_is_bounded() -> TestResult {
    let (mut client, _peer) = connected_at(Instant::now())?;
    let start = Instant::now();
    let event = client.run_until_event()?;
    assert!(matches!(event, Some(Event::Connected { .. })), "{event:?}");
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "queued event waited for socket I/O"
    );
    let start = Instant::now();
    assert!(
        client.run_until_event()?.is_none(),
        "a quiet link should be idle"
    );
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "idle read waited for a distant protocol timer"
    );
    assert!(!client.is_closed(), "idle does not mean closure");
    Ok(())
}

#[test]
fn a_link_that_a_timer_ends_reports_the_end() -> TestResult {
    let long_ago = Instant::now()
        .checked_sub(ProtocolKind::DExtra.inactivity_timeout())
        .ok_or("the clock of this computer began too recently")?;
    let (mut client, _peer) = connected_at(long_ago)?;
    let mut events = Vec::new();
    while !client.is_closed() {
        events.extend(client.run_until_event()?);
    }
    assert!(
        matches!(
            events.as_slice(),
            [
                Event::Connected { .. },
                Event::Disconnected {
                    reason: DisconnectReason::KeepaliveInactivity
                }
            ]
        ),
        "{events:?}"
    );
    Ok(())
}

#[test]
fn disconnect_gives_the_reason_of_an_end_that_nobody_has_read() -> TestResult {
    let long_ago = Instant::now()
        .checked_sub(ProtocolKind::DExtra.inactivity_timeout())
        .ok_or("the clock of this computer began too recently")?;
    let (mut client, peer) = connected_at(long_ago)?;
    for packet in stream().encode_start() {
        client
            .session
            .handle_input(long_ago, peer.local_addr()?, &packet)?;
    }
    let mut last = None;
    while !client.is_closed() {
        last = client.run_until_event()?;
    }
    assert!(
        matches!(last, Some(Event::VoiceEnd { .. })),
        "the end of the link comes after that of the stream: {last:?}"
    );
    for call in ["first", "second"] {
        let result = client.disconnect();
        assert!(
            matches!(
                result,
                Err(ShellError::DisconnectedBeforeUnlink {
                    reason: DisconnectReason::KeepaliveInactivity
                })
            ),
            "{call} call: {result:?}"
        );
    }
    assert_eq!(client.run_until_event()?, None, "the events are dropped");
    Ok(())
}

#[test]
fn transmission_and_extraction_preserve_header_frame_and_eot() -> TestResult {
    let (mut client, peer) = connected_at(Instant::now())?;
    let stream = stream();
    let (first, voice) = (FrameSequence::ZERO, VoiceFrame::silence());
    client.send_header(&stream.header, STREAM)?;
    client.send_voice(STREAM, first, &voice)?;
    client.send_eot(STREAM, first.next())?;
    let mut expected = stream.encode_start();
    expected.push(stream.encode_frame(first, &voice));
    expected.push(stream.encode_end(first.next()));
    for packet in expected {
        let mut bytes = [0_u8; 100];
        let (length, _) = peer.recv_from(&mut bytes)?;
        assert_eq!(bytes.get(..length), Some(packet.as_slice()), "packet");
    }
    let (session, socket) = client.into_parts();
    assert_eq!(session.state_kind(), ClientStateKind::Connected);
    assert_eq!(socket.local_addr()?.ip(), peer.local_addr()?.ip());
    Ok(())
}

#[test]
fn disconnect_observes_the_correlated_terminal_reply() -> TestResult {
    let (mut client, peer) = connected_at(Instant::now())?;
    let responder = std::thread::spawn(move || -> std::io::Result<()> {
        let mut request = [0_u8; 32];
        let (length, source) = peer.recv_from(&mut request)?;
        assert_eq!(request.get(..length), Some(b"W1AW    B \0".as_slice()));
        let _sent = peer.send_to(b"DISCONNECTED", source)?;
        Ok(())
    });
    assert_eq!(client.disconnect_reason(), None, "the link stands");
    client.disconnect()?;
    assert!(client.is_closed());
    assert_eq!(
        client.disconnect_reason(),
        Some(DisconnectReason::UnlinkAcked),
        "the reflector confirmed the end"
    );
    responder
        .join()
        .map_err(|_| "responder thread panicked")??;
    client.disconnect()?;
    Ok(())
}
