//! The handle of a modem task.

use std::fmt;
use std::time::Duration;

use mmdvm_core::{Command, MmdvmFrame, ModemMode};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout_at};

use crate::error::ShellError;
use crate::transport::Transport;

use super::{
    DstarConfiguration, Event, ModemLoop, ModemShutdown, Reply, Request, ShutdownFailure,
    ShutdownSummary, TaskCompletion,
};

/// How many requests wait for the modem task before a further one waits in its
/// method.
const COMMAND_CHANNEL_CAPACITY: usize = 32;

/// How many unread events are kept. A newer one takes the place of the oldest.
const EVENT_CHANNEL_CAPACITY: usize = 256;

/// How long [`AsyncModem::set_mode`] and [`AsyncModem::configure_dstar`] take
/// at most, with the wait for the modem task.
const CHANGE_TIMEOUT: Duration = Duration::from_secs(2);

/// A modem that a tokio task takes care of.
///
/// The task
///
/// - asks for the version at the start, and for the status every 250 ms;
/// - writes the queued D-STAR frames, at most one every 10 ms, and only while
///   the modem reports space for it;
/// - makes an [`Event`] of each frame that arrives.
///
/// It never waits for the program to read the events: the 256 newest ones are
/// kept.
///
/// [`shutdown`](Self::shutdown) ends the task and returns the stream. When the
/// handle is dropped instead, the task ends without sending the queued frames
/// and drops the stream.
///
/// ```no_run
/// use mmdvm::{AsyncModem, Event, ShellError, Transport};
/// use mmdvm_core::ModemMode;
///
/// async fn switch_on<S: Transport + 'static>(stream: S) -> Result<(), ShellError> {
///     let mut modem = AsyncModem::spawn(stream);
///     modem.set_mode(ModemMode::Dstar).await?;
///     while let Some(event) = modem.next_event().await {
///         if let Event::Status(status) = event {
///             println!("{} free slots", status.dstar_space);
///         }
///     }
///     Ok(())
/// }
/// ```
pub struct AsyncModem<T> {
    command_tx: mpsc::Sender<Request>,
    event_rx: broadcast::Receiver<Event>,
    join_handle: JoinHandle<TaskCompletion<T>>,
}
impl<T> fmt::Debug for AsyncModem<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AsyncModem")
            .field("command_capacity", &self.command_tx.capacity())
            .field("task_finished", &self.join_handle.is_finished())
            .finish_non_exhaustive()
    }
}

