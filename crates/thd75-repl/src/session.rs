//! A session: the connection to one radio, and the commands that go over it.
//!
//! They come from the prompt or from a script, or it is the only one of a
//! command line.

use std::collections::VecDeque;
use std::io::{self, IsTerminal as _};

use cli_console::prompt::Prompt;
use cli_console::{Exit, aprintln};
use kenwood_thd75::transport::EitherTransport;
use kenwood_thd75::{Error, LinkDiagnosis, Radio};
use mmdvm::dstar::DstarModemConfig;

use crate::aprs_args::StartArgs;
use crate::command::{Command, CommandError, CommandResult, RadioCommand};
use crate::script::Script;
use crate::signals::{CriticalSignalGuard, SignalRouter};
use crate::transport::EndpointInterface;
use crate::{
    AppResult, DstarStartError, RestoredCat, StartupFailure, aprs_mode, cat_monitor, channel,
    check, check_dstar_modem, commands, confirm, finish_with_cleanup, guide_exit_terminal_mode,
    help_text, journal, output, print_help, profile, verbosity, words,
};

/// What a session starts with.
#[derive(Debug)]
pub(crate) struct SessionOptions {
    /// Path or address of the radio, for messages.
    pub(crate) label: String,
    pub(crate) interface: EndpointInterface,
    /// One of the commands is `dstar start`, which needs a D-STAR modem.
    pub(crate) needs_modem: bool,
    /// The user will turn DV Gateway mode off.
    pub(crate) exit_terminal_mode: bool,
}

/// One connection to a radio, and what the commands keep from one to the next.
pub(crate) struct Session {
    /// `None` when the connection is closed.
    state: Option<State>,
    interface: EndpointInterface,
    editors: Editors,
    signals: SignalRouter,
}

/// What the connection carries.
enum State {
    /// The commands of the radio (CAT).
    Cat(Box<Radio<EitherTransport>>),
    /// The D-STAR modem of the radio (MMDVM), which takes no commands. Its
    /// answer does not tell which mode Menu 650 selects.
    Mmdvm(Box<Radio<EitherTransport>>),
    /// The packets of APRS (KISS). A signal goes to the guard, because the radio
    /// must leave this mode before the program ends.
    Aprs(Box<aprs_mode::Station>, CriticalSignalGuard),
}

/// What `tune`, `channel` and `profile` keep from one command to the next.
#[derive(Default)]
struct Editors {
    tuning: journal::Journal,
    channels: channel::Editor,
    profiles: profile::Editor,
}

impl Editors {
    /// The editors of a session. With a scripted radio they do not use the files
    /// of the user.
    fn new(transport: &EitherTransport) -> Self {
        #[cfg(feature = "testing")]
        if matches!(transport, EitherTransport::Mock(_)) {
            return Self {
                tuning: journal::Journal::simulated(),
                channels: channel::Editor::simulated(),
                profiles: profile::Editor::simulated(),
            };
        }
        #[cfg(not(feature = "testing"))]
        let _ = transport;
        Self::default()
    }
}

impl Session {
    /// Find out what the radio answers, and print it. From here on, a signal
    /// ends the program at once only if no operation holds it back.
    ///
    /// # Errors
    ///
    /// No commands can follow. The connection is closed.
    pub(crate) async fn start(
        transport: EitherTransport,
        options: SessionOptions,
    ) -> AppResult<Self> {
        let editors = Editors::new(&transport);
        let radio = Radio::new(transport);
        let signals = match SignalRouter::install() {
            Ok(signals) => signals,
            Err(error) => {
                let closed = radio.disconnect().await.map_err(Into::into);
                return finish_with_cleanup(Err(error), closed);
            }
        };
        let interface = options.interface;
        Ok(Self {
            state: Some(connect(radio, options).await?),
            interface,
            editors,
            signals,
        })
    }

