//! The settings of a reflector need a callsign: without one they do not
//! compile.
//!
//! Each program in `tests/compile_fail/` leaves a setting out, and the error of
//! the compiler stands beside it in a `.stderr` file.

use checked_newtype as _;
use cli_console as _;
use dstar_gateway_core as _;
use dstar_gateway_server as _;
use thiserror as _;
use tokio as _;
use tracing as _;
use tracing_subscriber as _;

#[test]
fn settings_without_a_callsign_do_not_compile() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/compile_fail/*.rs");
}
