// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! A link to a reflector: connect, receive, transmit, disconnect.
//!
//! Check what a person has entered, link, and take the events:
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use lodestar_core::session::{ReflectorEvent, ReflectorObserver};
//! use lodestar_core::{
//!     Reflector, ReflectorConnectionCandidate, ReflectorConnectionConfig, ReflectorProtocol,
//!     ReflectorSession, VoiceSequence, VoiceStreamId,
//! };
//!
//! #[derive(Debug)]
//! struct Printer;
//!
//! impl ReflectorObserver for Printer {
//!     fn on_event(&self, event: ReflectorEvent) {
//!         println!("{event:?}");
//!     }
//! }
//!
//! /// Links, sends one voice frame with its header, and ends the link.
//! async fn send_one(header: [u8; 41], voice: [u8; 12]) -> Result<(), Box<dyn std::error::Error>> {
//!     let configuration = ReflectorConnectionConfig::new(ReflectorConnectionCandidate {
//!         callsign: "N0CALL".to_owned(),
//!         reflector: Reflector {
//!             name: "XRF030".to_owned(),
//!             host: "xrf030.example.org".to_owned(),
//!             port: 30001,
//!             protocol: ReflectorProtocol::DExtra,
//!         },
//!         local_module: "B".to_owned(),
//!         reflector_module: "C".to_owned(),
//!     })?;
//!     let session = ReflectorSession::connect(configuration, Arc::new(Printer)).await?;
//!     let (stream, first) = (VoiceStreamId::new(1)?, VoiceSequence::ZERO);
//!     session.clone().send_header(header.to_vec(), stream).await?;
//!     session.clone().send_voice(stream, first, voice.to_vec()).await?;
//!     let _text = session.clone().send_eot(stream, first.next()).await?;
//!     session.disconnect().await?;
//!     Ok(())
//! }
//! ```
//!
//! # Cancellation
//!
//! This is about a dropped future in Rust. A call from Swift always runs to its
//! end.
//!
//! - [`ReflectorSession::connect`] closes its socket. A reflector that has
//!   accepted the link is not told.
//! - A `send` function has sent nothing if its request was still waiting for
//!   one of the 64 places in the queue. After that, the packet goes out all the
//!   same.
//! - [`ReflectorSession::disconnect`] has begun to end the link. A further call
//!   waits for the rest and returns the result.

use std::num::NonZeroU16;
use std::sync::Arc;

use dstar_gateway::auth::AuthClient;
use dstar_gateway::tokio_shell::{
    AsyncSession, ConnectError, Connector, LinkError, LinkFailure, LinkTarget,
};
use dstar_gateway_core::header::{DstarHeader, ENCODED_LEN as HEADER_ENCODED_LEN};
use dstar_gateway_core::hosts::{HostAddress, HostEndpoint};
use dstar_gateway_core::session::client::{
    ClientProtocol, DisconnectReason, Event, VoiceEndReason,
};
use dstar_gateway_core::voice::VoiceFrame;
use dstar_gateway_core::{Callsign, FrameSequence, Module, RoutingCallsign, StreamId};
use thiserror::Error;
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;

use crate::reflector::Reflector;
use crate::slow_data::{GpsPosition, StreamSlowData};
use crate::wire::{VoiceSequence, VoiceStreamId};

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;

/// What a person enters to link to a reflector. Nothing of it is checked yet.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReflectorConnectionCandidate {
    /// Callsign of the station, at most 7 characters, without a module. It is
    /// sent as it is written here, so use capital letters.
    pub callsign: String,
    /// The reflector.
    pub reflector: Reflector,
    /// Module of the station, one letter from `A` to `Z`. A small letter means
    /// the same.
    pub local_module: String,
    /// Module of the reflector, likewise.
    pub reflector_module: String,
}

/// A checked station and the module of the reflector that it links to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Object)]
pub struct ReflectorConnectionConfig {
    target: LinkTarget,
    reflector: RoutingCallsign,
}