    /// Run one command and close the connection.
    ///
    /// `name` is the first word of the command. The exit code is 1 when the user
    /// did not confirm a transmission.
    ///
    /// # Errors
    ///
    /// The command or the end of the connection failed.
    pub(crate) async fn run_alone(mut self, name: &str, command: Command) -> AppResult<Exit> {
        let result = match cli_console::check() {
            Ok(()) => self.execute(name, command).await,
            Err(error) => Err(error.into()),
        };
        let result = match result {
            Ok(()) if self.lacks_an_answer() => {
                Err("the radio did not finish an answer. Enter the command again.".into())
            }
            Ok(()) => Ok(Exit::Success),
            Err(CommandError::NotConfirmed) => Ok(Exit::Failure),
            Err(CommandError::Failed(error) | CommandError::SessionEnds(error)) => Err(error),
        };
        finish_with_cleanup(result, self.close().await)
    }

    /// Run the commands of a script, or those that the user enters at the
    /// prompt, until `quit` or the end of the input. Then close the connection.
    ///
    /// # Errors
    ///
    /// The session had to end earlier, or the end of the connection failed. A
    /// command that failed is no error.
    pub(crate) async fn run(mut self, script: Option<Script>) -> AppResult<()> {
        let result = self.run_lines(script).await;
        finish_with_cleanup(result, self.close().await)?;
        aprintln!("{}", output::goodbye());
        Ok(())
    }

    async fn run_lines(&mut self, script: Option<Script>) -> AppResult<()> {
        let mut input = if let Some(script) = script {
            Input::Script(script.into_commands().into())
        } else {
            let takes_commands = matches!(self.state, Some(State::Cat(_)));
            aprintln!("{}", output::start_hint(takes_commands));
            Input::Prompt(Prompt::new()?)
        };
        loop {
            // Nobody can follow a session whose output fails.
            cli_console::check()?;
            let Some(line) = self.next_line(&mut input).await? else {
                return Ok(());
            };
            let words: Vec<_> = line.split_whitespace().collect();
            let Some(name) = words.first().map(|word| word.to_lowercase()) else {
                continue;
            };
            match self.run_words(&name, &words).await {
                Ok(Next::Quit) => return Ok(()),
                Ok(Next::Command) | Err(CommandError::NotConfirmed) => {}
                Err(CommandError::Failed(error)) => aprintln!("{}", output::error(error)),
                Err(CommandError::SessionEnds(error)) => return Err(error),
            }
            self.repair().await?;
        }
    }

    /// Wait for the next line. `None` is the end of the input.
    ///
    /// A signal ends the wait and the session. It must not end the program at
    /// once, because the prompt has to put the terminal back.
    async fn next_line(&mut self, input: &mut Input) -> AppResult<Option<String>> {
        let signals = &self.signals;
        if let Some(State::Aprs(_, guard)) = &mut self.state {
            return input.next("aprs> ", signals, guard).await;
        }
        let mut guard = signals.begin_critical()?;
        let line = input.next("d75> ", signals, &mut guard).await?;
        guard.finish()?;
        Ok(line)
    }

    /// Run a command of the session. `name` is the first of its words, in small
    /// letters.
    async fn run_words(&mut self, name: &str, words: &[&str]) -> CommandResult<Next> {
        let command = match Command::of_every_mode(words) {
            Some(command) => command?,
            None if matches!(self.state, Some(State::Aprs(..))) => {
                self.run_in_aprs_mode(name, words).await?;
                return Ok(Next::Command);
            }
            None => {
                // In DV Gateway mode it would not matter how it is written.
                let _radio = radio(&mut self.state, name)?;
                Command::parse(words)?
            }
        };
        if matches!(command, Command::Quit) {
            return Ok(Next::Quit);
        }
        self.execute(name, command).await?;
        Ok(Next::Command)
    }

