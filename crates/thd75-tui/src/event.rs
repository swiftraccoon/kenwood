//! What reaches the screen, and what goes from it to the radio task.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use crossterm::event::{self, Event, KeyEventKind};
use tokio::sync::mpsc;

use crate::app::Message;
use crate::settings_edit::SettingsEdit;

/// Longest time until the keyboard thread sees that it has to end.
const TICK_RATE: Duration = Duration::from_millis(16);

/// Time to wait for that. After Alt-`[`, with which other keys begin,
/// `crossterm` waits for the rest of such a key, and the thread does not end.
const INPUT_STOP_LIMIT: Duration = Duration::from_millis(500);

/// Most commands that wait while the radio does something.
const COMMAND_CAPACITY: usize = 32;

/// What the radio task can be asked to do.
#[derive(Debug, Clone)]
pub(crate) enum RadioCommand {
    /// Do what was shown in a preview and confirmed with `Y`.
    Reviewed(Box<crate::editor::Action>),
    /// Read the whole memory.
    ReadMemory,
    /// Recall a memory channel.
    TuneChannel {
        band: kenwood_thd75::types::Band,
        channel: kenwood_thd75::types::RegularChannel,
    },
    /// Select the band and go one step up (`UP`).
    FreqUp(kenwood_thd75::types::Band),
    /// Select the band and go one step down (`DW`).
    FreqDown(kenwood_thd75::types::Band),
    /// Set the squelch level (`SQ`).
    SetSquelch {
        band: kenwood_thd75::types::Band,
        level: kenwood_thd75::types::SquelchLevel,
    },
    /// Turn the attenuator on or off (`RA`).
    SetAttenuator {
        band: kenwood_thd75::types::Band,
        enabled: bool,
    },
    /// Set the mode (`MD`). The radio refuses it in some of its states.
    SetOperatingMode {
        band: kenwood_thd75::types::Band,
        mode: kenwood_thd75::types::OperatingMode,
    },
    /// Show one band or both (`DL`).
    SetBandMode(kenwood_thd75::types::BandMode),
    /// Turn Bluetooth on or off (`BT`).
    SetBluetooth(bool),
    /// Turn VOX on or off (`VX`).
    SetVox(bool),
    /// Set the VOX gain (`VG`).
    SetVoxGain(kenwood_thd75::types::VoxGain),
    /// Set the VOX delay (`VD`).
    SetVoxDelay(kenwood_thd75::types::VoxDelay),
    /// Set the speed of packets (`AS`).
    SetPacketDataRate(kenwood_thd75::types::PacketDataRate),
    /// Set the beacon mode (`PT`).
    SetBeaconMode(kenwood_thd75::types::BeaconMode),
    /// Set the GPS receiver and its PC output (`GP`).
    SetGpsSettings(kenwood_thd75::types::GpsSettings),
    /// Set the frequency step (`SF`).
    SetStepSize {
        band: kenwood_thd75::types::Band,
        step: kenwood_thd75::types::StepSize,
    },
    /// Compare one page of the memory, then write the changed setting in it.
    ApplySetting(Box<SettingsEdit>),
    /// Set the transmit power (`PC`).
    SetPower {
        band: kenwood_thd75::types::Band,
        level: kenwood_thd75::types::PowerLevel,
    },
    /// Make the radio a KISS modem and start APRS. It takes no commands then.
    EnterAprs {
        /// The band of the packets.
        band: kenwood_thd75::types::TncDataBand,
        /// The callsign of the station.
        source: ax25_codec::Ax25Address,
    },
    /// End APRS, so that the radio takes commands again.
    ExitAprs,
    /// Transmit an APRS message, and repeat it until it is acknowledged.
    SendAprsMessage {
        addressee: aprs::DirectMessageAddressee,
        text: aprs::MessageText,
    },
}

/// Why a command was not sent to the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandRejection {
    /// Too many commands are waiting.
    Full,
    /// The radio task has ended.
    Closed,
    /// The radio is a KISS modem and takes no commands.
    AprsActive,
    /// The command is for APRS, which is not active.
    AprsEnded,
    /// The radio is lost, and the program searches for it.
    NoConnection,
}
impl std::fmt::Display for CommandRejection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Full => "too many commands are waiting",
            Self::Closed => "the connection is closed",
            Self::AprsActive => "APRS is active, end it first",
            Self::AprsEnded => "APRS is not active",
            Self::NoConnection => "there is no connection to the radio",
        })
    }
}
impl std::error::Error for CommandRejection {}

/// The way of commands to the radio task. It never waits.
#[derive(Debug, Clone)]
pub(crate) struct CommandSender {
    sender: mpsc::Sender<RadioCommand>,
    feedback: mpsc::UnboundedSender<Message>,
}
impl CommandSender {
    /// Send a command. If it is refused, the screen gets it back, too.
    pub(crate) fn send(&self, command: RadioCommand) -> Result<(), CommandRejection> {
        match self.sender.try_send(command) {
            Ok(()) => Ok(()),
            Err(error) => {
                let (reason, command) = match error {
                    mpsc::error::TrySendError::Full(command) => (CommandRejection::Full, command),
                    mpsc::error::TrySendError::Closed(command) => {
                        (CommandRejection::Closed, command)
                    }
                };
                let _feedback = self
                    .feedback
                    .send(Message::CommandRejected { command, reason });
                Err(reason)
            }
        }
    }
}

