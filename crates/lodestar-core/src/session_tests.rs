//! Links to a reflector on this computer, and the ends of a session.

use std::time::Duration;

use dstar_gateway::auth::{AuthError, AuthPhase};
use dstar_gateway_core::codec::{
    HEADER_COPIES, Packet, StreamEncoder, VoicePacket, dextra, encode_link_ack,
};
use dstar_gateway_core::{
    DExtra, Driver, HeaderFlags, NullSink, ProtocolKind, RepeaterIdentity, Session, SlowDataBlock,
    SlowDataTextMessage, Suffix, slowdata,
};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

use super::*;
use crate::reflector::ReflectorProtocol;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

const STREAM: StreamId = StreamId::new(0x1234).unwrap();
const LIMIT: Duration = Duration::from_secs(2);

fn candidate() -> ReflectorConnectionCandidate {
    ReflectorConnectionCandidate {
        callsign: "W1AW".to_owned(),
        reflector: Reflector {
            name: "XRF030".to_owned(),
            host: "127.0.0.1".to_owned(),
            port: 30001,
            protocol: ReflectorProtocol::DExtra,
        },
        local_module: "B".to_owned(),
        reflector_module: "C".to_owned(),
    }
}

fn session(backend: Backend) -> Result<Arc<ReflectorSession>, ReflectorError> {
    Ok(Arc::new(ReflectorSession {
        backend: Mutex::new(Some(backend)),
        configuration: ReflectorConnectionConfig::new(candidate())?,
    }))
}

/// Passes the events on to the test.
#[derive(Debug)]
struct Recorder(mpsc::UnboundedSender<ReflectorEvent>);

impl ReflectorObserver for Recorder {
    fn on_event(&self, event: ReflectorEvent) {
        let _is_sent = self.0.send(event).is_ok();
    }
}

/// The voice frames of a transmission with a text, up to its last block.
fn frames_with(text: &str) -> Result<Vec<(FrameSequence, VoiceFrame)>, TestError> {
    let blocks = text.parse::<SlowDataTextMessage>()?.blocks();
    let mut sequence = FrameSequence::ZERO;
    let mut frames = Vec::new();
    for slow_data in std::iter::once(slowdata::filler(sequence))
        .chain(blocks.into_iter().flat_map(SlowDataBlock::fragments))
    {
        let ambe = VoiceFrame::silence().ambe;
        frames.push((sequence, VoiceFrame { ambe, slow_data }));
        sequence = sequence.next();
    }
    Ok(frames)
}

/// A header as the reflector relays it and the radio sends it.
fn header() -> DstarHeader {
    DstarHeader {
        flags: HeaderFlags::NONE,
        rpt2: Callsign::from_wire_bytes(*b"XRF030 G"),
        rpt1: Callsign::from_wire_bytes(*b"XRF030 C"),
        ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
        my_call: Callsign::from_wire_bytes(*b"N0CALL  "),
        my_suffix: Suffix::from_wire_bytes(*b"D75 "),
    }
}

/// A session and the reflector on this computer that accepted its link.
struct LocalLink {
    session: Arc<ReflectorSession>,
    observed: mpsc::UnboundedReceiver<ReflectorEvent>,
    reflector: UdpSocket,
    station: RepeaterIdentity,
}

impl LocalLink {
    async fn new() -> Result<Self, TestError> {
        let reflector = UdpSocket::bind("127.0.0.1:0").await?;
        let mut input = candidate();
        input.reflector.port = reflector.local_addr()?.port();
        let configuration = ReflectorConnectionConfig::new(input)?;
        let station = RepeaterIdentity {
            callsign: "W1AW".parse()?,
            module: Module::B,
        };
        let (events, observed) = mpsc::unbounded_channel();
        let accept = async {
            let (_, peer) = reflector.peek_from(&mut [0; 64]).await?;
            reflector.connect(peer).await?;
            let request = receive(&reflector).await?;
            assert!(matches!(request, Packet::Link { .. }), "{request:?}");
            let _count = reflector.send(&encode_link_ack(station, Module::C)).await?;
            TestResult::Ok(())
        };
        let link = ReflectorSession::connect(configuration, Arc::new(Recorder(events)));
        let (session, accepted) = tokio::join!(link, accept);
        accepted?;
        Ok(Self {
            session: session?,
            observed,
            reflector,
            station,
        })
    }
}

