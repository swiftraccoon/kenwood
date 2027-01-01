// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The task that links to a reflector and exchanges voice with it.
//!
//! The window sends it [`SessionCommand`]s and shows its [`SessionEvent`]s. The
//! task alone has the [`AsyncSession`]. It hands received frames to the audio
//! thread, which sends its own frames as commands over the same channel:
//! `StartTx`, a `TxFrame` for each frame, and `EndTx`.

use std::fmt;
use std::time::Duration;

use crate::audio::{AudioCommand, AudioHandle};
use crate::geo::PositionReader;
use crate::hosts::DirectoryUpdate;
use dstar_gateway::auth::AuthClient;
use dstar_gateway::tokio_shell::{AsyncSession, Connector, LinkError, ShellError, fresh_stream_id};
use dstar_gateway_core::header::DstarHeader;
use dstar_gateway_core::hosts::HostEndpoint;
use dstar_gateway_core::session::client::{Event, VoiceEndReason};
use dstar_gateway_core::slowdata::{
    SlowData, SlowDataCollector, SlowDataError, SlowDataTextMessage,
};
use dstar_gateway_core::types::{
    FrameArrival, FrameOrder, FrameSequence, RoutingCallsign, StreamId, Suffix,
};
use dstar_gateway_core::voice::VoiceFrame;
use nmea_codec::Position;
use tokio::sync::mpsc;
use tokio::sync::watch;
use tokio::time::Instant;

pub(crate) use self::config::ConnectConfig;
pub(crate) use self::control::{ControlState, SessionEvents, SessionHandle};
use self::directory::DirectoryLoader;

mod config;
mod control;
mod directory;

/// A link and what it was made with. The header of each transmission names the
/// callsigns and modules of `cfg`, also if the form in the window has changed.
struct ActiveSession {
    runtime: AsyncSession,
    cfg: ConnectConfig,
    /// The transmission that comes over this link.
    received: EventState,
}

/// What the window and the audio thread ask of the session.
#[derive(Debug)]
pub(crate) enum SessionCommand {
    /// Link to a reflector.
    Connect(ConnectConfig),
    /// Load the list of the `DPlus` login server with this callsign.
    RefreshDirectory(RoutingCallsign),
    /// Begin a transmission: choose a stream ID and send the header.
    StartTx,
    /// Send a frame. Without a transmission it is ignored.
    TxFrame(VoiceFrame),
    /// End the transmission.
    EndTx,
}

/// The fields of a received header that the window shows, without the spaces
/// around them.
#[derive(Debug, Clone, Default)]
pub(crate) struct RxRoute {
    /// Suffix of the station, often the model of its radio, such as `D75`.
    pub(crate) suffix: String,
    /// Whom the station calls, `CQCQCQ` for everyone.
    pub(crate) to: String,
    /// Access repeater (RPT1).
    pub(crate) rpt1: String,
    /// Gateway repeater (RPT2).
    pub(crate) rpt2: String,
}

impl From<&DstarHeader> for RxRoute {
    fn from(header: &DstarHeader) -> Self {
        Self {
            suffix: header.my_suffix.to_string().trim().to_owned(),
            to: header.ur_call.to_string().trim().to_owned(),
            rpt1: header.rpt1.to_string().trim().to_owned(),
            rpt2: header.rpt2.to_string().trim().to_owned(),
        }
    }
}

/// The state of the link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConnStatus {
    /// There is no link.
    Disconnected,
    /// An attempt to link is under way, or the next one is planned.
    Connecting { peer: HostEndpoint },
    /// Linked to a module of a reflector.
    Connected {
        /// Callsign of the reflector.
        reflector: String,
        /// Letter of its module.
        module: char,
    },
    /// The link is being ended.
    Disconnecting,
}

/// The text of the status line.
impl fmt::Display for ConnStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disconnected => f.write_str("disconnected"),
            Self::Connecting { peer } => write!(f, "connecting to {peer}"),
            Self::Connected { reflector, module } => {
                write!(f, "connected: {reflector} / {module}")
            }
            Self::Disconnecting => f.write_str("disconnecting…"),
        }
    }
}

/// What the session tells the window.
#[derive(Debug)]
pub(crate) enum SessionEvent {
    /// The state of the link has changed.
    Status(ConnStatus),
    /// A line for the event log.
    Log(String),
    /// A station began to transmit.
    VoiceStart {
        /// ID of the stream.
        stream_id: StreamId,
        /// Callsign of the station.
        from: String,
        /// The other fields of its header.
        route: RxRoute,
    },
    /// The transmission of a station ended.
    VoiceEnd {
        /// ID of the stream.
        stream_id: StreamId,
        /// How many of its frames were played.
        frames: u32,
        /// Why it ended.
        reason: VoiceEndReason,
    },
    /// Something failed. The window shows it above the page as well.
    Error(String),
    /// The station sent a text.
    SlowDataMessage {
        /// ID of the stream.
        stream_id: StreamId,
        /// The text.
        message: SlowDataTextMessage,
    },
    /// The station sent its position.
    GpsPosition {
        /// ID of the stream.
        stream_id: StreamId,
        /// Where the station is.
        position: Position,
    },
    /// Answer of the `DPlus` login server, to a directory request or to the
    /// login of a connect attempt.
    DirectoryUpdate(DirectoryUpdate),
    /// Counters of the received transmission, once a second and at its end.
    RxStats {
        /// Frames that were played.
        received: u32,
        /// Frames that did not come.
        lost: u32,
        /// Frames that came too late, or had no valid number.
        late: u32,
    },
    /// How long the reflector has been silent, once a second during a link.
    LinkHealth {
        /// Seconds since its last packet. Its keepalives count.
        last_heard_secs: f32,
    },
}

/// The transmission that is being sent, with the number of its next frame.
#[derive(Debug)]
struct TxStream {
    sid: StreamId,
    seq: FrameSequence,
}

/// What [`decide_runtime_event`] remembers of the received transmission.
#[derive(Debug, Default)]
struct EventState {
    /// Frames that were played.
    rx_frame_count: u32,
    /// Collects the texts and GPS lines of the frames.
    slow_data: SlowDataCollector,
    /// Reads the positions of the GPS lines.
    positions: PositionReader,
    /// ID of the stream, or `None` between two transmissions.
    rx_stream_id: Option<StreamId>,
    /// Tells which frames are missing or late.
    order: FrameOrder,
    /// Frames that did not come.
    frames_lost: u32,
    /// Frames that came too late, or had no valid number.
    frames_late: u32,
}

/// What [`run`] has to do after an event of the link. The decision does
/// nothing by itself, so its tests need no reflector and no audio device.
#[derive(Debug)]
enum EventDecision {
    /// Tell the window.
    EmitSessionEvent(SessionEvent),
    /// A transmission begins: the audio thread takes a new decoder.
    AudioRxStart,
    /// Play a frame.
    AudioRxFrame(VoiceFrame),
    /// Fill in a frame that did not come.
    AudioRxLost,
    /// The transmission ended: play what the audio thread holds back, and fade
    /// out.
    AudioRxEnd,
    /// Give up the link, which the reflector or the network ended.
    ClearSession,
}

/// Compares the debug texts, since events have texts of any form.
#[cfg(test)]
impl PartialEq for EventDecision {
    fn eq(&self, other: &Self) -> bool {
        format!("{self:?}") == format!("{other:?}")
    }
}

/// Count and report a frame whose number is above 20.
fn reject_frame_sequence(seq: u8, state: &mut EventState) -> Vec<EventDecision> {
    state.frames_late = state.frames_late.saturating_add(1);
    vec![EventDecision::EmitSessionEvent(SessionEvent::Log(format!(
        "a frame with the number {seq} was dropped; the numbers go from 0 to 20"
    )))]
}

