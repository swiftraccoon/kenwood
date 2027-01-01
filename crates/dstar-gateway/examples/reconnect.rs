//! Keeps a link up: after a failure or a dropped link it waits and links again.
//!
//! The wait begins at one second and doubles with every failure, up to one
//! minute. A link that came about resets it. Stop the example with Ctrl-C.
//!
//! ```text
//! cargo run -p dstar-gateway --example reconnect -- N0CALL XRF000 127.0.0.1:30001 A
//! ```

use std::env;
use std::error::Error;
use std::time::Duration;

use dstar_gateway::tokio_shell::Connector;

mod common;

const SHORTEST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(60);

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt::init();
    let arguments: Vec<String> = env::args().skip(1).collect();
    let [callsign, reflector, endpoint, module] = arguments.as_slice() else {
        return Err("arguments: CALLSIGN REFLECTOR HOST:PORT MODULE".into());
    };
    let target = common::target(callsign, reflector, endpoint, module)?;

    let connector = Connector::new();
    let mut wait = SHORTEST_WAIT;
    loop {
        match connector.connect(&target).await {
            Ok(mut link) => {
                println!("linked to {reflector} {module} at {}", link.peer);
                wait = SHORTEST_WAIT;
                while let Some(event) = link.session.next_event().await {
                    println!("{event:?}");
                }
                if let Err(error) = link.session.join().await {
                    println!("the socket failed: {error}");
                }
            }
            Err(error) => println!("no link: {error}"),
        }
        println!("next attempt in {wait:?}");
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(LONGEST_WAIT);
    }
}