/// The next packet of the station.
async fn receive(reflector: &UdpSocket) -> Result<Packet, TestError> {
    let mut packet = [0; 64];
    let length = tokio::time::timeout(LIMIT, reflector.recv(&mut packet)).await??;
    let packet = packet.get(..length).ok_or("length of the packet")?;
    Ok(Packet::decode(ProtocolKind::DExtra, packet, &mut NullSink)?)
}

#[tokio::test]
async fn a_received_text_follows_the_frame_that_completes_it() -> TestResult {
    let mut link = LocalLink::new().await?;
    let header = header();
    let frames = frames_with("CALLING CQ")?;
    let stream = StreamEncoder {
        protocol: ProtocolKind::DExtra,
        stream_id: STREAM,
        header,
    };
    let mut packets = stream.encode_start();
    packets.extend(
        frames
            .iter()
            .map(|(sequence, frame)| stream.encode_frame(*sequence, frame)),
    );
    packets.push(stream.encode_end(FrameSequence::ZERO));
    for packet in packets {
        let _count = link.reflector.send(&packet).await?;
    }

    let stream_id = STREAM.get();
    let text = Some("CALLING CQ".to_owned());
    let start = [
        ReflectorEvent::Connected,
        ReflectorEvent::VoiceStart {
            stream_id,
            mycall: "N0CALL".to_owned(),
            suffix: "D75".to_owned(),
            urcall: "CQCQCQ".to_owned(),
            rpt1: "XRF030 C".to_owned(),
            rpt2: "XRF030 G".to_owned(),
            header_bytes: header.encode().to_vec(),
        },
    ];
    let voice = frames
        .iter()
        .map(|(sequence, frame)| ReflectorEvent::VoiceFrame {
            stream_id,
            seq: sequence.get(),
            voice_bytes: frame.to_bytes().to_vec(),
        });
    let end = [
        ReflectorEvent::SlowDataUpdate {
            stream_id,
            text: text.clone(),
            position: None,
        },
        ReflectorEvent::VoiceEnd {
            stream_id,
            reason: VoiceEndCause::Eot,
            text,
            position: None,
        },
    ];
    for event in start.into_iter().chain(voice).chain(end) {
        let received = tokio::time::timeout(LIMIT, link.observed.recv()).await?;
        assert_eq!(received, Some(event), "event in its order");
    }
    Ok(())
}

#[test]
fn a_text_stays_with_its_stream() -> TestResult {
    let (events, mut seen) = mpsc::unbounded_channel();
    let observer = Recorder(events);
    let mut received = None;
    let other = StreamId::new(0x4321).ok_or("identity of the other stream")?;
    let start = |stream_id| Event::VoiceStart {
        stream_id,
        header: header(),
        diagnostics: Vec::new(),
    };
    let voice = |stream_id| -> Result<Vec<Event>, TestError> {
        let frames = frames_with("CALLING CQ")?.into_iter();
        Ok(frames
            .map(|(sequence, frame)| Event::VoiceFrame {
                stream_id,
                seq: sequence.get(),
                frame,
            })
            .collect())
    };
    let end = |stream_id| Event::VoiceEnd {
        stream_id,
        reason: VoiceEndReason::Eot,
    };
    let mut texts = |events: Vec<Event>| {
        for event in events {
            handle_event(event, &observer, &mut received);
        }
        let mut texts = Vec::new();
        while let Ok(event) = seen.try_recv() {
            if let ReflectorEvent::SlowDataUpdate { text, .. }
            | ReflectorEvent::VoiceEnd { text, .. } = event
            {
                texts.push(text);
            }
        }
        texts
    };

    let mut without_an_end = vec![start(STREAM)];
    without_an_end.extend(voice(STREAM)?);
    let text = Some("CALLING CQ".to_owned());
    assert_eq!(texts(without_an_end), [text], "the link ends the stream");
    assert_eq!(
        texts(vec![start(other), end(other)]),
        [None],
        "the next stream begins without a text"
    );

    let mut foreign = vec![start(STREAM)];
    foreign.extend(voice(other)?);
    foreign.push(end(STREAM));
    assert_eq!(
        texts(foreign),
        [None],
        "the frames of another stream do not count"
    );

    let mut foreign_end = vec![start(STREAM)];
    foreign_end.extend(voice(STREAM)?);
    foreign_end.extend([end(other), end(STREAM)]);
    let text = Some("CALLING CQ".to_owned());
    assert_eq!(
        texts(foreign_end),
        [text.clone(), None, text],
        "the end of another stream has no text and takes none away"
    );
    Ok(())
}

