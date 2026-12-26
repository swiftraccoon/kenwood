//! `AsyncSession::spawn` does not take a session whose reflector has not
//! answered yet.

use std::sync::Arc;
use std::time::Instant;

use dstar_gateway::tokio_shell::AsyncSession;
use dstar_gateway_core::session::client::{Configured, DExtra, Session};
use dstar_gateway_core::types::Module;
use tokio::net::UdpSocket;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let session: Session<DExtra, Configured> = Session::<DExtra, Configured>::builder()
        .callsign("W1AW".parse()?)
        .local_module(Module::B)
        .reflector_module(Module::C)
        .peer("127.0.0.1:30001".parse()?)
        .build();

    let connecting = session.connect(Instant::now())?;

    let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await?);
    let _ = AsyncSession::spawn(connecting, socket);
    Ok(())
}
