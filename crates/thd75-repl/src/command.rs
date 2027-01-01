//! What the words of a command mean, at the prompt and on the command line.
//!
//! Reading them needs no radio, so a wrong word is refused before anything is
//! opened or sent. The module `commands` runs a command.

use std::num::NonZeroU32;
use std::time::Duration;

use cli_console::OutputError;
use kenwood_thd75::recovery::RecoveryError;
use kenwood_thd75::types::{
    Band, BeaconMode, DstarCallsign, DstarCallsignEntry, DstarMemo, DstarSlot, Frequency,
    GpsSettings, OperatingMode, PowerLevel, RegularChannel, SquelchLevel, StepSize, TncDataBand,
    TncMode, UsbAudioOutput, VoxDelay, VoxGain,
};
use mmdvm::dstar::DstarModemConfig;

use crate::aprs_args::StartArgs;
use crate::confirm::ConfirmationError;
use crate::signals::SignalError;
use crate::{AppResult, channel, help_text, output, parse_dstar_command, profile};

#[cfg(test)]
mod tests;

/// Any error, for its message.
pub(crate) type BoxedError = Box<dyn std::error::Error + Send + Sync>;

/// What became of a command.
pub(crate) type CommandResult<T = ()> = Result<T, CommandError>;

/// Why a command did not do what it was asked for.
///
/// It is no [`Error`](std::error::Error), because its receiver has to decide
/// how the program goes on.
#[derive(Debug)]
pub(crate) enum CommandError {
    /// It failed. The next command of a session can follow.
    Failed(BoxedError),
    /// The user did not want to transmit. A message has said that nothing was
    /// sent.
    NotConfirmed,
    /// It failed, and no other command may follow.
    SessionEnds(BoxedError),
}

impl CommandError {
    /// The error of an operation after which no other command may follow.
    pub(crate) fn session_ends(error: impl Into<BoxedError>) -> Self {
        Self::SessionEnds(error.into())
    }
}

impl From<BoxedError> for CommandError {
    fn from(error: BoxedError) -> Self {
        Self::Failed(error)
    }
}

impl From<kenwood_thd75::Error> for CommandError {
    fn from(error: kenwood_thd75::Error) -> Self {
        Self::Failed(error.into())
    }
}

impl From<RecoveryError> for CommandError {
    fn from(error: RecoveryError) -> Self {
        Self::Failed(error.into())
    }
}

impl From<String> for CommandError {
    fn from(message: String) -> Self {
        Self::Failed(message.into())
    }
}

impl From<&str> for CommandError {
    fn from(message: &str) -> Self {
        Self::Failed(message.into())
    }
}

impl From<SignalError> for CommandError {
    fn from(error: SignalError) -> Self {
        Self::SessionEnds(error.into())
    }
}

/// Nobody can follow a session that cannot print.
impl From<OutputError> for CommandError {
    fn from(error: OutputError) -> Self {
        Self::SessionEnds(error.into())
    }
}

impl From<ConfirmationError> for CommandError {
    fn from(error: ConfirmationError) -> Self {
        Self::SessionEnds(error.into())
    }
}

impl From<CommandError> for BoxedError {
    fn from(error: CommandError) -> Self {
        match error {
            CommandError::Failed(error) | CommandError::SessionEnds(error) => error,
            CommandError::NotConfirmed => "the transmission was not confirmed".into(),
        }
    }
}

/// A command with its checked values.
#[derive(Debug)]
pub(crate) enum Command {
    Help(Help),
    Quit,
    /// `last`: print this many lines again.
    Last(usize),
    /// `verbose` and `quiet`. Without a value it changes to the other one.
    Verbose(Option<bool>),
    /// `confirm`. Without a value it changes to the other one.
    Confirm(Option<bool>),
    Check,
    /// `dstar start`.
    Dstar(DstarModemConfig),
    /// `aprs start`.
    StartAprs(StartArgs),
    /// Any other command, for a radio that takes commands.
    Radio(RadioCommand),
}