#[uniffi::export]
impl ReflectorConnectionConfig {
    /// Check what was entered. This looks nothing up and sends nothing.
    ///
    /// # Errors
    ///
    /// - `InvalidCallsign`: the callsign or the name of the reflector is empty, has
    ///   more than 7 characters, or one that is not printable ASCII. The name of a
    ///   DCS reflector must also begin with `DCS`.
    /// - `InvalidModule`: a module is not one letter from `A` to `Z` or `a` to `z`.
    /// - `InvalidEndpoint`: the host is neither a host name nor an IP address, or
    ///   the port is 0.
    #[uniffi::constructor]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI passes a record by value"
    )]
    pub fn new(candidate: ReflectorConnectionCandidate) -> Result<Arc<Self>, ReflectorError> {
        let callsign = |text: &str| {
            text.parse::<RoutingCallsign>()
                .map_err(|error| ReflectorError::InvalidCallsign(error.to_string()))
        };
        let module = |text: &str| {
            text.parse::<Module>()
                .map_err(|error| ReflectorError::InvalidModule(format!("{text:?}: {error}")))
        };
        let reflector = callsign(&candidate.reflector.name)?;
        let endpoint = HostEndpoint {
            address: candidate
                .reflector
                .host
                .parse::<HostAddress>()
                .map_err(|error| ReflectorError::InvalidEndpoint(error.to_string()))?,
            port: NonZeroU16::new(candidate.reflector.port).ok_or_else(|| {
                ReflectorError::InvalidEndpoint("UDP port must be nonzero".to_owned())
            })?,
        };
        let target = LinkTarget {
            protocol: ClientProtocol::for_reflector(candidate.reflector.protocol.into(), reflector)
                .map_err(|error| ReflectorError::InvalidCallsign(error.to_string()))?,
            endpoint,
            callsign: callsign(&candidate.callsign)?,
            local_module: module(&candidate.local_module)?,
            reflector_module: module(&candidate.reflector_module)?,
        };
        Ok(Arc::new(Self { target, reflector }))
    }
}

/// A link to a reflector.
///
/// A task in the background receives and sends. It passes each event to the
/// observer, and sends what the `send` functions hand to it, in their order.
///
/// The link ends when you call `disconnect`, when the reflector falls silent,
/// when the network fails, or when the last reference to the session goes.
///
/// Cancelling a Swift task does not stop a call. The call goes on and returns
/// its result.
#[derive(uniffi::Object)]
pub struct ReflectorSession {
    backend: Mutex<Option<Backend>>,
    configuration: Arc<ReflectorConnectionConfig>,
}

impl std::fmt::Debug for ReflectorSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReflectorSession")
            .field("configuration", &self.configuration)
            .finish_non_exhaustive()
    }
}

impl ReflectorSession {
    /// Hand a command to the background task and wait for its answer.
    async fn request<T: Send>(
        &self,
        command: impl FnOnce(Reply<T>) -> TxCommand + Send,
    ) -> Result<T, ReflectorError> {
        let commands = self
            .backend
            .lock()
            .await
            .as_ref()
            .filter(|backend| backend.shutdown.is_some() && !backend.join.is_finished())
            .map(|backend| backend.tx.clone())
            .ok_or(ReflectorError::AlreadyDisconnected)?;
        let (reply, answer) = oneshot::channel();
        commands
            .send(command(reply))
            .await
            .map_err(|_| ReflectorError::AlreadyDisconnected)?;
        answer
            .await
            .map_err(|_| ReflectorError::AlreadyDisconnected)?
            .map_err(ReflectorError::Shell)
    }

    /// The header that goes to the reflector for a header from the radio.
    ///
    /// The radio addresses its gateway, so RPT1, RPT2 and YOUR are those of the
    /// link. Speaker, suffix and flags stay.
    fn build_reflector_header(&self, radio: &DstarHeader) -> DstarHeader {
        let ReflectorConnectionConfig { target, reflector } = &*self.configuration;
        DstarHeader::for_relay(target.routing(*reflector), radio.my_call, radio.my_suffix)
            .with_flags(radio.flags)
    }
}

