//! Tests of the words of the commands. They need no radio.

use super::*;

type TestResult = AppResult<()>;

fn words(command: &str) -> Vec<&str> {
    command.split_whitespace().collect()
}

/// Read a command for a radio that takes commands.
fn read(command: &str) -> AppResult<RadioCommand> {
    match Command::parse(&words(command)).map_err(|error| format!("{command}: {error}"))? {
        Command::Radio(read) => Ok(read),
        other => Err(format!("{command} was read as {other:?}").into()),
    }
}

/// Why this is no command.
fn refusal(command: &str) -> AppResult<String> {
    match Command::parse(&words(command)) {
        Ok(read) => Err(format!("{command} was read as {read:?}").into()),
        Err(error) => Ok(error.to_string()),
    }
}

#[test]
fn every_example_of_the_help_is_a_command() {
    let mut examples = vec!["nosuch"];
    for line in help_text::CAT_COMMANDS.lines() {
        // A heading can have a colon, too.
        if let Some((example, _)) = line.split_once(": ").filter(|_| !line.starts_with("--")) {
            examples.push(example);
        }
    }
    let count = examples.len();
    assert!(count > 40, "only {count} examples: {examples:?}");
    examples.retain(|example| Command::parse(&words(example)).is_err());
    // `lock` says that there is no such command, and `dstar` needs more words.
    assert_eq!(examples, ["nosuch", "lock", "dstar"]);
}

#[test]
fn the_words_give_the_band_and_the_value() -> TestResult {
    use super::Tune::{Direct, DvMcp, Steps};
    use RadioCommand::{FmRadio, Set, Show, Tnc, Tune, Vfo};
    let slot = DstarSlot::new(2)?;
    let own = DstarCallsignEntry::new(DstarCallsign::new("N0CALL")?, DstarMemo::new("D75A")?);
    let channel = RegularChannel::new(5)?;
    let gps = GpsSettings::new().with_enabled(true).with_pc_output(false);
    for (command, expected) in [
        ("freq", Show(Value::Frequency(Band::A))),
        ("FREQ B", Show(Value::Frequency(Band::B))),
        ("meter 1", Show(Value::Meter(Band::B))),
        ("vfo b", Vfo(Band::B)),
        ("up", Set(Setting::Up(Band::A))),
        ("down b", Set(Setting::Down(Band::B))),
        ("mode b", Show(Value::Mode(Band::B))),
        (
            "mode b Nfm",
            Set(Setting::Mode(Band::B, OperatingMode::Nfm)),
        ),
        ("step b", Show(Value::Step(Band::B))),
        (
            "step a 0",
            Set(Setting::Step(Band::A, StepSize::try_from(0)?)),
        ),
        (
            "sq a 6",
            Set(Setting::Squelch(Band::A, SquelchLevel::new(6)?)),
        ),
        (
            "power b el",
            Set(Setting::Power(Band::B, PowerLevel::ExtraLow)),
        ),
        ("att b", Show(Value::Attenuator(Band::B))),
        ("att b off", Set(Setting::Attenuator(Band::B, false))),
        ("band", Show(Value::OperationBand)),
        ("band b", Set(Setting::OperationBand(Band::B))),
        ("dualband off", Set(Setting::DualBand(false))),
        (
            "ifout if",
            Set(Setting::UsbOutput(UsbAudioOutput::IntermediateFrequency)),
        ),
        ("ch 5", Show(Value::Channel(channel))),
        ("channel 5", Show(Value::Channel(channel))),
        ("recall b 5", Set(Setting::Recall(Band::B, channel))),
        ("gps fix", Show(Value::GpsFix)),
        ("gps on off", Set(Setting::Gps(gps))),
        ("callsign 2", Show(Value::Callsign(slot))),
        ("callsign 2 N0CALL D75A", Set(Setting::Callsign(slot, own))),
        ("callsign 2 none", Set(Setting::ClearCallsign(slot))),
        ("slot 2", Set(Setting::CallsignSlot(slot))),
        ("bt", Show(Value::Bluetooth)),
        ("bt off", Set(Setting::Bluetooth(false))),
        ("bt pairing", RadioCommand::Pairing),
        ("vox", Show(Value::Vox)),
        ("vox gain", Show(Value::VoxGain)),
        ("vox gain 9", Set(Setting::VoxGain(VoxGain::new(9)?))),
        ("vox delay 6", Set(Setting::VoxDelay(VoxDelay::new(6)?))),
        (
            "beaconmode smart",
            Set(Setting::BeaconMode(BeaconMode::SmartBeaconing)),
        ),
        ("fm", Show(Value::FmRadio)),
        ("fm off", FmRadio(false)),
        ("tnc", Show(Value::Tnc)),
        ("tnc off", Tnc(TncMode::Off, None)),
        ("tnc aprs b", Tnc(TncMode::Aprs, Some(TncDataBand::B))),
        (
            "tune a 146.52",
            Tune(Steps(Band::A, Frequency::new(146_520_000))),
        ),
        (
            "tune b 145.245 DIRECT",
            Tune(Direct(Band::B, Frequency::new(145_245_000))),
        ),
        (
            "tune b 223.04 dv-mcp",
            Tune(DvMcp(Frequency::new(223_040_000))),
        ),
        ("tune restore", Tune(super::Tune::Restore)),
        ("monitor", RadioCommand::Monitor(None)),
        (
            "monitor 5",
            RadioCommand::Monitor(Some(Duration::from_secs(5))),
        ),
        (
            "health watch 5 60",
            RadioCommand::WatchBattery {
                period: Duration::from_secs(5),
                duration: Some(Duration::from_secs(60)),
            },
        ),
    ] {
        assert_eq!(read(command)?, expected, "{command}");
    }
    Ok(())
}

