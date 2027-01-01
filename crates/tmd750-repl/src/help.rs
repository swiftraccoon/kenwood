//! The list of commands that `help` prints.

use cli_console::aprintln;

/// The lines of the list: a heading between dashes, then the commands of a
/// task.
const LINES: &[&str] = &[
    "A command alone shows a setting; with a value it changes it.",
    "Without a or b, a command means band A. Any letter case will do.",
    "-- What the radio is doing --",
    "status: What both bands and the rest of the radio are doing.",
    "watch [all]: Print changes until Ctrl-C; all adds signal strength.",
    "identity | id: Model, firmware and radio type.",
    "serial: The serial number.",
    "clock [set ZONE]: The radio's clock; set takes the computer's time.",
    "ZONE is local time minus UTC, as in clock set -0400.",
    "smeter [a|b] | busy [a|b]: Signal strength, or if squelch is open.",
    "gateway: DV Gateway mode (Menu 650): Off, Direct or Terminal.",
    "card: Whether the microSD card in the slot of Menu 850 is ready.",
    "-- One band --",
    "tune [a|b] MHZ [fm|nfm|am|dv] [OFFSET] [TONE]: Tune in one line.",
    "OFFSET is in MHz, +5 or -0.6. TONE is tone HZ, ctcss HZ or dcs CODE.",
    "freq [a|b] [MHZ]: The frequency alone, as in freq b 446.000.",
    "mode [a|b] [fm|nfm|am|dv]: Operating mode.",
    "dv [a|b] | fm [a|b]: Short for mode dv and mode fm; or normal [a|b].",
    "power [a|b] [high|medium|low]: Transmit power.",
    "tuning [a|b] [vfo|memory|call|dr]: Tuning mode.",
    "step [a|b] [KHZ]: Tuning step, 1 to 100; rounds the frequency down.",
    "up [a|b] [1-100] | down [a|b] [1-100]: Steps with the control band.",
    "In tuning mode memory, up and down go to the next channels.",
    "squelch [a|b] [0-31]: Squelch level, until the knob is turned.",
    "volume [a|b] [0-200]: Volume, until the radio looks at the knob.",
    "It does that often, such as when the band begins to be heard.",
    "att [a|b] [on|off]: Attenuator.",
    "-- Both bands --",
    "bands [CTRL PTT]: Control band and PTT band, as in bands b a.",
    "After a beacon on the other band, this can show the wrong PTT band.",
    "display [dual|single]: Both bands on the display, or one.",
    "am-cut [3.0|4.5|6.0|7.5]: High-cut filter for AM, in kHz (Menu 120).",
    "-- Memory channels: 000-999, L00-L49, U00-U49, WX1-WX10 --",
    "memory CHANNEL: What is stored in a channel.",
    "channel [a|b]: What the band has now, which store would save.",
    "current [a|b]: The channel of a band in tuning mode memory.",
    "recall [a|b] CHANNEL: Go to a channel, in tuning mode memory.",
    "store [a|b] CHANNEL: Save what the band has now; the name stays.",
    "clear CHANNEL: Empty a channel; the name goes, too.",
    "No command here reaches the channel Pri; use mcp channels.",
    "-- D-STAR, APRS and packet --",
    "callsign 1-6 [CALL [MEMO]|none]: Show, store or clear a MY callsign.",
    "slot [1-6]: Which MY callsign is sent (Menu 610).",
    "aprs-callsign [CALL[-SSID]]: My callsign for APRS (Menu 500).",
    "position [gps|1-5]: My position: GPS or a stored one (Menu 401).",
    "beacon [manual|ptt|auto|smart]: What sends a beacon (Menu 510).",
    "tnc [a|b] [off|aprs|kiss]: TNC mode and its band.",
    "With beacon auto or smart, tnc aprs transmits by itself.",
    "tnc kiss is for another program, at the port of Menu 984.",
    "data-rate [1200|9600]: Packet speed (Menu 505).",
    "connector [a|b|1200|9600]: DATA connector: band or speed.",
    "-- Other settings --",
    "gps [on|off on|off]: GPS, then its PC output (Menus 400 and 403).",
    "sentences [gga,gll,gsa,gsv,rmc,vtg]: What the PC output contains.",
    "bluetooth [on|off]: Bluetooth; off ends a session over Bluetooth.",
    "vox [off|on|data]: VOX; with on and data, sound can transmit.",
    "vox-delay [MS] | vox-gain [0-9]: VOX delay, 250 to 3000, and gain.",
    "backlight [0-3]: A value without effect; Menu 900 is the brightness.",
    "-- Transmitting: you are responsible for every transmission --",
    "tx a|b SECONDS: Transmit on that band, 0.001 to 300; Ctrl-C stops.",
    "It becomes the PTT band and stays that.",
    "rx: Stop transmitting.",
    "send-beacon: Send one APRS beacon; needs beacon manual and tnc aprs.",
    "toggle-beacons: Turn the beacons of auto, smart and ptt on or off.",
    "-- This program --",
    "help | ?: This list.",
    "quit | exit: End the session.",
    "-- Not at the prompt, only after tmd750-repl --",
    "mcp --help: Settings by menu number, backup, restore, lists, files.",
    "dstar --help: Talk to D-STAR reflectors with this radio, not on air.",
];

/// The first line of a session.
const START: &str = "Type a command, such as status; help lists them, quit ends.";

/// Print what to do at the start of a session.
pub(crate) fn print_start() {
    aprintln!("{START}");
}

/// Print the list.
pub(crate) fn print() {
    for line in LINES {
        aprintln!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_fits_beside_the_time() {
        for line in LINES.iter().chain([&START]) {
            let length = "[00:00:00] ".len() + line.chars().count();
            assert!(length <= 80, "{length} characters: {line}");
        }
    }

    #[test]
    fn every_listed_command_is_known() {
        let commands = LINES
            .iter()
            .filter(|line| !line.starts_with("--"))
            .filter_map(|line| line.split_once(": "))
            .flat_map(|(commands, _)| commands.split(" | "));
        for command in commands {
            let word = command.split(' ').next().unwrap_or_default();
            if let Err(error) = crate::parse_command(word) {
                let error = error.to_string();
                assert!(!error.starts_with("unknown"), "{word}: {error}");
            }
        }
    }
}
