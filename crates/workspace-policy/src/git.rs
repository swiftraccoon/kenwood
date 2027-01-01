//! Questions to Git.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

use crate::PolicyResult;

/// Run Git in `root` and return what it prints.
///
/// Settings of the user do not change the form of the answer.
///
/// # Errors
///
/// Returns what Git says when it fails.
pub(crate) fn run<A: AsRef<OsStr>>(
    root: &Path,
    arguments: impl IntoIterator<Item = A>,
) -> PolicyResult<Vec<u8>> {
    let output = Command::new("git")
        .args(["--no-pager", "--literal-pathspecs"])
        .args(["-c", "core.quotePath=false", "-c", "color.ui=false"])
        .args(arguments)
        .current_dir(root)
        .output()
        .map_err(|error| format!("git does not start: {error}"))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if said.is_empty() {
        return Err(format!("git failed with {}", output.status).into());
    }
    Err(said.into())
}

/// Like [`run`], for an answer that is text. What is not UTF-8 in it becomes
/// U+FFFD.
pub(crate) fn text<A: AsRef<OsStr>>(
    root: &Path,
    arguments: impl IntoIterator<Item = A>,
) -> PolicyResult<String> {
    Ok(String::from_utf8_lossy(&run(root, arguments)?).into_owned())
}
