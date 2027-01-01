//! What a running endpoint tells about its stations: to the log, and to the
//! program.

use dstar_gateway_core::session::server::ServerEvent;
use dstar_gateway_core::types::ProtocolKind;
use tokio::sync::broadcast;

/// Something that happened at a [`Reflector`](crate::Reflector).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflectorEvent {
    /// Protocol of the station. Two stations with different protocols can have
    /// the same address.
    pub protocol: ProtocolKind,
    /// What happened.
    pub event: ServerEvent,
}

/// Logs the events of an endpoint, and passes them on to a program that wants
/// them.
pub(crate) fn report(
    protocol: ProtocolKind,
    events: Vec<ServerEvent>,
    program: Option<&broadcast::Sender<ReflectorEvent>>,
) {
    for event in events {
        let event = ReflectorEvent { protocol, event };
        event.log();
        if let Some(program) = program {
            // Fails if the program does not listen.
            drop(program.send(event));
        }
    }
}

impl ReflectorEvent {
    /// Writes a line to the log.
    ///
    /// Frames and dropped voice get none: a station sends 50 of them in a
    /// second.
    fn log(&self) {
        let protocol = self.protocol;
        match &self.event {
            ServerEvent::ClientLinked {
                peer,
                callsign,
                module,
            } => tracing::info!(%protocol, %callsign, %module, %peer, "linked"),
            ServerEvent::ClientUnlinked {
                peer,
                callsign,
                module,
                reason,
            } => tracing::info!(%protocol, %callsign, %module, %peer, %reason, "unlinked"),
            ServerEvent::ClientRejected {
                peer,
                callsign,
                module,
                reason,
            } => tracing::info!(
                %protocol,
                callsign = callsign.map(tracing::field::display),
                module = module.map(tracing::field::display),
                %peer,
                %reason,
                "refused a link"
            ),
            ServerEvent::ClientStreamStarted {
                peer,
                module,
                stream_id,
                header,
            } => tracing::info!(
                %protocol,
                callsign = %header.my_call,
                %module,
                %peer,
                %stream_id,
                "transmission begins"
            ),
            ServerEvent::ClientStreamEnded {
                peer,
                module,
                stream_id,
                reason,
            } => tracing::info!(
                %protocol,
                %module,
                %peer,
                %stream_id,
                %reason,
                "transmission ends"
            ),
            ServerEvent::ClientStreamUnheard {
                peer,
                module,
                stream_id,
                header,
            } => tracing::info!(
                %protocol,
                callsign = %header.my_call,
                %module,
                %peer,
                %stream_id,
                "transmission is not heard: another station has the module"
            ),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dstar_gateway_core::header::{DstarHeader, HeaderFlags};
    use dstar_gateway_core::session::client::VoiceEndReason;
    use dstar_gateway_core::session::server::{RejectReason, UnlinkReason};
    use dstar_gateway_core::types::{Callsign, Module, StreamId, Suffix};
    use dstar_gateway_core::voice::VoiceFrame;
    use std::io;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::sync::{Arc, Mutex, PoisonError};

    const PEER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 40001);
    const STREAM: StreamId = const { StreamId::new(0x1234).unwrap() };
    const STATION: Callsign = Callsign::from_wire_bytes(*b"W1AW    ");
    const HEADER: DstarHeader = DstarHeader {
        flags: HeaderFlags::NONE,
        rpt2: Callsign::from_wire_bytes(*b"XRF000 G"),
        rpt1: Callsign::from_wire_bytes(*b"XRF000 C"),
        ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
        my_call: Callsign::from_wire_bytes(*b"N0CALL  "),
        my_suffix: Suffix::EMPTY,
    };

    /// Memory for a log. A copy writes to the same memory.
    #[derive(Debug, Clone, Default)]
    struct Memory(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Memory {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let mut written = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            written.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// What the log gets for an event at the level `info`.
    fn logged(event: ServerEvent) -> Result<String, std::string::FromUtf8Error> {
        let memory = Memory::default();
        let log = memory.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || log.clone())
            .with_ansi(false)
            .with_target(false)
            .without_time()
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            report(ProtocolKind::DExtra, vec![event], None);
        });
        let written = memory.0.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8(written.clone())
    }

    #[test]
    fn the_log_says_who_links_and_talks_and_why_that_ends() -> Result<(), std::string::FromUtf8Error>
    {
        let (peer, module, stream_id) = (PEER, Module::C, STREAM);
        for (event, line) in [
            (
                ServerEvent::ClientLinked {
                    peer,
                    callsign: STATION,
                    module,
                },
                "linked protocol=DExtra callsign=W1AW module=C peer=127.0.0.1:40001",
            ),
            (
                ServerEvent::ClientUnlinked {
                    peer,
                    callsign: STATION,
                    module,
                    reason: UnlinkReason::Silent,
                },
                "unlinked protocol=DExtra callsign=W1AW module=C peer=127.0.0.1:40001 \
                 reason=nothing came from the station for too long",
            ),
            (
                ServerEvent::ClientRejected {
                    peer,
                    callsign: Some(STATION),
                    module: Some(module),
                    reason: RejectReason::MaxClients,
                },
                "refused a link protocol=DExtra callsign=W1AW module=C peer=127.0.0.1:40001 \
                 reason=the module is full",
            ),
            (
                ServerEvent::ClientRejected {
                    peer,
                    callsign: None,
                    module: None,
                    reason: RejectReason::Busy,
                },
                "refused a link protocol=DExtra peer=127.0.0.1:40001 \
                 reason=the reflector is full",
            ),
            (
                ServerEvent::ClientStreamStarted {
                    peer,
                    module,
                    stream_id,
                    header: HEADER,
                },
                "transmission begins protocol=DExtra callsign=N0CALL module=C \
                 peer=127.0.0.1:40001 stream_id=0x1234",
            ),
            (
                ServerEvent::ClientStreamEnded {
                    peer,
                    module,
                    stream_id,
                    reason: VoiceEndReason::Inactivity,
                },
                "transmission ends protocol=DExtra module=C peer=127.0.0.1:40001 \
                 stream_id=0x1234 reason=its frames stopped coming",
            ),
            (
                ServerEvent::ClientStreamUnheard {
                    peer,
                    module,
                    stream_id,
                    header: HEADER,
                },
                "transmission is not heard: another station has the module protocol=DExtra \
                 callsign=N0CALL module=C peer=127.0.0.1:40001 stream_id=0x1234",
            ),
        ] {
            assert_eq!(logged(event)?, format!(" INFO {line}\n"), "log");
        }
        Ok(())
    }

    #[test]
    fn there_is_no_line_for_a_single_datagram() -> Result<(), std::string::FromUtf8Error> {
        for event in [
            ServerEvent::ClientStreamFrame {
                peer: PEER,
                module: Module::C,
                stream_id: STREAM,
                seq: 0,
                frame: VoiceFrame::silence(),
            },
            ServerEvent::VoiceFromReadOnlyDropped {
                peer: PEER,
                stream_id: STREAM,
            },
        ] {
            assert_eq!(logged(event)?, "", "log");
        }
        Ok(())
    }
}
