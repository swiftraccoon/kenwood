//! The program as its users run it.

use std::process::Command;

/// A run of the program with these arguments.
pub(super) fn program<'a>(arguments: impl IntoIterator<Item = &'a str>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mcp-d75-extract"));
    let _arguments = command.args(arguments);
    command
}
