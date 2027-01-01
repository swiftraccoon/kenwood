// Portions of this file are derived from MMDVMHost by Jonathan Naylor
// G4KLX, Copyright (C) 2015-2026, licensed under GPL-2.0-or-later.
// See LICENSE for full attribution.

//! The modem task.
//!
//! It asks for the version and the status, and then does what is due first in
//! this order:
//!
//! 1. a request of the handle;
//! 2. the question for the status, every 250 ms;
//! 3. one queued frame, every 10 ms;
//! 4. reading.
//!
//! Reading is last, so that a modem that sends without a pause cannot keep the
//! task from the others. `MMDVMHost` also sends in every round.
//!
//! The task ends when the handle asks for it or is dropped, and when the stream
//! is closed or fails.

use std::time::Duration;

use mmdvm_core::{
    Command, FrameReader, MmdvmFrame, ModemMode, ModemStatus, NakReason, ProtocolVersion,
    VersionResponse,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{broadcast, mpsc};
use tokio::time::Instant;

use crate::error::ShellError;
use crate::transport::Transport;

use super::configuration::KenwoodRadio;
use super::{DstarConfiguration, Event, QueuedFrame, Reply, Request, TaskCompletion, TxQueue};

/// How often the task asks for the status, as `m_statusTimer(1000, 0, 250)` in
/// `MMDVMHost/Modem.cpp:245`.
const STATUS_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// The time between two queued frames, as `m_playoutTimer(1000, 0, 10)` in
/// `MMDVMHost/Modem.cpp:247`.
const PLAYOUT_INTERVAL: Duration = Duration::from_millis(10);

/// How many bytes are read at once. The longest frame has 510.
const RX_READ_CHUNK: usize = 512;

/// How long the write of one frame may take.
///
/// After that the stream is given up, because no frame can follow a part of
/// another one.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the task goes on to send queued frames after it was asked to end.
///
/// It looks at the time between two steps, so a write can take
/// [`WRITE_TIMEOUT`] more. [`Event::TxDropped`] counts the frames that are
/// left.
const SHUTDOWN_FLUSH_TIMEOUT: Duration = Duration::from_secs(2);

/// A configuration that waits for the version of the modem, or for its answer.
enum PendingConfiguration {
    WaitingVersion {
        configuration: DstarConfiguration,
        deadline: Instant,
        reply: Reply,
    },
    Written(Reply),
}

/// Why the task ends without an error.
enum End {
    /// The handle asked for it, or was dropped.
    Asked,
    /// The other end closed the stream.
    Closed,
}

/// What the version of the modem decides: the layout of its status, and which
/// configuration fits.
#[derive(Clone, Copy)]
struct ConfirmedVersion {
    protocol: ProtocolVersion,
    radio: Option<KenwoodRadio>,
}

/// The modem task.
pub(crate) struct ModemLoop<T: Transport> {
    transport: T,
    received: FrameReader,
    command_rx: mpsc::Receiver<Request>,
    event_tx: broadcast::Sender<Event>,
    tx_queue: TxQueue,
    dstar_space: u8,
    version: Option<ConfirmedVersion>,
    shutting_down: bool,
    /// When the task gives up the queued frames, once it was asked to end.
    flush_deadline: Option<Instant>,
    /// Where the answer to a written change of the mode goes. It stays here when
    /// nobody waits any more, so that another change is refused until the modem
    /// has answered.
    pending_set_mode: Option<Reply>,
    pending_configuration: Option<PendingConfiguration>,
}

impl<T: Transport> ModemLoop<T> {
    /// Prepare the task.
    pub(crate) const fn new(
        transport: T,
        command_rx: mpsc::Receiver<Request>,
        event_tx: broadcast::Sender<Event>,
    ) -> Self {
        Self {
            transport,
            received: FrameReader::new(),
            command_rx,
            event_tx,
            tx_queue: TxQueue::new(),
            dstar_space: 0,
            version: None,
            shutting_down: false,
            flush_deadline: None,
            pending_set_mode: None,
            pending_configuration: None,
        }
    }

    /// Run the task to its end. It returns the stream unless that failed.
    ///
    /// The last events are the number of the lost frames, and after it why the
    /// task has ended.
    pub(crate) async fn run(mut self) -> TaskCompletion<T> {
        let result = self.run_inner().await;

        // The program was told that these frames are queued.
        let undelivered = self.tx_queue.len();
        if undelivered > 0 {
            tracing::warn!(
                target: "mmdvm::tokio_shell",
                frames = undelivered,
                "exiting with undelivered TX frames"
            );
            self.emit_event(Event::TxDropped {
                frames: undelivered,
            });
        }

        match &result {
            Ok(End::Asked) => tracing::debug!(
                target: "mmdvm::tokio_shell",
                "modem loop exited cleanly"
            ),
            Ok(End::Closed) => {
                tracing::debug!(
                    target: "mmdvm::tokio_shell",
                    "transport EOF; modem loop exited"
                );
                self.emit_event(Event::TransportClosed);
            }
            Err(e) => {
                tracing::warn!(
                    target: "mmdvm::tokio_shell",
                    error = %e,
                    "modem loop exited with error"
                );
                self.emit_event(Event::Fatal {
                    message: e.to_string(),
                });
            }
        }
        TaskCompletion {
            transport: result.map(|_end| self.transport),
            dropped_frames: undelivered,
        }
    }

    async fn run_inner(&mut self) -> Result<End, ShellError> {
        self.write_frame(&MmdvmFrame::new(Command::GET_VERSION))
            .await?;
        self.write_frame(&MmdvmFrame::new(Command::GET_STATUS))
            .await?;

        let mut read_chunk = [0u8; RX_READ_CHUNK];

        let status_tick_start = Instant::now() + STATUS_POLL_INTERVAL;
        let playout_tick_start = Instant::now() + PLAYOUT_INTERVAL;
        let mut status_tick = tokio::time::interval_at(status_tick_start, STATUS_POLL_INTERVAL);
        let mut playout_tick = tokio::time::interval_at(playout_tick_start, PLAYOUT_INTERVAL);
        // After a delay, ask and write once and not for every tick that was missed.
        status_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        playout_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            self.dispatch_configuration().await?;
            if self.shutting_down {
                if self.tx_queue.is_empty() {
                    tracing::debug!(
                        target: "mmdvm::tokio_shell",
                        "shutdown complete; exiting loop"
                    );
                    return Ok(End::Asked);
                }
                if self
                    .flush_deadline
                    .is_some_and(|deadline| Instant::now() >= deadline)
                {
                    tracing::warn!(
                        target: "mmdvm::tokio_shell",
                        "shutdown flush deadline expired with frames still queued"
                    );
                    return Ok(End::Asked);
                }
            }

            tokio::select! {
                // The order matters: see the module.
                biased;

                maybe_cmd = self.command_rx.recv() => {
                    let Some(cmd) = maybe_cmd else {
                        tracing::debug!(
                            target: "mmdvm::tokio_shell",
                            "command channel closed; exiting loop"
                        );
                        // The frames of the program are dropped, but an echo gets
                        // its end.
                        self.tx_queue.cut_echo();
                        if let Some(end) = self.tx_queue.take_echo_end() {
                            self.write_queued(end).await?;
                        }
                        return Ok(End::Asked);
                    };
                    self.apply_command(cmd).await?;
                }

                _ = status_tick.tick() => {
                    // Also at the end: only a status tells that there is space for
                    // the frames that are left.
                    self.write_frame(&MmdvmFrame::new(Command::GET_STATUS)).await?;
                }

                _ = playout_tick.tick() => {
                    self.drain_tx_queue().await?;
                }

                read = self.transport.read(&mut read_chunk) => {
                    match read {
                        Ok(0) => return Ok(End::Closed),
                        Ok(n) => {
                            if let Some(slice) = read_chunk.get(..n) {
                                self.received.push(slice);
                            }
                            self.drain_rx();
                        }
                        Err(e) => {
                            tracing::warn!(
                                target: "mmdvm::tokio_shell",
                                error = %e,
                                "transport read failed"
                            );
                            return Err(ShellError::Io(e));
                        }
                    }
                }
            }
        }
    }

    /// Carry out a request of the handle.
    async fn apply_command(&mut self, cmd: Request) -> Result<(), ShellError> {
        match cmd {
            Request::ConfigureDstar {
                configuration,
                deadline,
                reply,
            } => {
                if matches!(
                    self.pending_configuration,
                    Some(PendingConfiguration::Written(_))
                ) {
                    let _send_result = reply.send(Err(ShellError::ConfigurationPending));
                } else {
                    // The handle waits for one configuration at a time. So one that is
                    // not written yet was given up, and this one takes its place.
                    self.pending_configuration = Some(PendingConfiguration::WaitingVersion {
                        configuration,
                        deadline,
                        reply,
                    });
                }
            }
            Request::GetVersion { reply } => {
                let reply = self
                    .write_for_request(&MmdvmFrame::new(Command::GET_VERSION), reply)
                    .await?;
                let _send_result = reply.send(Ok(()));
            }
            Request::GetStatus { reply } => {
                let reply = self
                    .write_for_request(&MmdvmFrame::new(Command::GET_STATUS), reply)
                    .await?;
                let _send_result = reply.send(Ok(()));
            }
            Request::SetMode {
                mode,
                deadline,
                reply,
            } => {
                if self.pending_set_mode.is_some() {
                    let _send_result = reply.send(Err(ShellError::ModeChangePending));
                } else if reply.is_closed() || Instant::now() >= deadline {
                    let _send_result = reply.send(Err(ShellError::ResponseTimeout));
                } else {
                    let frame = MmdvmFrame::with_payload(Command::SET_MODE, vec![mode.as_byte()])?;
                    self.pending_set_mode = Some(self.write_for_request(&frame, reply).await?);
                }
            }
            Request::SendDStarHeader { bytes, reply } => {
                let result =
                    self.tx_queue
                        .push_dstar_header(bytes)
                        .map_err(|_| ShellError::BufferFull {
                            mode: ModemMode::Dstar,
                        });
                let _send_result = reply.send(result);
            }
            Request::SendDStarData { bytes, reply } => {
                let result =
                    self.tx_queue
                        .push_dstar_data(bytes)
                        .map_err(|_| ShellError::BufferFull {
                            mode: ModemMode::Dstar,
                        });
                let _send_result = reply.send(result);
            }
            Request::SendDStarEot { reply } => {
                let result = self
                    .tx_queue
                    .push_dstar_eot()
                    .map_err(|_| ShellError::BufferFull {
                        mode: ModemMode::Dstar,
                    });
                let _send_result = reply.send(result);
            }
            #[cfg(feature = "dstar")]
            Request::PlayEcho { header, voice } => self.tx_queue.start_echo(header, voice),
            Request::SendRaw { frame, reply } => {
                let reply = self.write_for_request(&frame, reply).await?;
                let _send_result = reply.send(Ok(()));
            }
            Request::Shutdown { reply } => {
                self.shutting_down = true;
                self.tx_queue.cut_echo();
                self.flush_deadline = Some(Instant::now() + SHUTDOWN_FLUSH_TIMEOUT);
                let _send_result = reply.send(());
            }
        }
        Ok(())
    }

    /// Write the waiting configuration if the version of the modem is known and
    /// fits.
    async fn dispatch_configuration(&mut self) -> Result<(), ShellError> {
        let Some(pending) = self.pending_configuration.take() else {
            return Ok(());
        };
        let PendingConfiguration::WaitingVersion {
            configuration,
            deadline,
            reply,
        } = pending
        else {
            self.pending_configuration = Some(pending);
            return Ok(());
        };
        if reply.is_closed() || Instant::now() >= deadline {
            let _send_result = reply.send(Err(ShellError::ResponseTimeout));
        } else if let Some(version) = self.version {
            let expected = configuration.protocol();
            if expected != version.protocol {
                let _send_result = reply.send(Err(ShellError::ConfigurationProtocolMismatch {
                    expected,
                    got: version.protocol,
                }));
            } else if configuration.radio() != version.radio {
                let _send_result = reply.send(Err(ShellError::ConfigurationModemMismatch));
            } else {
                let frame = MmdvmFrame::with_payload(
                    Command::SET_CONFIG,
                    configuration.payload().to_vec(),
                )?;
                let reply = self.write_for_request(&frame, reply).await?;
                self.pending_configuration = Some(PendingConfiguration::Written(reply));
            }
        } else {
            self.pending_configuration = Some(PendingConfiguration::WaitingVersion {
                configuration,
                deadline,
                reply,
            });
        }
        Ok(())
    }

    /// Give the answer of the modem to the configuration that was written.
    fn complete_configuration(&mut self, result: Result<(), ShellError>) {
        match self.pending_configuration.take() {
            Some(PendingConfiguration::Written(reply)) => {
                let _send_result = reply.send(result);
            }
            pending => self.pending_configuration = pending,
        }
    }

    /// Read all complete frames out of the received bytes.
    fn drain_rx(&mut self) {
        while let Some(result) = self.received.next_frame() {
            match result {
                Ok(frame) => self.dispatch_frame(frame),
                // One damaged byte does not end the task.
                Err(error) => tracing::debug!(
                    target: "mmdvm::tokio_shell",
                    %error,
                    "dropped received bytes that are no frame"
                ),
            }
        }
    }

    /// Make an event of a frame, and answer the request that waits for it.
    fn dispatch_frame(&mut self, frame: MmdvmFrame) {
        match frame.command() {
            Command::GET_VERSION => self.handle_version(frame.payload()),
            Command::GET_STATUS => self.handle_status(frame.payload()),
            Command::ACK => {
                if let [cmd] = frame.payload() {
                    let command = Command::from(*cmd);
                    if command == Command::SET_MODE
                        && let Some(reply) = self.pending_set_mode.take()
                    {
                        let _send_result = reply.send(Ok(()));
                    }
                    if command == Command::SET_CONFIG {
                        self.complete_configuration(Ok(()));
                    }
                    self.emit_event(Event::Ack { command });
                } else {
                    self.protocol_violation(Command::ACK, "ACK requires one command byte");
                }
            }
            Command::NAK => {
                if let [cmd, reason] = frame.payload() {
                    let command = Command::from(*cmd);
                    let reason = NakReason::from(*reason);
                    if command == Command::SET_MODE
                        && let Some(reply) = self.pending_set_mode.take()
                    {
                        let _send_result = reply.send(Err(ShellError::Nak { command, reason }));
                    }
                    if command == Command::SET_CONFIG {
                        self.complete_configuration(Err(ShellError::Nak { command, reason }));
                    }
                    self.emit_event(Event::Nak { command, reason });
                } else {
                    self.protocol_violation(Command::NAK, "NAK requires command and reason bytes");
                }
            }
            Command::DSTAR_HEADER => {
                self.tx_queue.set_receiving(true);
                self.emit_dstar_header(frame.payload());
            }
            Command::DSTAR_DATA => self.emit_dstar_data(frame.payload()),
            Command::DSTAR_LOST => {
                self.tx_queue.set_receiving(false);
                self.emit_event(Event::DstarLost);
            }
            Command::DSTAR_EOT => {
                self.tx_queue.set_receiving(false);
                self.emit_event(Event::DstarEot);
            }
            Command::DEBUG1
            | Command::DEBUG2
            | Command::DEBUG3
            | Command::DEBUG4
            | Command::DEBUG5
            | Command::DEBUG_DUMP => {
                self.emit_event(Event::Debug {
                    command: frame.command(),
                    payload: frame.into_payload(),
                });
            }
            Command::SERIAL_DATA => {
                self.emit_event(Event::SerialData(frame.into_payload()));
            }
            Command::TRANSPARENT => {
                self.emit_event(Event::TransparentData(frame.into_payload()));
            }
            other => {
                self.emit_event(Event::UnhandledResponse {
                    command: other,
                    payload: frame.into_payload(),
                });
            }
        }
    }

    /// Take over a version. The modem is without space until its next status.
    fn handle_version(&mut self, payload: &[u8]) {
        self.dstar_space = 0;
        self.version = None;
        match VersionResponse::parse(payload) {
            Ok(v) => {
                // `parse` has removed zero bytes and spaces at the end.
                self.version = Some(ConfirmedVersion {
                    protocol: v.protocol(),
                    radio: KenwoodRadio::from_version(payload),
                });
                self.emit_event(Event::Version(v));
            }
            Err(e) => self.protocol_violation(Command::GET_VERSION, &e.to_string()),
        }
    }

    /// Take over a status in the layout of the version.
    fn handle_status(&mut self, payload: &[u8]) {
        let Some(version) = self.version else {
            self.protocol_violation(
                Command::GET_STATUS,
                "status arrived before a supported version response",
            );
            return;
        };
        let parsed = match version.protocol {
            ProtocolVersion::V1 => ModemStatus::parse_v1(payload),
            ProtocolVersion::V2 => ModemStatus::parse_v2(payload),
            _ => {
                self.protocol_violation(
                    Command::GET_STATUS,
                    "confirmed version has no supported status layout",
                );
                return;
            }
        };
        match parsed {
            Ok(s) => {
                self.dstar_space = s.dstar_space;
                self.emit_event(Event::Status(s));
            }
            // Without a status, queued frames are never sent.
            Err(e) => self.protocol_violation(Command::GET_STATUS, &e.to_string()),
        }
    }

    /// Report a frame that does not fit its command, in the log too.
    fn protocol_violation(&self, command: Command, detail: &str) {
        tracing::warn!(
            target: "mmdvm::tokio_shell",
            command = format!("0x{command:02X}"),
            detail,
            "protocol violation in modem response"
        );
        self.emit_event(Event::ProtocolViolation {
            command,
            detail: detail.to_owned(),
        });
    }

    /// Give an event to the handle, without waiting for it to be read.
    ///
    /// The program may wait for the answer to a request at that moment, and the
    /// task has to go on to give it one. The channel keeps the newest events, and
    /// its receiver counts the others for [`Event::EventsDropped`].
    fn emit_event(&self, event: Event) {
        if self.event_tx.send(event).is_err() {
            tracing::debug!(
                target: "mmdvm::tokio_shell",
                "event consumer dropped; suppressing further events"
            );
        }
    }

    /// Report a D-STAR header, which has 41 bytes.
    fn emit_dstar_header(&self, payload: &[u8]) {
        if let Ok(bytes) = <[u8; 41]>::try_from(payload) {
            self.emit_event(Event::DstarHeaderRx { bytes });
        } else {
            self.protocol_violation(
                Command::DSTAR_HEADER,
                &format!(
                    "D-STAR header payload is {} bytes, expected 41",
                    payload.len()
                ),
            );
        }
    }

    /// Report a D-STAR voice frame, which has 12 bytes.
    fn emit_dstar_data(&self, payload: &[u8]) {
        if let Ok(bytes) = <[u8; 12]>::try_from(payload) {
            self.emit_event(Event::DstarDataRx { bytes });
        } else {
            self.protocol_violation(
                Command::DSTAR_DATA,
                &format!(
                    "D-STAR data payload is {} bytes, expected 12",
                    payload.len()
                ),
            );
        }
    }

    /// Write one queued frame if the modem has space for it.
    ///
    /// One frame at a time, as in `MMDVMHost/Modem.cpp:1049-1084`: the count of
    /// free slots is a guess until the next status corrects it.
    async fn drain_tx_queue(&mut self) -> Result<(), ShellError> {
        match self.tx_queue.pop_if_space_allows(self.dstar_space) {
            Some(frame) => self.write_queued(frame).await,
            None => Ok(()),
        }
    }

    /// Write a frame out of the queue, and count the slots that it takes.
    async fn write_queued(&mut self, frame: QueuedFrame) -> Result<(), ShellError> {
        let wire = MmdvmFrame::with_payload(frame.command, frame.payload)?;
        tracing::trace!(
            target: "mmdvm::tokio_shell",
            command = format!("0x{:02X}", frame.command),
            mode = ?frame.mode,
            slots = frame.slots_required,
            dstar_space_before = self.dstar_space,
            "draining TX queue"
        );
        self.write_frame(&wire).await?;
        self.dstar_space = self.dstar_space.saturating_sub(frame.slots_required);
        Ok(())
    }

    /// Write a frame within [`WRITE_TIMEOUT`].
    async fn write_frame(&mut self, frame: &MmdvmFrame) -> Result<(), std::io::Error> {
        let bytes = frame.to_bytes();
        let write = async {
            self.transport.write_all(&bytes).await?;
            self.transport.flush().await
        };
        tokio::time::timeout(WRITE_TIMEOUT, write)
            .await
            .unwrap_or_else(|_elapsed| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!("transport write timed out after {WRITE_TIMEOUT:?}"),
                ))
            })
    }

    /// Write the frame of a request. If that fails, the caller gets the error, and
    /// the task ends with the same one.
    async fn write_for_request(
        &mut self,
        frame: &MmdvmFrame,
        reply: Reply,
    ) -> Result<Reply, ShellError> {
        if let Err(error) = self.write_frame(frame).await {
            let fatal = std::io::Error::new(error.kind(), error.to_string());
            let _send_result = reply.send(Err(ShellError::Io(error)));
            return Err(ShellError::Io(fatal));
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ConfigurationError, SignalLevel, SignalLevels, TxDelay};
    use super::*;
    use tokio::sync::oneshot;

    /// Make a configuration with one of the two public layouts.
    fn public(
        layout: fn(TxDelay, SignalLevels) -> DstarConfiguration,
    ) -> Result<DstarConfiguration, ConfigurationError> {
        let levels = SignalLevels {
            receive: SignalLevel::new(128),
            transmit: SignalLevel::new(128),
        };
        Ok(layout(TxDelay::new(10)?, levels))
    }

    #[tokio::test(start_paused = true)]
    async fn configuration_requires_matching_version_before_any_configuration_write()
    -> Result<(), Box<dyn std::error::Error>> {
        let (transport, mut peer) = tokio::io::duplex(128);
        let (_commands, receiver) = mpsc::channel(1);
        let (sender, _events) = broadcast::channel(8);
        let mut modem = ModemLoop::new(transport, receiver, sender);
        let (reply, response) = oneshot::channel();
        modem
            .apply_command(Request::ConfigureDstar {
                configuration: public(DstarConfiguration::mmdvm_v2)?,
                deadline: Instant::now() + Duration::from_secs(2),
                reply,
            })
            .await?;
        modem.dispatch_configuration().await?;
        assert!(
            matches!(
                modem.pending_configuration,
                Some(PendingConfiguration::WaitingVersion { .. })
            ),
            "an unconfirmed layout cannot reach the transport"
        );
        modem.handle_version(b"\x01TEST");
        modem.dispatch_configuration().await?;
        let response = tokio::time::timeout(Duration::from_millis(1), response).await;
        assert!(
            matches!(
                response,
                Ok(Ok(Err(ShellError::ConfigurationProtocolMismatch {
                    expected: ProtocolVersion::V2,
                    got: ProtocolVersion::V1,
                })))
            ),
            "a different confirmed version rejects the selected configuration: {response:?}"
        );
        let mut byte = [0_u8; 1];
        assert!(
            tokio::time::timeout(Duration::from_millis(1), peer.read(&mut byte))
                .await
                .is_err(),
            "nothing was written"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_radio_and_its_configuration_need_each_other()
    -> Result<(), Box<dyn std::error::Error>> {
        let (transport, mut peer) = tokio::io::duplex(128);
        let (_commands, receiver) = mpsc::channel(1);
        let (sender, _events) = broadcast::channel(8);
        let mut modem = ModemLoop::new(transport, receiver, sender);
        let th_d75 = DstarConfiguration::th_d75_terminal();
        let tm_d750 = DstarConfiguration::tm_d750_terminal();
        let other_modem = public(DstarConfiguration::mmdvm_v1)?;
        for (version, selected) in [
            (b"\x01TEST".as_slice(), th_d75),
            (b"\x01TEST", tm_d750),
            (b"\x01TM-D750 RTM1.00", th_d75),
            (b"\x01TH-D75 RTM1.00", tm_d750),
            (b"\x01TH-D75 RTM1.01", th_d75),
            (b"\x01TM-D750 RTM1.01", tm_d750),
            (b"\x01TH-D75 RTM1.00\0", th_d75),
            (b"\x01TM-D750 RTM1.00\0", tm_d750),
            (b"\x01TH-D75 RTM1.00", other_modem),
            (b"\x01TM-D750 RTM1.00", other_modem),
        ] {
            modem.handle_version(version);
            let (reply, response) = oneshot::channel();
            modem
                .apply_command(Request::ConfigureDstar {
                    configuration: selected,
                    deadline: Instant::now() + Duration::from_secs(2),
                    reply,
                })
                .await?;
            modem.dispatch_configuration().await?;
            let response = tokio::time::timeout(Duration::from_millis(1), response).await;
            assert!(
                matches!(
                    response,
                    Ok(Ok(Err(ShellError::ConfigurationModemMismatch)))
                ),
                "unexpected configuration result for {version:?}: {response:?}"
            );
        }
        let mut byte = [0_u8; 1];
        assert!(
            tokio::time::timeout(Duration::from_millis(1), peer.read(&mut byte))
                .await
                .is_err(),
            "nothing was written"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_configuration_blocks_the_next_one_until_its_answer()
    -> Result<(), Box<dyn std::error::Error>> {
        let (transport, mut peer) = tokio::io::duplex(128);
        let (_commands, receiver) = mpsc::channel(1);
        let (sender, _events) = broadcast::channel(8);
        let mut modem = ModemLoop::new(transport, receiver, sender);
        modem.handle_version(b"\x01TEST");
        let configuration = public(DstarConfiguration::mmdvm_v1)?;
        let (reply, response) = oneshot::channel();
        modem
            .apply_command(Request::ConfigureDstar {
                configuration,
                deadline: Instant::now() + Duration::from_secs(2),
                reply,
            })
            .await?;
        modem.dispatch_configuration().await?;
        drop(response);
        modem.dispatch_configuration().await?;
        modem.dispatch_frame(MmdvmFrame::with_payload(
            Command::ACK,
            vec![Command::SET_MODE.get()],
        )?);
        let (reply, response) = oneshot::channel();
        modem
            .apply_command(Request::ConfigureDstar {
                configuration,
                deadline: Instant::now() + Duration::from_secs(2),
                reply,
            })
            .await?;
        let response = tokio::time::timeout(Duration::from_millis(1), response).await;
        assert!(
            matches!(response, Ok(Ok(Err(ShellError::ConfigurationPending)))),
            "cancellation and an unrelated ACK cannot release a written configuration: {response:?}"
        );
        modem.dispatch_frame(MmdvmFrame::with_payload(
            Command::ACK,
            vec![Command::SET_CONFIG.get()],
        )?);
        let (reply, response) = oneshot::channel();
        modem
            .apply_command(Request::ConfigureDstar {
                configuration,
                deadline: Instant::now() + Duration::from_secs(2),
                reply,
            })
            .await?;
        modem.dispatch_configuration().await?;
        modem.dispatch_frame(MmdvmFrame::with_payload(
            Command::NAK,
            vec![Command::SET_CONFIG.get(), 4],
        )?);
        assert!(
            matches!(
                response.await?,
                Err(ShellError::Nak {
                    command: Command::SET_CONFIG,
                    reason: NakReason::DataIncorrect,
                })
            ),
            "the new configuration receives its own rejection after the late ACK retires the first"
        );
        let mut bytes = [0_u8; 52];
        let _read = peer.read_exact(&mut bytes).await?;
        let (first, consumed) = MmdvmFrame::from_bytes(&bytes)?.ok_or("first configuration")?;
        let (_, second) = bytes.split_at(consumed);
        let (second, consumed) = MmdvmFrame::from_bytes(second)?.ok_or("second configuration")?;
        assert_eq!(
            consumed, 26,
            "only two complete v1 configurations were written"
        );
        assert_eq!(
            first, second,
            "the refused overlap must write no third configuration"
        );
        Ok(())
    }

    #[test]
    fn status_cannot_grant_capacity_before_a_supported_version()
    -> Result<(), Box<dyn std::error::Error>> {
        let (transport, _peer) = tokio::io::duplex(64);
        let (_commands, receiver) = mpsc::channel(1);
        let (sender, mut events) = broadcast::channel(8);
        let mut modem = ModemLoop::new(transport, receiver, sender);
        let status = [1, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0];

        modem.handle_status(&status);
        assert_eq!(
            modem.dstar_space, 0,
            "unsolicited status cannot grant FIFO capacity"
        );
        assert!(
            matches!(
                events.try_recv()?,
                Event::ProtocolViolation {
                    command: Command::GET_STATUS,
                    ..
                }
            ),
            "a status before a version is a protocol violation"
        );
        modem.handle_version(&[3]);
        assert!(
            matches!(
                events.try_recv()?,
                Event::ProtocolViolation {
                    command: Command::GET_VERSION,
                    ..
                }
            ),
            "an unsupported version cannot establish the status layout"
        );
        modem.handle_status(&status);
        assert_eq!(
            modem.dstar_space, 0,
            "a rejected version leaves transmission blocked"
        );
        assert!(
            matches!(
                events.try_recv()?,
                Event::ProtocolViolation {
                    command: Command::GET_STATUS,
                    ..
                }
            ),
            "status remains rejected after a malformed version"
        );

        modem.handle_version(b"\x01TEST");
        assert!(
            matches!(events.try_recv()?, Event::Version(_)),
            "a supported version establishes the layout"
        );
        modem.handle_status(&[0, 1, 0, 17, 0, 0, 0]);
        assert_eq!(
            modem.dstar_space, 17,
            "only confirmed-layout status grants capacity"
        );
        assert!(
            matches!(events.try_recv()?, Event::Status(_)),
            "confirmed status is observable"
        );
        Ok(())
    }
}