#[tokio::test]
async fn voice_of_the_radio_goes_out_and_its_text_comes_back() -> TestResult {
    let mut link = LocalLink::new().await?;
    let id = VoiceStreamId::new(0x0042)?;
    let session = &link.session;
    session
        .clone()
        .send_header(header().encode().to_vec(), id)
        .await?;
    for (sequence, frame) in frames_with("73")? {
        let bytes = frame.to_bytes().to_vec();
        let sequence = VoiceSequence::new(sequence.get())?;
        session.clone().send_voice(id, sequence, bytes).await?;
    }
    let text = session.clone().send_eot(id, VoiceSequence::ZERO).await?;
    assert_eq!(text.as_deref(), Some("73"), "text of the radio");

    for _ in 0..HEADER_COPIES {
        let sent = receive(&link.reflector).await?;
        assert!(
            matches!(
                &sent,
                Packet::Voice(VoicePacket::Header { header, .. })
                    if header.rpt1.as_bytes() == b"W1AW   B"
                        && header.rpt2.as_bytes() == b"XRF030 C"
            ),
            "the header is routed over the link: {sent:?}"
        );
    }
    for (_, frame) in frames_with("73")? {
        let sent = receive(&link.reflector).await?;
        assert!(
            matches!(&sent, Packet::Voice(VoicePacket::Frame { frame: sent, .. }) if *sent == frame),
            "voice goes out unchanged: {sent:?}"
        );
    }
    let sent = receive(&link.reflector).await?;
    assert!(
        matches!(sent, Packet::Voice(VoicePacket::End { .. })),
        "{sent:?}"
    );

    let acknowledge = async {
        let request = receive(&link.reflector).await?;
        assert!(
            matches!(request, Packet::Unlink { station: Some(station) } if station == link.station),
            "{request:?}"
        );
        let _count = link.reflector.send(&dextra::UNLINKED).await?;
        TestResult::Ok(())
    };
    let (disconnected, acknowledged) = tokio::join!(session.clone().disconnect(), acknowledge);
    acknowledged?;
    disconnected?;
    let reason = DisconnectCause::UnlinkAcked;
    assert_eq!(
        all_events(&mut link.observed).await,
        [
            ReflectorEvent::Connected,
            ReflectorEvent::Disconnected { reason },
            ReflectorEvent::Ended,
        ],
        "the end comes with its cause"
    );
    Ok(())
}

/// The events up to the end of the session.
async fn all_events(observed: &mut mpsc::UnboundedReceiver<ReflectorEvent>) -> Vec<ReflectorEvent> {
    let mut events = Vec::new();
    while let Some(event) = observed.recv().await {
        events.push(event);
    }
    events
}

#[tokio::test]
async fn a_reflector_that_falls_silent_ends_the_link_once() -> TestResult {
    let mut link = LocalLink::new().await?;
    // The 60 seconds of silence pass at once.
    tokio::time::pause();
    let reason = DisconnectCause::KeepaliveTimeout;
    assert_eq!(
        all_events(&mut link.observed).await,
        [
            ReflectorEvent::Connected,
            ReflectorEvent::Disconnected { reason },
            ReflectorEvent::Ended,
        ],
        "the end comes with its cause"
    );
    link.session.disconnect().await?;
    Ok(())
}

