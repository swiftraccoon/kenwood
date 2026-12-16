//! Per-command detailed help text.
//!
//! `for_command(cmd)` returns a multi-line detailed help block for a
//! specific command, or `None` if the command name is unknown.
//!
//! `ALL_COMMANDS` lists every command with detailed help. The lint
//! test in this module iterates the list and runs the accessibility
//! lint over every entry.
//!
//! Mode help covers CAT commands, APRS commands and the binary-only connection
//! guard. The D-STAR modem check runs on persistent Terminal connections.

/// The names of every command that has a detailed help entry. Used by
/// `help all` to iterate and by the lint test to assert coverage.
pub const ALL_COMMANDS: &[&str] = &[
    "id",
    "battery",
    "clock",
    "freq",
    "mode",
    "squelch",
    "power",
    "tnc",
    "beaconmode",
    "att",
    "meter",
    "monitor",
    "health",
    "lock",
    "dualband",
    "band",
    "ifout",
    "bt",
    "vox",
    "fm",
    "vfo",
    "up",
    "down",
    "tune",
    "recall",
    "channel",
    "channels",
    "profile",
    "step",
    "gps",
    "urcall",
    "cq",
    "reflector",
    "unreflector",
    "aprs",
    "dstar",
    "last",
    "status",
    "check",
    "verbose",
    "quiet",
    "confirm",
    "help",
    "quit",
];

