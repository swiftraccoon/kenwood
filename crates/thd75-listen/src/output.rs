//! Texts of the program.
//!
//! A line has one fact and is understood by itself, and units are words, so
//! that a screen reader can speak it. The tests check that with
//! [`cli_console::accessibility`]. The messages of the D-STAR sources stand
//! where they are printed.

use cli_console::accessibility::megahertz;
use if_dsp::DemodMode;

use crate::parser::{FilterWidth, ListenerFrequency, SignalLevel, Volume};

/// Return the first line of a session: `TH-D75 IF listener, version 0.1.0.`
#[must_use]
pub fn banner(version: &str) -> String {
    format!("TH-D75 IF listener, version {version}.")
}

/// Return the line after the start:
/// `Listening on 435.64 megahertz, USB mode. Type help for commands.`
#[must_use]
pub fn ready(frequency: ListenerFrequency, mode: DemodMode) -> String {
    format!(
        "Listening on {}, {mode} mode. Type help for commands.",
        megahertz(frequency.as_hz())
    )
}

/// Return the answer to `tune`: `Tuned to 435.64 megahertz.`
#[must_use]
pub fn tuned(frequency: ListenerFrequency) -> String {
    format!("Tuned to {}.", megahertz(frequency.as_hz()))
}

/// Return the error of a `tune` that failed:
/// `could not tune to 435.65 megahertz: the radio did not answer within 5s.`
#[must_use]
pub fn not_tuned(frequency: ListenerFrequency, cause: &str) -> String {
    let frequency = megahertz(frequency.as_hz());
    format!("could not tune to {frequency}: {}.", unit_words(cause))
}

/// Return the line after this error if the radio receives as before:
/// `Still listening on 435.64 megahertz.`
#[must_use]
pub fn still_listening(frequency: ListenerFrequency) -> String {
    format!("Still listening on {}.", megahertz(frequency.as_hz()))
}

/// Return the error that ends the session, because the radio does not receive
/// as before either:
/// `could not go back to 435.64 megahertz: the radio did not answer within 5s.`
#[must_use]
pub fn not_returned(frequency: ListenerFrequency, cause: &str) -> String {
    let frequency = megahertz(frequency.as_hz());
    format!("could not go back to {frequency}: {}.", unit_words(cause))
}

/// Write the units of a frequency in an error of the library as words.
fn unit_words(cause: &str) -> String {
    cause
        .replace("MHz", "megahertz")
        .replace("kHz", "kilohertz")
}

/// Return the answer to `mode`: `Mode set to USB.`
#[must_use]
pub fn mode_set(mode: DemodMode) -> String {
    format!("Mode set to {mode}.")
}

/// Return the answer to `filter`: `Filter width set to 2.4 kilohertz.`
#[must_use]
pub fn filter_set(width: FilterWidth) -> String {
    format!("Filter width set to {} kilohertz.", width.hz() / 1_000.0)
}

/// Return the answer to `volume`: `Volume set to 50 percent.`
#[must_use]
pub fn volume_set(volume: Volume) -> String {
    format!("Volume set to {} percent.", volume.percent())
}

/// Return the answer to `signal`: `Signal: 12.3 decibels below full scale.`
#[must_use]
pub fn signal(level: SignalLevel) -> String {
    let below = level.dbfs().abs();
    format!("Signal: {below:.1} decibels below full scale.")
}

/// Return the answer to `status`: one line for each value and counter.
#[must_use]
pub fn status(
    frequency: ListenerFrequency,
    mode: DemodMode,
    filter: FilterWidth,
    volume: Volume,
    stream: &StreamHealth,
) -> String {
    format!(
        "Frequency: {}\nMode: {mode}\nFilter width: {} kilohertz\nVolume: {} percent\nAudio input blocks: {}\nAudio output blocks: {}\nAudio input overruns: {}\nAudio output underruns: {}",
        megahertz(frequency.as_hz()),
        filter.hz() / 1_000.0,
        volume.percent(),
        stream.input_blocks,
        stream.output_blocks,
        stream.overruns,
        stream.underruns,
    )
}

/// Counters of the sound since the start of the session.
///
/// While sound is played, the first two grow.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct StreamHealth {
    /// Blocks that came from the radio.
    pub input_blocks: usize,
    /// Blocks that the sound output asked for.
    pub output_blocks: usize,
    /// Blocks from the radio that were dropped because the computer was too
    /// slow.
    pub overruns: usize,
    /// Blocks for the sound output in which samples were missing.
    pub underruns: usize,
}

/// Return the last line of a session after which the radio is as before.
#[must_use]
pub const fn goodbye() -> &'static str {
    "Radio restored. Goodbye."
}

