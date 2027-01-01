//! The login profile script that starts the panel program.
//!
//! `systemd` starts a login shell for root on the serial port `ttySTM0`,
//! without a password. In every login shell `/etc/profile` sources
//! [`HEAD_PROFILE`]. That script makes the system partition writable, prepares
//! some directories, makes the partition read-only again, and starts
//! `ex5240-Head_main` in the background. This is how the panel program starts
//! when the panel boots.
//!
//! An interactive SSH login has a login shell, too. It does all of that once
//! more, beside the program that runs already or after it has ended.
//! [`guard_head_profile`] prevents both. A command that is given to `ssh` runs
//! without a login shell.
//!
//! A program that starts after another one has ended takes a new boot
//! [`snapshot`](crate::snapshot) of the panel in use. From then on the panel
//! forgets at each start what it has stored in `/etc` since the one before.
//! This was tried with firmware 1.03 in an emulator, not on a radio.
//!
//! Firmware 1.02 and 1.03 have the same script.

use crate::Error;

/// The login profile script that starts `ex5240-Head_main`.
pub const HEAD_PROFILE: &str = "/etc/profile.d/ex5240-head.sh";

/// The launch line in the factory profile script.
const HEAD_LAUNCH: &str = "/usr/bin/ex5240-Head_main -diSTM0 &";

/// The line that ends the script once a panel program has started.
///
/// The first condition holds while the program runs. The second one holds from
/// the time at which it has mounted the partition with the changed files, also
/// after it has ended. It rests on two facts:
///
/// - Only the panel program mounts
///   [`MOUNT_POINT`](crate::overlay::MOUNT_POINT). When the panel boots,
///   nothing is mounted there, and the script runs.
/// - A script on that partition is seen in `/etc` only after that. So it never
///   has to start the program.
const HEAD_GUARD: &str = concat!(
    "if ps -ef | grep -q \"[e]x5240-Head_main\"",
    " || grep -q \" /mnt ext4 \" /proc/mounts",
    "; then return; fi",
);

/// The first line of a guard around the launch line alone. What comes before it
/// in the script still ran.
const LAUNCH_GUARD: &str = "if ! ps -ef | grep -q \"[e]x5240-Head_main\"; then";

/// Whether the script has the line of [`guard_head_profile`].
///
/// The same line with a carriage return behind it does not count: with it, a
/// shell refuses the whole script.
#[must_use]
pub fn is_head_guarded(script: &str) -> bool {
    let mut lines = script.split('\n');
    lines.any(|line| line.trim_matches([' ', '\t']) == HEAD_GUARD)
}

/// Let the script do nothing once a panel program has started.
///
/// One line comes in front of everything that the script does. It ends the
/// script while a panel program runs, and also after one has ended: the
/// partition with the changed files stays mounted then. When the panel boots,
/// neither is the case, and the script starts the program.
///
/// All other lines stay, except for a guard around the launch line alone, which
/// goes. A script that has the line already is returned as it is.
///
/// The line ends with a line feed alone, also in a script with CR LF. A shell
/// takes a carriage return for a part of the last word, `fi`, and then refuses
/// the whole script, so the panel would come up without its program.
///
/// # Errors
///
/// Returns [`Error::Missing`] when the script does not start the panel program.
pub fn guard_head_profile(script: &str) -> Result<String, Error> {
    if is_head_guarded(script) {
        return Ok(script.to_owned());
    }
    let unguarded = unguard_head_profile(script);
    let script = unguarded.as_deref().unwrap_or(script);
    if !script.lines().any(|line| line.trim() == HEAD_LAUNCH) {
        return Err(Error::Missing {
            field: "ex5240-Head_main launch line",
        });
    }
    let first_line = script.split_inclusive('\n').next().unwrap_or_default();
    let interpreter = if first_line.starts_with("#!") {
        first_line
    } else {
        ""
    };
    let rest = script.strip_prefix(interpreter).unwrap_or(script);
    Ok([interpreter, HEAD_GUARD, "\n", rest].concat())
}

/// Take the guard of [`guard_head_profile`] out of the script, and one around
/// the launch line alone. Every other line stays.
///
/// Returns `None` when the script has neither.
#[must_use]
pub fn unguard_head_profile(script: &str) -> Option<String> {
    let lines = script.split_inclusive('\n');
    let unguarded: String = lines.filter(|line| line.trim() != HEAD_GUARD).collect();
    let unguarded = without_launch_guard(&unguarded);
    (unguarded != script).then_some(unguarded)
}

/// The script with its launch line as the factory has it, if there is a guard
/// around that line alone.
fn without_launch_guard(script: &str) -> String {
    let lines: Vec<&str> = script.split_inclusive('\n').collect();
    let guarded = lines.windows(3).position(|block| {
        let block = block.iter().map(|line| line.trim());
        block.eq([LAUNCH_GUARD, HEAD_LAUNCH, "fi"])
    });
    let Some((before, [guard, _launch, end, after @ ..])) =
        guarded.and_then(|start| lines.split_at_checked(start))
    else {
        return script.to_owned();
    };
    let indent = guard.strip_suffix(guard.trim_start()).unwrap_or_default();
    let (before, after) = (before.concat(), after.concat());
    [&before, indent, HEAD_LAUNCH, line_ending(end), &after].concat()
}

