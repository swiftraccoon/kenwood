//! What the command `terminal` says about DV Gateway Terminal Mode.

/// The text of the command, in lines that fit on a screen of 80 characters.
pub(super) const fn instructions() -> &'static str {
    "In Terminal Mode a computer uses the D-STAR modem of the radio.\n\
     This program shows the mode (command gateway) and can ask the modem\n\
     for its version and status (tmd750-repl dstar probe --help).\n\
     It cannot start a D-STAR session: how to configure this modem is not\n\
     known, so dstar start is always refused.\n\
     Turn the mode on and off at the radio with Menu 650.\n\
     While it is on, the interface of Menu 986 takes no commands. The\n\
     other USB port of the radio does.\n\
     This command writes no setting."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_names_the_commands_and_fits_beside_the_time() {
        let text = instructions();
        for part in ["command gateway", "dstar probe --help", "dstar start"] {
            assert!(text.contains(part), "{part}");
        }
        for line in text.lines() {
            let length = "[00:00:00] ".len() + line.chars().count();
            assert!(length <= 80, "{length} characters: {line}");
        }
    }
}