/// The background task of a session and the ways to it.
struct Backend {
    shutdown: Option<oneshot::Sender<()>>,
    join: JoinHandle<Result<(), String>>,
    tx: tokio::sync::mpsc::Sender<TxCommand>,
}

/// Where the background task answers a command. The error is the text of a
/// failure in `dstar-gateway`.
type Reply<T> = oneshot::Sender<Result<T, String>>;

/// What the `send` functions ask of the background task.
#[derive(Debug)]
enum TxCommand {
    Header {
        header: Box<DstarHeader>,
        stream_id: StreamId,
        reply: Reply<()>,
    },
    Voice {
        stream_id: StreamId,
        seq: FrameSequence,
        frame: VoiceFrame,
        reply: Reply<()>,
    },
    Eot {
        stream_id: StreamId,
        seq: FrameSequence,
        /// The text that the radio sent along, if all of it came.
        reply: Reply<Option<String>>,
    },
}

/// Why a link ended.
///
/// The first two follow a call of `disconnect`. With the others, the link ended
/// by itself. A link that the reflector refuses is an error of `connect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DisconnectCause {
    /// The reflector confirmed the end.
    UnlinkAcked,
    /// The reflector did not confirm the end within 2 seconds. Some never do, and
    /// the link is over all the same.
    DisconnectTimeout,
    /// The reflector ended the link. Some do so when they stop, or when they have
    /// not heard this station for too long.
    EndedByReflector,
    /// Nothing came from the reflector for 30 seconds with `DPlus`, or 60 seconds
    /// with `DExtra` and DCS.
    KeepaliveTimeout,
    /// The network failed, or a fault in this library ended the link. The log has
    /// the error.
    NetworkFailed,
    /// Another reason.
    Unknown,
}

/// Why a transmission ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum VoiceEndCause {
    /// The sender ended it.
    Eot,
    /// No frame came for 2 seconds.
    Inactivity,
    /// Another reason.
    Unknown,
}

/// What happens on a link.
///
/// 1. `Connected` comes first.
/// 2. Each transmission has one `VoiceStart`, its `VoiceFrame`s and one
///    `VoiceEnd`. A `SlowDataUpdate` follows the frame that completes a text or
///    a position. A `Keepalive` can come at any time.
/// 3. `Disconnected` comes once, when the link is over, and says why.
/// 4. `Ended` follows it and is the last one.
///
/// A transmission that is running when you call `disconnect`, or when the
/// network fails, has no `VoiceEnd`.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ReflectorEvent {
    /// The reflector accepted the link.
    Connected,
    /// The link is over.
    Disconnected {
        /// Why it ended.
        reason: DisconnectCause,
    },
    /// The reflector is still there.
    Keepalive,
    /// A station began to transmit.
    ///
    /// The callsigns have no spaces at their end. A field with a byte that is not
    /// printable ASCII shows all its bytes in hexadecimal.
    VoiceStart {
        /// Number of the transmission. Its frames and its end have the same one.
        stream_id: u16,
        /// MY: callsign of the speaker.
        mycall: String,
        /// The four characters behind MY.
        suffix: String,
        /// YOUR: whom the transmission is for, `CQCQCQ` for everyone.
        urcall: String,
        /// RPT1: the repeater that took the transmission.
        rpt1: String,
        /// RPT2: the gateway that passed it on.
        rpt2: String,
        /// The whole header, 41 bytes. `mmdvm_header_frame` makes the frame for
        /// the radio of it.
        header_bytes: Vec<u8>,
    },
    /// One voice frame, 20 ms of a transmission.
    VoiceFrame {
        /// Number of the transmission.
        stream_id: u16,
        /// Place of the frame in its group of 21, from 0 to 20. The value is passed
        /// on as it came, so a damaged frame can have another one.
        seq: u8,
        /// 9 bytes of AMBE voice and 3 bytes of slow data. `mmdvm_voice_frame`
        /// makes the frame for the radio of them.
        voice_bytes: Vec<u8>,
    },
    /// The text or the position of the running transmission has changed.
    SlowDataUpdate {
        /// Number of the transmission.
        stream_id: u16,
        /// The last text of the transmission, if one was complete.
        text: Option<String>,
        /// The last position of the transmission, if there was one.
        position: Option<GpsPosition>,
    },
    /// The transmission ended.
    VoiceEnd {
        /// Number of the transmission.
        stream_id: u16,
        /// Why it ended.
        reason: VoiceEndCause,
        /// The last text of the transmission, if one was complete: the message of
        /// up to 20 characters that is set in the radio of the speaker.
        text: Option<String>,
        /// The last position of the transmission, if there was one.
        position: Option<GpsPosition>,
    },
    /// The session is over. No other event follows.
    Ended,
    /// An event that this version of the library does not know.
    Unknown {
        /// The event in words for a developer.
        detail: String,
    },
}