/// Return the line for a setting that is not set back.
///
/// `by_hand` is the sentence of the library that says how to set it at the
/// radio: `Warning: could not restore active band: the radio did not answer
/// within 5s. Press A/B until Band A is selected.`
#[must_use]
pub fn restore_warning(item: &str, cause: &str, by_hand: Option<&str>) -> String {
    let cause = unit_words(cause);
    format!(
        "Warning: could not restore {item}: {cause}.{}",
        instruction(by_hand)
    )
}

/// Return the line for a setting that was left out after such a failure:
/// `Warning: also not restored: old USB audio output. Set Menu 102 to IF.`
#[must_use]
pub fn restore_left_out(item: &str, by_hand: Option<&str>) -> String {
    format!(
        "Warning: also not restored: {item}.{}",
        instruction(by_hand)
    )
}

/// Write a sentence such as `Press [A/B] until Band A is selected.` with words
/// for its units and without the brackets around the keys.
fn instruction(by_hand: Option<&str>) -> String {
    by_hand.map_or_else(String::new, |sentence| {
        format!(" {}", unit_words(sentence).replace(['[', ']'], ""))
    })
}

/// Return the error of a session after which the radio is not as before.
#[must_use]
pub const fn not_restored() -> &'static str {
    "the radio is not as before. The warnings say what to set by hand."
}

/// Return the line for the first time that samples were missing.
#[must_use]
pub const fn underrun_notice() -> &'static str {
    "Audio output fell behind once. Continuing."
}

/// Return all forms of the command line, for `--help`.
#[must_use]
pub const fn usage() -> &'static str {
    "\
Listen to D-STAR reflectors, to recordings, and to SSB, CW and AM with a TH-D75.

thd75-listen --dstar-ref HOST:PORT CALLSIGN MODULE SECONDS
  Play the calls on one module of a REF reflector for so many seconds.
  It needs the network and no radio, and it never transmits.
  PORT is usually 20001. SECONDS is a number from 1 through 65535.
  CALLSIGN is your own in capital letters, registered for D-STAR.

thd75-listen --dstar-list CALLSIGN [PREFIX]
  Print the names and addresses of the REF reflectors.
  It needs the network and your registered callsign.
  PREFIX, such as REF03, selects the names that begin with it.

thd75-listen --dstar-file PATH
  Play a recording: a call header of 41 bytes, then voice frames of 9 bytes.

thd75-listen --dstar-bt PEER SECONDS
  Play what is spoken into a TH-D75 in Reflector Terminal Mode.
  It needs Linux or macOS and a radio that is paired over Bluetooth.
  Set Menu 650 to Reflector TERM Mode and Menu 985 to Bluetooth first.
  PEER is the address of the radio. On macOS its name works as well.
  The radio stays in this mode at the end.

These options come last and go with the forms that play D-STAR.
  --history: list the last 20 calls at the end.
  --controls: type volume 50, mute, unmute, history or stop while it plays.
  The option --controls goes with --dstar-ref only.

These forms write sound to standard output and messages to standard error.
The sound has one channel and 8000 samples per second.
A sample is a signed number of 16 bits, low byte first.
Pipe the sound to a player. This example is for Linux.
thd75-listen --dstar-file call.bin | aplay -q -t raw -r 8000 -c 1 -f S16_LE

thd75-listen [--port DEVICE] [--freq MEGAHERTZ]
  Listen to SSB, CW and AM with a TH-D75 on a USB cable.
  Set Menu 980 to COM plus AF IF Output, and the speaker to 48000 hertz.
  Set Band B to VFO mode, at most 5 megahertz from the wanted frequency.
  DEVICE is the serial port of the radio. Without it, the program finds one.
  MEGAHERTZ is a multiple of 0.005 from 0.1 through 524.
  Without it, the frequency is 435.640 megahertz.
  At the prompt, the command help lists all commands.
  The radio gets its settings back at the end.

thd75-listen --help
  Print this text. The option -h does the same.

Exit code 0 is success, 1 is a failure, and 2 is a wrong command line."
}

/// Return the line after an error in the command line.
#[must_use]
pub const fn usage_hint() -> &'static str {
    "Type thd75-listen --help for all forms of the command line."
}

/// Return the commands of the prompt, one on each line.
#[must_use]
pub const fn help() -> &'static str {
    "tune 435.640: Tune the radio, megahertz, 5 kilohertz steps
mode usb: Set demodulation. Options: usb, lsb, cw, am
filter 2.4: Set filter width in kilohertz
volume 50: Set audio volume, 0 through 100
signal: Report the received signal level
status: Report tuning, mode, filter, volume, stream health
help: Show this list
quit: Restore the radio and exit"
}

/// Return what to check when the computer has no sound device of the radio.
#[must_use]
pub const fn no_device_guidance() -> &'static str {
    "The radio's audio device was not found.
The device is named ADC stream IN, not TH-D75.
Check that the USB cable is a data cable, not a charging cable.
Check that the radio is on and Menu 980 is COM plus AF IF Output.
A radio that only charges never appears as an audio device."
}