    /// Run a command that has been read.
    async fn execute(&mut self, name: &str, command: Command) -> CommandResult {
        match command {
            Command::Help(help) => print_help(&help, self.commands()),
            Command::Quit => {}
            Command::Last(count) => {
                if cli_console::replay(count) == 0 {
                    aprintln!("There are no lines to repeat.");
                }
            }
            Command::Verbose(value) => {
                let value = value.unwrap_or_else(|| !verbosity::is_verbose());
                verbosity::set_verbose(value);
                aprintln!("Verbose output: {}", output::on_off(value));
            }
            Command::Confirm(value) => {
                let value = value.unwrap_or_else(|| !confirm::is_required());
                confirm::set_required(value);
                aprintln!("Transmit confirmation: {}", output::on_off(value));
            }
            // The report is the answer here. Only the `check` subcommand turns
            // the result into an exit code.
            Command::Check => {
                let _passed = check::run();
            }
            Command::Dstar(config) => self.check_dstar_modem(config).await?,
            Command::StartAprs(args) => self.start_aprs(name, args).await?,
            Command::Radio(command) => self.run_on_radio(name, command).await?,
        }
        Ok(())
    }

    /// The commands that `help` lists.
    const fn commands(&self) -> &'static str {
        match self.state {
            Some(State::Mmdvm(_)) => help_text::MMDVM_COMMANDS,
            Some(State::Aprs(..)) => help_text::APRS_COMMANDS,
            Some(State::Cat(_)) | None => help_text::CAT_COMMANDS,
        }
    }

    async fn run_on_radio(&mut self, name: &str, command: RadioCommand) -> CommandResult {
        let radio = radio(&mut self.state, name)?;
        let signals = &self.signals;
        match command {
            RadioCommand::Show(value) => commands::show(radio, value).await,
            RadioCommand::Set(setting) => commands::set(radio, &setting, self.interface).await,
            RadioCommand::Status => {
                commands::status(radio).await;
                Ok(())
            }
            RadioCommand::Vfo(band) => commands::vfo(radio, band).await,
            RadioCommand::Channels(first, last) => commands::channels(radio, first, last).await,
            RadioCommand::EditChannels(operation) => {
                let editor = &mut self.editors.channels;
                editor.run(radio, &words(&operation), signals).await
            }
            RadioCommand::Profile(operation) => {
                let editor = &mut self.editors.profiles;
                editor.run(radio, &words(&operation), signals).await
            }
            RadioCommand::Tune(tune) => {
                commands::tune(radio, tune, &mut self.editors.tuning, signals).await
            }
            RadioCommand::Destinations => commands::destinations(radio).await,
            RadioCommand::Pairing => commands::pairing(radio, self.interface).await,
            RadioCommand::FmRadio(on) => commands::set_fm_radio(radio, on, signals).await,
            RadioCommand::Tnc(mode, data_band) => commands::set_tnc(radio, mode, data_band).await,
            RadioCommand::Health => {
                cat_monitor::health(radio);
                Ok(())
            }
            RadioCommand::WatchBattery { period, duration } => {
                cat_monitor::watch_battery(radio, period, duration, signals).await
            }
            RadioCommand::Monitor(duration) => {
                cat_monitor::watch_changes(radio, duration, signals).await
            }
        }
    }

    /// Whether a part of an answer can still be on its way.
    fn lacks_an_answer(&self) -> bool {
        matches!(&self.state, Some(State::Cat(radio)) if radio.cat_recovery_required())
    }

    /// Make sure that the next command does not get the answer of the last one.
    async fn repair(&mut self) -> AppResult<()> {
        let Some(State::Cat(radio)) = &mut self.state else {
            return Ok(());
        };
        if !radio.cat_recovery_required() {
            return Ok(());
        }
        aprintln!("The radio did not finish an answer. Repairing the connection.");
        if let Err(error) = radio.recover_cat().await {
            return Err(format!("repairing the connection failed: {error}").into());
        }
        aprintln!("The connection works again.");
        Ok(())
    }

    /// Run `dstar start`. After a failure the connection is closed.
    async fn check_dstar_modem(&mut self, config: DstarModemConfig) -> CommandResult {
        let radio = match self.state.take() {
            Some(State::Mmdvm(radio)) => radio,
            other => {
                self.state = other;
                return Err(CommandError::Failed(
                    DstarStartError::RequiresTerminal.into(),
                ));
            }
        };
        let radio = check_dstar_modem(*radio, config, &self.signals)
            .await
            .map_err(CommandError::SessionEnds)?;
        self.state = Some(State::Mmdvm(Box::new(radio)));
        Ok(())
    }

    /// Run `aprs start`. If the radio does not take commands again after a
    /// failure, the connection is closed.
    async fn start_aprs(&mut self, name: &str, args: StartArgs) -> CommandResult {
        let _radio = radio(&mut self.state, name)?;
        commands::confirm_transmit().await?;
        // From here on a signal must not end the program before the radio has
        // left the mode again.
        let guard = self.signals.begin_critical()?;
        let radio = match self.state.take() {
            Some(State::Cat(radio)) => radio,
            other => {
                self.state = other;
                return Err("the connection does not take commands".into());
            }
        };
        let (radio, error) = match aprs_mode::start(*radio, args).await {
            Ok(station) => {
                self.state = Some(State::Aprs(Box::new(station), guard));
                return Ok(());
            }
            Err(failure) => *failure,
        };
        let error = format!("entering APRS mode: {error}").into();
        guard.finish_command(Err(if let Some(radio) = radio {
            self.state = Some(State::Cat(Box::new(radio)));
            CommandError::Failed(error)
        } else {
            CommandError::SessionEnds(error)
        }))
    }

    /// Run a command that only exists in APRS mode. A signal ends the session.
    async fn run_in_aprs_mode(&mut self, name: &str, words: &[&str]) -> CommandResult {
        if matches!(words, [_, stop] if name == "aprs" && stop.eq_ignore_ascii_case("stop")) {
            return self.stop_aprs().await;
        }
        let Some(State::Aprs(station, guard)) = &mut self.state else {
            return Err("APRS mode is not on.".into());
        };
        let command = aprs_mode::run(station, name, words, &self.signals);
        tokio::select! {
            biased;
            result = command => result.map_err(CommandError::SessionEnds),
            error = guard.interrupted() => Err(error.into()),
        }
    }

    /// Run `aprs stop`. After a failure the connection is closed.
    async fn stop_aprs(&mut self) -> CommandResult {
        let (station, guard) = match self.state.take() {
            Some(State::Aprs(station, guard)) => (station, guard),
            other => {
                self.state = other;
                return Err("APRS mode is not on.".into());
            }
        };
        let result = aprs_mode::stop(*station).await;
        guard.finish_command(match result {
            Ok(radio) => {
                self.state = Some(State::Cat(Box::new(radio)));
                Ok(())
            }
            Err(error) => Err(CommandError::SessionEnds(error)),
        })
    }

    /// Leave APRS mode if it is on, and close the connection.
    async fn close(&mut self) -> AppResult<()> {
        match self.state.take() {
            None => Ok(()),
            Some(State::Cat(radio) | State::Mmdvm(radio)) => {
                radio.disconnect().await.map_err(Into::into)
            }
            Some(State::Aprs(station, guard)) => {
                let ended = aprs_mode::shut_down(*station).await;
                finish_with_cleanup(ended, guard.finish().map_err(Into::into))
            }
        }
    }
}

