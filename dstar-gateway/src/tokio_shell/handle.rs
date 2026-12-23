//! The handle of a session that runs in a task.

use std::sync::Arc;
use std::time::{Duration, Instant};

use dstar_gateway_core::header::DstarHeader;
use dstar_gateway_core::session::client::{Connected, DisconnectReason, Event, Protocol, Session};
use dstar_gateway_core::types::{FrameSequence, StreamId};
use dstar_gateway_core::voice::VoiceFrame;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot, watch};

use super::{Command, Reply, SessionLoop, ShellError, disconnect_result, now};

/// How many operations wait for the task. More of them wait in the caller.
const COMMAND_CHANNEL_CAPACITY: usize = 32;

/// How many events wait for the program: about five seconds of voice.
const EVENT_CHANNEL_CAPACITY: usize = 256;

/// Limit of [`AsyncSession::disconnect`]. The reflector has two seconds of it
/// to confirm.
const DISCONNECT_COMPLETION_TIMEOUT: Duration = Duration::from_secs(5);

/// A link to a reflector, which a tokio task keeps up.
///
/// The type is the same for every protocol. The task sends the keepalives;
/// [`Self::next_event`] returns what arrives.
///
/// Up to 256 events, about five seconds of voice, wait for
/// [`Self::next_event`]. While the queue is full, the task receives nothing and
/// sends no keepalives, only what the program sends. A program therefore has to
/// read the events all the time.
///
/// Dropping the handle ends the task and tells the reflector nothing, so the
/// station stays linked there until the reflector misses its keepalives.
/// [`Self::disconnect`] ends the link on both sides.
///
/// A transmission is a header, a frame every 20 ms, and an end:
///
/// ```no_run
/// use std::time::Duration;
///
/// use dstar_gateway::tokio_shell::{AsyncSession, ShellError, fresh_stream_id};
/// use dstar_gateway_core::{DstarHeader, FrameSequence, VoiceFrame};
///
/// async fn send(
///     session: &mut AsyncSession,
///     header: DstarHeader,
///     voice: &[VoiceFrame],
/// ) -> Result<(), ShellError> {
///     let stream = fresh_stream_id();
///     let mut number = FrameSequence::ZERO;
///     let mut clock = tokio::time::interval(Duration::from_millis(20));
///     session.send_header(header, stream).await?;
///     for frame in voice {
///         clock.tick().await;
///         session.send_voice(stream, number, *frame).await?;
///         number = number.next();
///     }
///     session.send_eot(stream, number).await
/// }
/// ```
#[derive(Debug)]
pub struct AsyncSession {
    pub(crate) command_tx: mpsc::Sender<Command>,
    pub(crate) event_rx: mpsc::Receiver<Event>,
    /// When the last datagram arrived.
    pub(crate) activity_rx: watch::Receiver<Instant>,
    /// The task has the request to disconnect. A second call after a cancelled
    /// one only waits.
    pub(crate) disconnect_requested: bool,
    /// Why the link ended, once the event was read.
    pub(crate) disconnect_reason: Option<DisconnectReason>,
    /// The task, until its result was read.
    pub(crate) completion: Option<tokio::task::JoinHandle<Result<(), ShellError>>>,
}

impl AsyncSession {
    /// Starts the task for a session that is linked.
    ///
    /// Most programs use [`Connector`](super::Connector), which does this for
    /// them. A program that opens the UDP socket itself links like this:
    ///
    /// ```no_run
    /// use std::sync::Arc;
    /// use std::time::{Duration, Instant};
    ///
    /// use dstar_gateway::tokio_shell::{AsyncSession, drive_connecting};
    /// use dstar_gateway_core::{Configured, DExtra, Module, Session};
    /// use tokio::net::UdpSocket;
    ///
    /// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
    /// let socket = UdpSocket::bind("0.0.0.0:30001").await?;
    /// let connecting = Session::<DExtra, Configured>::builder()
    ///     .callsign("N0CALL".parse()?)
    ///     .local_module(Module::B)
    ///     .reflector_module(Module::A)
    ///     .peer("192.0.2.1:30001".parse()?)
    ///     .build()
    ///     .connect(Instant::now())?;
    /// let connected = drive_connecting(connecting, &socket, Duration::from_secs(5)).await?;
    ///
    /// let mut session = AsyncSession::spawn(connected, Arc::new(socket));
    /// while let Some(event) = session.next_event().await {
    ///     println!("{event:?}");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The task ends with the link, with the handle, or when the socket fails;
    /// [`Self::join`] returns the error. Nothing else may receive from the
    /// socket, because it would take packets away from the session.
    ///
    /// # Panics
    ///
    /// If no tokio runtime is current. If the timers of the runtime are not
    /// enabled, the task fails with [`ShellError::Task`].
    #[must_use]
    pub fn spawn<P: Protocol>(session: Session<P, Connected>, socket: Arc<UdpSocket>) -> Self {
        let (command_tx, command_rx) = mpsc::channel(COMMAND_CHANNEL_CAPACITY);
        let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
        let (activity_tx, activity_rx) = watch::channel(now());

        let inner_loop = SessionLoop {
            session,
            socket,
            event_tx,
            command_rx,
            activity_tx,
        };

        let completion = tokio::spawn(inner_loop.run());

        Self {
            command_tx,
            event_rx,
            activity_rx,
            disconnect_requested: false,
            disconnect_reason: None,
            completion: Some(completion),
        }
    }

