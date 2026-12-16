//! Receive `DPlus` downlink voice. The only outbound traffic is authentication,
//! name resolution and session control. The audio path sees inbound events only.

use std::net::SocketAddr;
use std::num::NonZeroU16;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dstar_gateway::auth::AuthClient;
use dstar_gateway::tokio_shell::{AsyncSession, drive_connecting};
use dstar_gateway_core::{
    DPlus, DstarHeader, Event, FrameSequence, Module, RoutingCallsign, Session, StreamId,
    VoiceEndReason,
};
use mbelib_rs::AmbeDecoder;
use tokio::net::{UdpSocket, lookup_host};
use tokio::time::{timeout, timeout_at};

use super::{Audio, Failure, Receiver, controls::Controls};

#[cfg(test)]
mod tests;

const SETUP_TIMEOUT: Duration = Duration::from_secs(5);

/// A literal socket address or DNS name with an explicit nonzero UDP port.
struct Peer(String);

impl Peer {
    fn new(value: &str) -> Result<Self, Failure> {
        let valid = value.parse::<SocketAddr>().map_or_else(
            |_| {
                value.rsplit_once(':').is_some_and(|(host, port)| {
                    valid_host(host)
                        && port.bytes().all(|b| b.is_ascii_digit())
                        && port.parse::<NonZeroU16>().is_ok()
                })
            },
            |address| address.port() != 0,
        );
        if !valid {
            return Err("Supply a reflector hostname or IP address and a nonzero port.".into());
        }
        Ok(Self(value.into()))
    }

    async fn resolve(&self) -> Result<SocketAddr, Failure> {
        timeout(SETUP_TIMEOUT, lookup_host(self.0.as_str()))
            .await??
            .next()
            .ok_or_else(|| "The reflector hostname resolved to no addresses.".into())
    }
}

fn valid_host(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    host.len() <= 253
        && host.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn listening(module: Module) -> String {
    format!("Listening on reflector module {module}.")
}

pub(super) struct Reflector {
    peer: Peer,
    callsign: RoutingCallsign,
    module: Module,
    duration: Duration,
}

impl Reflector {
    pub(super) fn new(
        peer: &str,
        callsign: &str,
        module: &str,
        duration: Duration,
    ) -> Result<Self, Failure> {
        Ok(Self {
            peer: Peer::new(peer)?,
            callsign: RoutingCallsign::new(callsign)?,
            module: module.parse()?,
            duration,
        })
    }

    async fn connect(&self) -> Result<AsyncSession<DPlus>, Failure> {
        let peer = self.peer.resolve().await?;
        let hosts = AuthClient::new()
            .authenticate(self.callsign.callsign())
            .await?;
        let bind = if peer.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let socket = Arc::new(UdpSocket::bind(bind).await?);
        let connecting = Session::<DPlus, _>::builder()
            .callsign(self.callsign)
            .local_module(Module::B)
            .reflector_module(self.module)
            .peer(peer)
            .build()
            .authenticate(hosts)?
            .connect(Instant::now())?;
        let connected = drive_connecting(connecting, &socket, SETUP_TIMEOUT).await?;
        Ok(AsyncSession::spawn(connected, socket))
    }

    /// The listening window begins after LINK succeeds. Always request UNLINK
    /// on timeout or failure, including a stalled output queue.
    pub(super) async fn listen(
        self,
        send: impl FnMut(Audio) -> Result<(), Failure>,
        interactive: bool,
    ) -> Result<Receiver, Failure> {
        let mut controls = Controls::new(interactive)?;
        let mut client = self.connect().await?;
        eprintln!("{}", listening(self.module));
        let result = self.receive(&mut client, send, &mut controls).await;
        let unlink = client.disconnect().await;
        match (result, unlink) {
            (Err(error), Err(close)) => Err(format!("{error} Disconnect failed. {close}").into()),
            (result, Ok(())) => result,
            (Ok(_), Err(error)) => Err(error.into()),
        }
    }

    async fn receive(
        &self,
        client: &mut AsyncSession<DPlus>,
        mut send: impl FnMut(Audio) -> Result<(), Failure>,
        controls: &mut Controls,
    ) -> Result<Receiver, Failure> {
        let end = tokio::time::Instant::now() + self.duration;
        let mut stream = Downlink::new(self.module);
        while tokio::time::Instant::now() < end {
            if controls.stop_requested(&stream.receiver) {
                break;
            }
            let Ok(event) = timeout_at(controls.deadline(end), client.next_event()).await else {
                continue;
            };
            let event = event.ok_or("Reflector session closed early.")?;
            if let Some(mut audio) = stream.consume(&event)? {
                controls.adjust(&mut audio);
                send(audio)?;
            }
        }
        eprintln!("Filtered {} other headers.", stream.receiver.filtered);
        Ok(stream.receiver)
    }
}

/// RPT1 or RPT2 can carry the reflector route. Check the REF prefix and
/// number as well as the module, since a local repeater can share its letter.
fn selected(header: &DstarHeader, module: Module) -> bool {
    [header.rpt1, header.rpt2].iter().any(|route| {
        matches!(
            route.as_bytes(),
            [b'R', b'E', b'F', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9', b' ', letter]
                if *letter == module.as_byte()
        )
    })
}

struct Downlink {
    module: Module,
    active: Option<StreamId>,
    next: Option<FrameSequence>,
    receiver: Receiver,
}

impl Downlink {
    fn new(module: Module) -> Self {
        Self {
            module,
            active: None,
            next: None,
            receiver: Receiver::default(),
        }
    }

    const fn stop(&mut self, lost: bool) {
        if self.active.take().is_some() && lost {
            self.receiver.losses = self.receiver.losses.saturating_add(1);
        }
        self.receiver.decoder = None;
        self.next = None;
    }

    fn consume(&mut self, event: &Event<DPlus>) -> Result<Option<Audio>, Failure> {
        match event {
            Event::VoiceStart {
                stream_id, header, ..
            } => {
                self.stop(true);
                if selected(header, self.module) {
                    self.active = Some(*stream_id);
                    self.receiver.start(header);
                } else {
                    self.receiver.filtered = self.receiver.filtered.saturating_add(1);
                }
            }
            Event::VoiceFrame {
                stream_id,
                seq,
                frame,
            } if self.active == Some(*stream_id) => {
                let Some(index) = FrameSequence::new(*seq) else {
                    self.stop(true);
                    return Ok(None);
                };
                if self.next == Some(index.next()) {
                    return Ok(None);
                }
                if self.next.is_some_and(|expected| expected != index) {
                    self.receiver.losses = self.receiver.losses.saturating_add(1);
                    self.receiver.decoder = Some(AmbeDecoder::new());
                }
                self.next = Some(index.next());
                return Ok(self.receiver.decode(&frame.ambe));
            }
            Event::VoiceEnd { stream_id, reason } if self.active == Some(*stream_id) => {
                self.stop(*reason != VoiceEndReason::Eot);
            }
            Event::Disconnected { reason } => {
                return Err(format!("Reflector disconnected. Reason {reason:?}.").into());
            }
            _ => {}
        }
        Ok(None)
    }
}
