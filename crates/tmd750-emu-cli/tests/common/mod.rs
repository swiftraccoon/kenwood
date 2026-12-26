//! Runs the program without the variables of the person who runs the tests.

use std::error::Error;
use std::process::{Command, Output};

/// The program in a process with an empty environment.
pub(super) fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tmd750-emu-cli"));
    let _clean = command.env_clear();
    // Without this, a program built for a coverage report writes its counts to
    // the working directory, which some tests expect to be empty.
    if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
        let _profile = command.env("LLVM_PROFILE_FILE", profile);
    }
    command
}

/// The exit code, the standard output and the standard error of a process.
pub(super) fn finish(output: Output) -> Result<(Option<i32>, String, String), Box<dyn Error>> {
    let code = output.status.code();
    let stdout = String::from_utf8(output.stdout)?;
    let stderr = String::from_utf8(output.stderr)?;
    Ok((code, stdout, stderr))
}
