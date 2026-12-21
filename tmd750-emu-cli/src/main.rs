#![doc = include_str!("../README.md")]
#![deny(clippy::print_stdout, clippy::print_stderr)]

#[cfg(test)]
use tempfile as _;
#[cfg(all(test, not(feature = "unicorn")))]
use {kenwood_transport as _, tmd750_fw as _, tokio as _};

mod cli;
#[cfg(feature = "unicorn")]
mod firmware;
#[cfg(feature = "unicorn")]
mod mcu_run;
#[cfg(feature = "unicorn")]
mod radio;

fn main() -> cli_console::Exit {
    cli_console::run(cli::execute)
}