/// Return what to check when the computer has no serial port of the radio.
#[must_use]
pub const fn no_serial_guidance() -> &'static str {
    "No TH-D75 USB serial port was found.
The IF stream exists only on the USB connector, not Bluetooth.
Check that the radio is on and the cable is a data cable.
A radio that only charges never shows a serial port."
}

#[cfg(test)]
mod tests {
    use super::*;
    use cli_console::accessibility::check_output;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn assert_lint(s: &str) {
        if let Err(v) = check_output(s) {
            unreachable!("line {s:?} failed accessibility lint: {v:?}");
        }
    }

    #[test]
    fn fixed_strings_lint() {
        assert_lint(&banner("0.1.0"));
        assert_lint(goodbye());
        assert_lint(underrun_notice());
        assert_lint(help());
        assert_lint(usage());
        assert_lint(usage_hint());
        assert_lint(no_device_guidance());
        assert_lint(no_serial_guidance());
    }

    #[test]
    fn tuning_and_mode_lines() -> TestResult {
        let frequency = "435.640".parse()?;
        assert_eq!(tuned(frequency), "Tuned to 435.64 megahertz.");
        assert_eq!(mode_set(DemodMode::Usb), "Mode set to USB.");
        assert_eq!(mode_set(DemodMode::Lsb), "Mode set to LSB.");
        assert_lint(&tuned(frequency));
        assert_lint(&mode_set(DemodMode::Cw));
        assert_lint(&ready(frequency, DemodMode::Usb));
        Ok(())
    }

    #[test]
    fn filter_volume_signal_lines() -> TestResult {
        let width = FilterWidth::new(2400.0)?;
        assert_eq!(filter_set(width), "Filter width set to 2.4 kilohertz.");
        assert_eq!(volume_set(Volume::new(50)?), "Volume set to 50 percent.");
        assert_eq!(
            signal(SignalLevel::new(-12.34)?),
            "Signal: 12.3 decibels below full scale."
        );
        assert_eq!(
            signal(SignalLevel::new(5.0)?),
            "Signal: 0.0 decibels below full scale."
        );
        assert_lint(&filter_set(width));
        assert_lint(&volume_set(Volume::new(0)?));
        assert_lint(&signal(SignalLevel::new(-60.0)?));
        Ok(())
    }

    #[test]
    fn status_block_lints_per_line() -> TestResult {
        let health = StreamHealth {
            input_blocks: 500,
            output_blocks: 498,
            overruns: 0,
            underruns: 2,
        };
        let s = status(
            "435.640".parse()?,
            DemodMode::Usb,
            FilterWidth::new(2600.0)?,
            Volume::new(40)?,
            &health,
        );
        assert!(s.contains("Frequency: 435.64 megahertz"), "{s}");
        assert!(s.contains("Audio input blocks: 500"), "{s}");
        assert!(s.contains("Audio output underruns: 2"), "{s}");
        assert_lint(&s);
        Ok(())
    }

    /// Check a message that can be longer than a line, as the program prints it.
    fn assert_message_lints(message: &str) {
        let lines = cli_console::Layout::Ascii.render(message, None);
        assert_lint(&lines.join("\n"));
    }

    #[test]
    fn errors_of_the_radio_have_words_for_units() -> TestResult {
        let cause = "the radio stopped at 435.645 MHz on the way to 435.65 MHz";
        let error = not_tuned("435.65".parse()?, cause);
        assert_eq!(
            error,
            "could not tune to 435.65 megahertz: the radio stopped at 435.645 megahertz on the \
             way to 435.65 megahertz."
        );
        assert_message_lints(&format!("Error: {error}"));
        let error = not_returned("435.64".parse()?, "steps of 12.5 kHz do not fit");
        assert_eq!(
            error,
            "could not go back to 435.64 megahertz: steps of 12.5 kilohertz do not fit."
        );
        assert_message_lints(&format!("Error: {error}"));
        assert_lint(&still_listening("435.64".parse()?));
        Ok(())
    }

    #[test]
    fn warnings_say_what_to_do_at_the_radio() {
        let warning = restore_warning(
            "step of Band B",
            "expected 12.5 kHz, got 5.0 kHz",
            Some("Press [F], then [PF2], and choose 12.5 kHz."),
        );
        assert_eq!(
            warning,
            "Warning: could not restore step of Band B: expected 12.5 kilohertz, got 5.0 \
             kilohertz. Press F, then PF2, and choose 12.5 kilohertz."
        );
        assert_message_lints(&warning);
        let left_out = restore_left_out("active band", Some("Press [A/B] until Band A is on."));
        assert_eq!(
            left_out,
            "Warning: also not restored: active band. Press A/B until Band A is on."
        );
        assert_message_lints(&left_out);
        assert_lint(&restore_left_out("check of the saved settings", None));
        assert_message_lints(&format!("Error: {}", not_restored()));
    }
}
