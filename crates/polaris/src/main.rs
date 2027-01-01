// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

#![doc = include_str!("../README.md")]
#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::net::SocketAddr;

use clap::Parser;
use cli_console::Exit;
use cli_console::logging::Logging;
use cli_console::signals::EndSignals;
use dstar_gateway_core::types::{Module, ProtocolKind, RoutingCallsign};
use dstar_gateway_server::{AllowAllAuthorizer, Reflector, ReflectorConfig};

/// End of the program. `main` prints the error.
type CommandResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// What goes to the log without `RUST_LOG`: from the D-STAR crates also the
/// datagrams that have no effect.
const DEFAULT_FILTER: &str = "dstar_gateway=debug,info";

/// The text of `--help` before the options.
const LONG_ABOUT: &str = "\
D-STAR reflector for tests

Stations link to one of its modules by DExtra and hear each other. Everybody may
link and talk.

It runs until Ctrl-C or SIGTERM. The log on stderr says at which address it
takes links, who links and who talks. A filter in the environment variable
RUST_LOG, such as warn, selects other lines. The exit code is 0 after Ctrl-C and
SIGTERM, 1 after a failure and 2 for a wrong command line.";

/// The text of `-h` and `--help` after the options.
const AFTER_HELP: &str = "\
Without --bind, only programs on this computer can link. For links from the
network, use --bind 0.0.0.0:30001.";

/// The arguments of the program.
#[derive(Debug, Parser)]
#[command(version, about, long_about = LONG_ABOUT, after_help = AFTER_HELP)]
struct Arguments {
    /// Take links at this address and UDP port.
    #[arg(long, value_name = "ADDRESS:PORT", default_value = "127.0.0.1:30001")]
    bind: SocketAddr,
    /// Give the reflector this callsign of up to seven characters.
    #[arg(long, value_name = "CALLSIGN", default_value = "POLARIS")]
    callsign: RoutingCallsign,
    /// Offer these modules, letters from A to Z.
    #[arg(
        long,
        value_name = "LETTER,...",
        value_delimiter = ',',
        default_value = "A,B,C,D"
    )]
    modules: Vec<Module>,
}

fn main() -> Exit {
    cli_console::run(run)
}

#[tokio::main]
async fn run(arguments: Arguments) -> CommandResult {
    let _log = Logging::on_stderr(DEFAULT_FILTER).start(env!("CARGO_PKG_NAME"));
    let config = ReflectorConfig::builder()
        .callsign(arguments.callsign)
        .modules(arguments.modules)
        .bind(arguments.bind)
        .disable(ProtocolKind::DPlus)
        .disable(ProtocolKind::Dcs)
        .build()?;
    let mut signals = EndSignals::new()?;
    let reflector = Reflector::new(config, AllowAllAuthorizer);
    let shutdown = reflector.shutdown_handle();
    let running = reflector.run();
    tokio::pin!(running);
    tokio::select! {
        ended = &mut running => return Ok(ended?),
        signal = signals.recv() => tracing::info!(%signal, "stopping"),
    }
    shutdown.shutdown();
    Ok(running.await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readme_commands_parse() -> Result<(), String> {
        let readme = include_str!("../README.md");
        cli_console::testing::parse_commands::<Arguments>(readme).map(drop)
    }

    #[test]
    fn without_an_option_links_come_from_this_computer_only() -> CommandResult {
        let arguments = Arguments::try_parse_from(["polaris"])?;
        assert_eq!(arguments.bind, "127.0.0.1:30001".parse()?, "address");
        assert_eq!(arguments.callsign, "POLARIS".parse()?, "callsign");
        let modules = [Module::A, Module::B, Module::C, Module::D];
        assert_eq!(arguments.modules, modules, "modules");
        Ok(())
    }
}