/// What the operator sees of the slow data that a frame completed: a text, a
/// position, or a line in the event log about GPS data that was damaged or has
/// no position.
fn slow_data_event(
    received: Result<SlowData, SlowDataError>,
    state: &mut EventState,
) -> Option<SessionEvent> {
    match received {
        Ok(SlowData::Text(message)) => Some(SessionEvent::SlowDataMessage {
            stream_id: state.rx_stream_id?,
            message,
        }),
        Ok(SlowData::Gps(line)) => Some(match state.positions.read(&line) {
            Some(position) => SessionEvent::GpsPosition {
                stream_id: state.rx_stream_id?,
                position,
            },
            None => SessionEvent::Log(format!("GPS line without a position: {line}")),
        }),
        Ok(_) => None,
        Err(error) => Some(SessionEvent::Log(error.to_string())),
    }
}

/// Conceal the frames missing before a frame, then play it and read its slow
/// data. A late frame is only counted: its place has been played.
fn decide_voice_frame(seq: u8, frame: VoiceFrame, state: &mut EventState) -> Vec<EventDecision> {
    let Some(sequence) = FrameSequence::new(seq) else {
        return reject_frame_sequence(seq, state);
    };
    let mut decisions = Vec::new();
    let arrival = state.order.observe(sequence);
    if arrival == FrameArrival::Late {
        state.frames_late = state.frames_late.saturating_add(1);
        return decisions;
    }
    if arrival.concealed() < arrival.missing() {
        tracing::debug!(
            lost = arrival.missing(),
            seq,
            "RX dropout without concealment"
        );
    }
    state.frames_lost = state
        .frames_lost
        .saturating_add(u32::from(arrival.missing()));
    for _ in 0..arrival.concealed() {
        decisions.push(EventDecision::AudioRxLost);
    }
    state.rx_frame_count = state.rx_frame_count.saturating_add(1);
    decisions.push(EventDecision::AudioRxFrame(frame));
    for received in state.slow_data.push(sequence, frame.slow_data) {
        if let Some(event) = slow_data_event(received, state) {
            decisions.push(EventDecision::EmitSessionEvent(event));
        }
    }
    decisions
}

/// What [`run`] has to do after an event of the link. Changes nothing but
/// `state`.
fn decide_runtime_event(event: Event, state: &mut EventState) -> Vec<EventDecision> {
    match event {
        Event::VoiceStart {
            stream_id, header, ..
        } => {
            *state = EventState {
                rx_stream_id: Some(stream_id),
                ..EventState::default()
            };
            vec![
                EventDecision::AudioRxStart,
                EventDecision::EmitSessionEvent(SessionEvent::VoiceStart {
                    stream_id,
                    from: header.my_call.to_string(),
                    route: (&header).into(),
                }),
            ]
        }
        Event::VoiceFrame { seq, frame, .. } => decide_voice_frame(seq, frame, state),
        Event::VoiceEnd { stream_id, reason } => {
            let ended = std::mem::take(state);
            vec![
                EventDecision::AudioRxEnd,
                EventDecision::EmitSessionEvent(SessionEvent::RxStats {
                    received: ended.rx_frame_count,
                    lost: ended.frames_lost,
                    late: ended.frames_late,
                }),
                EventDecision::EmitSessionEvent(SessionEvent::VoiceEnd {
                    stream_id,
                    frames: ended.rx_frame_count,
                    reason,
                }),
            ]
        }
        // Not the end that the operator asks for: the call that ends the link
        // takes that event itself. A status that stayed on `Connected` would
        // hide that every transmission fails.
        Event::Disconnected { reason } => vec![
            EventDecision::EmitSessionEvent(SessionEvent::Error(format!(
                "the link ended: {reason}"
            ))),
            EventDecision::ClearSession,
        ],
        // The status line shows how long ago the reflector was heard. In the
        // event log these would hide all other lines.
        Event::Keepalive { .. } => {
            tracing::trace!("keepalive of the reflector");
            Vec::new()
        }
        Event::Connected { peer } => vec![EventDecision::EmitSessionEvent(SessionEvent::Log(
            format!("the reflector answers from {peer}"),
        ))],
        other => {
            tracing::debug!(event = ?other, "event without a meaning for the operator");
            Vec::new()
        }
    }
}