/// How a session goes on after a line.
enum Next {
    /// With the next command.
    Command,
    /// It ends, after `quit`.
    Quit,
}

/// The radio, if it takes commands. `name` is the command for it.
fn radio<'a>(
    state: &'a mut Option<State>,
    name: &str,
) -> CommandResult<&'a mut Radio<EitherTransport>> {
    match state {
        Some(State::Cat(radio)) => Ok(radio),
        Some(State::Mmdvm(_)) => Err(format!(
            "{name} does not work in DV Gateway mode.\n\
             Set Menu 650 to Off at the radio, then start the program again."
        )
        .into()),
        Some(State::Aprs(..)) | None => Err("the connection does not take commands".into()),
    }
}

/// Where the lines of a session come from.
enum Input {
    /// The commands of a script that are left.
    Script(VecDeque<String>),
    Prompt(Prompt),
}

impl Input {
    /// Wait for the next line, or for a signal, which is the error. `None` is the
    /// end of the input, or Ctrl-C at a terminal.
    async fn next(
        &mut self,
        prompt: &'static str,
        signals: &SignalRouter,
        guard: &mut CriticalSignalGuard,
    ) -> AppResult<Option<String>> {
        let line = async {
            match self {
                Self::Script(commands) => {
                    let command = commands.pop_front();
                    if let Some(command) = &command {
                        aprintln!("{prompt}{command}");
                    }
                    Ok(command)
                }
                Self::Prompt(editor) => edit_line(editor, prompt, signals).await,
            }
        };
        tokio::select! {
            biased;
            error = guard.interrupted() => Err(error.into()),
            line = line => line,
        }
    }
}

