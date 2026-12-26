//! A `DExtra` reflector that writes its log as JSON, one object per line.
//!
//! `RUST_LOG` selects what is logged; without it, everything from the level
//! `info` on. A program that does the same needs the feature `json` of
//! `tracing-subscriber`.
//!
//! ```text
//! RUST_LOG=info,dstar_gateway_server=debug \
//!     cargo run -p dstar-gateway-server --example json_log -- 127.0.0.1:30001
//! ```

use std::env;
use std::error::Error;

use dstar_gateway_core::{Module, ProtocolKind};
use dstar_gateway_server::{AllowAllAuthorizer, Reflector, ReflectorConfig};
use tracing_subscriber::EnvFilter;

// Dependencies that this example does not use.
use checked_newtype as _;
use cli_console as _;
use thiserror as _;
use trybuild as _;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(filter)
        .init();
    let address = env::args().nth(1).ok_or("argument: ADDRESS:PORT")?;
    let config = ReflectorConfig::builder()
        .callsign("XRF000".parse()?)
        .modules([Module::A, Module::B, Module::C])
        .bind(address.parse()?)
        .disable(ProtocolKind::DPlus)
        .disable(ProtocolKind::Dcs)
        .build()?;
    tracing::info!(address, "reflector starts");
    Reflector::new(config, AllowAllAuthorizer).run().await?;
    Ok(())
}