/// Receives the events of a session.
///
/// The app writes a class for it and passes an object of that class to
/// `connect`. The session lets go of the object after `Ended`.
#[uniffi::export(rust, foreign)]
pub trait ReflectorObserver: Send + Sync + std::fmt::Debug {
    /// Take one event.
    ///
    /// One background thread makes this call for all sessions. Until it returns, no
    /// session receives or sends. Return quickly, and do not wait here for another
    /// function of a session.
    fn on_event(&self, event: ReflectorEvent);
}

/// Why there is no link, or why a call failed.
#[derive(Debug, Clone, PartialEq, Eq, Error, uniffi::Error)]
#[non_exhaustive]
pub enum ReflectorError {
    /// A callsign or the name of a reflector cannot be sent.
    #[error("invalid callsign: {0}")]
    InvalidCallsign(String),
    /// A module is not one letter from `A` to `Z` or `a` to `z`.
    #[error("invalid module letter: {0}")]
    InvalidModule(String),
    /// The host is neither a host name nor an IP address, or the port is 0.
    #[error("invalid reflector endpoint: {0}")]
    InvalidEndpoint(String),
    /// The host name could not be looked up within 5 seconds, or has no address.
    #[error("DNS lookup failed: {0}")]
    DnsFailed(String),
    /// The system gave no UDP socket.
    #[error("socket bind failed: {0}")]
    SocketBindFailed(String),
    /// The first packet to the reflector could not be made.
    #[error("session build failed: {0}")]
    BuildFailed(String),
    /// The login at the `DPlus` server failed. From `connect` it means that the
    /// link failed as well, and the text has both reasons.
    #[error("authentication failed: {0}")]
    AuthFailed(String),
    /// The reflector refused the link, or the network failed during the handshake.
    #[error("connect failed: {0}")]
    ConnectFailed(String),
    /// The reflector did not answer within 5 seconds.
    #[error("handshake timed out")]
    HandshakeTimeout,
    /// The 35 seconds for all steps were over before the first handshake.
    #[error("reflector connection exceeded the 35-second setup deadline")]
    ConnectionTimeout,
    /// The session has ended, or `disconnect` was called.
    #[error("already disconnected")]
    AlreadyDisconnected,
    /// The link refused what was asked for, or the network failed.
    #[error("session shell error: {0}")]
    Shell(String),
    /// The background task of the session crashed.
    #[error("session task panicked: {0}")]
    TaskPanic(String),
    /// A header does not have 41 bytes.
    #[error("D-STAR header must be {expected} bytes, got {got}")]
    BadHeaderLength {
        /// The right length, 41.
        expected: u32,
        /// Length of the header in bytes.
        got: u32,
    },
    /// A voice frame does not have 12 bytes.
    #[error("voice frame must be 12 bytes, got {got}")]
    BadVoiceLength {
        /// Length of the frame in bytes.
        got: u32,
    },
}

/// The header in bytes from Swift.
pub(crate) fn header_of(bytes: &[u8]) -> Result<&[u8; HEADER_ENCODED_LEN], ReflectorError> {
    bytes
        .as_array()
        .ok_or_else(|| ReflectorError::BadHeaderLength {
            expected: u32::try_from(HEADER_ENCODED_LEN).unwrap_or(u32::MAX),
            got: u32::try_from(bytes.len()).unwrap_or(u32::MAX),
        })
}

