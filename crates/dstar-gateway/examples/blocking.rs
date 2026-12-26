//! Links to a `DExtra` reflector without a tokio runtime and prints for half a
//! minute what happens there.
//!
//! ```text
//! cargo run -p dstar-gateway --features blocking --example blocking -- N0CALL 127.0.0.1:30001 A
//! ```

use std::env;
use std::error::Error;
use std::net::{ToSocketAddrs as _, UdpSocket};
use std::time::{Duration, Instant};

use dstar_gateway::blocking_shell::{BlockingSession, drive_connecting};
use dstar_gateway_core::session::client::{DExtra, Session};
use dstar_gateway_core::types::Module;

// Dependencies that this example does not use.
use aprs as _;
use pcap_parser as _;
#[cfg(feature = "insecure-plaintext-xlx-directory")]
use reqwest as _;
use thiserror as _;
use tokio as _;
use tracing as _;
use trybuild as _;

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt::init();
    let arguments: Vec<String> = env::args().skip(1).collect();
    let [callsign, endpoint, module] = arguments.as_slice() else {
        return Err("arguments: CALLSIGN HOST:PORT MODULE".into());
    };
    let peer = endpoint
        .to_socket_addrs()?
        .next()
        .ok_or("the host name has no address")?;
    let local = if peer.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(local)?;
    let connecting = Session::<DExtra, _>::builder()
        .callsign(callsign.parse()?)
        .local_module(Module::B)
        .reflector_module(module.parse()?)
        .peer(peer)
        .build()
        .connect(Instant::now())?;
    let connected = drive_connecting(connecting, &socket, Duration::from_secs(5))?;

    let mut session = BlockingSession::new(connected, socket)?;
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end && !session.is_closed() {
        // `None` after 100 ms without an event.
        if let Some(event) = session.run_until_event()? {
            println!("{event:?}");
        }
    }
    session.disconnect()?;
    Ok(())
}