impl RadioCommand {
    /// Whether the radio leaves its normal mode for this and shows PROG MCP.
    pub(crate) fn uses_programming_mode(&self) -> bool {
        match self {
            Self::ReadMemory | Self::ApplySetting(_) => true,
            Self::Reviewed(action) => action.uses_programming_mode(),
            _ => false,
        }
    }
}

/// The way of commands to the radio task, with room for 32 of them.
/// `feedback` gets the refused ones.
pub(crate) fn command_channel(
    feedback: mpsc::UnboundedSender<Message>,
) -> (CommandSender, mpsc::Receiver<RadioCommand>) {
    let (sender, receiver) = mpsc::channel(COMMAND_CAPACITY);
    (CommandSender { sender, feedback }, receiver)
}

/// The messages of the keyboard and the radio task, in the order they come.
pub(crate) struct EventHandler {
    rx: mpsc::UnboundedReceiver<Message>,
    tx: mpsc::UnboundedSender<Message>,
    cmd_tx: CommandSender,
    input_stop: Arc<AtomicBool>,
    input_thread: Option<std::thread::JoinHandle<()>>,
}

impl EventHandler {
    /// Prepare the messages and the commands. The keyboard is not read yet.
    pub(crate) fn new() -> (Self, mpsc::Receiver<RadioCommand>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = command_channel(tx.clone());

        let input_stop = Arc::new(AtomicBool::new(false));
        (
            Self {
                rx,
                tx,
                cmd_tx,
                input_stop,
                input_thread: None,
            },
            cmd_rx,
        )
    }

    /// Read the keyboard from now on, in one thread of its own.
    pub(crate) fn start_input(&mut self) -> std::io::Result<()> {
        if self.input_thread.is_some() || self.input_stop.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "the keyboard is read already, or no longer",
            ));
        }
        #[cfg(unix)]
        let poll = {
            let keyboard = crate::keyboard::Keyboard::open()?;
            move |timeout| keyboard.poll(timeout, event::poll)
        };
        #[cfg(not(unix))]
        let poll = event::poll;
        let input_tx = self.tx.clone();
        let thread_stop = Arc::clone(&self.input_stop);
        self.input_thread = Some(
            std::thread::Builder::new()
                .name("tui-keyboard".to_owned())
                .spawn(move || {
                    read_input(&thread_stop, &input_tx, poll, event::read);
                })?,
        );
        Ok(())
    }

    /// A way to send messages to the screen.
    pub(crate) fn sender(&self) -> mpsc::UnboundedSender<Message> {
        self.tx.clone()
    }

    /// A way to send commands to the radio task.
    pub(crate) fn command_sender(&self) -> CommandSender {
        self.cmd_tx.clone()
    }

    /// Wait for the next message, at most one tick.
    pub(crate) async fn next(&mut self) -> Message {
        match tokio::time::timeout(TICK_RATE, self.rx.recv()).await {
            Ok(message) => message.unwrap_or(Message::Quit),
            Err(_elapsed)
                if self
                    .input_thread
                    .as_ref()
                    .is_some_and(std::thread::JoinHandle::is_finished) =>
            {
                Message::Quit
            }
            Err(_elapsed) => Message::Tick,
        }
    }

    /// A message that is there already. Keys are left out.
    pub(crate) fn next_result(&mut self) -> Option<Message> {
        loop {
            match self.rx.try_recv().ok()? {
                Message::Key(_) => {}
                message => return Some(message),
            }
        }
    }

    /// Stop reading the keyboard, and wait for its thread.
    ///
    /// A thread that does not end in half a second is left to itself, because it
    /// waits for the rest of a key. It ends with the process.
    pub(crate) async fn stop_input(&mut self) -> Result<(), KeyboardPanicked> {
        self.input_stop.store(true, Ordering::Release);
        let Some(thread) = self.input_thread.take() else {
            return Ok(());
        };
        let end = async {
            while !thread.is_finished() {
                tokio::time::sleep(TICK_RATE).await;
            }
        };
        if tokio::time::timeout(INPUT_STOP_LIMIT, end).await.is_err() {
            tracing::warn!("the keyboard thread goes on, because a key is not complete");
            return Ok(());
        }
        thread.join().map_err(|_panic| KeyboardPanicked)
    }
}

impl Drop for EventHandler {
    fn drop(&mut self) {
        self.input_stop.store(true, Ordering::Release);
    }
}

/// The keyboard thread panicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyboardPanicked;
impl std::fmt::Display for KeyboardPanicked {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("The keyboard thread failed.")
    }
}
impl std::error::Error for KeyboardPanicked {}

