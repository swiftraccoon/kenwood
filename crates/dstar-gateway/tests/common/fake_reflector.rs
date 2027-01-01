//! A reflector on this computer that answers one station and records all that
//! it receives.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};

use dstar_gateway_core::types::ProtocolKind;
use tokio::net::UdpSocket;

/// Answers link requests, polls and unlinks with packets written by hand, so
/// that no encoder of the workspace checks itself.
#[derive(Debug)]
pub(crate) struct FakeReflector {
    socket: Arc<UdpSocket>,
    record: Arc<Mutex<Record>>,
}

#[derive(Debug, Default)]
struct Record {
    station: Option<SocketAddr>,
    datagrams: Vec<Vec<u8>>,
}

impl FakeReflector {
    /// Accept every link of `protocol`.
    pub(crate) async fn spawn(protocol: ProtocolKind) -> std::io::Result<Self> {
        Self::spawn_with(protocol, *b"OKRW").await
    }

    /// Refuse every `DPlus` link.
    pub(crate) async fn spawn_refusing() -> std::io::Result<Self> {
        Self::spawn_with(ProtocolKind::DPlus, *b"BUSY").await
    }

    async fn spawn_with(protocol: ProtocolKind, login: [u8; 4]) -> std::io::Result<Self> {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await?);
        let record = Arc::new(Mutex::new(Record::default()));
        let (receiver, log) = (Arc::clone(&socket), Arc::clone(&record));
        drop(tokio::spawn(async move {
            let mut buffer = [0; 2048];
            while let Ok((length, station)) = receiver.recv_from(&mut buffer).await {
                let datagram = buffer.get(..length).unwrap_or_default();
                {
                    let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
                    log.station = Some(station);
                    log.datagrams.push(datagram.to_vec());
                }
                if let Some(answer) = answer(protocol, login, datagram) {
                    drop(receiver.send_to(&answer, station).await);
                }
            }
        }));
        Ok(Self { socket, record })
    }

    /// Address of the reflector.
    pub(crate) fn address(&self) -> std::io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// Address of the station that sent the last datagram.
    pub(crate) fn station(&self) -> Option<SocketAddr> {
        self.record
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .station
    }

    /// Every datagram so far, in the order of arrival.
    pub(crate) fn received(&self) -> Vec<Vec<u8>> {
        self.record
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .datagrams
            .clone()
    }

    /// Send a datagram to the station.
    pub(crate) async fn send(&self, datagram: &[u8]) -> std::io::Result<()> {
        let station = self.station().ok_or(std::io::ErrorKind::NotConnected)?;
        let _length = self.socket.send_to(datagram, station).await?;
        Ok(())
    }
}

/// What a reflector of `protocol` answers. `login` is the word for a `DPlus`
/// login.
fn answer(protocol: ProtocolKind, login: [u8; 4], datagram: &[u8]) -> Option<Vec<u8>> {
    // DExtra and DCS repeat the station and the modules of a request.
    let reply = |word: &[u8; 4]| Some([datagram.get(..10)?, word].concat());
    match (protocol, datagram.len()) {
        // A DExtra unlink names no module.
        (ProtocolKind::DExtra, 11) if datagram.get(9) == Some(&b' ') => {
            Some(b"DISCONNECTED".to_vec())
        }
        (ProtocolKind::DExtra, 11) | (ProtocolKind::Dcs, 519) => reply(b"ACK\0"),
        (ProtocolKind::Dcs, 19) => reply(b"NAK\0"),
        (ProtocolKind::DPlus, 28) => Some([*b"\x08\xC0\x04\0", login].concat()),
        // Polls, and the first login packet and the unlink of DPlus.
        (ProtocolKind::DPlus, 3 | 5) | (ProtocolKind::DExtra, 9) | (ProtocolKind::Dcs, 17) => {
            Some(datagram.to_vec())
        }
        _ => None,
    }
}