/// Runs until the window asks for the end, or its side of a channel is gone.
/// `login` asks the login server, for the list and for `DPlus` links.
#[expect(
    clippy::too_many_lines,
    reason = "one loop that waits for five things at once; with a function for each command their order would be hard to see"
)]
pub(crate) async fn run(
    mut cmd_rx: mpsc::Receiver<SessionCommand>,
    mut terminal: watch::Receiver<ControlState>,
    evt_tx: SessionEvents,
    audio: AudioHandle,
    login: AuthClient,
) {
    let connector = Connector::new().with_auth_client(login.clone());
    let mut directory = DirectoryLoader::new(login, evt_tx.clone());
    let mut session: Option<ActiveSession> = None;
    // Frames that were sent of the transmission in `tx_stream`.
    let mut tx_frame_count: u32 = 0;
    // `Some` between `StartTx` and `EndTx`.
    let mut tx_stream: Option<TxStream> = None;
    let mut reconnect = Reconnect::default();
    // Once a second. What a slow attempt to link has missed is not made up.
    let mut health_tick = tokio::time::interval(Duration::from_secs(1));
    health_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut terminal_generation = 0;

    loop {
        let request = *terminal.borrow_and_update();
        if request.shutdown {
            break;
        }
        if request.generation != terminal_generation {
            terminal_generation = request.generation;
            reconnect = Reconnect::default();
            // What waits belongs to the link or asks for one, except the
            // request for the list.
            while let Ok(command) = cmd_rx.try_recv() {
                if let SessionCommand::RefreshDirectory(callsign) = command {
                    directory.load(callsign);
                }
            }
            retire_session(&mut session, &mut tx_stream, &audio, &evt_tx).await;
        }
        tokio::select! {
            biased;
            changed = terminal.changed() => {
                if changed.is_err() { break; }
            }
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else { break };
                match cmd {
                    SessionCommand::RefreshDirectory(callsign) => directory.load(callsign),
                    SessionCommand::Connect(cfg) => {
                        if session.is_some() {
                            let _unused = evt_tx.send(SessionEvent::Log("already linked".into())).await;
                            continue;
                        }
                        // The operator's choice takes the place of a link
                        // that was to be made again.
                        reconnect = Reconnect::default();
                        match connect(&connector, cfg, &mut terminal, &audio, &evt_tx).await {
                            None => {}
                            Some(Ok(active)) => {
                                reconnect = Reconnect::to(&active.cfg);
                                session = Some(active);
                            }
                            Some(Err(e)) => {
                                let _unused = evt_tx.send(SessionEvent::Error(format!("connect failed: {e}"))).await;
                                let _unused = evt_tx.send(SessionEvent::Status(ConnStatus::Disconnected)).await;
                            }
                        }
                    }
                    SessionCommand::StartTx => {
                        let Some(active) = session.as_mut() else {
                            audio.set_connected(None);
                            let _unused = evt_tx.send(SessionEvent::Log("cannot transmit: not linked".into())).await;
                            continue;
                        };
                        if tx_stream.is_some() {
                            let _unused = evt_tx.send(SessionEvent::Log("already transmitting".into())).await;
                            continue;
                        }
                        match start_tx(active, &mut tx_stream).await {
                            Ok(sid) => {
                                let _unused = evt_tx.send(SessionEvent::Log(format!(
                                    "your transmission {sid} begins"
                                ))).await;
                                // The transmission before may have ended with
                                // its link, without an `EndTx`.
                                tx_frame_count = 0;
                            }
                            Err(e) => {
                                let _unused = evt_tx.send(SessionEvent::Error(format!("the transmission failed: {e}"))).await;
                                lose_session(&mut session, &mut tx_stream, &audio, &evt_tx, &mut reconnect).await;
                            }
                        }
                    }
                    SessionCommand::TxFrame(frame) => {
                        let Some(active) = session.as_mut() else { continue };
                        let Some(ts) = tx_stream.as_mut() else { continue };
                        let seq = ts.seq;
                        tx_frame_count = tx_frame_count.saturating_add(1);
                        tracing::trace!(
                            sid = format_args!("{:#06X}", ts.sid.get()),
                            seq = seq.get(),
                            frame_num = tx_frame_count,
                            "TX voice frame"
                        );
                        if let Err(e) = active.runtime.send_voice(ts.sid, seq, frame).await {
                            let _unused = evt_tx.send(SessionEvent::Error(format!("the transmission failed: {e}"))).await;
                            lose_session(&mut session, &mut tx_stream, &audio, &evt_tx, &mut reconnect).await;
                            continue;
                        }
                        ts.seq = ts.seq.next();
                    }
                    SessionCommand::EndTx => {
                        if let (Some(active), Some(ts)) = (session.as_mut(), tx_stream.take()) {
                            let seq = ts.seq;
                            tracing::info!(
                                sid = format_args!("{:#06X}", ts.sid.get()),
                                eot_seq = seq.get(),
                                frames = tx_frame_count,
                                "TX ending; sending EOT"
                            );
                            if let Err(e) = active.runtime.send_eot(ts.sid, seq).await {
                                let _unused = evt_tx.send(SessionEvent::Error(format!("the end of the transmission was not sent: {e}"))).await;
                            } else {
                                let _unused = evt_tx.send(SessionEvent::Log(format!(
                                    "your transmission {} ended after {tx_frame_count} frames",
                                    ts.sid
                                ))).await;
                            }
                            tx_frame_count = 0;
                        }
                    }
                }
            }
            event = next_event_opt(session.as_mut()) => {
                let (Some(ev), Some(active)) = (event, session.as_mut()) else {
                    // The socket failed, for example without a network.
                    lose_session(&mut session, &mut tx_stream, &audio, &evt_tx, &mut reconnect).await;
                    continue;
                };
                tracing::trace!(event = ?ev, "runtime event");
                for decision in decide_runtime_event(ev, &mut active.received) {
                    match decision {
                        EventDecision::EmitSessionEvent(se) => {
                            let _unused = evt_tx.send(se).await;
                        }
                        EventDecision::AudioRxStart => {
                            audio.send(AudioCommand::RxStart);
                        }
                        EventDecision::AudioRxFrame(frame) => {
                            audio.send(AudioCommand::RxFrame(frame));
                        }
                        EventDecision::AudioRxLost => {
                            audio.send(AudioCommand::RxLost);
                        }
                        EventDecision::AudioRxEnd => {
                            audio.send(AudioCommand::RxEnd);
                        }
                        EventDecision::ClearSession => {
                            lose_session(&mut session, &mut tx_stream, &audio, &evt_tx, &mut reconnect).await;
                        }
                    }
                }
            }
            _ = health_tick.tick(), if session.is_some() => {
                if let Some(active) = session.as_ref() {
                    let age = active.runtime.activity().borrow().elapsed();
                    let _unused = evt_tx
                        .send(SessionEvent::LinkHealth {
                            last_heard_secs: age.as_secs_f32(),
                        })
                        .await;
                    let received = &active.received;
                    if received.rx_frame_count > 0 {
                        let _unused = evt_tx
                            .send(SessionEvent::RxStats {
                                received: received.rx_frame_count,
                                lost: received.frames_lost,
                                late: received.frames_late,
                            })
                            .await;
                    }
                }
            }
            cfg = reconnect.due() => {
                match connect(&connector, cfg, &mut terminal, &audio, &evt_tx).await {
                    None => {}
                    Some(Ok(active)) => {
                        reconnect = Reconnect::to(&active.cfg);
                        session = Some(active);
                    }
                    // The status stays on `Connecting` between two attempts.
                    Some(Err(e)) => {
                        let _unused = evt_tx
                            .send(SessionEvent::Log(format!(
                                "reconnect attempt {} failed: {e}",
                                reconnect.attempts
                            )))
                            .await;
                        let _pause = reconnect.plan();
                    }
                }
            }
        }
    }
    retire_session(&mut session, &mut tx_stream, &audio, &evt_tx).await;
}

/// Links to the reflector of `cfg` and shows the progress. From then on the
/// operator can transmit.
///
/// `None` means that the operator gave up or quit before the link was up.
async fn connect(
    connector: &Connector,
    cfg: ConnectConfig,
    terminal: &mut watch::Receiver<ControlState>,
    audio: &AudioHandle,
    events: &SessionEvents,
) -> Option<Result<ActiveSession, LinkError>> {
    let _sent = events.send(SessionEvent::Status(cfg.connecting())).await;
    let result = tokio::select! {
        biased;
        _ = terminal.changed() => return None,
        result = connector.connect(&cfg.target) => result,
    };
    let link = match result {
        Ok(link) => link,
        Err(error) => return Some(Err(error)),
    };
    let _sent = events.send(SessionEvent::Status(cfg.connected())).await;
    let _sent = events
        .send(SessionEvent::Log(format!(
            "connected to {} module {} via {}",
            cfg.reflector,
            cfg.target.reflector_module,
            cfg.target.protocol.kind(),
        )))
        .await;
    if let Some(login) = link.login {
        let _sent = events.send(SessionEvent::DirectoryUpdate(login)).await;
    }
    audio.set_connected(Some(cfg.callsign()));
    Some(Ok(ActiveSession {
        runtime: link.session,
        cfg,
        received: EventState::default(),
    }))
}

/// Closes a link that is lost, and plans to make it again if the operator wants
/// that.
async fn lose_session(
    session: &mut Option<ActiveSession>,
    tx_stream: &mut Option<TxStream>,
    audio: &AudioHandle,
    events: &SessionEvents,
    reconnect: &mut Reconnect,
) {
    retire_session(session, tx_stream, audio, events).await;
    if let Some(pause) = reconnect.plan() {
        let _sent = events
            .send(SessionEvent::Log(format!(
                "reconnecting in {}s",
                pause.as_secs()
            )))
            .await;
    }
}

/// Ends the link, if there is one, with the transmissions in both directions,
/// and waits until the session is over.
async fn retire_session(
    session: &mut Option<ActiveSession>,
    tx_stream: &mut Option<TxStream>,
    audio: &AudioHandle,
    events: &SessionEvents,
) {
    audio.set_connected(None);
    if let Some(mut active) = session.take() {
        audio.send(AudioCommand::RxEnd);
        let _sent = events
            .send(SessionEvent::Status(ConnStatus::Disconnecting))
            .await;
        if let Some(stream) = tx_stream.take()
            && let Err(error) = active.runtime.send_eot(stream.sid, stream.seq).await
        {
            let _sent = events
                .send(SessionEvent::Error(format!(
                    "the end of the transmission was not sent: {error}"
                )))
                .await;
        }
        // The reason of a link that had ended before is known already.
        if let Err(error) = active.runtime.disconnect().await
            && active.runtime.disconnect_reason().is_none()
        {
            let _sent = events
                .send(SessionEvent::Error(format!("the link ended: {error}")))
                .await;
        }
    }
    *tx_stream = None;
    let _sent = events
        .send(SessionEvent::Status(ConnStatus::Disconnected))
        .await;
}

/// How a lost link is made again.
#[derive(Debug, Default)]
struct Reconnect {
    /// The link to make, if the operator wants that.
    config: Option<ConnectConfig>,
    /// Attempts since the link was lost.
    attempts: u8,
    /// Time of the next one.
    next: Option<Instant>,
}

impl Reconnect {
    /// For a link that is up.
    fn to(config: &ConnectConfig) -> Self {
        Self {
            config: config.reconnect_on_drop.then(|| config.clone()),
            ..Self::default()
        }
    }