/// What `help` prints.
#[derive(Debug)]
pub(crate) enum Help {
    /// The commands of the present mode.
    Commands,
    /// The texts about all commands.
    All,
    /// This text about one command.
    About(String),
}

impl Command {
    /// Read the words of a command for a radio that takes commands.
    ///
    /// # Errors
    ///
    /// It does not exist, or one of its words is wrong.
    pub(crate) fn parse(words: &[&str]) -> AppResult<Self> {
        if let Some(command) = Self::of_every_mode(words) {
            return command;
        }
        match words {
            [name, start, args @ ..]
                if name.eq_ignore_ascii_case("aprs") && start.eq_ignore_ascii_case("start") =>
            {
                Ok(Self::StartAprs(StartArgs::parse(args)?))
            }
            _ => RadioCommand::parse(words).map(Self::Radio),
        }
    }

    /// Read a command that works in every mode of a session. `None` stands for
    /// another word.
    pub(crate) fn of_every_mode(words: &[&str]) -> Option<AppResult<Self>> {
        let (name, args) = words.split_first()?;
        Some(match name.to_lowercase().as_str() {
            "help" | "?" => Help::parse(args).map(Self::Help),
            "quit" | "exit" | "q" => no_value("quit", args).map(|()| Self::Quit),
            "last" | "repeat" => {
                optional("last", args, count).map(|count| Self::Last(count.unwrap_or(1)))
            }
            "verbose" => {
                optional("verbose", args, |word| switch(word, "verbose state")).map(Self::Verbose)
            }
            "quiet" => no_value("quiet", args).map(|()| Self::Verbose(Some(false))),
            "confirm" => {
                optional("confirm", args, |word| switch(word, "confirm state")).map(Self::Confirm)
            }
            "check" => no_value("check", args).map(|()| Self::Check),
            "dstar" => parse_dstar_command(words)
                .map(Self::Dstar)
                .map_err(Into::into),
            _ => return None,
        })
    }

    /// Read the command of a command line. The program ends after it.
    ///
    /// # Errors
    ///
    /// Those of [`Self::parse`]. It is also an error when the command only
    /// prepares others, or needs what an earlier one of the same session did.
    pub(crate) fn parse_alone(words: &[&str]) -> AppResult<Self> {
        let command = Self::parse(words)?;
        let args = words.get(1..).unwrap_or_default();
        // How many words name the command.
        let count = match &command {
            Self::Last(_) | Self::Verbose(_) | Self::Confirm(_) => 1,
            Self::StartAprs(_) | Self::Radio(RadioCommand::Tune(Tune::Restore | Tune::Accept)) => 2,
            Self::Radio(RadioCommand::EditChannels(_)) if !channel::works_alone(args)? => 2,
            Self::Radio(RadioCommand::Profile(_)) if !profile::works_alone(args)? => 2,
            _ => return Ok(command),
        };
        let name = words.get(..count).unwrap_or(words).join(" ");
        Err(format!(
            "{name} works only in a session.\n\
             Start thd75-repl without a command, or with --script."
        )
        .into())
    }
}

impl Help {
    fn parse(words: &[&str]) -> AppResult<Self> {
        match words {
            [] => Ok(Self::Commands),
            [word, ..] if word.eq_ignore_ascii_case("all") => Ok(Self::All),
            [word, ..] => help_text::topic(word)
                .map(Self::About)
                .ok_or_else(|| format!("no help about {word:?}. help lists the commands.").into()),
        }
    }
}

