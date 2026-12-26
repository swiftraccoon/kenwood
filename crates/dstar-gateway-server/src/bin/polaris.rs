// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! A `DExtra` reflector for tests. Everybody may link and talk.
//!
//! ```text
//! cargo run -p dstar-gateway-server --bin polaris
//! ```
//!
//! It runs until Ctrl-C. The README of `dstar-gateway-server` lists the
//! variables of the environment that change its settings.

#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::env;

use cli_console::logging::Logging;
use cli_console::{Exit, finish};
use dstar_gateway_core::types::{Module, ProtocolKind};
use dstar_gateway_server::{AllowAllAuthorizer, Reflector, ReflectorConfig, ReflectorError};

// Dependencies that this program does not use.
use checked_newtype as _;
#[cfg(test)]
use tracing_subscriber as _;
#[cfg(test)]
use trybuild as _;

/// What goes to the log without `RUST_LOG`: the levels from `debug` on for the
/// D-STAR crates, and from `info` on for others.
const DEFAULT_FILTER: &str = "dstar_gateway=debug,dstar_gateway_server=debug,polaris=debug,info";

/// What went wrong while the reflector ran.
#[derive(Debug, thiserror::Error)]
enum RunError {
    #[error("reflector failed: {0}")]
    Reflector(#[source] ReflectorError),
    #[error("Ctrl-C handler failed: {0}")]
    Signal(#[source] std::io::Error),
    #[error("Ctrl-C handler failed ({signal}); reflector shutdown failed ({reflector})")]
    SignalAndReflector {
        signal: std::io::Error,
        reflector: ReflectorError,
    },
}

fn environment_value(name: &str, fallback: &str) -> Result<String, String> {
    match env::var(name) {
        Ok(value) => Ok(value),
        Err(env::VarError::NotPresent) => Ok(fallback.to_owned()),
        Err(error) => Err(format!("{name}: {error}")),
    }
}

fn main() -> Exit {
    finish(run())
}

#[tokio::main]
async fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let _log = Logging::on_stderr(DEFAULT_FILTER).start("polaris");

    let bind_str = environment_value("POLARIS_BIND", "0.0.0.0:30001")?;
    let callsign_str = environment_value("POLARIS_CALLSIGN", "POLARIS")?;
    let modules_str = environment_value("POLARIS_MODULES", "ABCD")?;

    let modules: Vec<Module> = modules_str
        .chars()
        .map(Module::try_from)
        .collect::<Result<_, _>>()
        .map_err(|error| format!("POLARIS_MODULES: {error}"))?;
    let callsign = callsign_str
        .parse()
        .map_err(|error| format!("POLARIS_CALLSIGN: {error}"))?;
    let bind = bind_str
        .parse()
        .map_err(|error| format!("POLARIS_BIND: {error}"))?;

    let config = ReflectorConfig::builder()
        .callsign(callsign)
        .modules(modules)
        .bind(bind)
        .disable(ProtocolKind::DPlus)
        .disable(ProtocolKind::Dcs)
        .max_clients_per_module(50)
        .build()
        // The other settings are fixed and fit.
        .map_err(|error| format!("POLARIS_MODULES: {error}"))?;

    tracing::info!(
        callsign = %callsign_str,
        bind = %bind_str,
        modules = %modules_str,
        "POLARIS reflector starting"
    );

    let reflector = Reflector::new(config, AllowAllAuthorizer);
    let shutdown = reflector.shutdown_handle();
    let run = reflector.run();
    tokio::pin!(run);
    tokio::select! {
        result = &mut run => result.map_err(RunError::Reflector)?,
        signal = tokio::signal::ctrl_c() => {
            shutdown.shutdown();
            match (signal, run.await) {
                (Ok(()), Ok(())) => {}
                (Ok(()), Err(error)) => return Err(RunError::Reflector(error).into()),
                (Err(error), Ok(())) => return Err(RunError::Signal(error).into()),
                (Err(signal), Err(reflector)) => return Err(RunError::SignalAndReflector { signal, reflector }.into()),
            }
        }
    }

    Ok(())
}