/// A link that breaks with the first packet: its socket cannot reach the
/// address of the reflector.
async fn link_without_a_network() -> Result<AsyncSession, TestError> {
    let reflector = "[::1]:30001".parse()?;
    let now = tokio::time::Instant::now().into_std();
    let mut connecting = Session::<DExtra, _>::builder()
        .callsign("W1AW".parse()?)
        .local_module(Module::B)
        .reflector_module(Module::C)
        .peer(reflector)
        .build()
        .connect(now)?;
    let _request = connecting.poll_transmit().ok_or("no request to link")?;
    let station = RepeaterIdentity {
        callsign: "W1AW".parse()?,
        module: Module::B,
    };
    connecting.handle_input(now, reflector, &encode_link_ack(station, Module::C))?;
    let socket = UdpSocket::bind("127.0.0.1:0").await?;
    Ok(AsyncSession::spawn(connecting.promote()?, Arc::new(socket)))
}

#[tokio::test]
async fn a_failed_network_ends_the_link_once() -> TestResult {
    let (events, mut observed) = mpsc::unbounded_channel();
    let (shutdown, stop) = oneshot::channel();
    let (tx, requests) = mpsc::channel(1);
    let link = link_without_a_network().await?;
    let join = tokio::spawn(run_session_task(
        link,
        Arc::new(Recorder(events)),
        stop,
        requests,
    ));
    let session = session(Backend {
        shutdown: Some(shutdown),
        join,
        tx,
    })?;
    let id = VoiceStreamId::new(1)?;
    let sent = session
        .clone()
        .send_header(header().encode().to_vec(), id)
        .await;
    assert!(matches!(sent, Err(ReflectorError::Shell(_))), "{sent:?}");
    let reason = DisconnectCause::NetworkFailed;
    assert_eq!(
        all_events(&mut observed).await,
        [
            ReflectorEvent::Connected,
            ReflectorEvent::Disconnected { reason },
            ReflectorEvent::Ended,
        ],
        "the end comes with its cause"
    );
    session.disconnect().await?;
    Ok(())
}

#[tokio::test]
async fn a_link_that_the_app_ends_at_once_has_all_its_events() -> TestResult {
    // The task takes the request and the first event in any order.
    for _ in 0..20 {
        let (events, mut observed) = mpsc::unbounded_channel();
        let (shutdown, stop) = oneshot::channel();
        let (_tx, requests) = mpsc::channel(1);
        drop(shutdown);
        let link = link_without_a_network().await?;
        let result = run_session_task(link, Arc::new(Recorder(events)), stop, requests).await;
        assert!(result.is_err(), "the network failed, too");
        let reason = DisconnectCause::NetworkFailed;
        assert_eq!(
            all_events(&mut observed).await,
            [
                ReflectorEvent::Connected,
                ReflectorEvent::Disconnected { reason },
                ReflectorEvent::Ended,
            ],
            "nothing is missing"
        );
    }
    Ok(())
}