/// The voice frame in bytes from Swift.
pub(crate) fn voice_of(bytes: &[u8]) -> Result<&[u8; 12], ReflectorError> {
    bytes
        .as_array()
        .ok_or_else(|| ReflectorError::BadVoiceLength {
            got: u32::try_from(bytes.len()).unwrap_or(u32::MAX),
        })
}

#[uniffi::export(async_runtime = "tokio")]
impl ReflectorSession {
    /// Whether the session is still running.
    ///
    /// While `disconnect` waits for the end, this call waits too.
    pub async fn is_connected(self: Arc<Self>) -> bool {
        self.backend
            .lock()
            .await
            .as_ref()
            .is_some_and(|backend| backend.shutdown.is_some() && !backend.join.is_finished())
    }

    /// Begin a transmission with a header from the radio.
    ///
    /// `header_bytes` are those of `RadioFrame::Header`. RPT1, RPT2 and YOUR are
    /// replaced by those of the link; speaker, suffix and flags stay. The checksum
    /// of the radio is not checked.
    ///
    /// `stream_id` is a number from 1 to 65535 that you choose for the
    /// transmission. In Swift, 0 throws an error of the bindings.
    ///
    /// The call returns when the packet has left, which does not mean that it has
    /// arrived. Do not repeat a failed call: the packet can have left all the same.
    ///
    /// # Errors
    ///
    /// - `BadHeaderLength`: the header does not have 41 bytes.
    /// - `AlreadyDisconnected`: the session has ended, or `disconnect` was called.
    /// - `Shell`: the network failed. This ends the session.
    pub async fn send_header(
        self: Arc<Self>,
        header_bytes: Vec<u8>,
        stream_id: VoiceStreamId,
    ) -> Result<(), ReflectorError> {
        let radio_header = DstarHeader::decode(header_of(&header_bytes)?);
        let header = self.build_reflector_header(&radio_header);
        self.request(|reply| TxCommand::Header {
            header: Box::new(header),
            stream_id: stream_id.core(),
            reply,
        })
        .await
    }

    /// Send one voice frame of the transmission.
    ///
    /// `voice_bytes` are those of `RadioFrame::Voice`: 9 bytes of AMBE voice and 3
    /// bytes of slow data. `seq` counts the frames from 0 to 20 and then from 0
    /// again. In Swift, a higher number throws an error of the bindings.
    ///
    /// # Errors
    ///
    /// - `BadVoiceLength`: the frame does not have 12 bytes.
    /// - `AlreadyDisconnected`: the session has ended, or `disconnect` was called.
    /// - `Shell`: no header was sent for this transmission, or the network failed.
    pub async fn send_voice(
        self: Arc<Self>,
        stream_id: VoiceStreamId,
        seq: VoiceSequence,
        voice_bytes: Vec<u8>,
    ) -> Result<(), ReflectorError> {
        let frame = VoiceFrame::from_bytes(*voice_of(&voice_bytes)?);
        self.request(|reply| TxCommand::Voice {
            stream_id: stream_id.core(),
            seq: seq.core(),
            frame,
            reply,
        })
        .await
    }

    /// End the transmission.
    ///
    /// `seq` is the number after that of the last frame. The result is the text
    /// that the radio sent along in the slow data, if all of it came. The app shows
    /// it for the own transmission.
    ///
    /// # Errors
    ///
    /// - `AlreadyDisconnected`: the session has ended, or `disconnect` was called.
    /// - `Shell`: no header was sent for this transmission, or the network failed.
    pub async fn send_eot(
        self: Arc<Self>,
        stream_id: VoiceStreamId,
        seq: VoiceSequence,
    ) -> Result<Option<String>, ReflectorError> {
        self.request(|reply| TxCommand::Eot {
            stream_id: stream_id.core(),
            seq: seq.core(),
            reply,
        })
        .await
    }

