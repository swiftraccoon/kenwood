//! The task behind an [`AsyncSession`](super::AsyncSession).

use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dstar_gateway_core::session::client::{ClientStateKind, Connected, Event, Protocol, Session};
use dstar_gateway_core::session::{Driver, is_datagram_error};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};

use super::{Command, ShellError, now};

#[cfg(test)]
#[path = "../../tests/common/fake_reflector.rs"]
#[expect(
    dead_code,
    reason = "these tests use a part of what the integration tests need"
)]
mod fake_reflector;

/// A session with its socket and the channels to its handle.
///
/// Each round does what is due by the clock, sends the datagrams that are ready
/// and hands over the events. Then it waits for a datagram, a command or the
/// next deadline.
pub(crate) struct SessionLoop<P> {
    pub(crate) session: Session<P, Connected>,
    pub(crate) socket: Arc<UdpSocket>,
    pub(crate) event_tx: mpsc::Sender<Event>,
    pub(crate) command_rx: mpsc::Receiver<Command>,
    /// When the last datagram arrived.
    pub(crate) activity_tx: watch::Sender<Instant>,
}

impl<P: Protocol> SessionLoop<P> {
    /// Works until the link ends, the handle is dropped or the socket fails.
    pub(crate) async fn run(mut self) -> Result<(), ShellError> {
        let result = self.run_inner().await;
        match &result {
            Ok(()) => tracing::debug!(
                target: "dstar_gateway::tokio_shell",
                "session loop exited cleanly"
            ),
            Err(e) => tracing::warn!(
                target: "dstar_gateway::tokio_shell",
                error = %e,
                "session loop exited with error"
            ),
        }
        result
    }

    async fn run_inner(&mut self) -> Result<(), ShellError> {
        let mut rx_buf = [0u8; 2048];

        loop {
            self.session.handle_timeout(now());
            self.flush_transmit().await?;
            while let Some(evt) = self.session.poll_event() {
                if self.deliver_event(evt).await?.is_break() {
                    return Ok(());
                }
            }
            if self.session.state_kind() == ClientStateKind::Closed {
                return Ok(());
            }

            let next_wake = self.session.poll_timeout();

            tokio::select! {
                biased;

                () = sleep_until_or_pending(next_wake) => {
                    self.session.handle_timeout(now());
                }

                cmd = self.command_rx.recv() => {
                    let Some(cmd) = cmd else {
                        tracing::debug!(
                            target: "dstar_gateway::tokio_shell",
                            "command channel closed; exiting loop"
                        );
                        return Ok(());
                    };
                    self.apply_command(cmd).await?;
                }

                recv = self.socket.recv_from(&mut rx_buf) => {
                    let (n, peer) = match recv {
                        Ok(v) => v,
                        Err(e) if is_datagram_error(&e) => {
                            tracing::debug!(
                                target: "dstar_gateway::tokio_shell",
                                error = %e,
                                "lost a datagram"
                            );
                            continue;
                        }
                        Err(e) => {
                            tracing::warn!(
                                target: "dstar_gateway::tokio_shell",
                                error = %e,
                                "UDP recv_from failed"
                            );
                            return Err(ShellError::Receive(e));
                        }
                    };
                    if peer != self.session.peer() {
                        tracing::debug!(
                            target: "dstar_gateway::tokio_shell",
                            expected = %self.session.peer(),
                            actual = %peer,
                            bytes_len = n,
                            "ignoring UDP datagram from unexpected peer"
                        );
                        continue;
                    }
                    // Fails only without a receiver, and then nobody reads it.
                    let _unused = self.activity_tx.send(now());
                    let slice = rx_buf.get(..n).unwrap_or(&[]);
                    if let Err(e) = self.session.handle_input(now(), peer, slice) {
                        tracing::warn!(
                            target: "dstar_gateway::tokio_shell",
                            error = %e,
                            peer = %peer,
                            bytes_len = slice.len(),
                            "handle_input rejected datagram"
                        );
                        return Err(e.into());
                    }
                }

            }
        }
    }

    /// Hands an event to the program.
    ///
    /// While the queue is full, commands still go out; datagrams and deadlines
    /// wait. `Break` means that the handle is gone.
    async fn deliver_event(&mut self, event: Event) -> Result<ControlFlow<()>, ShellError> {
        loop {
            let command = tokio::select! {
                biased;

                permit = self.event_tx.reserve() => {
                    let Ok(permit) = permit else {
                        tracing::debug!(
                            target: "dstar_gateway::tokio_shell",
                            "event consumer dropped; exiting loop"
                        );
                        return Ok(ControlFlow::Break(()));
                    };
                    permit.send(event);
                    return Ok(ControlFlow::Continue(()));
                }

                command = self.command_rx.recv() => command,
            };
            let Some(command) = command else {
                tracing::debug!(
                    target: "dstar_gateway::tokio_shell",
                    "command channel closed; exiting loop"
                );
                return Ok(ControlFlow::Break(()));
            };
            self.apply_command(command).await?;
        }
    }