/// A command of a radio that takes commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RadioCommand {
    /// Read a value.
    Show(Value),
    /// Change a value.
    Set(Setting),
    Status,
    Vfo(Band),
    /// `channels`: the first and the last of them.
    Channels(RegularChannel, RegularChannel),
    /// `channel` with these words after it. `channel::Editor` reads them.
    EditChannels(Vec<String>),
    /// `profile` with these words after it. `profile::Editor` reads them.
    Profile(Vec<String>),
    Tune(Tune),
    /// `urcall`: the D-STAR destinations.
    Destinations,
    /// `bt pairing`.
    Pairing,
    /// `fm on` and `fm off`, a setting in the memory of the radio.
    FmRadio(bool),
    /// `tnc` with a mode. Without a band it stays on its band.
    Tnc(TncMode, Option<TncDataBand>),
    Health,
    WatchBattery {
        period: Duration,
        /// How long. Without it, until Ctrl-C.
        duration: Option<Duration>,
    },
    /// `monitor`, for this time or until Ctrl-C.
    Monitor(Option<Duration>),
}

/// A value that the radio tells in one answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Value {
    Model,
    Battery,
    Clock,
    Frequency(Band),
    Meter(Band),
    Step(Band),
    Mode(Band),
    Squelch(Band),
    Power(Band),
    Attenuator(Band),
    OperationBand,
    DualBand,
    UsbOutput,
    Channel(RegularChannel),
    GpsFix,
    Callsign(DstarSlot),
    CallsignSlot,
    Bluetooth,
    FmRadio,
    Vox,
    VoxGain,
    VoxDelay,
    BeaconMode,
    Tnc,
}

/// A new value for the radio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Setting {
    Up(Band),
    Down(Band),
    Step(Band, StepSize),
    Mode(Band, OperatingMode),
    Squelch(Band, SquelchLevel),
    Power(Band, PowerLevel),
    Attenuator(Band, bool),
    OperationBand(Band),
    DualBand(bool),
    UsbOutput(UsbAudioOutput),
    Recall(Band, RegularChannel),
    Gps(GpsSettings),
    Callsign(DstarSlot, DstarCallsignEntry),
    ClearCallsign(DstarSlot),
    CallsignSlot(DstarSlot),
    Bluetooth(bool),
    Vox(bool),
    VoxGain(VoxGain),
    VoxDelay(VoxDelay),
    BeaconMode(BeaconMode),
}

/// What `tune` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tune {
    /// Go there step by step.
    Steps(Band, Frequency),
    /// `direct`: go there at once, with a command of the radio.
    Direct(Band, Frequency),
    /// `dv-mcp`: go there at once on band B, with a page of the memory as well.
    DvMcp(Frequency),
    /// Show the last change at once.
    Journal,
    /// Undo it.
    Restore,
    /// Keep it.
    Accept,
}

impl RadioCommand {
    fn parse(words: &[&str]) -> AppResult<Self> {
        let (name, args) = words.split_first().unwrap_or((&"", &[]));
        let kept = || args.iter().map(|&word| word.to_owned()).collect();
        Ok(match name.to_lowercase().as_str() {
            "status" => no_value("status", args).map(|()| Self::Status)?,
            "vfo" => Self::Vfo(one_band("vfo", args)?),
            "channel" if !matches!(args, [number] if number.parse::<u16>().is_ok()) => {
                Self::EditChannels(kept())
            }
            "channels" => {
                let (first, last) = channel_range(args)?;
                Self::Channels(first, last)
            }
            "profile" => Self::Profile(kept()),
            "tune" => Self::Tune(tune(args)?),
            "urcall" | "ur" if args.is_empty() => Self::Destinations,
            "urcall" | "ur" => {
                return Err("urcall only shows the destination. See help urcall.".into());
            }
            "bluetooth" | "bt" if matches!(args, [word] if word.eq_ignore_ascii_case("pairing")) => {
                Self::Pairing
            }
            "fm" => optional("fm", args, |word| switch(word, "FM receiver state"))?
                .map_or(Self::Show(Value::FmRadio), Self::FmRadio),
            "tnc" => tnc(args)?,
            "health" => health(args)?,
            "monitor" => Self::Monitor(match args {
                [] => None,
                [limit] if let Some(limit) = seconds(limit) => Some(limit),
                _ => return Err(wrong_form("monitor")),
            }),
            "lock" => {
                let message = "no command can show or set the key lock. Use the radio itself.";
                return Err(message.into());
            }
            "aprs" if matches!(args, [word] if word.eq_ignore_ascii_case("stop")) => {
                return Err("aprs stop ends APRS mode, which is not on.".into());
            }
            "aprs" => return Err(wrong_form("aprs")),
            name => return Self::of_one_value(name, args),
        })
    }