    /// End the link and wait until it has ended.
    ///
    /// The reflector has 2 seconds to confirm the end. Without its answer the link
    /// ends all the same, and that is no error. Before the call returns, the
    /// observer gets `Disconnected` and `Ended`, and none of the events that were
    /// still waiting.
    ///
    /// If the link had ended by itself, the first call succeeds as well.
    ///
    /// # Errors
    ///
    /// - `AlreadyDisconnected`: an earlier call has ended the session.
    /// - `Shell`: the link broke before it could be ended.
    /// - `TaskPanic`: the background task of the session crashed.
    pub async fn disconnect(self: Arc<Self>) -> Result<(), ReflectorError> {
        let mut guard = self.backend.lock().await;
        let backend = guard.as_mut().ok_or(ReflectorError::AlreadyDisconnected)?;
        if let Some(shutdown) = backend.shutdown.take() {
            let _sent = shutdown.send(());
        }
        let result = match (&mut backend.join).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(msg)) => Err(ReflectorError::Shell(msg)),
            Err(join_err) => Err(ReflectorError::TaskPanic(format!("{join_err}"))),
        };
        drop(guard.take());
        result
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl ReflectorSession {
    /// Link to a reflector and start the session.
    ///
    /// The lookup of the host name, the login at the `DPlus` server and the
    /// handshakes have 35 seconds together. If only the login fails, there is a
    /// session, and the log has the reason.
    ///
    /// # Errors
    ///
    /// The case names the step that failed: `DnsFailed`, `SocketBindFailed`,
    /// `BuildFailed`, `ConnectFailed`, `HandshakeTimeout` or `ConnectionTimeout`.
    /// If the login failed before that step, the case is `AuthFailed`, and its text
    /// has both reasons.
    #[uniffi::constructor(name = "connect")]
    pub async fn connect(
        configuration: Arc<ReflectorConnectionConfig>,
        observer: Arc<dyn ReflectorObserver>,
    ) -> Result<Arc<Self>, ReflectorError> {
        let link = Connector::new().connect(&configuration.target).await?;
        if let Some(Err(error)) = &link.login {
            tracing::warn!(%error, "DPlus login failed; linked without it");
        }
        let (shutdown, stop) = oneshot::channel();
        let (tx, requests) = tokio::sync::mpsc::channel(64);
        let join = tokio::spawn(run_session_task(link.session, observer, stop, requests));
        Ok(Arc::new(Self {
            backend: Mutex::new(Some(Backend {
                shutdown: Some(shutdown),
                join,
                tx,
            })),
            configuration,
        }))
    }
}

impl From<LinkError> for ReflectorError {
    fn from(error: LinkError) -> Self {
        let failure = match error.failure {
            LinkFailure::Lookup(error) => Self::DnsFailed(error.to_string()),
            LinkFailure::NoAddress => Self::DnsFailed(LinkFailure::NoAddress.to_string()),
            LinkFailure::Bind(error) => Self::SocketBindFailed(error.to_string()),
            LinkFailure::Session(error) => Self::BuildFailed(error.to_string()),
            LinkFailure::TimedOut(_) => Self::ConnectionTimeout,
            LinkFailure::Handshake(ConnectError::TimedOut(_)) => Self::HandshakeTimeout,
            other => Self::ConnectFailed(other.to_string()),
        };
        match error.login {
            None => failure,
            Some(login) => Self::AuthFailed(format!(
                "{failure}. DPlus auth also failed: {login}. Register your callsign at \
                 dstargateway.org, or try an XRF/DCS reflector (those don't require auth)."
            )),
        }
    }
}

/// Log in at the `DPlus` server and return the reflectors that it lists, sorted
/// by name.
///
/// The callsign must be registered at `dstargateway.org`. It is sent as it is
/// written, so use capital letters.
///
/// # Errors
///
/// - `InvalidCallsign`: the callsign is empty, has more than 8 characters, or
///   one that is not printable ASCII.
/// - `AuthFailed`: the server cannot be reached, or its answer cannot be read.
#[uniffi::export(async_runtime = "tokio")]
pub async fn fetch_dplus_directory(callsign: String) -> Result<Vec<Reflector>, ReflectorError> {
    let cs = callsign
        .parse::<Callsign>()
        .map_err(|e| ReflectorError::InvalidCallsign(format!("{callsign}: {e}")))?;
    let directory = AuthClient::new()
        .authenticate(cs)
        .await
        .map_err(|e| ReflectorError::AuthFailed(format!("{e}")))?;
    Ok(directory.iter().map(Reflector::from).collect())
}