#[tokio::test]
async fn voice_of_a_wrong_length_or_without_a_header_is_refused() -> TestResult {
    let link = LocalLink::new().await?;
    let id = VoiceStreamId::new(0x0042)?;
    let session = &link.session;
    let sent = session.clone().send_header(vec![0; 40], id).await;
    let expected = ReflectorError::BadHeaderLength {
        expected: 41,
        got: 40,
    };
    assert_eq!(sent, Err(expected), "short header");
    for got in [11, 13] {
        let bytes = vec![0; usize::try_from(got)?];
        let voice = session.clone().send_voice(id, VoiceSequence::ZERO, bytes);
        assert_eq!(
            voice.await,
            Err(ReflectorError::BadVoiceLength { got }),
            "{got} bytes"
        );
    }
    let frame = VoiceFrame::silence().to_bytes().to_vec();
    let voice = session.clone().send_voice(id, VoiceSequence::ZERO, frame);
    let sent = voice.await;
    assert!(
        matches!(sent, Err(ReflectorError::Shell(_))),
        "voice without a header: {sent:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_task_that_takes_no_more_commands_is_a_closed_session() -> TestResult {
    let (shutdown, receiver) = oneshot::channel::<()>();
    let (tx, mut commands) = mpsc::channel(1);
    let (finish, finished) = oneshot::channel::<()>();
    let join = tokio::spawn(async move {
        // Takes the first command without an answer, then ends slowly.
        drop(commands.recv().await);
        drop(commands);
        let _finished = finished.await;
        drop(receiver);
        Ok(())
    });
    let handle = session(Backend {
        shutdown: Some(shutdown),
        join,
        tx,
    })?;
    for command in ["taken without an answer", "not taken"] {
        let sent = handle
            .clone()
            .send_eot(VoiceStreamId::new(1)?, VoiceSequence::ZERO)
            .await;
        assert_eq!(sent, Err(ReflectorError::AlreadyDisconnected), "{command}");
    }
    let _sent = finish.send(());
    handle.disconnect().await?;
    Ok(())
}

#[test]
fn a_failed_login_is_named_beside_the_failed_link() {
    let failure = || LinkFailure::Handshake(ConnectError::Rejected);
    assert_eq!(
        ReflectorError::from(LinkError::from(failure())),
        ReflectorError::ConnectFailed("the reflector refused the link".to_owned()),
        "without a login"
    );
    let error = ReflectorError::from(LinkError {
        failure: failure(),
        login: Some(AuthError::Timeout {
            elapsed: Duration::from_secs(10),
            phase: AuthPhase::Connect,
        }),
    });
    let text = error.to_string();
    assert!(matches!(error, ReflectorError::AuthFailed(_)), "{error:?}");
    for part in ["refused", "timed out after 10s", "dstargateway.org"] {
        assert!(text.contains(part), "{part:?} is missing in {text:?}");
    }
}

#[test]
fn every_step_of_a_failed_link_has_its_own_error() {
    let lookup = || std::io::Error::other("no such host");
    for (failure, expected) in [
        (
            LinkFailure::Lookup(lookup()),
            ReflectorError::DnsFailed("no such host".to_owned()),
        ),
        (
            LinkFailure::NoAddress,
            ReflectorError::DnsFailed("the host name has no address".to_owned()),
        ),
        (
            LinkFailure::Bind(lookup()),
            ReflectorError::SocketBindFailed("no such host".to_owned()),
        ),
        (
            LinkFailure::TimedOut(Duration::from_secs(35)),
            ReflectorError::ConnectionTimeout,
        ),
        (
            LinkFailure::Handshake(ConnectError::TimedOut(Duration::from_secs(5))),
            ReflectorError::HandshakeTimeout,
        ),
    ] {
        let error = ReflectorError::from(LinkError::from(failure));
        assert_eq!(error, expected, "{expected:?}");
    }
}

#[test]
fn a_wrong_callsign_module_host_or_port_is_refused() {
    for invalid in [
        ReflectorConnectionCandidate {
            callsign: "ABCDEFGH".to_owned(),
            ..candidate()
        },
        ReflectorConnectionCandidate {
            local_module: "BC".to_owned(),
            ..candidate()
        },
        ReflectorConnectionCandidate {
            reflector_module: "?".to_owned(),
            ..candidate()
        },
        ReflectorConnectionCandidate {
            reflector: Reflector {
                port: 0,
                ..candidate().reflector
            },
            ..candidate()
        },
        ReflectorConnectionCandidate {
            reflector: Reflector {
                host: "host:123".to_owned(),
                ..candidate().reflector
            },
            ..candidate()
        },
        ReflectorConnectionCandidate {
            reflector: Reflector {
                protocol: ReflectorProtocol::Dcs,
                ..candidate().reflector
            },
            ..candidate()
        },
    ] {
        assert!(
            ReflectorConnectionConfig::new(invalid).is_err(),
            "a wrong value was accepted"
        );
    }
}

#[tokio::test]
async fn a_session_whose_task_has_ended_is_not_connected() -> TestResult {
    let (shutdown, _receiver) = oneshot::channel();
    let (tx, _commands) = tokio::sync::mpsc::channel(1);
    let join = tokio::spawn(async { Ok(()) });
    while !join.is_finished() {
        tokio::task::yield_now().await;
    }
    let handle = session(Backend {
        shutdown: Some(shutdown),
        join,
        tx,
    })?;
    assert!(!handle.clone().is_connected().await, "the task has ended");
    let sent = tokio::time::timeout(
        Duration::from_millis(50),
        handle
            .clone()
            .send_eot(VoiceStreamId::new(1)?, VoiceSequence::ZERO),
    )
    .await?;
    assert!(
        matches!(sent, Err(ReflectorError::AlreadyDisconnected)),
        "{sent:?}"
    );
    handle.disconnect().await?;
    Ok(())
}

#[tokio::test]
async fn a_second_disconnect_returns_the_result_of_a_cancelled_one() -> TestResult {
    let (shutdown, receiver) = oneshot::channel();
    let (started_tx, mut started_rx) = oneshot::channel();
    let (finish_tx, finish_rx) = oneshot::channel();
    let (tx, _commands) = tokio::sync::mpsc::channel(1);
    let join = tokio::spawn(async move {
        let _signal = receiver.await;
        let _notified = started_tx.send(());
        let _finish = finish_rx.await;
        Err("original close failure".to_owned())
    });
    let handle = session(Backend {
        shutdown: Some(shutdown),
        join,
        tx,
    })?;
    {
        let closing = handle.clone().disconnect();
        tokio::pin!(closing);
        tokio::select! {
            result = &mut closing => { result?; return Err("disconnect did not wait for the task".into()); }
            started = &mut started_rx => started?,
        }
    }
    assert!(
        !handle.clone().is_connected().await,
        "the session is ending"
    );
    finish_tx.send(()).map_err(|()| "the task has ended")?;
    let result = handle.clone().disconnect().await;
    assert_eq!(
        result,
        Err(ReflectorError::Shell("original close failure".to_owned()))
    );
    assert_eq!(
        handle.disconnect().await,
        Err(ReflectorError::AlreadyDisconnected)
    );
    Ok(())
}

#[tokio::test]
async fn a_header_from_the_radio_gets_only_a_new_route() -> TestResult {
    let (shutdown, _receiver) = oneshot::channel();
    let (tx, _commands) = tokio::sync::mpsc::channel(1);
    let handle = session(Backend {
        shutdown: Some(shutdown),
        join: tokio::spawn(async { Ok(()) }),
        tx,
    })?;
    let radio = DstarHeader {
        flags: HeaderFlags::from_bytes([0x80, 0x12, 0x34]),
        rpt1: Callsign::from_wire_bytes(*b"DIRECT  "),
        rpt2: Callsign::from_wire_bytes(*b"DIRECT  "),
        ur_call: Callsign::from_wire_bytes(*b"ORIGINAL"),
        my_call: Callsign::from_wire_bytes(*b"N0CALL  "),
        my_suffix: Suffix::from_wire_bytes(*b"D75 "),
    };
    let routed = handle.build_reflector_header(&radio);
    assert_eq!(routed.rpt1.as_bytes(), b"W1AW   B");
    assert_eq!(routed.rpt2.as_bytes(), b"XRF030 C");
    assert_eq!(routed.ur_call.as_bytes(), b"CQCQCQ  ");
    assert_eq!(
        (routed.flags, routed.my_call, routed.my_suffix),
        (radio.flags, radio.my_call, radio.my_suffix)
    );
    handle.disconnect().await?;
    Ok(())
}