    /// When the last datagram of the reflector arrived, keepalives included.
    ///
    /// Before the first one it is the time at which the task started. A program
    /// that shows the state of the link compares it with the present time.
    #[must_use]
    pub fn activity(&self) -> watch::Receiver<Instant> {
        self.activity_rx.clone()
    }

    /// Waits for the next event. `None` if the session has ended and no event is
    /// left.
    ///
    /// # Cancellation
    ///
    /// Dropping the future loses no event, so it can stand in a `select!`.
    pub async fn next_event(&mut self) -> Option<Event> {
        let event = self.event_rx.recv().await;
        if let Some(Event::Disconnected { reason }) = event.as_ref() {
            self.disconnect_reason = Some(*reason);
        }
        event
    }

    /// Waits until the session ends by itself and returns its error.
    ///
    /// This tells why [`Self::next_event`] returned `None`: the socket failed,
    /// or the link ended, for which [`Self::disconnect_reason`] has the reason.
    /// The call drops the events that wait and does not end the link. Further
    /// calls return `Ok(())`.
    ///
    /// # Errors
    ///
    /// The error that ended the session, or [`ShellError::Task`] if its task
    /// panicked.
    ///
    /// # Cancellation
    ///
    /// Dropping the future loses only events. The next call waits again.
    pub async fn join(&mut self) -> Result<(), ShellError> {
        let Some(task) = self.completion.as_mut() else {
            return Ok(());
        };
        let mut events_open = true;
        let result = loop {
            tokio::select! {
                result = &mut *task => break result.map_err(ShellError::Task),
                event = self.event_rx.recv(), if events_open => {
                    match event {
                        Some(Event::Disconnected { reason }) => self.disconnect_reason = Some(reason),
                        Some(_) => {}
                        None => events_open = false,
                    }
                }
            }
        };
        self.completion = None;
        result?
    }

    /// Why the link ended. `None` until [`Self::next_event`] or
    /// [`Self::disconnect`] has seen its end.
    #[must_use]
    pub const fn disconnect_reason(&self) -> Option<DisconnectReason> {
        self.disconnect_reason
    }

    /// Starts a voice stream.
    ///
    /// The number tells the stream from the one before;
    /// [`fresh_stream_id`](super::fresh_stream_id) makes one. A stream that was
    /// running is over. `Ok` means that the UDP socket took the packet:
    /// reflectors do not confirm voice.
    ///
    /// # Errors
    ///
    /// - [`ShellError::State`] if the link has ended.
    /// - [`ShellError::SessionClosed`] if the task has ended.
    /// - [`ShellError::SessionFailed`] if the socket fails. The task ends.
    ///
    /// # Cancellation
    ///
    /// A dropped future can still send, because the task may have the packet
    /// already.
    pub async fn send_header(
        &mut self,
        header: DstarHeader,
        stream_id: StreamId,
    ) -> Result<(), ShellError> {
        self.request(|reply| Command::SendHeader {
            header: Box::new(header),
            stream_id,
            reply,
        })
        .await
    }

    /// Sends a frame of the stream, which is due every 20 ms.
    ///
    /// The session does not pace the frames: it sends each one at once.
    ///
    /// # Errors
    ///
    /// Those of [`Self::send_header`], and [`ShellError::State`] also if the
    /// stream has no header or has ended.
    ///
    /// # Cancellation
    ///
    /// The same as with [`Self::send_header`].
    pub async fn send_voice(
        &mut self,
        stream_id: StreamId,
        seq: FrameSequence,
        frame: VoiceFrame,
    ) -> Result<(), ShellError> {
        self.request(|reply| Command::SendVoice {
            stream_id,
            seq,
            frame: Box::new(frame),
            reply,
        })
        .await
    }