/// Passes the events of the link on and does what the `send` functions ask for,
/// until the link ends or `shutdown` fires.
///
/// The observer gets [`ReflectorEvent::Connected`] first, and one
/// [`ReflectorEvent::Disconnected`] with [`ReflectorEvent::Ended`] at the end,
/// whatever ends the link. The text and the position that come in go into the
/// events. The text that the radio sends goes into the answer to
/// [`TxCommand::Eot`].
async fn run_session_task(
    mut session: AsyncSession,
    observer: Arc<dyn ReflectorObserver>,
    mut shutdown: oneshot::Receiver<()>,
    mut tx_rx: tokio::sync::mpsc::Receiver<TxCommand>,
) -> Result<(), String> {
    let mut received: Option<(StreamId, StreamSlowData)> = None;
    // Of the radio: a header begins it, and the end takes it.
    let mut transmitted = StreamSlowData::default();

    observer.on_event(ReflectorEvent::Connected);
    // `is_known`: the observer has got the reason why the link ended.
    let (is_known, result) = loop {
        tokio::select! {
            // Also fires when the last reference to the session is gone.
            _ = &mut shutdown => {
                let is_known = session.disconnect_reason().is_some();
                let result = session.disconnect().await;
                break (is_known, result.map_err(|e| format!("{e}")));
            }
            Some(cmd) = tx_rx.recv() => {
                match cmd {
                    TxCommand::Header { header, stream_id, reply } => {
                        transmitted = StreamSlowData::default();
                        let r = session
                            .send_header(*header, stream_id)
                            .await
                            .map_err(|e| format!("{e}"));
                        drop(reply.send(r));
                    }
                    TxCommand::Voice { stream_id, seq, frame, reply } => {
                        let _is_changed = transmitted.push(seq, frame.slow_data);
                        let r = session
                            .send_voice(stream_id, seq, frame)
                            .await
                            .map_err(|e| format!("{e}"));
                        drop(reply.send(r));
                    }
                    TxCommand::Eot { stream_id, seq, reply } => {
                        let text = std::mem::take(&mut transmitted).text;
                        let r = session
                            .send_eot(stream_id, seq)
                            .await
                            .map(|()| text)
                            .map_err(|e| format!("{e}"));
                        drop(reply.send(r));
                    }
                }
            }
            event = session.next_event() => {
                let Some(event) = event else {
                    let is_known = session.disconnect_reason().is_some();
                    if let Err(error) = session.join().await {
                        tracing::warn!(%error, "the link to the reflector broke");
                    }
                    break (is_known, Ok(()));
                };
                handle_event(event, observer.as_ref(), &mut received);
            }
        }
    };
    if !is_known {
        let reason = session
            .disconnect_reason()
            .map_or(DisconnectCause::NetworkFailed, map_disconnect_reason);
        observer.on_event(ReflectorEvent::Disconnected { reason });
    }
    observer.on_event(ReflectorEvent::Ended);
    result
}