impl<T: Transport + 'static> AsyncModem<T> {
    /// Send a configuration for D-STAR, and wait until the modem confirms it.
    ///
    /// The task compares the configuration with the version that the modem has
    /// reported, and waits for the version if necessary. All of this takes at most
    /// 2 seconds.
    ///
    /// # Errors
    ///
    /// | Error | Reason |
    /// | --- | --- |
    /// | [`ShellError::ConfigurationProtocolMismatch`] | The modem speaks the other version of the protocol. Nothing was sent. |
    /// | [`ShellError::ConfigurationModemMismatch`] | The configuration is for a Kenwood radio and the modem is not that radio, or the other way round. Nothing was sent. |
    /// | [`ShellError::ConfigurationPending`] | The modem has not answered an earlier configuration yet. |
    /// | [`ShellError::ResponseTimeout`] | No version or no answer came in time. |
    /// | [`ShellError::Nak`] | The modem refused the configuration. |
    /// | [`ShellError::Io`] | The stream failed. The task has ended. |
    /// | [`ShellError::SessionClosed`] | The task had ended before. |
    ///
    /// # Cancellation
    ///
    /// When the future is dropped or the time is over, a configuration that is not
    /// written yet never will be. One that is written can still take effect. Until
    /// the modem has answered it, another one is refused.
    pub async fn configure_dstar(
        &mut self,
        configuration: DstarConfiguration,
    ) -> Result<(), ShellError> {
        self.request_change(|deadline, reply| Request::ConfigureDstar {
            configuration,
            deadline,
            reply,
        })
        .await
    }

    /// Start the task for the modem at the other end of `transport`.
    ///
    /// The modem must already speak the MMDVM protocol. The task first asks it for
    /// its version and its status.
    ///
    /// # Panics
    ///
    /// Panics outside of a tokio runtime. The runtime needs its time driver, which
    /// `#[tokio::main]` switches on.
    #[must_use]
    pub fn spawn(transport: T) -> Self {
        let (command_tx, command_rx) = mpsc::channel(COMMAND_CHANNEL_CAPACITY);
        let (event_tx, event_rx) = broadcast::channel(EVENT_CHANNEL_CAPACITY);

        let loop_state = ModemLoop::new(transport, command_rx, event_tx);
        let join_handle = tokio::spawn(async move { loop_state.run().await });

        Self {
            command_tx,
            event_rx,
            join_handle,
        }
    }

    /// Wait for the next event.
    ///
    /// Returns `None` when the task has ended and all events are read.
    ///
    /// When more than 256 events were not read, the oldest are lost. This method
    /// then returns [`Event::EventsDropped`] with their number, and after it the
    /// oldest event that is left.
    ///
    /// # Cancellation
    ///
    /// No event is lost when the future is dropped.
    pub async fn next_event(&mut self) -> Option<Event> {
        match self.event_rx.recv().await {
            Ok(event) => Some(event),
            Err(broadcast::error::RecvError::Lagged(count)) => Some(Event::EventsDropped { count }),
            Err(broadcast::error::RecvError::Closed) => None,
        }
    }

    /// Queue a D-STAR header, the beginning of a transmission.
    ///
    /// Returns as soon as the frame is in the queue. The task writes it when the
    /// modem reports more than 4 free slots.
    ///
    /// # Errors
    ///
    /// - [`ShellError::BufferFull`]: 64 frames wait already.
    /// - [`ShellError::SessionClosed`]: the task has ended.
    ///
    /// # Cancellation
    ///
    /// The frame can be sent although the future was dropped. The same holds for
    /// all methods that send something.
    pub async fn send_dstar_header(&mut self, bytes: [u8; 41]) -> Result<(), ShellError> {
        self.request(|reply| Request::SendDStarHeader { bytes, reply })
            .await
    }

    /// Queue a D-STAR voice frame: 9 bytes of AMBE and 3 bytes of slow data.
    ///
    /// A frame is 20 ms of voice. The task writes it when the modem reports more
    /// than 1 free slot.
    ///
    /// # Errors
    ///
    /// As [`Self::send_dstar_header`].
    pub async fn send_dstar_data(&mut self, bytes: [u8; 12]) -> Result<(), ShellError> {
        self.request(|reply| Request::SendDStarData { bytes, reply })
            .await
    }

    /// Queue the end of a D-STAR transmission.
    ///
    /// The task writes it when the modem reports more than 1 free slot.
    ///
    /// # Errors
    ///
    /// As [`Self::send_dstar_header`].
    pub async fn send_dstar_eot(&mut self) -> Result<(), ShellError> {
        self.request(|reply| Request::SendDStarEot { reply }).await
    }

    /// Send an echo, unless the radio transmits.
    ///
    /// The task takes a frame out of `voice` whenever the modem has space for it
    /// and no other frame waits. It ends the echo when it finds none, and drops
    /// `voice` then. A new transmission of the radio, a header of the program and
    /// [`Self::shutdown`] cut the echo short. If its header has been sent, its end
    /// is sent in each of these cases.
    #[cfg(feature = "dstar")]
    pub(crate) fn play_echo(&self, header: [u8; 41], voice: mpsc::Receiver<[u8; 12]>) {
        let request = Request::PlayEcho { header, voice };
        if let Err(error) = self.command_tx.try_send(request) {
            tracing::warn!(
                target: "mmdvm::tokio_shell",
                %error,
                "the modem task takes no echo"
            );
        }
    }

    /// Switch the modem to a mode, and wait until it confirms that.
    ///
    /// This takes at most 2 seconds. The answer also arrives as [`Event::Ack`] or
    /// [`Event::Nak`].
    ///
    /// # Errors
    ///
    /// | Error | Reason |
    /// | --- | --- |
    /// | [`ShellError::ModeChangePending`] | The modem has not answered an earlier change yet. |
    /// | [`ShellError::ResponseTimeout`] | No answer came in time. |
    /// | [`ShellError::Nak`] | The modem refused the mode. |
    /// | [`ShellError::Io`] | The stream failed. The task has ended. |
    /// | [`ShellError::SessionClosed`] | The task had ended before. |
    ///
    /// # Cancellation
    ///
    /// When the future is dropped or the time is over, a change that is written can
    /// still take effect. Until the modem has answered it, another one is refused.
    pub async fn set_mode(&mut self, mode: ModemMode) -> Result<(), ShellError> {
        self.request_change(|deadline, reply| Request::SetMode {
            mode,
            deadline,
            reply,
        })
        .await
    }

    /// Ask for the version again. The answer is an [`Event::Version`].
    ///
    /// Returns when the question is written. After the answer, queued frames wait
    /// for the next status.
    ///
    /// # Errors
    ///
    /// - [`ShellError::Io`]: the stream failed, and the task has ended.
    /// - [`ShellError::SessionClosed`]: the task had ended before.
    pub async fn request_version(&mut self) -> Result<(), ShellError> {
        self.request(|reply| Request::GetVersion { reply }).await
    }

    /// Ask for the status now, and not only within the next 250 ms. The answer is
    /// an [`Event::Status`].
    ///
    /// Returns when the question is written.
    ///
    /// # Errors
    ///
    /// As [`Self::request_version`].
    pub async fn request_status(&mut self) -> Result<(), ShellError> {
        self.request(|reply| Request::GetStatus { reply }).await
    }

    /// Write any other command with its payload.
    ///
    /// The frame does not wait in the queue, and it is written even if the modem
    /// has no space for it. For D-STAR, use the `send_dstar_*` methods.
    ///
    /// # Errors
    ///
    /// | Error | Reason |
    /// | --- | --- |
    /// | [`ShellError::Core`] | The payload has more than 506 bytes. |
    /// | [`ShellError::ReservedCommand`] | The command is `SET_MODE` or `SET_CONFIG`; use [`Self::set_mode`] or [`Self::configure_dstar`]. |
    /// | [`ShellError::Io`] | The stream failed. The task has ended. |
    /// | [`ShellError::SessionClosed`] | The task had ended before. |
    pub async fn send_raw(&mut self, command: Command, payload: Vec<u8>) -> Result<(), ShellError> {
        if matches!(command, Command::SET_MODE | Command::SET_CONFIG) {
            return Err(ShellError::ReservedCommand { command });
        }
        let frame = MmdvmFrame::with_payload(command, payload)?;
        self.request(|reply| Request::SendRaw { frame, reply })
            .await
    }

    /// Give a request to the modem task and wait for its answer.
    async fn request(&self, request: impl FnOnce(Reply) -> Request) -> Result<(), ShellError> {
        let (reply, answer) = oneshot::channel();
        self.command_tx
            .send(request(reply))
            .await
            .map_err(|_| ShellError::SessionClosed)?;
        answer.await.map_err(|_| ShellError::SessionClosed)?
    }

    /// Like [`Self::request`], for what the modem itself answers. The task gets the
    /// deadline too, and writes nothing after it.
    async fn request_change(
        &self,
        request: impl FnOnce(Instant, Reply) -> Request,
    ) -> Result<(), ShellError> {
        let deadline = Instant::now() + CHANGE_TIMEOUT;
        timeout_at(deadline, self.request(|reply| request(deadline, reply)))
            .await
            .map_err(|_| ShellError::ResponseTimeout)?
    }

    /// End the task and return its stream.
    ///
    /// The task goes on for up to 2 seconds to send the queued frames. A write that
    /// hangs can take 5 seconds more. The modem gets no command, so it stays in its
    /// mode.
    ///
    /// [`ModemShutdown::summary`] has the number of frames that were not sent and
    /// the events that were not read. When the modem closed the stream before, this
    /// method still returns it.
    ///
    /// # Errors
    ///
    /// Returns [`ShutdownFailure`], also with a summary, when the stream is lost:
    ///
    /// - [`ShellError::Io`]: it failed, now or before.
    /// - [`ShellError::Task`]: the task panicked, or its runtime stopped it.
    ///
    /// # Cancellation
    ///
    /// When the future is dropped, the task still ends, but the stream is lost.
    pub async fn shutdown(mut self) -> Result<ModemShutdown<T>, ShutdownFailure> {
        let (tx, rx) = oneshot::channel();
        if self
            .command_tx
            .send(Request::Shutdown { reply: tx })
            .await
            .is_ok()
        {
            // Without an answer, the task has ended by itself, which is fine too.
            if rx.await.is_err() {
                tracing::debug!(
                    target: "mmdvm::tokio_shell",
                    "loop exited before acknowledging shutdown"
                );
            }
        }

        // The task never waits for a reader of its events. After it has ended, no more
        // of them come.
        let (transport, dropped_frames) = match self.join_handle.await {
            Ok(completion) => (completion.transport, Some(completion.dropped_frames)),
            Err(error) => (Err(ShellError::Task(error)), None),
        };
        let mut summary = ShutdownSummary {
            dropped_frames,
            events: Vec::new(),
            skipped_events: 0,
        };
        loop {
            match self.event_rx.try_recv() {
                Ok(event) => summary.events.push(event),
                Err(broadcast::error::TryRecvError::Lagged(count)) => {
                    // Once at most, because no more events come.
                    summary.skipped_events = count;
                }
                Err(
                    broadcast::error::TryRecvError::Closed | broadcast::error::TryRecvError::Empty,
                ) => break,
            }
        }
        match transport {
            Ok(transport) => Ok(ModemShutdown { transport, summary }),
            Err(error) => Err(ShutdownFailure { error, summary }),
        }
    }
}
