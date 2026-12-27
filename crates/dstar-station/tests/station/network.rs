//! A reflector on this computer, and the other stations there.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use dstar_gateway::tokio_shell::{AsyncSession, Connector, LinkTarget, fresh_stream_id};
use dstar_gateway_core::slowdata::filler;
use dstar_gateway_core::{
    ClientProtocol, DstarHeader, Event, FrameSequence, Module, ProtocolKind, Suffix, VoiceFrame,
};
use dstar_gateway_server::{
    AllowAllAuthorizer, FrameRate, Reflector as Server, ReflectorConfig, ShutdownHandle,
};
use dstar_station::Reflector;
use tokio::net::UdpSocket;
use tokio::time::timeout;

use crate::{PATIENCE, TestResult};

/// The reflector XRF000 with its modules A and B. Each takes two stations.
pub(crate) struct Network {
    address: SocketAddr,
    shutdown: ShutdownHandle,
}

impl Network {
    pub(crate) async fn start() -> TestResult<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = socket.local_addr()?;
        let config = ReflectorConfig::builder()
            .callsign("XRF000".parse()?)
            .modules([Module::A, Module::B])
            .bind(address)
            .disable(ProtocolKind::DPlus)
            .disable(ProtocolKind::Dcs)
            .max_clients_per_module(2)
            .keepalive_interval(Duration::from_millis(100))
            .tx_rate_limit_frames_per_sec(FrameRate::new(100_000.0)?)
            .build()?;
        let server =
            Server::new(config, AllowAllAuthorizer).with_socket(ProtocolKind::DExtra, socket);
        let shutdown = server.shutdown_handle();
        let _running = tokio::spawn(server.run());
        Ok(Self { address, shutdown })
    }

    /// A module by its name, such as `XRF000A`.
    pub(crate) fn module(&self, name: &str) -> TestResult<Reflector> {
        let reflector: Reflector = name.parse()?;
        Ok(reflector.at(self.address.to_string().parse()?))
    }

    /// Link another station to a module.
    pub(crate) async fn link(&self, callsign: &str, module: Module) -> TestResult<Talker> {
        let target = LinkTarget {
            protocol: ClientProtocol::DExtra,
            endpoint: self.address.to_string().parse()?,
            callsign: callsign.parse()?,
            local_module: Module::B,
            reflector_module: module,
        };
        let header = DstarHeader::for_relay(
            target.routing("XRF000".parse()?),
            target.callsign.into(),
            Suffix::EMPTY,
        );
        let session = Connector::new().connect(&target).await?.session;
        Ok(Talker { session, header })
    }

    /// Switch the reflector off. It says nothing any more.
    pub(crate) fn switch_off(&self) {
        self.shutdown.shutdown();
    }
}

/// A station that is linked with a program of its own.
pub(crate) struct Talker {
    session: AsyncSession,
    pub(crate) header: DstarHeader,
}

impl Talker {
    /// Say these frames, one after the other.
    pub(crate) async fn talk(&mut self, frames: &[VoiceFrame]) -> TestResult {
        let stream = fresh_stream_id();
        self.session.send_header(self.header, stream).await?;
        let mut number = FrameSequence::ZERO;
        for frame in frames {
            self.session.send_voice(stream, number, *frame).await?;
            number = number.next();
        }
        Ok(self.session.send_eot(stream, number).await?)
    }

    /// The header and the frames of the next call that comes from the reflector.
    pub(crate) async fn hears(&mut self) -> TestResult<(DstarHeader, Vec<VoiceFrame>)> {
        let call = async {
            let mut begun = Err("no header");
            let mut frames = Vec::new();
            loop {
                match self.session.next_event().await.ok_or("no link")? {
                    Event::VoiceStart { header, .. } => begun = Ok(header),
                    Event::VoiceFrame { frame, .. } => frames.push(frame),
                    Event::VoiceEnd { .. } => return Ok((begun?, frames)),
                    _ => {}
                }
            }
        };
        timeout(PATIENCE, call).await?
    }
}

/// So many frames with their numbers in the voice, and without a text.
pub(crate) fn speech(count: u8) -> Vec<VoiceFrame> {
    let mut frames = Vec::new();
    let mut number = FrameSequence::ZERO;
    for voice in 0..count {
        frames.push(VoiceFrame {
            ambe: [voice; 9],
            slow_data: filler(number),
        });
        number = number.next();
    }
    frames
}