/// Return detailed help text for a single command, or `None` if the
/// command name is not recognized.
#[must_use]
pub fn for_command(cmd: &str) -> Option<&'static str> {
    match cmd {
        "id" | "identify" => Some(ID_HELP),
        "battery" | "bat" => Some(BATTERY_HELP),
        "clock" | "time" => Some(CLOCK_HELP),
        "freq" | "frequency" => Some(FREQ_HELP),
        "mode" => Some(MODE_HELP),
        "squelch" | "sq" => Some(SQUELCH_HELP),
        "power" | "pwr" => Some(POWER_HELP),
        "tnc" => Some(TNC_HELP),
        "beaconmode" => Some(BEACONMODE_HELP),
        "att" | "attenuator" => Some(ATT_HELP),
        "meter" | "smeter" => Some(METER_HELP),
        "monitor" => Some(MONITOR_HELP),
        "health" => Some(HEALTH_HELP),
        "lock" => Some(LOCK_HELP),
        "dualband" | "dual" => Some(DUALBAND_HELP),
        "band" => Some(BAND_HELP),
        "ifout" | "usbout" => Some(IFOUT_HELP),
        "bt" | "bluetooth" => Some(BT_HELP),
        "vox" => Some(VOX_HELP),
        "fm" => Some(FM_HELP),
        "vfo" => Some(VFO_HELP),
        "up" => Some(UP_HELP),
        "down" => Some(DOWN_HELP),
        "tune" => Some(TUNE_HELP),
        "recall" => Some(RECALL_HELP),
        "ch" | "channel" => Some(CHANNEL_HELP),
        "channels" => Some(CHANNELS_HELP),
        "profile" => Some(PROFILE_HELP),
        "step" => Some(STEP_HELP),
        "gps" => Some(GPS_HELP),
        "urcall" | "ur" => Some(URCALL_HELP),
        "cq" => Some(CQ_HELP),
        "reflector" | "ref" => Some(REFLECTOR_HELP),
        "unreflector" | "unlink" | "unref" => Some(UNREFLECTOR_HELP),
        "aprs" => Some(APRS_HELP),
        "dstar" => Some(DSTAR_HELP),
        "last" | "repeat" => Some(LAST_HELP),
        "status" => Some(STATUS_HELP),
        "check" => Some(CHECK_HELP),
        "verbose" | "quiet" => Some(VERBOSE_HELP),
        "confirm" => Some(CONFIRM_HELP),
        "help" | "?" => Some(HELP_HELP),
        "quit" | "exit" | "q" => Some(QUIT_HELP),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Mode help text (multi-line blobs listing all commands per mode).
// ---------------------------------------------------------------------------

/// CAT mode help text listing all available commands.
pub const CAT_MODE_HELP: &str = "-- Information --
help: Show this help text
id: Radio model and identification
battery: Battery charge level
clock: Radio real-time clock
quit: Exit the program
-- Reading radio state --
freq: Frequency on band A (or: freq b)
mode: Operating mode on band A (or: mode b)
squelch: Squelch level on band A (or: squelch b)
power: Transmit power on band A (or: power b)
att (attenuator): Attenuator on or off (or: att b)
meter: Signal strength meter, S0 to S9 (or: meter b)
monitor: Follow CAT updates until Ctrl-C (or: monitor 10 for ten seconds)
health: Link statistics, or health watch 5 for battery and link samples
lock: Unavailable; no verified CAT key-lock operation
dualband: Dual band display on or off
bt (bluetooth): Bluetooth on or off
vox: Voice-operated transmit on or off
fm: FM broadcast radio on or off
vfo: Full variable frequency oscillator state (or: vfo b)
-- Changing settings --
mode a fm: Set mode. Options: fm, nfm, am, dv, lsb, usb, cw, dr, wfm
squelch a 3: Set squelch level, 0 through 6
power a high: Set power. Options: high, medium, low, extra-low
att a on: Set attenuator on or off
dualband on: Set dual band on or off
band b: Switch the operation band (a or b)
ifout if: Stream band B IF to a computer (af restores audio)
bt on: Set Bluetooth on or off
vox on: Set voice-operated transmit on or off
vox gain 5: Set voice-operated transmit gain, 0 through 9
vox delay 3: Set voice-operated transmit delay, 0 through 6
fm on: Set FM broadcast radio on or off
step a 5: Set frequency step size by index, 0 through 11
-- Tuning --
up: Step frequency up on band A (or: up b)
down: Step frequency down on band A (or: down b)
tune a 146.520: Step band A's VFO to 146.520 megahertz
recall a 5: Recall memory channel 5 on band A
-- Memory channels --
ch 5: Read memory channel 5
channel: Preview and apply memory changes. See help channel
channels: List programmed channels, default 0 through 19
channels 0 100: List programmed channels 0 through 99
-- Operating profiles --
Use profile list for saved slots and help profile for settings and recovery
-- D-STAR digital voice --
urcall: Read destination callsign (D-STAR your-call field)
urcall W1AW: Set destination callsign
cq: Set destination to CQ CQ CQ (general call)
reflector REF030 C: Set a reflector-link request destination
unreflector: Set the reflector-unlink request destination
-- GPS --
gps fix: Read position, quality, satellites, altitude, speed and course
gps on on: Set GPS receiver on, PC output on
gps off off: Set GPS receiver off, PC output off
-- APRS packet radio mode --
aprs start MYCALL b 7: Enter APRS on TNC Band B with callsign and SSID
-- D-STAR gateway --
dstar start MYCALL: Requires an existing Terminal connection";

/// Help shown when startup proved MMDVM framing but no gateway session is
/// active yet. Framing alone does not identify the Menu 650 mode.
pub const MMDVM_MODE_HELP: &str = "The selected radio link speaks DV Gateway/MMDVM.
CAT commands are unavailable on this link.
dstar start MYCALL: Check the TH-D75 Terminal modem without transmitting
help dstar: Show detailed D-STAR modem help
quit: Exit without changing the radio setting
To restore CAT, set Menu 650 (DV Gateway) to Off and restart.";

/// APRS mode help text listing APRS-specific commands.
pub const APRS_MODE_HELP: &str = "You are in APRS packet radio mode.
-- APRS commands --
monitor: Continuously listen for APRS events (Ctrl-C to stop)
msg W1AW Hello there: Send an APRS message to a station
position 35.30 -82.46 Portable: Send a position beacon
compressed 35.30 -82.46 Portable: Send a compressed position beacon
mice 35.30 -82.46 25 90: Send a Mic-E beacon, speed in knots, course in degrees
object CAMP 35.31 -82.45 Field day: Send an object report
status QRV mobile: Send a status report with your own text
motion 35.30 -82.46 55 180: SmartBeaconing update, speed in kilometers per hour
beacon: Send a status beacon
stations: List recently heard stations
igate r/35.30/-82.46/100 2 60 30 30: Bridge RF and APRS-IS
Requires explicit locality and time limits for Internet-to-RF gating.
aprs stop: Leave APRS mode, return to normal radio control
quit: Exit the program";

// ---------------------------------------------------------------------------
// Per-command detailed help entries.
// ---------------------------------------------------------------------------

const ID_HELP: &str = "id: Read the radio model and identification.
Syntax: id
Example: id
Related commands: status, clock";

const BATTERY_HELP: &str = "battery: Read the current battery charge level.
Syntax: battery
Output is one of: empty, one third, two thirds, full, charging.
Example: battery
Related commands: status";

const CLOCK_HELP: &str = "clock: Read the radio's real-time clock.
Syntax: clock
Example: clock
Related commands: status";

const FREQ_HELP: &str = "freq: Read the current frequency on a band.
Syntax: freq [a or b]
Default band is A.
Example: freq
Example: freq b
Related commands: tune, up, down, vfo, channel";

const MODE_HELP: &str = "mode: Read or set the operating mode on a band.
Syntax: mode [a or b] [mode_name]
Valid modes: fm, nfm, am, dv, lsb, usb, cw, dr, wfm.
Example: mode a
Example: mode a fm
Example: mode b dv
Related commands: freq, vfo";

const SQUELCH_HELP: &str = "squelch: Read or set the squelch level on a band.
Syntax: squelch [a or b] [0 through 6]
Example: squelch
Example: squelch a 3
Related commands: meter";

const TNC_HELP: &str = "tnc: Read or set the built-in TNC protocol mode.
Usage: tnc reads the current mode and selected TNC data band.
tnc off [a or b]: Turn the TNC off and select its data band.
tnc aprs [a or b]: Hand packet operation to the radio firmware on that band.
When the band is omitted, the current TNC data band is retained.
Use aprs start for managed KISS.
Packet speed is a separate radio setting; it is not a TN parameter.";

const BEACONMODE_HELP: &str = "beaconmode: Read or set the firmware beacon mode.
Usage: beaconmode reads the current setting.
beaconmode manual, ptt, auto, or smart sets it.
Auto, smart, and ptt make the radio transmit by itself while the
TNC is in APRS mode, so those settings ask for transmit confirmation.";

const POWER_HELP: &str = "power: Read or set the transmit power on a band.
Syntax: power [a or b] [level]
Valid levels: high, medium, low, extra-low.
Example: power a
Example: power a high
Related commands: vox";

const ATT_HELP: &str = "att: Read or set the attenuator on a band.
Syntax: att [a or b] [on or off]
Example: att a
Example: att a on
Related commands: freq";

const METER_HELP: &str = "meter: Read the signal strength meter on a band.
Syntax: meter [a or b]
Output is a letter-number pair from S0 to S9.
Example: meter
Example: meter b
Related commands: squelch, status";

const MONITOR_HELP: &str = "monitor: Follow live radio updates.
CAT syntax: monitor [positive whole seconds]
Example: monitor 30
The CAT monitor temporarily enables auto-information for both bands.
It reads the meter once when needed after a squelch opening.
APRS syntax: monitor
Press Ctrl-C to stop. Use quiet to suppress recurring details.";

const HEALTH_HELP: &str = "health: Show link statistics or follow battery and link changes.
Syntax: health
Syntax: health watch <interval seconds> [duration seconds]
Example: health watch 5 60
Plain health uses local counters. Watch reads the battery immediately,
then at the specified interval. Use positive whole seconds.
One lost link can reconnect after checking the same radio identity.
USB waits 5 seconds. Recovery has a 20-second deadline including that wait.
Partial replies and timeouts stop the watch without reconnecting.
Press Ctrl-C to stop. Quiet mode shows errors and the final summary.
Reports CAT timings, failures, timeouts, reconnects and missed updates.
Counters include startup and persist through reconnects.";

const LOCK_HELP: &str = "lock: Key lock is unavailable through verified CAT operations.
The LC mnemonic controls LCD backlight mode, not key lock.
Use the radio menu for key-lock configuration.
Related commands: status";

const BAND_HELP: &str = "band: Read or set the operation band.
Syntax: band [a or b]
The operation band is the band the radio's controls act on.
Switching bands changes what the radio is receiving.
Example: band
Example: band b
Related commands: dualband, freq";

const IFOUT_HELP: &str = "ifout: Read or set the USB audio output source.
Syntax: ifout [af or if or detect]
af: Received audio, the normal setting.
if: Band B IF signal, 12 kilohertz centered, to a computer.
detect: Band B detection signal to a computer.
IF and Detect require Single Band mode on Band B.
They also sound from the radio speaker and hide band A.
Set af again when finished.
Alias: usbout
Example: ifout
Example: ifout if
Related commands: band, dualband";

const DUALBAND_HELP: &str = "dualband: Read or set the dual-band display mode.
Syntax: dualband [on or off]
Example: dualband
Example: dualband on";

const BT_HELP: &str = "bt: Read or set the Bluetooth state.
Syntax: bt [on, off, or pairing]
Use USB for off or pairing. Pairing requires macOS and qualified 1.03.AZM.
Verify Menu 991 navigation first. Start on the English top-level Menu.
Confirm passkeys manually. Stock firmware uses Menu 934.
Example: bt
Example: bt off";

const VOX_HELP: &str = "vox: Read or set voice-operated transmit.
Syntax: vox [on or off]
Syntax: vox gain [0 through 9]
Syntax: vox delay [0 through 6]
Example: vox on
Example: vox gain 5
Example: vox delay 3";

const FM_HELP: &str = "fm: Read or set the FM broadcast radio receiver.
Syntax: fm [on or off]
Example: fm on";

const VFO_HELP: &str = "vfo: Read the full variable frequency oscillator state.
Syntax: vfo [a or b]
Reports frequency, step size, transmit offset, and mode.
Example: vfo
Example: vfo b";

const UP_HELP: &str = "up: Step the frequency up by one increment.
Syntax: up [a or b]
Example: up
Example: up b
Related commands: down, step, tune";

const DOWN_HELP: &str = "down: Step the frequency down by one increment.
Syntax: down [a or b]
Example: down
Example: down b
Related commands: up, step, tune";

const TUNE_HELP: &str = "tune changes a VFO frequency in megahertz.
tune a 146.520 selects band A and verifies each step to the target.
tune b 446.000 does the same for band B. Use whole steps in VFO mode.
Add direct for one verified frequency write when a change is needed.
Example: tune a 146.905 direct
Use the same receive grid and range for both frequencies.
Ranges in megahertz exclude the upper end. RX/TX steps are in kilohertz.
A 146.600 to 147: DV simplex, reverse on, 5/5
A 222 to 223.920: FM or DV simplex, reverse off, 20/20
A 445 to 447: FM or DV simplex, reverse off, 12.5/25 or 25/25
B 145.100 to 145.500: FM or DV minus shift, reverse off, 5/5 or 10/5
B 145.100 to 145.500: FM minus shift, reverse off, 20/5
B 174 to 216: FM simplex, reverse off, 25/50 or 50/50
B 445 to 447: FM or DV simplex, reverse off, 5/5
Direct tuning requires K01 firmware 1.03.AZM over USB serial or Bluetooth.
Select the target band in VFO mode with single or dual display.
Turn off tone, fine tuning, TNC and auto information.
Use manual beaconing and USB audio. The full channel is checked after tuning.
For Band B DV on USB use tune b 223.040 dv-mcp with a fresh backup.
Use single display and 20/20 steps from 223.000 through 223.060.
This reads page 7 and can temporarily change and restore the saved mode.
Allow USB to reconnect after each programming session.
tune journal reviews a pending direct change, including after a restart.
tune restore checks the radio and VFO before restoring the original settings.
tune accept keeps current settings and removes the journal.
Resolve a pending change before another direct tune.";

const RECALL_HELP: &str = "recall: Recall a memory channel on a band.
Syntax: recall [a or b] [channel number]
Example: recall a 5
Related commands: channel, channels";

const CHANNEL_HELP: &str = "channel: Read live memories or edit a channel image.
Use ch 5 for a live read. The editor accepts regular channels 0 to 999.
channel snapshot new.bin reads the radio and saves a new raw backup.
channel archive backups saves a timestamped file in an existing directory.
channel history backups 42 lists backups and tracks optional channel 42.
channel load current.bin loads a local raw or .d75 backup.
channel show 5 displays the loaded channel.
Each change previews one operation and replaces the previous preview.
channel create 42 hz=145100000 band=vhf name=LOCAL
channel edit 42 shift=minus offset=600000 signaling=tone tone=100
channel copy 42 43
channel move 42 43 moves a programmed slot to a vacant slot.
channel reorder 42=43 43=42 swaps slots. Supply every move together.
channel sort name 42-46 80 sorts selected slots by name, frequency or group.
channel bulk 42-46 80 group=3 lockout=on edits programmed slots together.
channel groups lists labels and membership counts.
channel group 2=City%20Park 3= renames group 2 and clears label 3.
channel group-restore saved.d75 2 3 restores only the selected labels.
channel duplicates lists sets sharing receive frequency and mode.
channel resolve keep 42 remove 43 44 clears only the listed duplicates.
channel delete 42
channel restore saved.d75 42 43
Fields use key=value. Use %20 for spaces and %25 for a percent sign.
Use hertz for hz, offset, tx, rx-step, tx-step, fine-step, tone and ctcss.
Use tx for split or offset with shift simplex, minus, plus or minus7.6.
Bands are vhf, uhf, 220 and 50. Group numbers run from 0 through 29.
Use on or off for lockout, reverse and fine. Set mode by name.
Signaling options are off, tone, ctcss, dcs and cross.
Use dcs=D023 or cross=d/o, t/d, d/c or t/c as appropriate.
D-STAR fields are ur, rpt1, rpt2, digital (off, code, call) and code.
channel rows local.csv lists RepeaterBook records with CSV line numbers.
channel compare local.csv compares the loaded FM memories.
channel import local.csv 2=42 3=43 maps CSV lines to empty memories.
channel correct local.csv 42=input 43=tone 44=both selects changes.
channel preview repeats the preview. channel discard clears it.
channel apply writes and verifies the pending changes on the radio.
channel journal reviews a saved change, including after a restart.
channel rollback restores original pages after checking the radio.
channel accept keeps current settings and removes the journal.
channel recover fresh.bin checks a partial write before rollback.
Keep the original backup. Exiting discards previews and keeps journals.
Related commands: channels, recall";

const PROFILE_HELP: &str = "Save and restore selected operating settings.
Choose home, mobile, travel or emergency. Save a backup first.
profile list shows the slots. profile fields lists available settings.
profile save home reads all supported settings from the radio.
profile save mobile beep beep-volume saves only the named settings.
profile import travel saved.d75 reads a backup instead.
profile inspect home shows saved values. Save and import need an empty slot.
After inspection, use profile replace home to overwrite from the radio
or profile replace home from saved.d75 to overwrite from a backup.
Add field names to import or replace to limit the saved settings.
profile compare home travel compares two saved profiles.
profile diff home compares the radio. Add a backup path to compare offline.
profile preview home shows proposed changes on this radio.
profile apply home writes and verifies the preview. profile discard cancels.
profile journal reviews a pending change, including after a restart.
profile rollback restores checked originals. profile accept keeps changes.
Each profile command clears your previous review. Exit keeps the journal.";

const CHANNELS_HELP: &str = "channels: List programmed memory channels in a range.
Syntax: channels [start] [end]
Default range is 0 through 19.
Example: channels
Example: channels 0 100
Related commands: channel, recall";

const STEP_HELP: &str = "step: Read or set the frequency step size.
Syntax: step [a or b] [index 0 through 11]
Index maps: 0=5, 1=6.25, 2=8.33, 3=9, 4=10, 5=12.5, 6=15 kilohertz.
Index maps: 7=20, 8=25, 9=30, 10=50, 11=100 kilohertz.
Example: step a 5
Related commands: up, down";

const GPS_HELP: &str = "gps: Read position or set GPS receiver and PC output.
Syntax: gps fix
Listen for up to two seconds on the current PC output interface.
Coordinates are included in output history. No position is transmitted.
Syntax: gps [on or off] [on or off]
First argument controls the GPS receiver.
Second argument controls PC serial output of NMEA sentences.
Example: gps on on
Example: gps off off";

const URCALL_HELP: &str = "urcall: Read or set the D-STAR destination callsign.
Syntax: urcall [callsign] [suffix]
Example: urcall
Example: urcall W1AW
Example: urcall W1AW P
Related commands: cq, reflector";

const CQ_HELP: &str = "cq: Set the D-STAR destination to CQ CQ CQ.
Syntax: cq
Sets the urcall field to the general call destination.
Example: cq
Related commands: urcall";

const REFLECTOR_HELP: &str = "reflector: Set a D-STAR reflector-link request destination.
Syntax: reflector [name] [module]
Example: reflector REF030 C
Related commands: unreflector, dstar";

const UNREFLECTOR_HELP: &str = "unreflector: Set the reflector-unlink request destination.
Syntax: unreflector
Example: unreflector
Related commands: reflector";

const APRS_HELP: &str = "aprs: Enter or leave APRS packet radio mode.
Syntax: aprs start <callsign> <a or b> [ssid] [digi]
Syntax: aprs stop
Example: aprs start W1AW b 7
The required a or b value selects the TNC data band, not packet speed.
Related commands: beacon, msg, position";

const DSTAR_HELP: &str = "dstar: Check an existing TH-D75 Terminal connection.
Syntax: dstar start <callsign>
The modem must report protocol 1 and TH-D75 RTM1.00.
The check polls twice, checks the second status for D-STAR and stops.
It sends no voice, disables automatic echo and leaves Menu 650 unchanged.
Reflector links are unavailable.
Use --exit-terminal-mode to guide manual return to CAT on a binary link.";

const LAST_HELP: &str = "last: Re-announce previous output lines.
Syntax: last
Syntax: last [number]
Syntax: last all
Example: last
Example: last 5
Example: last all";

const STATUS_HELP: &str = "status: Dump the full radio state in one block.
Syntax: status
Reads model, firmware, battery, clock, and both bands' settings.
Issues sequential CAT queries; elapsed time depends on the connection.
Example: status";

const CHECK_HELP: &str = "check: Run the accessibility output self-check.
Syntax: check
Evaluates eight line rules on named samples; six other rules need tests.
Also available without connecting a radio: thd75-repl check
Example: check";

const VERBOSE_HELP: &str = "verbose: Toggle verbose monitor output.
Syntax: verbose
Syntax: verbose [on or off]
Syntax: quiet (same as verbose off)
Example: verbose off";

const CONFIRM_HELP: &str = "confirm: Toggle transmit-command confirmation.
Syntax: confirm [on or off]
When on, transmitting APRS commands and CAT routing requests prompt first.
Default is on. Disabling lasts for the current session.
Example: confirm off
Example: confirm on";

const HELP_HELP: &str = "help: Show help text.
Syntax: help
Syntax: help [command]
Syntax: help all
Example: help
Example: help freq";

const QUIT_HELP: &str = "quit: Exit the program.
Syntax: quit
Aliases: exit, q
Example: quit";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lint;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn all_commands_have_help() {
        for cmd in ALL_COMMANDS {
            assert!(
                for_command(cmd).is_some(),
                "command {cmd:?} is listed in ALL_COMMANDS but has no help entry",
            );
        }
    }

    #[test]
    fn every_help_text_passes_lint() -> TestResult {
        for cmd in ALL_COMMANDS {
            let text = for_command(cmd).ok_or_else(|| format!("no help entry for {cmd:?}"))?;
            let lint_result = lint::check_output(text);
            assert!(
                lint_result.is_ok(),
                "help for {cmd:?} violates accessibility rules: {lint_result:?}\ntext:\n{text}"
            );
        }
        Ok(())
    }

    #[test]
    fn unknown_command_returns_none() {
        assert_eq!(for_command("nosuchcommand"), None);
    }

    #[test]
    fn freq_help_includes_example() -> TestResult {
        let text = for_command("freq").ok_or("freq has help")?;
        assert!(text.contains("Example:"));
        assert!(text.contains("Syntax:"));
        Ok(())
    }

    #[test]
    fn mode_help_texts_pass_lint() {
        for (name, text) in [
            ("CAT_MODE_HELP", CAT_MODE_HELP),
            ("MMDVM_MODE_HELP", MMDVM_MODE_HELP),
            ("APRS_MODE_HELP", APRS_MODE_HELP),
        ] {
            let lint_result = lint::check_output(text);
            assert!(lint_result.is_ok(), "{name} lints clean: {lint_result:?}");
        }
    }
}