/// Without this, the command would go to another band or show the old value.
#[test]
fn a_wrong_word_is_never_left_out() -> TestResult {
    for command in [
        "freq invalid",
        "meter invalid",
        "vfo invalid",
        "up invalid",
        "down invalid",
        "mode invalid fm",
        "step invalid 5",
        "squelch invalid 3",
        "power invalid high",
        "att invalid on",
        "recall invalid 5",
        "tune invalid 146.520",
        "tune invalid 145.245 direct",
        "tnc aprs invalid",
        "band invalid",
    ] {
        assert_eq!(
            refusal(command)?,
            r#"invalid band "invalid". Use a or b."#,
            "{command}"
        );
    }
    for command in [
        "freq a b",
        "mode a fm b",
        "step a invalid",
        "step a 12",
        "squelch a 7",
        "power a invalid",
        "att a invalid",
        "dualband invalid",
        "bt invalid",
        "bt pairing now",
        "fm invalid",
        "vox invalid",
        "vox gain invalid",
        "vox gain 10",
        "vox delay 7",
        "gps on",
        "gps fix now",
        "callsign 7 N0CALL",
        "callsign 1 NONE D75A",
        "slot 0",
        "ch",
        "ch 1000",
        "recall b",
        "status now",
        "urcall W1AW",
        "tune",
        "tune b",
        "tune b bad direct",
        "tune b 145.245 dirct",
        "tune b 145.245 direct now",
        "tune a 223.040 dv-mcp",
        "tune b 223.040 dv-mcp now",
        "tune restore now",
        "monitor 0",
        "monitor 5 5",
        "health watch",
        "health watch 5 0",
        "health now",
        "tnc invalid",
        "last x",
        "verbose invalid",
        "quiet now",
        "quit now",
        "aprs",
        "aprs stop",
        "aprs start",
        "aprs start N0CALL a 16",
        "dstar stop",
    ] {
        let _error = refusal(command)?;
    }
    Ok(())
}

#[test]
fn the_error_of_a_wrong_form_shows_the_right_one() -> TestResult {
    for command in [
        "tune",
        "ch",
        "recall",
        "channels 1 2 3",
        "gps",
        "health now",
        "monitor 0",
        "tnc aprs a b",
        "vox x",
        "aprs",
    ] {
        let error = refusal(command)?;
        let name = command.split(' ').next().unwrap_or_default();
        let form = format!("this is not how {name} is written.\nSyntax: {name}");
        assert!(error.starts_with(&form), "{command}: {error}");
    }
    Ok(())
}

#[test]
fn the_end_of_a_channel_range_is_left_out_and_must_be_above_its_first() -> TestResult {
    for (command, expected) in [
        ("channels", Some((0, 19))),
        ("channels 990", Some((990, 999))),
        ("channels 0 100", Some((0, 99))),
        ("channels 999 1000", Some((999, 999))),
        ("channels 5 6", Some((5, 5))),
        ("channels 5 5", None),
        ("channels 5 4", None),
        ("channels 0 0", None),
        ("channels 5 1001", None),
        ("channels 5 65536", None),
        ("channels 5 x", None),
        ("channels 5 -1", None),
        ("channels 1000", None),
        ("channels x 10", None),
        ("channels 1 2 3", None),
    ] {
        match expected {
            Some((first, last)) => assert_eq!(
                read(command)?,
                RadioCommand::Channels(RegularChannel::new(first)?, RegularChannel::new(last)?),
                "{command}"
            ),
            None => {
                let _error = refusal(command)?;
            }
        }
    }
    Ok(())
}

#[test]
fn a_command_line_takes_what_is_complete_by_itself() -> TestResult {
    let alone = |command: &str| Command::parse_alone(&words(command));
    for command in [
        "help tune",
        "quit",
        "check",
        "dstar start N0CALL",
        "status",
        "monitor 5",
        "tune b 446.100",
        "tune b 145.245 direct",
        "tune journal",
        "channel snapshot now.BIN",
        "channel archive backups",
        "channel history backups 42",
        "channel rows list.csv",
        "channel journal",
        "profile save home beep",
        "profile preview home",
        "profile diff home",
        "profile list",
    ] {
        let _command = alone(command).map_err(|error| format!("{command}: {error}"))?;
    }
    for command in [
        "channel preview",
        "channel accept",
        "channel discard",
        "channel recover now.d75",
        "channel show 42",
        "profile replace home",
        "profile accept",
        "profile discard",
    ] {
        let error = alone(command).err().ok_or_else(|| command.to_owned())?;
        let text = error.to_string();
        assert!(
            text.contains(" works only in a session."),
            "{command}: {text}"
        );
    }
    // A wrong word is told first.
    for command in [
        "channel snapshot now.d75",
        "channel history backups 1000",
        "channel edit 42 nosuch=2",
        "profile save nosuch",
        "profile save home nosuch",
        "profile diff nosuch",
        "profile nosuch",
    ] {
        let error = alone(command).err().ok_or_else(|| command.to_owned())?;
        let text = error.to_string();
        assert!(!text.contains(" session."), "{command}: {text}");
    }
    Ok(())
}