    /// Read a command that shows or changes one value.
    fn of_one_value(name: &str, args: &[&str]) -> AppResult<Self> {
        let show = |name, value| no_value(name, args).map(|()| Self::Show(value));
        Ok(match name {
            "id" | "identify" => show("id", Value::Model)?,
            "battery" | "bat" => show("battery", Value::Battery)?,
            "clock" | "time" => show("clock", Value::Clock)?,
            "freq" | "frequency" => Self::Show(Value::Frequency(one_band("freq", args)?)),
            "meter" | "smeter" => Self::Show(Value::Meter(one_band("meter", args)?)),
            "up" => Self::Set(Setting::Up(one_band("up", args)?)),
            "down" => Self::Set(Setting::Down(one_band("down", args)?)),
            "step" => {
                let index = |word: &str| number(word, "step index", StepSize::COUNT - 1);
                Self::of_band("step", args, index, Value::Step, Setting::Step)?
            }
            "mode" => Self::of_band("mode", args, mode, Value::Mode, Setting::Mode)?,
            "squelch" | "sq" => {
                let level = |word: &str| number(word, "squelch level", SquelchLevel::MAX);
                Self::of_band("squelch", args, level, Value::Squelch, Setting::Squelch)?
            }
            "power" | "pwr" => Self::of_band("power", args, power, Value::Power, Setting::Power)?,
            "attenuator" | "att" => {
                let state = |word: &str| switch(word, "attenuator state");
                Self::of_band("att", args, state, Value::Attenuator, Setting::Attenuator)?
            }
            "band" => {
                let target = optional("band", args, band)?;
                Self::show_or_set(target, Value::OperationBand, Setting::OperationBand)
            }
            "dualband" | "dual" => {
                let state = optional("dualband", args, |word| switch(word, "dual-band state"))?;
                Self::show_or_set(state, Value::DualBand, Setting::DualBand)
            }
            "ifout" | "usbout" => {
                let target = optional("ifout", args, usb_output)?;
                Self::show_or_set(target, Value::UsbOutput, Setting::UsbOutput)
            }
            "ch" | "channel" => match args {
                [number] => Self::Show(Value::Channel(number.parse()?)),
                _ => return Err(wrong_form("ch")),
            },
            "recall" => match args {
                [target, number] => Self::Set(Setting::Recall(band(target)?, number.parse()?)),
                _ => return Err(wrong_form("recall")),
            },
            "gps" => gps(args)?,
            "callsign" => callsign(args)?,
            "slot" => match args {
                [] => Self::Show(Value::CallsignSlot),
                [slot] if let Some(slot) = parse_slot(slot) => {
                    Self::Set(Setting::CallsignSlot(slot))
                }
                _ => return Err("slot takes no argument or one slot 1 through 6".into()),
            },
            "bluetooth" | "bt" => {
                let state = optional("bt", args, |word| switch(word, "Bluetooth state"))?;
                Self::show_or_set(state, Value::Bluetooth, Setting::Bluetooth)
            }
            "vox" => vox(args)?,
            "beaconmode" => {
                let source = optional("beaconmode", args, beacon_mode)?;
                Self::show_or_set(source, Value::BeaconMode, Setting::BeaconMode)
            }
            _ => return Err(output::unknown_command(name).into()),
        })
    }

    /// Without a new value, a command shows the present one.
    fn show_or_set<T>(value: Option<T>, show: Value, set: impl FnOnce(T) -> Setting) -> Self {
        value.map_or(Self::Show(show), |value| Self::Set(set(value)))
    }