    /// Ends the stream. `seq` is the number that its next frame would have had.
    ///
    /// # Errors
    ///
    /// Those of [`Self::send_voice`].
    ///
    /// # Cancellation
    ///
    /// The same as with [`Self::send_header`].
    pub async fn send_eot(
        &mut self,
        stream_id: StreamId,
        seq: FrameSequence,
    ) -> Result<(), ShellError> {
        self.request(|reply| Command::SendEot {
            stream_id,
            seq,
            reply,
        })
        .await
    }

    /// Hands a command to the session task and waits for its answer.
    async fn request(&self, command: impl FnOnce(Reply) -> Command) -> Result<(), ShellError> {
        let (reply, answer) = oneshot::channel();
        self.command_tx
            .send(command(reply))
            .await
            .map_err(|_| ShellError::SessionClosed)?;
        answer.await.map_err(|_| ShellError::SessionClosed)?
    }

    /// Ends the link.
    ///
    /// Asks the reflector to end it, drops the queued events and waits until
    /// the session is over: the reflector has two seconds to confirm. Many
    /// `DExtra` reflectors never do, so a missing answer is no error;
    /// [`Self::disconnect_reason`] tells the two cases apart. After five
    /// seconds the call gives up in any case.
    ///
    /// # Errors
    ///
    /// - [`ShellError::DisconnectedBeforeUnlink`] if the link had ended for
    ///   another reason.
    /// - [`ShellError::State`] if the link ended in the same moment.
    ///   [`Self::next_event`] has the reason.
    /// - [`ShellError::SessionClosed`] if the task has ended.
    /// - [`ShellError::DisconnectStalled`] if the session is not over after
    ///   five seconds.
    /// - The error of the socket, if it failed.
    ///
    /// # Cancellation
    ///
    /// The next call goes on waiting. It does not ask the reflector again.
    pub async fn disconnect(&mut self) -> Result<(), ShellError> {
        let deadline = tokio::time::Instant::now() + DISCONNECT_COMPLETION_TIMEOUT;
        if let Some(reason) = self.disconnect_reason {
            self.join_before(deadline).await?;
            return disconnect_result(reason);
        }

        // Make room for new events, but only once: a busy module must not put
        // off the request.
        for _ in 0..EVENT_CHANNEL_CAPACITY {
            let Ok(event) = self.event_rx.try_recv() else {
                break;
            };
            if let Event::Disconnected { reason } = event {
                self.disconnect_reason = Some(reason);
                self.join_before(deadline).await?;
                return disconnect_result(reason);
            }
        }

        let mut command_reply = if self.disconnect_requested {
            None
        } else {
            let (reply, receiver) = oneshot::channel();
            let sent = tokio::time::timeout_at(
                deadline,
                self.command_tx.send(Command::Disconnect { reply }),
            )
            .await
            .map_err(|_| ShellError::DisconnectStalled)?;
            if sent.is_err() {
                self.join_before(deadline).await?;
                return Err(ShellError::SessionClosed);
            }
            self.disconnect_requested = true;
            Some(receiver)
        };

        let completion = async {
            loop {
                if let Some(receiver) = command_reply.as_mut() {
                    tokio::select! {
                        biased;

                        event = self.event_rx.recv() => {
                            let Some(event) = event else {
                                return Err(ShellError::SessionClosed);
                            };
                            if let Event::Disconnected { reason } = event {
                                self.disconnect_reason = Some(reason);
                                return Ok(reason);
                            }
                        }

                        reply = receiver => {
                            match reply.map_err(|_| ShellError::SessionClosed)? {
                                Ok(()) => command_reply = None,
                                Err(error) => {
                                    // The next call may ask again.
                                    self.disconnect_requested = false;
                                    return Err(error);
                                }
                            }
                        }
                    }
                } else {
                    let Some(event) = self.event_rx.recv().await else {
                        return Err(ShellError::SessionClosed);
                    };
                    if let Event::Disconnected { reason } = event {
                        self.disconnect_reason = Some(reason);
                        return Ok(reason);
                    }
                }
            }
        };

        let outcome = tokio::time::timeout_at(deadline, completion)
            .await
            .map_err(|_| ShellError::DisconnectStalled)?;
        let reason = match outcome {
            Ok(reason) => reason,
            Err(error) => {
                if matches!(
                    &error,
                    ShellError::SessionClosed | ShellError::SessionFailed(_)
                ) {
                    self.join_before(deadline).await?;
                }
                return Err(error);
            }
        };
        self.join_before(deadline).await?;
        disconnect_result(reason)
    }