    /// Sends the datagrams that the session has ready.
    async fn flush_transmit(&mut self) -> Result<(), ShellError> {
        while let Some(tx) = self.session.poll_transmit() {
            // The first byte tells a keepalive from voice.
            let first_byte = tx.payload.first().copied().unwrap_or(0);
            tracing::trace!(
                target: "dstar_gateway::tokio_shell",
                dst = %tx.dst,
                bytes = tx.payload.len(),
                first = format_args!("{first_byte:#04x}"),
                "UDP send_to"
            );
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                self.socket.send_to(&tx.payload, tx.dst),
            )
            .await
            .map_err(|_| ShellError::SendStalled)?;
            if let Err(error) = result {
                tracing::warn!(
                    target: "dstar_gateway::tokio_shell",
                    %error,
                    dst = %tx.dst,
                    "UDP send_to failed"
                );
                return Err(ShellError::Send(error));
            }
        }
        Ok(())
    }

    /// Does what the handle asks for, and answers it.
    ///
    /// The answer `Ok` means that the socket took the datagrams. If the socket
    /// fails, the command and the task get the same error.
    async fn apply_command(&mut self, cmd: Command) -> Result<(), ShellError> {
        let (result, reply) = match cmd {
            Command::SendHeader {
                header,
                stream_id,
                reply,
            } => (self.session.send_header(&header, stream_id), reply),
            Command::SendVoice {
                stream_id,
                seq,
                frame,
                reply,
            } => (self.session.send_voice(stream_id, seq, &frame), reply),
            Command::SendEot {
                stream_id,
                seq,
                reply,
            } => (self.session.send_eot(stream_id, seq), reply),
            Command::Disconnect { reply } => (self.session.disconnect_in_place(now()), reply),
        };
        if let Err(error) = result {
            drop(reply.send(Err(error.into())));
            return Ok(());
        }
        if let Err(error) = self.flush_transmit().await {
            let source = Arc::new(error);
            drop(reply.send(Err(ShellError::SessionFailed(Arc::clone(&source)))));
            return Err(ShellError::SessionFailed(source));
        }
        drop(reply.send(Ok(())));
        Ok(())
    }
}

/// Waits until the time, or for ever without one.
async fn sleep_until_or_pending(deadline: Option<Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(tokio::time::Instant::from_std(d)).await,
        None => std::future::pending::<()>().await,
    }
}

#[cfg(test)]
mod tests {
    use super::fake_reflector::FakeReflector;
    use super::*;
    use crate::tokio_shell::drive_connecting;
    use dstar_gateway_core::codec::{Packet, VoicePacket};
    use dstar_gateway_core::session::client::DExtra;
    use dstar_gateway_core::{
        Callsign, DstarHeader, FrameSequence, HeaderFlags, Module, NullSink, ProtocolKind,
        StreamId, Suffix, VoiceFrame,
    };
    use std::time::Duration;
    use tokio::sync::oneshot;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    const TEST_TIMEOUT: Duration = Duration::from_secs(2);
    const STREAM: StreamId = StreamId::new(0x1234).unwrap();
    const FIRST: FrameSequence = FrameSequence::ZERO.next();