    /// Read `[a or b]` or `<a or b> <value>`. Without a word it is band A.
    fn of_band<T>(
        name: &str,
        args: &[&str],
        read: impl FnOnce(&str) -> AppResult<T>,
        show: impl FnOnce(Band) -> Value,
        set: impl FnOnce(Band, T) -> Setting,
    ) -> AppResult<Self> {
        Ok(match args {
            [target, value] => Self::Set(set(band(target)?, read(value)?)),
            _ => Self::Show(show(one_band(name, args)?)),
        })
    }
}

/// The words do not have the form that the help shows.
fn wrong_form(name: &str) -> BoxedError {
    let syntax = help_text::syntax(name).join("\n");
    format!("this is not how {name} is written.\n{syntax}").into()
}

/// Check that no word follows the name of a command.
fn no_value(name: &str, args: &[&str]) -> AppResult<()> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(format!("{name} takes no more words.").into())
    }
}

/// Read `[value]`.
fn optional<T>(
    name: &str,
    args: &[&str],
    read: impl FnOnce(&str) -> AppResult<T>,
) -> AppResult<Option<T>> {
    match args {
        [] => Ok(None),
        [word] => read(word).map(Some),
        _ => Err(wrong_form(name)),
    }
}

/// Read `[a or b]`. Without a word it is band A.
fn one_band(name: &str, args: &[&str]) -> AppResult<Band> {
    Ok(optional(name, args, band)?.unwrap_or(Band::A))
}

fn band(word: &str) -> AppResult<Band> {
    match word.to_lowercase().as_str() {
        "a" | "0" => Ok(Band::A),
        "b" | "1" => Ok(Band::B),
        _ => Err(format!("invalid band {word:?}. Use a or b.").into()),
    }
}

/// Read `on` or `off`, or a word that means the same.
fn switch(word: &str, what: &str) -> AppResult<bool> {
    match word.to_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Ok(true),
        "off" | "false" | "0" | "no" => Ok(false),
        _ => Err(format!("invalid {what} {word:?}. Use on or off.").into()),
    }
}

/// Read a number that has the type `T` from 0 to `max`.
fn number<T: TryFrom<u8>>(word: &str, what: &str, max: u8) -> AppResult<T> {
    let number = word.parse::<u8>().ok();
    number
        .and_then(|number| T::try_from(number).ok())
        .ok_or_else(|| format!("invalid {what} {word:?}. Use a number from 0 to {max}.").into())
}

/// Read a time in whole seconds.
fn seconds(word: &str) -> Option<Duration> {
    let seconds = word.parse::<NonZeroU32>().ok()?;
    Some(Duration::from_secs(u64::from(seconds.get())))
}

/// Read the number of lines for `last`.
fn count(word: &str) -> AppResult<usize> {
    if word.eq_ignore_ascii_case("all") {
        // The replay ends with what the history holds.
        return Ok(usize::MAX);
    }
    word.parse()
        .map_err(|_| format!("invalid count {word:?}. Use a number or \"all\".").into())
}

fn mode(word: &str) -> AppResult<OperatingMode> {
    Ok(match word.to_lowercase().as_str() {
        "fm" => OperatingMode::Fm,
        "nfm" => OperatingMode::Nfm,
        "am" => OperatingMode::Am,
        "dv" => OperatingMode::Dv,
        "lsb" => OperatingMode::Lsb,
        "usb" => OperatingMode::Usb,
        "cw" => OperatingMode::Cw,
        "dr" => OperatingMode::Dr,
        "wfm" => OperatingMode::Wfm,
        _ => {
            return Err(format!(
                "unknown mode: {word}\nValid modes: fm, nfm, am, dv, lsb, usb, cw, dr, wfm"
            )
            .into());
        }
    })
}

fn power(word: &str) -> AppResult<PowerLevel> {
    Ok(match word.to_lowercase().as_str() {
        "high" | "h" => PowerLevel::High,
        "medium" | "med" | "m" => PowerLevel::Medium,
        "low" | "l" => PowerLevel::Low,
        "extra-low" | "el" | "elow" => PowerLevel::ExtraLow,
        _ => {
            return Err(format!(
                "unknown power level: {word}\nValid levels: high, medium, low, extra-low"
            )
            .into());
        }
    })
}