    async fn join_before(&mut self, deadline: tokio::time::Instant) -> Result<(), ShellError> {
        tokio::time::timeout_at(deadline, self.join())
            .await
            .map_err(|_| ShellError::DisconnectStalled)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    const STREAM: StreamId = StreamId::new(0x1234).unwrap();

    fn test_session(
        command_tx: mpsc::Sender<Command>,
        event_rx: mpsc::Receiver<Event>,
    ) -> AsyncSession {
        let (_activity_tx, activity_rx) = watch::channel(Instant::now());
        AsyncSession {
            command_tx,
            event_rx,
            activity_rx,
            disconnect_requested: false,
            disconnect_reason: None,
            completion: None,
        }
    }

    fn keepalive() -> Event {
        Event::Keepalive {
            peer: ([127, 0, 0, 1], 20_001).into(),
        }
    }

    fn disconnected() -> Event {
        Event::Disconnected {
            reason: DisconnectReason::UnlinkAcked,
        }
    }

    #[tokio::test]
    async fn a_command_that_the_task_does_not_answer_finds_the_session_closed() -> TestResult {
        let (command_tx, mut command_rx) = mpsc::channel(1);
        let (_event_tx, event_rx) = mpsc::channel(1);
        let mut session = test_session(command_tx, event_rx);
        let (result, ()) = tokio::join!(session.send_eot(STREAM, FrameSequence::ZERO), async {
            drop(command_rx.recv().await);
        });
        assert!(
            matches!(result, Err(ShellError::SessionClosed)),
            "the task dropped the command: {result:?}"
        );
        drop(command_rx);
        let result = session.send_eot(STREAM, FrameSequence::ZERO).await;
        assert!(
            matches!(result, Err(ShellError::SessionClosed)),
            "the task has ended: {result:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn cancelled_join_retains_the_running_task_and_its_failure() -> TestResult {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (_event_tx, event_rx) = mpsc::channel(1);
        let mut session = test_session(command_tx, event_rx);
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        session.completion = Some(tokio::spawn(async move {
            let _sent = started_tx.send(());
            let _released = release_rx.await;
            Err(ShellError::SendStalled)
        }));
        let mut first = Box::pin(session.join());
        tokio::select! {
            result = first.as_mut() => return Err(format!("join completed before release: {result:?}").into()),
            started = started_rx => started?,
        }
        drop(first);
        let _sent = release_tx.send(());
        let result = session.join().await;
        assert!(matches!(result, Err(ShellError::SendStalled)), "{result:?}");
        assert!(
            session.completion.is_none(),
            "completed result is consumed once"
        );
        Ok(())
    }

    #[tokio::test]
    async fn disconnect_drains_a_full_event_channel_before_command_dispatch() -> TestResult {
        let (command_tx, mut command_rx) = mpsc::channel(1);
        let (event_tx, event_rx) = mpsc::channel(1);
        event_tx.send(keepalive()).await?;

        let (blocked_send_started, blocked_send_observed) = oneshot::channel();
        let loop_task = tokio::spawn(async move {
            let _send_result = blocked_send_started.send(());
            event_tx.send(keepalive()).await?;
            let Some(Command::Disconnect { reply }) = command_rx.recv().await else {
                return Err("disconnect command channel closed".into());
            };
            drop(reply.send(Ok(())));
            event_tx.send(disconnected()).await?;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });
        blocked_send_observed.await?;

        let mut session = test_session(command_tx, event_rx);
        tokio::time::timeout(Duration::from_secs(1), session.disconnect()).await??;
        loop_task.await??;
        Ok(())
    }

    #[tokio::test]
    async fn disconnect_dispatches_before_draining_events_beyond_one_queue_capacity() -> TestResult
    {
        let (command_tx, mut command_rx) = mpsc::channel(1);
        // One event more than the queue holds, and it is the end of the link.
        let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY + 1);
        for _ in 0..EVENT_CHANNEL_CAPACITY {
            event_tx.send(keepalive()).await?;
        }
        event_tx.send(disconnected()).await?;

        let mut session = test_session(command_tx, event_rx);
        session.disconnect().await?;
        assert!(
            matches!(command_rx.try_recv(), Ok(Command::Disconnect { .. })),
            "events beyond the initial queue capacity must not delay command dispatch"
        );
        assert_eq!(
            session.disconnect_reason(),
            Some(DisconnectReason::UnlinkAcked),
            "the end of the link behind a full queue"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn disconnect_deadline_includes_join_after_the_terminal_event() -> TestResult {
        let (command_tx, mut command_rx) = mpsc::channel(1);
        let (event_tx, event_rx) = mpsc::channel(1);
        let mut session = test_session(command_tx, event_rx);
        session.completion = Some(tokio::spawn(async move {
            let Some(Command::Disconnect { reply }) = command_rx.recv().await else {
                return Err(ShellError::SessionClosed);
            };
            drop(reply.send(Ok(())));
            event_tx
                .send(disconnected())
                .await
                .map_err(|_| ShellError::SessionClosed)?;
            std::future::pending::<Result<(), ShellError>>().await
        }));

        let result = tokio::time::timeout(
            DISCONNECT_COMPLETION_TIMEOUT + Duration::from_secs(1),
            session.disconnect(),
        )
        .await?;
        assert!(
            matches!(result, Err(ShellError::DisconnectStalled)),
            "joining the task must share the disconnect deadline: {result:?}"
        );
        let task = session
            .completion
            .take()
            .ok_or("timed-out join lost its task")?;
        task.abort();
        assert!(task.await.is_err(), "aborted task must be joined");
        Ok(())
    }

    #[tokio::test]
    async fn cancelled_disconnect_resumes_without_a_second_command() -> TestResult {
        let (command_tx, mut command_rx) = mpsc::channel(1);
        let (event_tx, event_rx) = mpsc::channel(1);
        let (command_seen, command_observed) = oneshot::channel();
        let (release_event, event_released) = oneshot::channel();
        let loop_task = tokio::spawn(async move {
            let Some(Command::Disconnect { reply }) = command_rx.recv().await else {
                return Err("disconnect command channel closed".into());
            };
            drop(reply.send(Ok(())));
            let _send_result = command_seen.send(());
            event_released.await?;
            event_tx.send(disconnected()).await?;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });

        let mut session = test_session(command_tx, event_rx);
        let mut first_attempt = Box::pin(session.disconnect());
        tokio::select! {
            result = first_attempt.as_mut() => {
                return Err(format!("disconnect completed before cancellation: {result:?}").into());
            }
            observed = command_observed => {
                observed?;
            }
        }
        drop(first_attempt);

        let _send_result = release_event.send(());
        session.disconnect().await?;
        loop_task.await??;
        Ok(())
    }

    #[tokio::test]
    async fn rejected_disconnect_can_be_requested_again() -> TestResult {
        let (command_tx, mut command_rx) = mpsc::channel(1);
        let (event_tx, event_rx) = mpsc::channel(1);
        let loop_task = tokio::spawn(async move {
            let Some(Command::Disconnect { reply: first }) = command_rx.recv().await else {
                return Err("first disconnect command channel closed".into());
            };
            drop(first.send(Err(ShellError::DisconnectStalled)));

            let Some(Command::Disconnect { reply: second }) = command_rx.recv().await else {
                return Err("second disconnect command channel closed".into());
            };
            drop(second.send(Ok(())));
            event_tx.send(disconnected()).await?;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });

        let mut session = test_session(command_tx, event_rx);
        let first = session.disconnect().await;
        assert!(
            matches!(first, Err(ShellError::DisconnectStalled)),
            "command rejection was not surfaced: {first:?}"
        );
        session.disconnect().await?;
        loop_task.await??;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn disconnect_has_a_shell_deadline_when_no_terminal_event_arrives() -> TestResult {
        let (command_tx, mut command_rx) = mpsc::channel(1);
        let (event_tx, event_rx) = mpsc::channel(1);
        let loop_task = tokio::spawn(async move {
            let Some(Command::Disconnect { reply }) = command_rx.recv().await else {
                return;
            };
            drop(reply.send(Ok(())));
            std::future::pending::<()>().await;
            drop(event_tx);
        });

        let mut session = test_session(command_tx, event_rx);
        let result = session.disconnect().await;
        assert!(
            matches!(result, Err(ShellError::DisconnectStalled)),
            "the wait has to end: {result:?}"
        );
        loop_task.abort();
        Ok(())
    }
}
