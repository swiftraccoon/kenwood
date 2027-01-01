//! Writes the packets of a `DExtra` reflector to a new file for one minute.
//!
//! Each record is a length of four bytes, most significant first, and the
//! packet. The example drives the session of `dstar-gateway-core` itself, so it
//! also shows what [`AsyncSession`] does for a program.
//!
//! ```text
//! cargo run -p dstar-gateway --example record_datagrams -- N0CALL 127.0.0.1:30001 A packets.bin
//! ```

use std::env;
use std::error::Error;
use std::fs::File;
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dstar_gateway::tokio_shell::{AsyncSession, drive_connecting};
use dstar_gateway_core::session::client::{Connected, DExtra, Session};
use dstar_gateway_core::session::{Driver as _, is_datagram_error};
use dstar_gateway_core::types::Module;
use tokio::net::UdpSocket;
use tokio::time::timeout_at;

// Dependencies that this example does not use.
use aprs as _;
use pcap_parser as _;
#[cfg(feature = "insecure-plaintext-xlx-directory")]
use reqwest as _;
use thiserror as _;
use tracing as _;
use trybuild as _;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt::init();
    let arguments: Vec<String> = env::args().skip(1).collect();
    let [callsign, endpoint, module, path] = arguments.as_slice() else {
        return Err("arguments: CALLSIGN HOST:PORT MODULE NEW-FILE".into());
    };
    let peer = tokio::net::lookup_host(endpoint)
        .await?
        .next()
        .ok_or("the host name has no address")?;
    let mut file = File::create_new(path)?;
    let local = if peer.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = Arc::new(UdpSocket::bind(local).await?);
    let connecting = Session::<DExtra, _>::builder()
        .callsign(callsign.parse()?)
        .local_module(Module::B)
        .reflector_module(module.parse()?)
        .peer(peer)
        .build()
        .connect(Instant::now())?;
    let mut session = drive_connecting(connecting, &socket, Duration::from_secs(5)).await?;

    let recorded = record(&mut session, &socket, &mut file).await;
    let ended = AsyncSession::spawn(session, socket).disconnect().await;
    recorded?;
    Ok(ended?)
}

/// Drives the session for one minute and writes what arrives.
async fn record(
    session: &mut Session<DExtra, Connected>,
    socket: &UdpSocket,
    file: &mut impl Write,
) -> Result<(), Box<dyn Error>> {
    let end = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut buffer = [0; 2048];
    while tokio::time::Instant::now() < end {
        session.handle_timeout(Instant::now());
        while let Some(packet) = session.poll_transmit() {
            let _count = socket.send_to(&packet.payload, packet.dst).await?;
        }
        while let Some(event) = session.poll_event() {
            println!("{event:?}");
        }
        let wake = session
            .poll_timeout()
            .map_or(end, |due| tokio::time::Instant::from_std(due).min(end));
        match timeout_at(wake, socket.recv_from(&mut buffer)).await {
            Ok(Ok((length, source))) => {
                let packet = buffer.get(..length).ok_or("length of the packet")?;
                file.write_all(&u32::try_from(length)?.to_be_bytes())?;
                file.write_all(packet)?;
                session.handle_input(Instant::now(), source, packet)?;
            }
            Ok(Err(error)) if is_datagram_error(&error) => {}
            Ok(Err(error)) => return Err(error.into()),
            Err(_elapsed) => {}
        }
    }
    Ok(())
}
