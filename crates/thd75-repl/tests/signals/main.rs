//! What Ctrl-C and the other signals do to a session with a scripted radio
//! (`--mock-radio`, which needs the feature `testing`).
//!
//! The tests run the program on Unix. Windows has no SIGTERM.

#[cfg(unix)]
mod session;

// The program and its other tests use these packages.
#[cfg(unix)]
use rustix as _;
use {
    aprs as _, aprs_is as _, aprs_station as _, ax25_codec as _, clap as _, cli_console as _,
    dstar_gateway_core as _, durable_file as _, kenwood_schema as _, kenwood_thd75 as _,
    kenwood_transport as _, kiss_link as _, kiss_tnc as _, mmdvm as _, mmdvm_core as _,
    nmea_codec as _, proptest as _, time as _, tokio as _, tracing as _,
};