fn usb_output(word: &str) -> AppResult<UsbAudioOutput> {
    Ok(match word.to_lowercase().as_str() {
        "audio" | "af" => UsbAudioOutput::Audio,
        "intermediate-frequency" | "if" => UsbAudioOutput::IntermediateFrequency,
        "detect" => UsbAudioOutput::Detect,
        _ => return Err(format!("unknown output {word:?}. Use af, if, or detect.").into()),
    })
}

fn beacon_mode(word: &str) -> AppResult<BeaconMode> {
    Ok(match word.to_lowercase().as_str() {
        "manual" => BeaconMode::Manual,
        "ptt" => BeaconMode::Ptt,
        "auto" => BeaconMode::Auto,
        "smart" | "smartbeaconing" => BeaconMode::SmartBeaconing,
        _ => {
            return Err(format!(
                "unknown beacon mode: {word}\nValid modes: manual, ptt, auto, smart"
            )
            .into());
        }
    })
}

/// Read `[off, aprs or kiss] [a or b]`.
fn tnc(args: &[&str]) -> AppResult<RadioCommand> {
    let (mode, target) = match args {
        [] => return Ok(RadioCommand::Show(Value::Tnc)),
        [mode] => (mode, None),
        [mode, target] => (mode, Some(target)),
        _ => return Err(wrong_form("tnc")),
    };
    let mode = match mode.to_lowercase().as_str() {
        "off" => TncMode::Off,
        "aprs" => TncMode::Aprs,
        "kiss" => TncMode::Kiss,
        _ => {
            return Err(format!(
                "unknown TNC mode: {mode}\n\
                 Valid modes: off, aprs, kiss. For APRS by this program use aprs start."
            )
            .into());
        }
    };
    let target = target.map(|word| band(word)).transpose()?;
    let data_band = target.map(|band| match band {
        Band::A => TncDataBand::A,
        Band::B => TncDataBand::B,
    });
    Ok(RadioCommand::Tnc(mode, data_band))
}

fn tune(args: &[&str]) -> AppResult<Tune> {
    let is = |word: &str, name: &str| word.eq_ignore_ascii_case(name);
    let frequency = Frequency::from_mhz_str;
    Ok(match args {
        [word] if is(word, "journal") => Tune::Journal,
        [word] if is(word, "restore") => Tune::Restore,
        [word] if is(word, "accept") => Tune::Accept,
        [target, word] => Tune::Steps(band(target)?, frequency(word)?),
        [target, word, method] if is(method, "direct") => {
            Tune::Direct(band(target)?, frequency(word)?)
        }
        [target, word, method] if is(method, "dv-mcp") && matches!(band(target), Ok(Band::B)) => {
            Tune::DvMcp(frequency(word)?)
        }
        _ => return Err(wrong_form("tune")),
    })
}

/// Read `[first] [end]`, and return the first and the last channel.
///
/// The end is not part of the range. Without it, the range has 20 channels, or
/// as many as there are.
fn channel_range(args: &[&str]) -> AppResult<(RegularChannel, RegularChannel)> {
    let (first, end) = match args {
        [] => ("0", None),
        [first] => (*first, None),
        [first, end] => (*first, Some(end)),
        _ => return Err(wrong_form("channels")),
    };
    let first: RegularChannel = first.parse()?;
    let Some(end) = end else {
        let mut channels = RegularChannel::all().skip(first.into()).take(20);
        return Ok((first, channels.next_back().unwrap_or(first)));
    };
    let last = end
        .parse()
        .ok()
        .and_then(|end: u16| RegularChannel::new(end.checked_sub(1)?).ok())
        .filter(|last| *last >= first)
        .ok_or_else(|| {
            format!(
                "the end must be a number from {} to {}, not {end}",
                first.as_raw() + 1,
                RegularChannel::COUNT
            )
        })?;
    Ok((first, last))
}

