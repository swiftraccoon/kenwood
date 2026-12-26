//! How the `polaris` binary ends when it cannot start.

use std::process::Command;

use cli_console::Exit;
use cli_console::testing::final_error;

use checked_newtype as _;
use dstar_gateway_core as _;
use dstar_gateway_server as _;
use thiserror as _;
use tokio as _;
use tracing as _;
use tracing_subscriber as _;
use trybuild as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_wrong_setting_is_one_error_that_names_it() -> TestResult {
    for (name, value) in [
        ("POLARIS_BIND", "nowhere"),
        ("POLARIS_CALLSIGN", "TOOLONGCALL"),
        ("POLARIS_MODULES", "A1"),
        ("POLARIS_MODULES", ""),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_polaris"))
            .env_remove("RUST_LOG")
            .env(name, value)
            .output()?;
        let error = final_error(&output, Exit::Failure)?;
        assert!(error.starts_with(&format!("{name}: ")), "{error}");
        assert_eq!(error.lines().count(), 1, "{error}");
    }
    Ok(())
}
