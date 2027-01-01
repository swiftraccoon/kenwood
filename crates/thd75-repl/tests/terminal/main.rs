//! After the program has ended, the terminal is as it was before.
//!
//! The tests run sessions with a scripted radio (`--mock-radio`, which needs
//! the feature `testing`) in pseudo-terminals, which are not on any screen.
//! Windows has none of this kind.

#[cfg(unix)]
mod prompt;
#[cfg(unix)]
#[path = "../../../thd75-tui/tests/terminal/pseudo_terminal.rs"]
mod pseudo_terminal;

// The program and its other tests use these packages.
#[cfg(not(unix))]
use cli_console as _;
use {
    aprs as _, aprs_is as _, aprs_station as _, ax25_codec as _, clap as _,
    dstar_gateway_core as _, durable_file as _, kenwood_schema as _, kenwood_thd75 as _,
    kenwood_transport as _, kiss_link as _, kiss_tnc as _, mmdvm as _, mmdvm_core as _,
    nmea_codec as _, proptest as _, time as _, tokio as _, tracing as _,
};