/// Read `fix` or `<on or off> <on or off>`.
fn gps(args: &[&str]) -> AppResult<RadioCommand> {
    match args {
        [word] if word.eq_ignore_ascii_case("fix") => Ok(RadioCommand::Show(Value::GpsFix)),
        [receiver, output] => Ok(RadioCommand::Set(Setting::Gps(
            GpsSettings::new()
                .with_enabled(switch(receiver, "GPS state")?)
                .with_pc_output(switch(output, "PC output state")?),
        ))),
        _ => Err(wrong_form("gps")),
    }
}

/// Read `<slot>`, `<slot> <callsign> [memo]` or `<slot> none`.
///
/// A callsign and a memo keep their case and are one word each.
fn callsign(args: &[&str]) -> AppResult<RadioCommand> {
    let is_none = |word: &str| word.eq_ignore_ascii_case("none");
    let parsed = args
        .split_first()
        .and_then(|(slot, values)| Some((parse_slot(slot)?, values)));
    let (slot, call, memo) = match parsed {
        Some((slot, [])) => return Ok(RadioCommand::Show(Value::Callsign(slot))),
        Some((slot, [word])) if is_none(word) => {
            return Ok(RadioCommand::Set(Setting::ClearCallsign(slot)));
        }
        Some((slot, [call])) => (slot, call, ""),
        Some((slot, [call, memo])) if !is_none(call) => (slot, call, *memo),
        _ => {
            return Err(
                "callsign takes a slot 1 through 6, then optionally CALL [MEMO] or none".into(),
            );
        }
    };
    let (Ok(call), Ok(memo)) = (DstarCallsign::new(call), DstarMemo::new(memo)) else {
        return Err("a callsign has up to 8 and a memo up to 4 ASCII characters, no comma".into());
    };
    let entry = DstarCallsignEntry::new(call, memo);
    Ok(RadioCommand::Set(Setting::Callsign(slot, entry)))
}

fn parse_slot(word: &str) -> Option<DstarSlot> {
    DstarSlot::new(word.parse().ok()?).ok()
}

/// Read `[on or off]`, `gain [number]` or `delay [number]`.
fn vox(args: &[&str]) -> AppResult<RadioCommand> {
    if let [word, values @ ..] = args {
        if word.eq_ignore_ascii_case("gain") {
            let level = |word: &str| number(word, "VOX gain", VoxGain::MAX);
            let level = optional("vox", values, level)?;
            return Ok(RadioCommand::show_or_set(
                level,
                Value::VoxGain,
                Setting::VoxGain,
            ));
        }
        if word.eq_ignore_ascii_case("delay") {
            let time = |word: &str| number(word, "VOX delay", VoxDelay::MAX);
            let time = optional("vox", values, time)?;
            return Ok(RadioCommand::show_or_set(
                time,
                Value::VoxDelay,
                Setting::VoxDelay,
            ));
        }
    }
    let state = optional("vox", args, |word| {
        switch(word, "VOX state").map_err(|_| wrong_form("vox"))
    })?;
    Ok(RadioCommand::show_or_set(state, Value::Vox, Setting::Vox))
}

/// Read nothing or `watch <seconds> [seconds in all]`.
fn health(args: &[&str]) -> AppResult<RadioCommand> {
    let times = match args {
        [] => return Ok(RadioCommand::Health),
        [word, times @ ..] if word.eq_ignore_ascii_case("watch") => times,
        _ => return Err(wrong_form("health")),
    };
    let (period, duration) = match times {
        [period] => (seconds(period), None),
        [period, duration] if let Some(duration) = seconds(duration) => {
            (seconds(period), Some(duration))
        }
        _ => (None, None),
    };
    let period = period.ok_or_else(|| wrong_form("health"))?;
    Ok(RadioCommand::WatchBattery { period, duration })
}