/// Wait for a line from the prompt. `None` is the end of the input, or Ctrl-C
/// at a terminal. The guard of the session gets the other signals, and Ctrl-C
/// when the lines come from a pipe.
async fn edit_line(
    editor: &mut Prompt,
    prompt: &str,
    signals: &SignalRouter,
) -> AppResult<Option<String>> {
    // The editor takes Ctrl-C itself, except with a `TERM` such as `dumb`.
    let mut interrupts = io::stdin().is_terminal().then(|| signals.watch());
    let interrupt = async {
        match &mut interrupts {
            Some(interrupts) => interrupts.recv().await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        () = interrupt => Ok(None),
        line = editor.read_line(prompt) => Ok(line?),
    }
}

/// Find out whether the radio takes commands or is a D-STAR modem, and print
/// it. After a failure the connection is closed.
async fn connect(mut radio: Radio<EitherTransport>, options: SessionOptions) -> AppResult<State> {
    let failure = match identify(&mut radio, &options).await {
        Ok(Some(connected)) => {
            aprintln!("{connected}");
            return Ok(State::Cat(Box::new(radio)));
        }
        Ok(None) => match radio.probe_silent_link().await {
            LinkDiagnosis::MmdvmMode if options.exit_terminal_mode => {
                let RestoredCat {
                    radio,
                    identity,
                    firmware,
                } = guide_exit_terminal_mode(radio).await?;
                let connected = output::connected(identity.model, &firmware, &options.label);
                aprintln!("{connected}");
                return Ok(State::Cat(Box::new(radio)));
            }
            LinkDiagnosis::MmdvmMode => {
                aprintln!("{}", output::connected_to_modem(&options.label));
                return Ok(State::Mmdvm(Box::new(radio)));
            }
            diagnosis @ (LinkDiagnosis::ReconnectRequired | LinkDiagnosis::Unresponsive) => {
                let label = options.label;
                StartupFailure::NoCommands { label, diagnosis }.into()
            }
        },
        Err(error) => error,
    };
    finish_with_cleanup(Err(failure), radio.disconnect().await.map_err(Into::into))
}

/// Ask the radio who it is, and return the line that says so. `None` stands for
/// a radio that takes no commands. It may still be a D-STAR modem.
async fn identify(
    radio: &mut Radio<EitherTransport>,
    options: &SessionOptions,
) -> AppResult<Option<String>> {
    // Ask for the model first, which changes nothing. Only when that fails,
    // leave a packet mode, but not when `dstar start` needs the modem.
    let prepared = if options.needs_modem {
        radio.identify().await.map(drop)
    } else {
        radio.prepare_cat_or_retain_for_diagnosis().await
    };
    match prepared {
        // This is the wrong connection.
        Ok(()) if options.needs_modem => return Err(DstarStartError::RequiresTerminal.into()),
        Ok(()) => {}
        Err(error @ Error::OtherModel { .. }) => {
            let label = options.label.clone();
            return Err(StartupFailure::OtherModel { label, error }.into());
        }
        Err(error) => {
            tracing::debug!(%error, "the radio takes no commands; asking for a modem");
            return Ok(None);
        }
    }
    let info = match radio.identify().await {
        Ok(info) => info,
        Err(error) => {
            tracing::debug!(%error, "no second answer about the model; asking for a modem");
            return Ok(None);
        }
    };
    let firmware = match radio.get_firmware_version().await {
        Ok(firmware) => firmware,
        Err(error) => {
            tracing::debug!(%error, "no answer about the firmware; asking for a modem");
            return Ok(None);
        }
    };
    // The library compares it before commands go on after a repair.
    let _serial = radio.get_serial_information().await?;
    Ok(Some(output::connected(
        info.model,
        &firmware,
        &options.label,
    )))
}