    #[tokio::test]
    async fn command_failure_waits_for_udp_and_join_retains_the_same_cause() -> TestResult {
        let peer = "[::1]:30001".parse()?;
        let now = Instant::now();
        let mut connecting = Session::<DExtra, _>::builder()
            .callsign("W1AW".parse()?)
            .local_module(Module::B)
            .reflector_module(Module::C)
            .peer(peer)
            .build()
            .connect(now)?;
        let _link = connecting.poll_transmit().ok_or("missing LINK")?;
        connecting.handle_input(now, peer, b"W1AW    BCACK\0")?;
        let connected = connecting.promote()?;
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await?);
        let mut client = crate::tokio_shell::AsyncSession::spawn(connected, socket);
        let header = DstarHeader {
            flags: HeaderFlags::NONE,
            rpt2: Callsign::from_wire_bytes(*b"XRF030 G"),
            rpt1: Callsign::from_wire_bytes(*b"XRF030 C"),
            ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
            my_call: Callsign::from_wire_bytes(*b"W1AW    "),
            my_suffix: Suffix::EMPTY,
        };
        let result = tokio::time::timeout(TEST_TIMEOUT, client.send_header(header, STREAM)).await?;
        let Err(ShellError::SessionFailed(command_cause)) = result else {
            return Err(
                format!("send must observe the incompatible socket family: {result:?}").into(),
            );
        };
        assert!(
            matches!(command_cause.as_ref(), ShellError::Send(_)),
            "{command_cause:?}"
        );
        let result = tokio::time::timeout(TEST_TIMEOUT, client.join()).await?;
        let Err(ShellError::SessionFailed(task_cause)) = result else {
            return Err(format!("join must expose the task failure: {result:?}").into());
        };
        assert!(
            Arc::ptr_eq(&command_cause, &task_cause),
            "the command and the task have the same error"
        );
        Ok(())
    }

    async fn voice_packets(
        fake: &FakeReflector,
    ) -> Result<Vec<Packet>, Box<dyn std::error::Error>> {
        let packets = tokio::time::timeout(TEST_TIMEOUT, async {
            loop {
                let voice = fake
                    .received()
                    .into_iter()
                    .filter(|packet| packet.starts_with(b"DSVT"))
                    .collect::<Vec<_>>();
                if voice.len() == 3 {
                    return voice;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .map_err(|_| "commands were acknowledged but UDP output remained blocked")?;
        packets
            .iter()
            .map(|packet| Packet::decode(ProtocolKind::DExtra, packet, &mut NullSink))
            .collect::<Result<_, _>>()
            .map_err(Into::into)
    }

    #[tokio::test]
    async fn full_event_queue_allows_commands_and_udp_output_without_reordering_events()
    -> TestResult {
        let fake = FakeReflector::spawn(ProtocolKind::DExtra).await?;
        let peer = fake.address()?;
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await?);
        let connecting = Session::<DExtra, _>::builder()
            .callsign("W1AW".parse()?)
            .local_module(Module::B)
            .reflector_module(Module::C)
            .peer(peer)
            .build()
            .connect(Instant::now())?;
        let session = drive_connecting(connecting, &socket, TEST_TIMEOUT).await?;
        let (event_tx, mut events) = mpsc::channel(1);
        event_tx.send(Event::Keepalive { peer }).await?;
        let (command_tx, command_rx) = mpsc::channel(1);
        let (activity_tx, _activity_rx) = watch::channel(Instant::now());
        let actor = tokio::spawn(
            SessionLoop {
                session,
                socket,
                event_tx,
                command_rx,
                activity_tx,
            }
            .run(),
        );

        // The handshake's Connected event is blocked behind the occupied
        // one-slot channel. No event receiver is polled until every command
        // has completed and all of its packets have reached the fake peer.
        let header = DstarHeader {
            flags: HeaderFlags::NONE,
            rpt2: Callsign::from_wire_bytes(*b"XRF030 G"),
            rpt1: Callsign::from_wire_bytes(*b"XRF030 C"),
            ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
            my_call: Callsign::from_wire_bytes(*b"W1AW    "),
            my_suffix: Suffix::EMPTY,
        };
        let stream_id = STREAM;
        let frame = VoiceFrame::silence();
        let (header_reply, header_result) = oneshot::channel();
        let (voice_reply, voice_result) = oneshot::channel();
        let (eot_reply, eot_result) = oneshot::channel();
        for (command, result) in [
            (
                Command::SendHeader {
                    header: Box::new(header),
                    stream_id,
                    reply: header_reply,
                },
                header_result,
            ),
            (
                Command::SendVoice {
                    stream_id,
                    seq: FIRST,
                    frame: Box::new(frame),
                    reply: voice_reply,
                },
                voice_result,
            ),
            (
                Command::SendEot {
                    stream_id,
                    seq: FIRST.next(),
                    reply: eot_reply,
                },
                eot_result,
            ),
        ] {
            command_tx.send(command).await?;
            tokio::time::timeout(TEST_TIMEOUT, result)
                .await
                .map_err(|_| "outbound command blocked behind a full event queue")???;
        }
        assert_eq!(
            voice_packets(&fake).await?,
            [
                Packet::Voice(VoicePacket::Header { stream_id, header }),
                Packet::Voice(VoicePacket::Frame {
                    stream_id,
                    header: None,
                    seq: 1,
                    frame,
                }),
                Packet::Voice(VoicePacket::End {
                    stream_id,
                    seq: 2 | 0x40,
                }),
            ]
        );
        let first_event = events.recv().await;
        assert!(
            matches!(first_event, Some(Event::Keepalive { .. })),
            "the prefilled event must be delivered first, got {first_event:?}"
        );
        let second_event = tokio::time::timeout(TEST_TIMEOUT, events.recv()).await?;
        assert!(
            matches!(second_event, Some(Event::Connected { .. })),
            "the pending handshake event must follow the prefilled event, got {second_event:?}"
        );
        drop(command_tx);
        tokio::time::timeout(TEST_TIMEOUT, actor).await???;
        Ok(())
    }
}
