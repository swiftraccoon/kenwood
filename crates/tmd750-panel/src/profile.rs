//! The login profile script that starts the panel program.
//!
//! `systemd` starts a login shell for root on the serial port `ttySTM0`,
//! without a password. In every login shell `/etc/profile` runs
//! [`HEAD_PROFILE`], and that starts `ex5240-Head_main` in the background. This
//! is how the panel program starts when the radio is turned on. An interactive
//! SSH login therefore starts a second instance, unless the script checks for a
//! running one.
//!
//! Firmware 1.02 and 1.03 have the same script.

use crate::Error;

/// The login profile script that starts `ex5240-Head_main`.
pub const HEAD_PROFILE: &str = "/etc/profile.d/ex5240-head.sh";

/// The launch line in the factory profile script.
const HEAD_LAUNCH: &str = "/usr/bin/ex5240-Head_main -diSTM0 &";

/// The guard line that prevents a second panel program.
const HEAD_GUARD: &str = "if ! ps -ef | grep -q \"[e]x5240-Head_main\"; then";

/// Whether the script already contains the panel program guard.
#[must_use]
pub fn is_head_guarded(script: &str) -> bool {
    script.lines().any(|line| line.trim() == HEAD_GUARD)
}

/// Wrap the `ex5240-Head_main` launch in a check for a running instance.
///
/// The script is returned unchanged when it already contains the guard. The
/// launch line is replaced with a guarded block that keeps its indentation and
/// line ending. Every other line is preserved.
///
/// # Errors
///
/// Returns [`Error::Missing`] when the script has neither the guard nor the
/// launch line.
pub fn guard_head_launch(script: &str) -> Result<String, Error> {
    if is_head_guarded(script) {
        return Ok(script.to_owned());
    }
    let mut guarded = String::with_capacity(script.len() + 128);
    let mut found = false;
    for line in script.split_inclusive('\n') {
        let (content, ending) = split_line_ending(line);
        if !found && content.trim() == HEAD_LAUNCH {
            let indent = &content[..content.len() - content.trim_start().len()];
            let separator = if ending.is_empty() { "\n" } else { ending };
            guarded.push_str(indent);
            guarded.push_str(HEAD_GUARD);
            guarded.push_str(separator);
            guarded.push_str(indent);
            guarded.push_str("    ");
            guarded.push_str(HEAD_LAUNCH);
            guarded.push_str(separator);
            guarded.push_str(indent);
            guarded.push_str("fi");
            guarded.push_str(ending);
            found = true;
        } else {
            guarded.push_str(line);
        }
    }
    if !found {
        return Err(Error::Missing {
            field: "ex5240-Head_main launch line",
        });
    }
    Ok(guarded)
}

/// Split a line into its content and its line ending (`\n`, `\r\n`, or
/// empty).
fn split_line_ending(line: &str) -> (&str, &str) {
    line.strip_suffix('\n').map_or((line, ""), |rest| {
        rest.strip_suffix('\r')
            .map_or((rest, "\n"), |rest| (rest, "\r\n"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const FACTORY: &str = "\
#APL起動
#バックグランド起動を通常
/usr/bin/ex5240-Head_main -diSTM0 &
";

    const GUARDED: &str = "\
#APL起動
#バックグランド起動を通常
if ! ps -ef | grep -q \"[e]x5240-Head_main\"; then
    /usr/bin/ex5240-Head_main -diSTM0 &
fi
";

    #[test]
    fn wraps_the_factory_launch() -> TestResult {
        let guarded = guard_head_launch(FACTORY)?;
        assert_eq!(guarded, GUARDED, "the factory launch is guarded");
        assert!(is_head_guarded(&guarded), "the guard is detected");
        Ok(())
    }

    #[test]
    fn leaves_a_guarded_script_unchanged() -> TestResult {
        let once = guard_head_launch(FACTORY)?;
        let twice = guard_head_launch(&once)?;
        assert_eq!(twice, once, "guarding again changes nothing");
        Ok(())
    }

    #[test]
    fn preserves_crlf_line_endings() -> TestResult {
        let script = "#APL\r\n/usr/bin/ex5240-Head_main -diSTM0 &\r\n";
        let guarded = guard_head_launch(script)?;
        assert_eq!(
            guarded,
            "#APL\r\nif ! ps -ef | grep -q \"[e]x5240-Head_main\"; then\r\n    /usr/bin/ex5240-Head_main -diSTM0 &\r\nfi\r\n",
            "CRLF line endings are preserved"
        );
        Ok(())
    }

    #[test]
    fn preserves_indentation() -> TestResult {
        let script = "    /usr/bin/ex5240-Head_main -diSTM0 &\n";
        let guarded = guard_head_launch(script)?;
        assert_eq!(
            guarded,
            "    if ! ps -ef | grep -q \"[e]x5240-Head_main\"; then\n        /usr/bin/ex5240-Head_main -diSTM0 &\n    fi\n",
            "indentation is preserved"
        );
        Ok(())
    }

    #[test]
    fn handles_a_launch_without_a_final_newline() -> TestResult {
        let script = "/usr/bin/ex5240-Head_main -diSTM0 &";
        let guarded = guard_head_launch(script)?;
        assert_eq!(
            guarded,
            "if ! ps -ef | grep -q \"[e]x5240-Head_main\"; then\n    /usr/bin/ex5240-Head_main -diSTM0 &\nfi",
            "the block is separated and the final newline is preserved"
        );
        Ok(())
    }

    #[test]
    fn rejects_a_script_without_the_launch() {
        let result = guard_head_launch("#!/bin/sh\n");
        assert!(
            matches!(result, Err(Error::Missing { field }) if field == "ex5240-Head_main launch line"),
            "a missing launch line is reported"
        );
        assert!(!is_head_guarded("#!/bin/sh\n"), "the guard is absent");
    }
}