fn read_input(
    stop: &AtomicBool,
    sender: &mpsc::UnboundedSender<Message>,
    mut poll: impl FnMut(Duration) -> std::io::Result<bool>,
    mut read: impl FnMut() -> std::io::Result<Event>,
) {
    while !stop.load(Ordering::Acquire) && !sender.is_closed() {
        let result = match poll(TICK_RATE) {
            Ok(false) => continue,
            Ok(true) => read(),
            Err(error) => Err(error),
        };
        let message = match result {
            Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => Message::Key(key),
            Ok(Event::Resize(..)) => Message::Resized,
            Ok(_) => continue,
            Err(error) => {
                let _send = sender.send(Message::TerminalFailure(error));
                return;
            }
        };
        if sender.send(message).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    use super::{CommandRejection, Event, EventHandler, RadioCommand, command_channel, read_input};
    use crate::app::{App, Message};

    #[test]
    fn queue_capacity_and_closed_receiver_preserve_rejected_requests()
    -> Result<(), Box<dyn std::error::Error>> {
        let (feedback, mut feedback_rx) = tokio::sync::mpsc::unbounded_channel();
        let (sender, mut receiver) = command_channel(feedback);
        for _ in 0..32 {
            sender.send(RadioCommand::ReadMemory)?;
        }
        assert_eq!(
            sender.send(RadioCommand::ExitAprs),
            Err(CommandRejection::Full)
        );
        assert!(matches!(
            feedback_rx.try_recv()?,
            Message::CommandRejected {
                command: RadioCommand::ExitAprs,
                reason: CommandRejection::Full
            }
        ));
        receiver.close();
        assert_eq!(
            sender.send(RadioCommand::ReadMemory),
            Err(CommandRejection::Closed)
        );
        assert!(matches!(
            feedback_rx.try_recv()?,
            Message::CommandRejected {
                command: RadioCommand::ReadMemory,
                reason: CommandRejection::Closed
            }
        ));
        Ok(())
    }

    #[test]
    fn closed_ui_receiver_prevents_another_keyboard_poll() {
        let stop = AtomicBool::new(false);
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        drop(receiver);
        let polls = AtomicUsize::new(0);
        read_input(
            &stop,
            &sender,
            |_timeout| {
                let _previous = polls.fetch_add(1, Ordering::AcqRel);
                Err(std::io::Error::other("unexpected poll"))
            },
            || Err(std::io::Error::other("unexpected read")),
        );
        assert_eq!(
            polls.load(Ordering::Acquire),
            0,
            "closed UI left a keyboard reader active"
        );
    }
    #[test]
    fn keyboard_polling_stops_without_a_key_and_reports_io_errors()
    -> Result<(), Box<dyn std::error::Error>> {
        let stop = AtomicBool::new(false);
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let count = AtomicUsize::new(0);
        read_input(
            &stop,
            &sender,
            |_timeout| {
                let previous = count.fetch_add(1, Ordering::AcqRel);
                if previous >= 3 {
                    return Err(std::io::Error::other("stop was ignored"));
                }
                if previous == 2 {
                    stop.store(true, Ordering::Release);
                }
                Ok(false)
            },
            || Err(std::io::Error::other("unexpected terminal read")),
        );
        assert_eq!(count.load(Ordering::Acquire), 3);
        assert!(receiver.try_recv().is_err());
        stop.store(false, Ordering::Release);
        read_input(
            &stop,
            &sender,
            |_timeout| Err(std::io::Error::other("injected poll failure")),
            || Err(std::io::Error::other("unexpected terminal read")),
        );
        assert!(matches!(receiver.try_recv()?, Message::TerminalFailure(_)));
        drop(receiver);
        read_input(
            &stop,
            &sender,
            |_timeout| {
                let _old = count.fetch_add(1, Ordering::AcqRel);
                Ok(false)
            },
            || Err(std::io::Error::other("unexpected terminal read")),
        );
        assert_eq!(
            count.load(Ordering::Acquire),
            3,
            "closed receiver retained keyboard polling"
        );
        Ok(())
    }

    #[test]
    fn a_new_window_size_draws_the_screen_again() -> Result<(), Box<dyn std::error::Error>> {
        let stop = AtomicBool::new(false);
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        read_input(
            &stop,
            &sender,
            |_timeout| Ok(true),
            || {
                stop.store(true, Ordering::Release);
                Ok(Event::Resize(100, 40))
            },
        );
        let mut app = App::new(String::new(), None);
        assert!(
            app.update(receiver.try_recv()?),
            "the screen keeps the picture of the old size"
        );
        Ok(())
    }

    #[tokio::test]
    async fn stopping_the_input_waits_for_the_reader() -> Result<(), Box<dyn std::error::Error>> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (cmd_tx, _cmd_rx) = command_channel(tx.clone());
        let input_stop = Arc::new(AtomicBool::new(false));
        let completed = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&input_stop);
        let thread_completed = Arc::clone(&completed);
        let input_thread = std::thread::Builder::new().spawn(move || {
            while !thread_stop.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            thread_completed.store(true, Ordering::Release);
        })?;
        let mut events = EventHandler {
            rx,
            tx,
            cmd_tx,
            input_stop,
            input_thread: Some(input_thread),
        };
        events.stop_input().await?;
        assert!(
            completed.load(Ordering::Acquire),
            "input task was not joined"
        );
        assert!(events.input_thread.is_none());
        Ok(())
    }
}
