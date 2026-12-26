//! Runs the program without the variables of the person who runs the tests.

use std::error::Error;
use std::process::Command;

use cli_console::Exit;
use cli_console::testing::final_error;

/// The program in a process with an empty environment.
pub(super) fn program() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tmd750-fw-cli"));
    let _clean = command.env_clear();
    // Without this, a program built for a coverage report writes its counts to
    // the working directory.
    if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
        let _profile = command.env("LLVM_PROFILE_FILE", profile);
    }
    command
}

/// What a command prints that ends without an error.
pub(super) fn printed(command: &mut Command) -> Result<String, Box<dyn Error>> {
    let output = command.output()?;
    if output.status.success() && output.stderr.is_empty() {
        Ok(String::from_utf8(output.stdout)?)
    } else {
        Err(format!("expected success: {output:?}").into())
    }
}

/// The error of a command that prints nothing else and ends with code 1.
pub(super) fn failure(command: &mut Command) -> Result<String, Box<dyn Error>> {
    Ok(final_error(&command.output()?, Exit::Failure)?)
}