/// How `line` ends: `\n`, `\r\n`, or not at all.
fn line_ending(line: &str) -> &str {
    line.strip_prefix(line.trim_end_matches(['\r', '\n']))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{MOUNT_POINT, PARTITION};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const FACTORY: &str = "\
#!/bin/sh

mount -o remount,rw /
mount -o remount,ro /

#APL起動
#バックグランド起動を通常
/usr/bin/ex5240-Head_main -diSTM0 &
";

    const GUARDED: &str = "\
#!/bin/sh
if ps -ef | grep -q \"[e]x5240-Head_main\" || grep -q \" /mnt ext4 \" /proc/mounts; then return; fi

mount -o remount,rw /
mount -o remount,ro /

#APL起動
#バックグランド起動を通常
/usr/bin/ex5240-Head_main -diSTM0 &
";

    /// With a guard around the launch line alone.
    const LAUNCH_GUARDED: &str = "\
#!/bin/sh

mount -o remount,rw /
mount -o remount,ro /

#APL起動
#バックグランド起動を通常
if ! ps -ef | grep -q \"[e]x5240-Head_main\"; then
    /usr/bin/ex5240-Head_main -diSTM0 &
fi
";

    #[test]
    fn nothing_of_the_script_runs_beside_the_program() -> TestResult {
        assert_eq!(guard_head_profile(FACTORY)?, GUARDED);
        assert!(is_head_guarded(GUARDED), "the guard is found");
        assert!(!is_head_guarded(FACTORY), "the factory has none");
        assert_eq!(guard_head_profile(GUARDED)?, GUARDED, "one is enough");
        Ok(())
    }

    #[test]
    fn a_login_beside_a_dead_panel_program_starts_no_other() -> TestResult {
        let guarded = guard_head_profile(FACTORY)?;
        let (_running, mounted) = guarded
            .split_once(" || ")
            .ok_or("only a running program ends the script")?;
        let (pattern, _script) = mounted
            .strip_prefix("grep -q \"")
            .and_then(|rest| rest.split_once("\" /proc/mounts; then return; fi\n"))
            .ok_or("the script does not look at the mounts")?;
        // No character of the pattern is special, so `grep` looks for the text.
        let after_the_program = format!("{PARTITION} {MOUNT_POINT} ext4 rw,relatime 0 0\n");
        assert!(after_the_program.contains(pattern), "{pattern:?}");
        let before_it = "/dev/root / ext4 ro,relatime 0 0\n";
        assert!(!before_it.contains(pattern), "a start needs the script");
        Ok(())
    }

    #[test]
    fn a_guard_around_the_launch_alone_is_replaced() -> TestResult {
        assert!(!is_head_guarded(LAUNCH_GUARDED), "the mounts still run");
        assert_eq!(guard_head_profile(LAUNCH_GUARDED)?, GUARDED);
        Ok(())
    }

    #[test]
    fn a_guard_can_be_taken_out_again() {
        for guarded in [GUARDED, LAUNCH_GUARDED] {
            let factory = unguard_head_profile(guarded);
            assert_eq!(factory.as_deref(), Some(FACTORY), "{guarded}");
        }
        let changed = LAUNCH_GUARDED.replace("fi\n", "\nfi\n");
        for unguarded in [FACTORY, "", &changed] {
            assert_eq!(unguard_head_profile(unguarded), None, "{unguarded}");
        }
    }

    #[test]
    fn a_shell_accepts_the_guard_in_front_of_both_line_endings() -> TestResult {
        // `sh -n` and `dash -n` accept both forms, and refuse the second one
        // with a carriage return behind `fi`.
        let with_cr = FACTORY.replace('\n', "\r\n");
        for (script, interpreter) in [
            (FACTORY, "#!/bin/sh\n"),
            (with_cr.as_str(), "#!/bin/sh\r\n"),
        ] {
            let guarded = guard_head_profile(script)?;
            let rest = guarded
                .strip_prefix(interpreter)
                .and_then(|rest| rest.strip_prefix(HEAD_GUARD))
                .and_then(|rest| rest.strip_prefix('\n'));
            assert_eq!(rest, script.strip_prefix(interpreter), "{guarded:?}");
            assert!(is_head_guarded(&guarded), "{guarded:?}");
            assert_eq!(unguard_head_profile(&guarded).as_deref(), Some(script));
            assert_eq!(guard_head_profile(&guarded)?, guarded, "one is enough");
        }
        Ok(())
    }

    #[test]
    fn a_guard_that_no_shell_accepts_is_replaced() -> TestResult {
        let refused = GUARDED.replace('\n', "\r\n");
        assert!(!is_head_guarded(&refused), "the shell refuses the script");
        let guarded = guard_head_profile(&refused)?;
        assert_eq!(guarded, refused.replace("; fi\r\n", "; fi\n"));
        assert_eq!(
            unguard_head_profile(&refused),
            unguard_head_profile(&guarded)
        );
        Ok(())
    }

    #[test]
    fn line_endings_and_indents_stay() -> TestResult {
        for script in [
            "#!/bin/sh\r\n\t/usr/bin/ex5240-Head_main -diSTM0 &\r\n",
            "/usr/bin/ex5240-Head_main -diSTM0 &",
            "    /usr/bin/ex5240-Head_main -diSTM0 &\n",
        ] {
            let guarded = guard_head_profile(script)?;
            assert_eq!(unguard_head_profile(&guarded).as_deref(), Some(script));
        }
        let indented = "  if ! ps -ef | grep -q \"[e]x5240-Head_main\"; then\r\n    \
                        /usr/bin/ex5240-Head_main -diSTM0 &\r\n  fi";
        assert_eq!(
            unguard_head_profile(indented).as_deref(),
            Some("  /usr/bin/ex5240-Head_main -diSTM0 &")
        );
        Ok(())
    }

    #[test]
    fn another_script_is_refused() {
        for script in ["", "#!/bin/sh\n", "#/usr/bin/ex5240-Head_main -diSTM0 &\n"] {
            let refused = guard_head_profile(script);
            assert!(
                matches!(refused, Err(Error::Missing { field }) if field == "ex5240-Head_main launch line"),
                "{script:?}: {refused:?}"
            );
        }
    }
}