    /// Plan the next attempt: at once after the loss, then 3, 10 and always 20
    /// seconds after the one before has failed. Returns the pause, or `None` if
    /// there is no link to make.
    fn plan(&mut self) -> Option<Duration> {
        let _wanted = self.config.as_ref()?;
        let pause = Duration::from_secs(match self.attempts {
            0 => 0,
            1 => 3,
            2 => 10,
            _ => 20,
        });
        self.attempts = self.attempts.saturating_add(1);
        self.next = Some(Instant::now() + pause);
        Some(pause)
    }

    /// Wait for the time of the next attempt, for ever if none is planned.
    /// Returns the link to make.
    async fn due(&mut self) -> ConnectConfig {
        let (Some(config), Some(time)) = (&self.config, self.next) else {
            return std::future::pending().await;
        };
        tokio::time::sleep_until(time).await;
        self.next = None;
        config.clone()
    }
}

/// The next event of the link, or `None` if its socket failed. Without a link
/// it waits for ever.
async fn next_event_opt(session: Option<&mut ActiveSession>) -> Option<Event> {
    match session {
        Some(s) => s.runtime.next_event().await,
        None => std::future::pending().await,
    }
}

/// Begin a transmission: choose a stream ID, note it in `stream` and send the
/// header.
async fn start_tx(
    active: &mut ActiveSession,
    stream: &mut Option<TxStream>,
) -> Result<StreamId, ShellError> {
    let sid = fresh_stream_id();
    let callsign = active.cfg.callsign().into();
    let header = DstarHeader::for_relay(active.cfg.routing(), callsign, Suffix::EMPTY);
    tracing::info!(
        sid = format_args!("{:#06X}", sid.get()),
        my_call = %header.my_call,
        rpt1 = %header.rpt1,
        rpt2 = %header.rpt2,
        "TX starting; sending header"
    );
    *stream = Some(TxStream {
        sid,
        seq: FrameSequence::ZERO,
    });
    active.runtime.send_header(header, sid).await?;
    Ok(sid)
}

