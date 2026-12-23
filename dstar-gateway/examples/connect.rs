//! Links to a module of a reflector and prints for one minute what happens
//! there.
//!
//! The arguments are your callsign, the name of the reflector, its address and
//! the module. The name tells the protocol: `REF` is `DPlus`, `XRF` and `XLX`
//! are `DExtra`, `DCS` is DCS.
//!
//! ```text
//! cargo run -p dstar-gateway --example connect -- N0CALL XRF000 127.0.0.1:30001 A
//! ```
//!
//! This address is that of the test reflector in this workspace, which runs
//! with `cargo run -p dstar-gateway-server --bin polaris`.

use std::env;
use std::error::Error;
use std::time::Duration;

use dstar_gateway::tokio_shell::Connector;

mod common;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt::init();
    let arguments: Vec<String> = env::args().skip(1).collect();
    let [callsign, reflector, endpoint, module] = arguments.as_slice() else {
        return Err("arguments: CALLSIGN REFLECTOR HOST:PORT MODULE".into());
    };
    let target = common::target(callsign, reflector, endpoint, module)?;

    let mut link = Connector::new().connect(&target).await?;
    println!("linked to {reflector} {module} at {}", link.peer);
    if let Some(Err(error)) = &link.login {
        println!("the login failed: {error}");
    }

    let end = tokio::time::Instant::now() + Duration::from_secs(60);
    while let Ok(Some(event)) = tokio::time::timeout_at(end, link.session.next_event()).await {
        println!("{event:?}");
    }
    link.session.disconnect().await?;
    Ok(())
}