/// Passes an event on to the observer and collects the slow data of the stream.
///
/// A voice frame goes out before the [`ReflectorEvent::SlowDataUpdate`] that it
/// completes, and [`ReflectorEvent::VoiceEnd`] has the last text and position.
fn handle_event(
    event: Event,
    observer: &dyn ReflectorObserver,
    received: &mut Option<(StreamId, StreamSlowData)>,
) {
    let mut update = None;
    observer.on_event(match event {
        // The observer has this already. In the queue, it can get lost.
        Event::Connected { .. } => return,
        Event::Disconnected { reason } => ReflectorEvent::Disconnected {
            reason: map_disconnect_reason(reason),
        },
        Event::Keepalive { .. } => ReflectorEvent::Keepalive,
        Event::VoiceStart {
            stream_id, header, ..
        } => {
            *received = Some((stream_id, StreamSlowData::default()));
            ReflectorEvent::VoiceStart {
                stream_id: stream_id.get(),
                mycall: header.my_call.to_string(),
                suffix: header.my_suffix.to_string(),
                urcall: header.ur_call.to_string(),
                rpt1: header.rpt1.to_string(),
                rpt2: header.rpt2.to_string(),
                header_bytes: header.encode().to_vec(),
            }
        }
        Event::VoiceFrame {
            stream_id,
            seq,
            frame,
        } => {
            if let Some((_, said)) = received.as_mut().filter(|(id, _)| *id == stream_id)
                && let Some(sequence) = FrameSequence::new(seq)
                && said.push(sequence, frame.slow_data)
            {
                update = Some(ReflectorEvent::SlowDataUpdate {
                    stream_id: stream_id.get(),
                    text: said.text.clone(),
                    position: said.position.clone(),
                });
            }
            ReflectorEvent::VoiceFrame {
                stream_id: stream_id.get(),
                seq,
                voice_bytes: frame.to_bytes().to_vec(),
            }
        }
        Event::VoiceEnd { stream_id, reason } => {
            let said = received
                .take_if(|(id, _)| *id == stream_id)
                .map(|(_, said)| said)
                .unwrap_or_default();
            ReflectorEvent::VoiceEnd {
                stream_id: stream_id.get(),
                reason: map_voice_end_reason(reason),
                text: said.text,
                position: said.position,
            }
        }
        other => ReflectorEvent::Unknown {
            detail: format!("{other:?}"),
        },
    });
    if let Some(update) = update {
        observer.on_event(update);
    }
}

/// The reason why a link ended, in the form for Swift.
const fn map_disconnect_reason(reason: DisconnectReason) -> DisconnectCause {
    match reason {
        DisconnectReason::UnlinkAcked => DisconnectCause::UnlinkAcked,
        DisconnectReason::EndedByReflector => DisconnectCause::EndedByReflector,
        DisconnectReason::KeepaliveInactivity => DisconnectCause::KeepaliveTimeout,
        DisconnectReason::DisconnectTimeout => DisconnectCause::DisconnectTimeout,
        _ => DisconnectCause::Unknown,
    }
}

/// The reason why a transmission ended, in the form for Swift.
const fn map_voice_end_reason(reason: VoiceEndReason) -> VoiceEndCause {
    match reason {
        VoiceEndReason::Eot => VoiceEndCause::Eot,
        VoiceEndReason::Inactivity => VoiceEndCause::Inactivity,
        _ => VoiceEndCause::Unknown,
    }
}

#[cfg(test)]
mod cause_mapping_tests {
    use super::{
        DisconnectCause, DisconnectReason, VoiceEndCause, VoiceEndReason, map_disconnect_reason,
        map_voice_end_reason,
    };

    #[test]
    fn each_end_of_a_link_has_its_cause() {
        for (reason, cause) in [
            (DisconnectReason::UnlinkAcked, DisconnectCause::UnlinkAcked),
            (
                DisconnectReason::EndedByReflector,
                DisconnectCause::EndedByReflector,
            ),
            (
                DisconnectReason::KeepaliveInactivity,
                DisconnectCause::KeepaliveTimeout,
            ),
            (
                DisconnectReason::DisconnectTimeout,
                DisconnectCause::DisconnectTimeout,
            ),
        ] {
            assert_eq!(map_disconnect_reason(reason), cause, "{reason}");
        }
    }

    #[test]
    fn each_end_of_a_transmission_has_its_cause() {
        for (reason, cause) in [
            (VoiceEndReason::Eot, VoiceEndCause::Eot),
            (VoiceEndReason::Inactivity, VoiceEndCause::Inactivity),
        ] {
            assert_eq!(map_voice_end_reason(reason), cause, "{reason}");
        }
    }
}