#[cfg(test)]
mod tests {
    use super::{ConnStatus, EventDecision, EventState, SessionEvent, decide_runtime_event};
    use dstar_gateway_core::session::client::{DisconnectReason, Event, VoiceEndReason};
    use dstar_gateway_core::slowdata::{self, GpsLine, SlowDataBlock, SlowDataTextMessage};
    use dstar_gateway_core::types::{Callsign, FrameSequence, StreamId, Suffix};
    use dstar_gateway_core::voice::VoiceFrame;
    use dstar_gateway_core::{DstarHeader, HeaderFlags};
    use nmea_codec::Position;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const PEER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 20001);

    /// The stream ID `n`, which is not zero.
    const fn sid(n: u16) -> StreamId {
        match StreamId::new(n) {
            Some(s) => s,
            None => unreachable!(),
        }
    }

    const fn voice_start(stream_id: StreamId) -> Event {
        Event::VoiceStart {
            stream_id,
            header: DstarHeader {
                flags: HeaderFlags::NONE,
                rpt2: Callsign::from_wire_bytes(*b"REF030 G"),
                rpt1: Callsign::from_wire_bytes(*b"REF030 C"),
                ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
                my_call: Callsign::from_wire_bytes(*b"W1AW    "),
                my_suffix: Suffix::EMPTY,
            },
            diagnostics: Vec::new(),
        }
    }

    /// A frame of silence with this number.
    const fn silence(seq: u8) -> Event {
        Event::VoiceFrame {
            stream_id: sid(0x1234),
            seq,
            frame: VoiceFrame::silence(),
        }
    }

    const fn voice_end(stream_id: StreamId) -> Event {
        Event::VoiceEnd {
            stream_id,
            reason: VoiceEndReason::Eot,
        }
    }

    #[test]
    fn the_status_line_tells_the_state_of_the_link() -> TestResult {
        for (status, line) in [
            (ConnStatus::Disconnected, "disconnected"),
            (
                ConnStatus::Connecting {
                    peer: "127.0.0.1:30001".parse()?,
                },
                "connecting to 127.0.0.1:30001",
            ),
            (
                ConnStatus::Connected {
                    reflector: "REF030".to_owned(),
                    module: 'C',
                },
                "connected: REF030 / C",
            ),
            (ConnStatus::Disconnecting, "disconnecting…"),
        ] {
            assert_eq!(status.to_string(), line, "{status:?}");
        }
        Ok(())
    }

    /// The state behind the start of this stream.
    fn receiving(stream_id: StreamId) -> EventState {
        let mut state = EventState::default();
        let _start = decide_runtime_event(voice_start(stream_id), &mut state);
        state
    }

    /// The events of the frames that carry these blocks, from frame 0 on.
    fn receive_blocks(
        state: &mut EventState,
        blocks: impl IntoIterator<Item = SlowDataBlock>,
    ) -> Vec<SessionEvent> {
        let mut frames = Vec::new();
        let mut sequence = FrameSequence::ZERO;
        for slow_data in blocks.into_iter().flat_map(SlowDataBlock::fragments) {
            if sequence == FrameSequence::ZERO {
                frames.push((sequence, slowdata::filler(sequence)));
                sequence = sequence.next();
            }
            frames.push((sequence, slow_data));
            sequence = sequence.next();
        }

        let mut events = Vec::new();
        for (sequence, slow_data) in frames {
            let event = Event::VoiceFrame {
                stream_id: sid(0x1234),
                seq: sequence.get(),
                frame: VoiceFrame {
                    slow_data,
                    ..VoiceFrame::silence()
                },
            };
            for decision in decide_runtime_event(event, state) {
                if let EventDecision::EmitSessionEvent(event) = decision {
                    events.push(event);
                }
            }
        }
        events
    }

    #[test]
    fn a_lost_link_is_explained_and_given_up() {
        let decisions = decide_runtime_event(
            Event::Disconnected {
                reason: DisconnectReason::KeepaliveInactivity,
            },
            &mut EventState::default(),
        );
        assert!(
            matches!(
                decisions.as_slice(),
                [
                    EventDecision::EmitSessionEvent(SessionEvent::Error(reason)),
                    EventDecision::ClearSession
                ] if reason == "the link ended: nothing came from the reflector for too long"
            ),
            "the operator sees why, then the link goes: {decisions:?}"
        );
    }

    #[test]
    fn voice_start_resets_frame_counter_and_emits_audio_reset() -> TestResult {
        let mut state = EventState {
            rx_frame_count: 99,
            ..EventState::default()
        };
        let decisions = decide_runtime_event(voice_start(sid(0x1234)), &mut state);
        assert_eq!(
            state.rx_frame_count, 0,
            "VoiceStart resets the frame counter"
        );
        let first = decisions.first().ok_or("no decisions emitted")?;
        assert!(matches!(first, EventDecision::AudioRxStart));
        let second = decisions.get(1).ok_or("missing second decision")?;
        assert!(
            matches!(
                second,
                EventDecision::EmitSessionEvent(SessionEvent::VoiceStart { stream_id, from, route })
                    if stream_id.get() == 0x1234
                        && from == "W1AW"
                        && route.to == "CQCQCQ"
                        && route.rpt1 == "REF030 C"
            ),
            "the operator sees stream, station and route: {second:?}"
        );
        Ok(())
    }

    #[test]
    fn voice_frame_increments_counter_and_routes_to_audio() -> TestResult {
        let mut state = EventState {
            rx_frame_count: 7,
            ..EventState::default()
        };
        let decisions = decide_runtime_event(silence(1), &mut state);
        assert_eq!(state.rx_frame_count, 8);
        assert_eq!(decisions.len(), 1);
        let first = decisions.first().ok_or("no decisions emitted")?;
        assert!(matches!(first, EventDecision::AudioRxFrame(_)));
        Ok(())
    }

    #[test]
    fn a_text_message_is_shown_with_its_stream_and_its_received_bytes() {
        let mut bytes = *b"CQ working          ";
        bytes[1] = 0xFF;
        for bytes in [*b"CQ working          ", bytes] {
            let message = SlowDataTextMessage::from_wire_bytes(bytes);
            let mut state = receiving(sid(0xABCD));
            let events = receive_blocks(&mut state, message.blocks());
            assert!(
                matches!(
                    events.as_slice(),
                    [SessionEvent::SlowDataMessage { stream_id, message: shown }]
                        if stream_id.get() == 0xABCD && *shown == message
                ),
                "one message with the bytes {bytes:02X?}: {events:?}"
            );
        }
    }

    #[test]
    fn a_new_stream_starts_without_the_text_of_the_one_before() -> TestResult {
        let [first, others @ ..] = "one message".parse::<SlowDataTextMessage>()?.blocks();
        let mut state = receiving(sid(1));
        assert!(
            receive_blocks(&mut state, others).is_empty(),
            "a part of the message is missing"
        );
        let _start = decide_runtime_event(voice_start(sid(2)), &mut state);
        assert!(
            receive_blocks(&mut state, [first]).is_empty(),
            "the missing part came with another stream"
        );
        Ok(())
    }

    #[test]
    fn voice_end_reports_frame_count_and_resets() -> TestResult {
        let mut state = EventState {
            rx_frame_count: 42,
            ..EventState::default()
        };
        let decisions = decide_runtime_event(voice_end(sid(0x9ABC)), &mut state);
        assert_eq!(state.rx_frame_count, 0, "VoiceEnd resets the counter");
        // `AudioRxEnd` and `RxStats` come before it.
        let third = decisions.get(2).ok_or("missing VoiceEnd decision")?;
        let EventDecision::EmitSessionEvent(SessionEvent::VoiceEnd {
            stream_id, frames, ..
        }) = third
        else {
            return Err(format!("expected VoiceEnd decision, got {third:?}").into());
        };
        assert_eq!(stream_id.get(), 0x9ABC);
        assert_eq!(
            *frames, 42,
            "frame count must be the value at the moment of EOT"
        );
        Ok(())
    }

    #[test]
    fn the_address_that_answers_is_logged() {
        let mut state = EventState::default();
        let decisions = decide_runtime_event(Event::Connected { peer: PEER }, &mut state);
        assert!(
            matches!(
                decisions.as_slice(),
                [EventDecision::EmitSessionEvent(SessionEvent::Log(line))]
                    if line == "the reflector answers from 127.0.0.1:20001"
            ),
            "one line: {decisions:?}"
        );
    }

    /// Keepalives come every few seconds. The status line shows how old the
    /// last one is.
    #[test]
    fn keepalive_emits_no_decisions() {
        let mut state = EventState::default();
        let decisions = decide_runtime_event(Event::Keepalive { peer: PEER }, &mut state);
        assert!(
            decisions.is_empty(),
            "keepalive must be silent, got {decisions:?}"
        );
    }

    #[test]
    fn a_gps_line_is_shown_as_a_position() -> TestResult {
        let line = GpsLine::new("$$CRCDE32,W1AW>APDPRS,DSTAR*:!4030.00N/06015.00W>Test")?;
        let expected = Position::new(40.5, -60.25)?;
        let mut state = receiving(sid(0x5678));
        let events = receive_blocks(&mut state, line.blocks());
        assert!(
            matches!(
                events.as_slice(),
                [SessionEvent::GpsPosition { stream_id, position }]
                    if stream_id.get() == 0x5678 && *position == expected
            ),
            "one position: {events:?}"
        );
        Ok(())
    }

    #[test]
    fn useless_gps_lines_are_logged() -> TestResult {
        let damaged = SlowDataBlock::new(0x35, *b"$GP\xFFA");
        let mut state = receiving(sid(1));
        let events = receive_blocks(
            &mut state,
            [vec![damaged], GpsLine::new("$GPRMC,1*00")?.blocks()].concat(),
        );
        assert!(
            matches!(
                events.as_slice(),
                [SessionEvent::Log(damage), SessionEvent::Log(invalid)]
                    if damage == "GPS line dropped: byte 0xff is not printable ASCII"
                        && invalid == "GPS line without a position: $GPRMC,1*00"
            ),
            "a message for each line: {events:?}"
        );
        Ok(())
    }

    #[test]
    fn unknown_receive_sequence_cannot_overflow_gap_arithmetic() {
        let mut state = EventState::default();
        let decisions = decide_runtime_event(silence(u8::MAX), &mut state);
        assert_eq!(state.frames_late, 1);
        assert!(matches!(
            decisions.as_slice(),
            [EventDecision::EmitSessionEvent(SessionEvent::Log(_))]
        ));
    }

    #[test]
    fn sequence_gap_emits_concealment_decisions() {
        let mut state = EventState::default();
        let _first = decide_runtime_event(silence(0), &mut state);
        // Frames 1 and 2 are missing.
        let decisions = decide_runtime_event(silence(3), &mut state);
        assert_eq!(state.frames_lost, 2);
        assert_eq!(
            decisions.len(),
            3,
            "two conceal + one frame, got {decisions:?}"
        );
        assert!(matches!(
            decisions.first(),
            Some(EventDecision::AudioRxLost)
        ));
        assert!(matches!(decisions.get(1), Some(EventDecision::AudioRxLost)));
        assert!(matches!(
            decisions.get(2),
            Some(EventDecision::AudioRxFrame(_))
        ));
    }

    /// Frame 0 follows frame 20.
    #[test]
    fn seq_wrap_without_gap_is_clean() {
        let mut state = EventState::default();
        for seq in [19_u8, 20, 0] {
            let decisions = decide_runtime_event(silence(seq), &mut state);
            assert_eq!(decisions.len(), 1, "seq {seq}: got {decisions:?}");
        }
        assert_eq!(state.frames_lost, 0);
    }

    /// Something was played in place of a late frame. Playing the frame as well
    /// would add 20 ms.
    #[test]
    fn late_frame_is_dropped_not_double_played() {
        let mut state = EventState::default();
        let _first = decide_runtime_event(silence(5), &mut state);
        let late = decide_runtime_event(silence(4), &mut state);
        assert!(
            late.is_empty(),
            "late frame must produce no decisions, got {late:?}"
        );
        assert_eq!(state.frames_late, 1);
        // The next frame is in order again.
        let next = decide_runtime_event(silence(6), &mut state);
        assert_eq!(next.len(), 1, "got {next:?}");
    }

    /// A sound held for a long time is worse than a pause.
    #[test]
    fn long_gap_resyncs_without_concealment() {
        let mut state = EventState::default();
        let _first = decide_runtime_event(silence(0), &mut state);
        // 1 through 14 are lost, more than a player fills.
        let decisions = decide_runtime_event(silence(15), &mut state);
        assert_eq!(
            decisions.len(),
            1,
            "no concealment on a dropout, got {decisions:?}"
        );
        assert!(matches!(
            decisions.first(),
            Some(EventDecision::AudioRxFrame(_))
        ));
        assert_eq!(state.frames_lost, 14);
    }

    #[test]
    fn voice_end_reports_stream_stats() -> TestResult {
        let mut state = EventState::default();
        let _f0 = decide_runtime_event(silence(0), &mut state);
        let _f3 = decide_runtime_event(silence(3), &mut state);
        let decisions = decide_runtime_event(voice_end(sid(0x1234)), &mut state);
        let first = decisions.first().ok_or("no decisions")?;
        assert!(
            matches!(first, EventDecision::AudioRxEnd),
            "expected the audio holdback flush first, got {first:?}"
        );
        let second = decisions.get(1).ok_or("missing RxStats decision")?;
        assert!(
            matches!(
                second,
                EventDecision::EmitSessionEvent(SessionEvent::RxStats {
                    received: 2,
                    lost: 2,
                    late: 0,
                })
            ),
            "expected RxStats second, got {second:?}"
        );
        assert_eq!(state.frames_lost, 0, "counters reset after VoiceEnd");
        Ok(())
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::{
        ActiveSession, ConnStatus, EventState, Reconnect, SessionEvent, SessionEvents,
        SessionHandle, connect, lose_session, next_event_opt,
    };
    use crate::audio::{AudioCommand, AudioHandle, AudioRequests};
    use dstar_gateway::auth::AuthClient;
    use dstar_gateway::tokio_shell::{AsyncSession, Connector};
    use dstar_gateway_core::codec::{Packet, StreamEncoder, VoicePacket};
    use dstar_gateway_core::header::{DstarHeader, RelayRouting};
    use dstar_gateway_core::session::client::{DExtra, Event, Session};
    use dstar_gateway_core::types::{FrameSequence, Module, ProtocolKind, StreamId, Suffix};
    use dstar_gateway_core::voice::VoiceFrame;
    use dstar_gateway_core::{Driver, NullSink};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::{TcpListener, UdpSocket};
    use tokio::task::JoinHandle;
    use tokio::time::Instant;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn loopback_config(
        peer: std::net::SocketAddr,
        reconnect_on_drop: bool,
    ) -> Result<super::ConnectConfig, Box<dyn std::error::Error>> {
        let routing = RelayRouting {
            operator: "W1AW".parse()?,
            local_module: Module::A,
            reflector: "POLARIS".parse()?,
            reflector_module: Module::B,
        };
        Ok(super::ConnectConfig::new(
            ProtocolKind::DExtra,
            routing,
            peer.to_string().parse()?,
            reconnect_on_drop,
        )?)
    }

    /// Starts the session. The rest are the ends of its channels that otherwise
    /// belong to the window and to the audio thread.
    fn start(login: AuthClient) -> (SessionHandle, SessionEvents, AudioRequests, JoinHandle<()>) {
        let (handle, commands, terminal) = SessionHandle::channel();
        let events = SessionEvents::default();
        let (audio, _reports, requests) = AudioHandle::test_handle();
        let session = super::run(commands, terminal, events.clone(), audio, login);
        (handle, events, requests, tokio::spawn(session))
    }

    /// A login server that is not there, so that no test asks the real one.
    fn no_login() -> AuthClient {
        AuthClient::new().with_endpoint(([127, 0, 0, 1], 1).into())
    }

    /// Answers the next request of a station.
    async fn answer(reflector: &UdpSocket, packet: &[u8]) -> std::io::Result<()> {
        let (_length, station) = reflector.recv_from(&mut [0; 64]).await?;
        let _sent = reflector.send_to(packet, station).await?;
        Ok(())
    }

    #[tokio::test]
    async fn a_link_is_shown_and_lets_the_operator_transmit() -> TestResult {
        let reflector = UdpSocket::bind("127.0.0.1:0").await?;
        let config = loopback_config(reflector.local_addr()?, false)?;
        let (_handle, _commands, mut terminal) = SessionHandle::channel();
        let events = SessionEvents::default();
        let (audio, ..) = AudioHandle::test_handle();
        let connector = Connector::new();
        let (link, answered) = tokio::join!(
            connect(&connector, config, &mut terminal, &audio, &events),
            answer(&reflector, b"W1AW    ABACK\0"),
        );
        answered?;
        let mut active = link.ok_or("nobody disconnected")??;
        let shown = (events.try_recv()?, events.try_recv()?);
        assert!(
            matches!(
                &shown,
                (
                    SessionEvent::Status(ConnStatus::Connected { reflector, module: 'B' }),
                    SessionEvent::Log(text),
                ) if reflector == "POLARIS" && text == "connected to POLARIS module B via DExtra"
            ),
            "{shown:?}"
        );
        assert_eq!(
            audio.identity(),
            Some("W1AW".parse()?),
            "station that transmits"
        );
        let (ended, answered) = tokio::join!(
            active.runtime.disconnect(),
            answer(&reflector, b"DISCONNECTED"),
        );
        answered?;
        ended?;
        Ok(())
    }

    #[tokio::test]
    async fn a_refused_link_leaves_the_operator_disconnected() -> TestResult {
        let reflector = UdpSocket::bind("127.0.0.1:0").await?;
        let config = loopback_config(reflector.local_addr()?, false)?;
        let (_handle, _commands, mut terminal) = SessionHandle::channel();
        let events = SessionEvents::default();
        let (audio, ..) = AudioHandle::test_handle();
        let connector = Connector::new();
        let (link, answered) = tokio::join!(
            connect(&connector, config, &mut terminal, &audio, &events),
            answer(&reflector, b"W1AW    ABNAK\0"),
        );
        answered?;
        assert!(
            matches!(link, Some(Err(_))),
            "the reflector refused the link"
        );
        let shown = events.try_recv()?;
        assert!(
            matches!(shown, SessionEvent::Status(ConnStatus::Connecting { .. })),
            "{shown:?}"
        );
        assert!(events.try_recv().is_err(), "nothing else is shown");
        assert_eq!(audio.identity(), None, "nobody transmits");
        Ok(())
    }

    #[tokio::test]
    async fn disconnect_cancels_an_in_progress_handshake_without_audio_devices() -> TestResult {
        let server = UdpSocket::bind("127.0.0.1:0").await?;
        let config = loopback_config(server.local_addr()?, false)?;
        let (handle, events, _requests, mut task) = start(no_login());
        handle.try_send(super::SessionCommand::Connect(config))?;
        let mut bytes = [0; 64];
        let _packet =
            tokio::time::timeout(Duration::from_secs(1), server.recv_from(&mut bytes)).await??;
        handle.disconnect();
        // The handshake would end by itself after 5 seconds.
        let disconnected = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if matches!(
                    events.try_recv(),
                    Ok(SessionEvent::Status(ConnStatus::Disconnected))
                ) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await;
        handle.shutdown();
        let completed = tokio::time::timeout(Duration::from_secs(1), &mut task).await;
        if completed.is_err() {
            task.abort();
            let _cancelled = task.await;
            return Err("session ignored shutdown during handshake".into());
        }
        completed??;
        assert!(
            disconnected.is_ok(),
            "disconnect waited for connection completion"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_stop_leaves_the_request_for_the_list_alone() -> TestResult {
        let server = TcpListener::bind("127.0.0.1:0").await?;
        let login = AuthClient::new().with_endpoint(server.local_addr()?);
        let limit = Duration::from_secs(5);
        let request = || -> Result<_, dstar_gateway_core::types::TypeError> {
            Ok(super::SessionCommand::RefreshDirectory("W1AW".parse()?))
        };
        for under_way in [false, true] {
            let (handle, events, _requests, task) = start(login.clone());
            handle.try_send(request()?)?;
            let mut station = None;
            if under_way {
                station = Some(tokio::time::timeout(limit, server.accept()).await??.0);
                handle.try_send(request()?)?;
                until(|| {
                    came(
                        &events,
                        |event| matches!(event, SessionEvent::Log(line) if line == "the list is loading already"),
                    )
                })
                .await?;
            }
            handle.disconnect();
            let mut station = match station {
                Some(station) => station,
                None => tokio::time::timeout(limit, server.accept()).await??.0,
            };
            let _length = station.read_exact(&mut [0; 56]).await?;
            let list = [
                b"\x22\xC0\x01\0\0\0\0\0".as_slice(),
                b"192.0.2.30\0\0\0\0\0\0",
                b"REF030  A\x80",
            ];
            station.write_all(&list.concat()).await?;
            drop(station);
            until(|| {
                came(
                    &events,
                    |event| matches!(event, SessionEvent::DirectoryUpdate(Ok(list)) if list.len() == 1),
                )
            })
            .await?;
            handle.shutdown();
            task.await?;
        }
        Ok(())
    }

    /// Lets the session work until `ready` has a value. The clock stands still
    /// meanwhile, so that nothing on its way between two sockets comes too late.
    async fn until<T>(mut ready: impl FnMut() -> Option<T> + Send) -> Result<T, &'static str> {
        for _ in 0..100_000 {
            if let Some(value) = ready() {
                return Ok(value);
            }
            std::thread::sleep(Duration::from_micros(100));
            tokio::task::yield_now().await;
        }
        Err("nothing happened in ten seconds")
    }

    /// Lets at most `limit` pass until `ready` has a value. Returns how much
    /// passed.
    async fn pass(limit: Duration, mut ready: impl FnMut() -> bool + Send) -> Duration {
        let start = Instant::now();
        while start.elapsed() < limit && !ready() {
            std::thread::sleep(Duration::from_micros(50));
            tokio::time::advance(Duration::from_millis(100)).await;
        }
        start.elapsed()
    }

    /// Takes the events that have come up to one that is `wanted`.
    fn came(events: &SessionEvents, mut wanted: impl FnMut(&SessionEvent) -> bool) -> Option<()> {
        std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| wanted(&event))
            .then_some(())
    }

    const fn is_connected(event: &SessionEvent) -> bool {
        matches!(event, SessionEvent::Status(ConnStatus::Connected { .. }))
    }

    fn is_first_failure(event: &SessionEvent) -> bool {
        matches!(event, SessionEvent::Log(line) if line.starts_with("reconnect attempt 1 failed"))
    }

    /// The station whose request for a link has arrived. Its other packets are
    /// dropped.
    fn request(reflector: &UdpSocket) -> Option<std::net::SocketAddr> {
        let mut packet = [0; 64];
        loop {
            let (length, station) = reflector.try_recv_from(&mut packet).ok()?;
            if packet.get(..length) == Some(b"W1AW    AB\x0B") {
                return Some(station);
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_lost_link_is_made_again_until_the_operator_chooses_another() -> TestResult {
        let lost = UdpSocket::bind("127.0.0.1:0").await?;
        let chosen = UdpSocket::bind("127.0.0.1:0").await?;
        let (handle, events, _requests, task) = start(no_login());
        let long = Duration::from_secs(120);

        let config = loopback_config(lost.local_addr()?, true)?;
        handle.try_send(super::SessionCommand::Connect(config))?;
        for pause in [Duration::ZERO, Duration::from_secs(3)] {
            let mut station = None;
            let passed = pass(long, || {
                station = station.or_else(|| request(&lost));
                station.is_some()
            })
            .await;
            assert!(
                passed.abs_diff(pause) <= Duration::from_millis(500),
                "a request after {passed:?} instead of {pause:?}"
            );
            let station = station.ok_or("no request")?;
            let _sent = lost.send_to(b"W1AW    ABACK\0", station).await?;
            until(|| came(&events, is_connected)).await?;

            // The reflector falls silent, and does not answer the first attempt
            // with its three requests.
            let mut errors = Vec::new();
            let _passed = pass(long, || {
                came(&events, |event| {
                    if let SessionEvent::Error(line) = event {
                        errors.push(line.clone());
                    }
                    is_first_failure(event)
                })
                .is_some()
            })
            .await;
            assert_eq!(
                errors,
                ["the link ended: nothing came from the reflector for too long"],
                "one error tells why the link was lost"
            );
            for _ in 0..3 {
                let _station = until(|| request(&lost)).await?;
            }
        }

        let config = loopback_config(chosen.local_addr()?, true)?;
        handle.try_send(super::SessionCommand::Connect(config))?;
        let station = until(|| request(&chosen)).await?;
        let _sent = chosen.send_to(b"W1AW    ABNAK\0", station).await?;
        until(|| {
            came(
                &events,
                |event| matches!(event, SessionEvent::Error(line) if line.starts_with("connect failed")),
            )
        })
        .await?;
        let passed = pass(long, || request(&lost).is_some()).await;
        assert_eq!(passed, long, "the lost reflector is asked again");

        handle.shutdown();
        task.await?;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_ends_the_attempts_to_make_a_lost_link_again() -> TestResult {
        let long = Duration::from_secs(120);
        for moment in ["during an attempt", "between two attempts"] {
            let reflector = UdpSocket::bind("127.0.0.1:0").await?;
            let (handle, events, _requests, task) = start(no_login());
            let config = loopback_config(reflector.local_addr()?, true)?;
            handle.try_send(super::SessionCommand::Connect(config))?;
            let station = until(|| request(&reflector)).await?;
            let _sent = reflector.send_to(b"W1AW    ABACK\0", station).await?;
            until(|| came(&events, is_connected)).await?;

            // The reflector falls silent and does not answer the next attempt.
            let passed = pass(long, || request(&reflector).is_some()).await;
            assert!(passed < long, "{moment}: no attempt was made");
            if moment == "between two attempts" {
                let passed = pass(long, || came(&events, is_first_failure).is_some()).await;
                assert!(passed < long, "{moment}: the first one goes on");
            }
            while events.try_recv().is_ok() {}
            handle.disconnect();
            until(|| {
                came(&events, |event| {
                    matches!(event, SessionEvent::Status(ConnStatus::Disconnected))
                })
            })
            .await?;
            while request(&reflector).is_some() {}
            let passed = pass(long, || request(&reflector).is_some()).await;
            assert_eq!(passed, long, "{moment}: another attempt follows the stop");

            handle.shutdown();
            task.await?;
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_drops_a_link_that_was_asked_for_and_waits() -> TestResult {
        let long = Duration::from_secs(120);
        let first = UdpSocket::bind("127.0.0.1:0").await?;
        let second = UdpSocket::bind("127.0.0.1:0").await?;
        let (handle, events, _requests, task) = start(no_login());
        for reflector in [&first, &second] {
            let config = loopback_config(reflector.local_addr()?, false)?;
            handle.try_send(super::SessionCommand::Connect(config))?;
        }
        let _station = until(|| request(&first)).await?;
        handle.disconnect();
        until(|| {
            came(&events, |event| {
                matches!(event, SessionEvent::Status(ConnStatus::Disconnected))
            })
        })
        .await?;
        let passed = pass(long, || request(&second).is_some()).await;
        assert_eq!(passed, long, "the second link is made after the stop");

        handle.shutdown();
        task.await?;
        Ok(())
    }

    /// What the next packet of the station is, without the keepalives.
    fn next_packet(reflector: &UdpSocket) -> Option<&'static str> {
        let mut packet = [0; 64];
        loop {
            let (length, _station) = reflector.try_recv_from(&mut packet).ok()?;
            let packet = packet.get(..length)?;
            return match Packet::decode(ProtocolKind::DExtra, packet, &mut NullSink).ok()? {
                Packet::Poll(_) => continue,
                Packet::Unlink { .. } => Some("unlink"),
                Packet::Voice(VoicePacket::Header { .. }) => Some("header"),
                Packet::Voice(VoicePacket::Frame { .. }) => Some("frame"),
                Packet::Voice(VoicePacket::End { .. }) => Some("end"),
                _ => Some("another packet"),
            };
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_ends_the_own_transmission_and_then_the_link() -> TestResult {
        let reflector = UdpSocket::bind("127.0.0.1:0").await?;
        let (handle, events, _requests, task) = start(no_login());
        let config = loopback_config(reflector.local_addr()?, false)?;
        handle.try_send(super::SessionCommand::Connect(config))?;
        let station = until(|| request(&reflector)).await?;
        let _sent = reflector.send_to(b"W1AW    ABACK\0", station).await?;
        until(|| came(&events, is_connected)).await?;

        handle.try_send(super::SessionCommand::StartTx)?;
        handle.try_send(super::SessionCommand::TxFrame(VoiceFrame::silence()))?;
        let mut packets = Vec::new();
        until(|| {
            packets.extend(next_packet(&reflector));
            packets.contains(&"frame").then_some(())
        })
        .await?;
        handle.disconnect();
        until(|| {
            packets.extend(next_packet(&reflector));
            packets.contains(&"unlink").then_some(())
        })
        .await?;
        packets.dedup();
        assert_eq!(packets, ["header", "frame", "end", "unlink"], "the order");

        handle.shutdown();
        task.await?;
        Ok(())
    }

    /// The start of a transmission, with its first three frames.
    fn transmission() -> Result<Vec<Vec<u8>>, Box<dyn std::error::Error>> {
        let stream = StreamEncoder {
            protocol: ProtocolKind::DExtra,
            stream_id: StreamId::new(0x1234).ok_or("0 is no stream")?,
            header: DstarHeader {
                flags: dstar_gateway_core::HeaderFlags::NONE,
                rpt2: "POLARISG".parse()?,
                rpt1: "POLARISB".parse()?,
                ur_call: "CQCQCQ".parse()?,
                my_call: "N0CALL".parse()?,
                my_suffix: Suffix::EMPTY,
            },
        };
        let mut packets = stream.encode_start();
        let mut sequence = FrameSequence::ZERO;
        for _ in 0..3 {
            packets.push(stream.encode_frame(sequence, &VoiceFrame::silence()));
            sequence = sequence.next();
        }
        Ok(packets)
    }

    #[tokio::test(start_paused = true)]
    async fn the_end_of_a_link_ends_the_transmission_that_is_received() -> TestResult {
        let long = Duration::from_secs(120);
        let reflector = UdpSocket::bind("127.0.0.1:0").await?;
        let (handle, events, requests, task) = start(no_login());
        let config = loopback_config(reflector.local_addr()?, false)?;

        handle.try_send(super::SessionCommand::Connect(config.clone()))?;
        let station = until(|| request(&reflector)).await?;
        let _sent = reflector.send_to(b"W1AW    ABACK\0", station).await?;
        until(|| came(&events, is_connected)).await?;
        for packet in transmission()? {
            let _sent = reflector.send_to(&packet, station).await?;
        }
        let requests = std::sync::Mutex::new(requests);
        let mut played = Vec::new();
        until(|| {
            played.extend(requests.lock().ok()?.commands());
            (played.len() >= 4).then_some(())
        })
        .await?;
        let requests = requests.into_inner()?;
        assert!(
            matches!(
                played.as_slice(),
                [
                    AudioCommand::RxStart,
                    AudioCommand::RxFrame(_),
                    AudioCommand::RxFrame(_),
                    AudioCommand::RxFrame(_)
                ]
            ),
            "the transmission is played: {played:?}"
        );

        handle.disconnect();
        let passed = pass(long, || {
            came(&events, |event| {
                matches!(event, SessionEvent::Status(ConnStatus::Disconnected))
            })
            .is_some()
        })
        .await;
        assert!(passed < long, "the link does not end");
        let ended = requests.commands();
        assert!(
            matches!(ended.as_slice(), [AudioCommand::RxEnd]),
            "the audio thread learns of the end: {ended:?}"
        );

        handle.try_send(super::SessionCommand::Connect(config))?;
        let station = until(|| request(&reflector)).await?;
        let _sent = reflector.send_to(b"W1AW    ABACK\0", station).await?;
        until(|| came(&events, is_connected)).await?;
        let mut reports = Vec::new();
        let _passed = pass(Duration::from_secs(3), || {
            reports.extend(std::iter::from_fn(|| events.try_recv().ok()));
            false
        })
        .await;
        assert!(
            reports
                .iter()
                .any(|report| matches!(report, SessionEvent::LinkHealth { .. })),
            "the link is up: {reports:?}"
        );
        assert!(
            !reports
                .iter()
                .any(|report| matches!(report, SessionEvent::RxStats { .. })),
            "counters of the link before: {reports:?}"
        );

        handle.shutdown();
        task.await?;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_socket_ends_the_transmission_that_is_received() -> TestResult {
        let peer = "[::1]:30001".parse()?;
        let now = Instant::now().into_std();
        let mut linking = Session::<DExtra, _>::builder()
            .callsign("W1AW".parse()?)
            .local_module(Module::A)
            .reflector_module(Module::B)
            .peer(peer)
            .build()
            .connect(now)?;
        let _request = linking.poll_transmit().ok_or("no request to link")?;
        linking.handle_input(now, peer, b"W1AW    ABACK\0")?;
        // It cannot send to an IPv6 address, so the first keepalive fails.
        let socket = std::sync::Arc::new(UdpSocket::bind("127.0.0.1:0").await?);
        let mut session = Some(ActiveSession {
            runtime: AsyncSession::spawn(linking.promote()?, socket),
            cfg: loopback_config(peer, true)?,
            received: EventState::default(),
        });
        while let Some(event) = next_event_opt(session.as_mut()).await {
            assert!(
                matches!(event, Event::Connected { .. }),
                "nothing says that the link ended: {event:?}"
            );
        }

        let events = SessionEvents::default();
        let (audio, _reports, requests) = AudioHandle::test_handle();
        let mut reconnect = Reconnect::to(&loopback_config(peer, true)?);
        lose_session(&mut session, &mut None, &audio, &events, &mut reconnect).await;
        assert!(session.is_none(), "the link is given up");
        let commands = requests.commands();
        assert!(
            matches!(commands.as_slice(), [AudioCommand::RxEnd]),
            "the audio thread learns of the end: {commands:?}"
        );
        let shown = std::iter::from_fn(|| events.try_recv().ok()).collect::<Vec<_>>();
        assert!(
            matches!(
                shown.as_slice(),
                [
                    SessionEvent::Error(reason),
                    SessionEvent::Status(ConnStatus::Disconnected),
                    SessionEvent::Log(next)
                ] if reason.starts_with("the link ended: ") && next == "reconnecting in 0s"
            ),
            "the operator sees the reason and the next attempt: {shown:?}"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn attempts_come_at_once_and_then_after_3_10_and_20_seconds() -> TestResult {
        let config = loopback_config(([127, 0, 0, 1], 30_001).into(), true)?;
        for link in 1..=2 {
            let mut reconnect = Reconnect::to(&config);
            for (attempt, seconds) in (1..).zip([0, 3, 10, 20, 20]) {
                let pause = Duration::from_secs(seconds);
                assert_eq!(
                    reconnect.plan(),
                    Some(pause),
                    "link {link}, attempt {attempt}"
                );
                assert_eq!(reconnect.attempts, attempt, "number of the attempt");
                let start = Instant::now();
                let _config = reconnect.due().await;
                assert_eq!(start.elapsed(), pause, "link {link}, attempt {attempt}");
            }
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn no_attempt_is_made_unless_it_is_wanted_and_planned() -> TestResult {
        let peer = ([127, 0, 0, 1], 30_001).into();
        let mut unwanted = Reconnect::to(&loopback_config(peer, false)?);
        assert_eq!(unwanted.plan(), None, "the operator does not want it");
        let mut planned = Reconnect::to(&loopback_config(peer, true)?);
        let _pause = planned.plan();
        let _config = planned.due().await;
        for (mut reconnect, state) in [
            (Reconnect::default(), "without a link"),
            (unwanted, "not wanted"),
            (Reconnect::to(&loopback_config(peer, true)?), "link is up"),
            (planned, "attempt under way"),
        ] {
            let due = tokio::time::timeout(Duration::from_secs(3600), reconnect.due()).await;
            assert!(due.is_err(), "{state}: {due:?}");
        }
        Ok(())
    }
}
