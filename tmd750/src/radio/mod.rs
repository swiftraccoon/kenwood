//! Commands to the radio, and its programming mode.
//!
//! [`Radio`] is a connection to one radio. It sends commands, which the radio
//! carries out while it stays in operation. [`Radio::enter_mcp`] puts the radio
//! into programming mode, in which a program reads and writes its memory.
//!
//! ```rust,no_run
//! use kenwood_tmd750::types::{Band, Frequency, PowerLevel, StepSize, TuningMode};
//! use kenwood_tmd750::{Error, Radio};
//! use kenwood_transport::Transport;
//!
//! async fn tune<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
//!     radio.set_tuning_mode(Band::A, TuningMode::Vfo).await?;
//!     radio.set_step_size(Band::A, StepSize::Hz5000).await?;
//!     radio.set_frequency(Band::A, Frequency::from_mhz_str("146.520")?).await?;
//!     radio.set_power_level(Band::A, PowerLevel::Low).await?;
//!     println!("{}", radio.get_channel_record(Band::A).await?);
//!     Ok(())
//! }
//! ```
//!
//! | To | Use |
//! |---|---|
//! | read or change one thing | the `get_*` and `set_*` methods of [`Radio`] |
//! | see everything at once, or follow it | [`Radio::read_status`], [`Radio::watch`] |
//! | step the frequency | [`Radio::frequency_up`], [`Radio::frequency_down`] |
//! | use memory channels | [`Radio::get_memory_channel`], [`Radio::recall_memory_channel`], [`Radio::program_memory_channels`] |
//! | transmit | [`Radio::transmit_for`], [`Radio::transmit_until`], [`Radio::send_aprs_beacon`] |
//! | get the position, packets and waypoints | [`Radio::read_position`], [`Radio::next_output`] |
//! | send a command that has no method | [`Radio::send_cat_line`] |
//! | read and write the memory | [`programming`], or [`session`] for all steps in one call |
//! | save the settings, channels and lists | [`backup`] |
//! | know when the radio answers again after programming mode | [`readiness`] |
//! | use the radio as a D-STAR modem for a reflector | [`terminal`] |
//! | use the radio as a packet modem, for APRS and others | [`kiss`] |
//!
//! On USB, [`UsbRadio`](crate::UsbRadio) opens and closes the connection for
//! each of its calls and does most of this with one of them.
//!
//! What this module says about the radio holds for firmware 1.02 and 1.03.

use std::collections::VecDeque;
use std::fmt;
use std::num::NonZeroU32;
use std::time::Duration;

use crate::error::{CommandName, Error, McpError, ProtocolError, TimeoutOperation};
use crate::pc_output::PcOutput;
use crate::protocol::cat::{Command, Response};
use crate::types::{
    Band, DvGatewayMode, FirmwareIdentity, OperatingMode, RadioModel, RadioType, SelectableMode,
};
use kenwood_transport::Transport;

pub use cat::{STEP_READBACK_ATTEMPTS, STEP_READBACK_INTERVAL, STEP_SETTLE, STEP_SPACING};
pub use channel_batch::{ChannelBatchError, ChannelWrite, ProgrammedChannels};
pub use position::POSITION_TIMEOUT;
pub use programming::{KEEP_ALIVE_INTERVAL, McpJournal, McpSession, SESSION_IDLE_LIMIT};
pub use transmit::VOX_SETTLE;

pub mod backup;
mod cat;
mod channel_batch;
#[cfg(test)]
mod identity_tests;
#[cfg(test)]
mod io_tests;
pub mod kiss;
#[cfg(test)]
mod kiss_tests;
pub mod menu;
#[cfg(test)]
mod output_tests;
mod pm1_page;
mod position;
pub mod probe;
pub mod programming;
pub mod readiness;
mod receive;
mod reset;
pub mod session;
pub mod terminal;
pub mod text_field_update;
mod transmit;

/// How long a write, and the reply to it, may take until [`Radio::set_timeout`]
/// sets something else.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(1500);

/// How long the reply to [`Radio::set_bluetooth`] may take.
///
/// The radio starts its Bluetooth anew when it is switched on, and answers
/// after 1.6 to 2.2 seconds.
pub const BLUETOOTH_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the first reply on a new Bluetooth connection may take.
///
/// The radio holds it back until about five seconds after the previous
/// Bluetooth connection was closed. The command is not lost.
/// [`Radio::new_bluetooth`] waits this long.
pub const BLUETOOTH_FIRST_REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// How long after the end of programming mode the first reply on a new
/// Bluetooth connection may take.
///
/// It comes 20 to 22 seconds after the end, however early the command was sent.
/// [`Radio::new_bluetooth_after_exit`] waits until this time.
pub const BLUETOOTH_EXIT_REPLY_BOUND: Duration = Duration::from_secs(30);

/// How long to wait for the first reply on a Bluetooth connection that was
/// opened `since_exit` after the end of programming mode.
///
/// This is the time left until [`BLUETOOTH_EXIT_REPLY_BOUND`], and at least
/// [`BLUETOOTH_FIRST_REPLY_TIMEOUT`]. Measure `since_exit` from the moment the
/// radio acknowledged the exit, or a later one: a value that is too large gives
/// the reply too little time.
#[must_use]
pub const fn bluetooth_first_reply_timeout_after_exit(since_exit: Duration) -> Duration {
    let remaining = BLUETOOTH_EXIT_REPLY_BOUND.saturating_sub(since_exit);
    if remaining.as_nanos() > BLUETOOTH_FIRST_REPLY_TIMEOUT.as_nanos() {
        remaining
    } else {
        BLUETOOTH_FIRST_REPLY_TIMEOUT
    }
}

/// How long a command goes on reading after a reply that the radio may send
/// twice.
///
/// The radio answers the command after a volume change twice, and sometimes one
/// after a `?`. The second answer comes one to two milliseconds after the
/// first, and is discarded.
pub const REPEAT_WINDOW: Duration = Duration::from_millis(20);

/// How many commands after a `?` go on reading for [`REPEAT_WINDOW`].
pub const REJECTION_SETTLE_COMMANDS: u8 = 2;

/// The longest line that is read from the radio, in bytes without its carriage
/// return.
///
/// A longer one is a [`ProtocolError::CatLineTooLong`]. The longest line that
/// the radio can send is not known.
pub const MAX_CAT_LINE_BYTES: usize = 1024;

/// How many replies to other commands make a command fail. Fewer are discarded.
///
/// Empty lines and those that the radio sends by itself do not count.
pub const MAX_STALE_LINES: usize = 4;

/// How many lines that the radio sent by itself [`Radio`] keeps for
/// [`Radio::next_output`] and [`Radio::take_output`]. A further one takes the
/// place of the oldest.
pub const OUTPUT_LINES_KEPT: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProtocolState {
    CatReady,
    /// A command was not answered. Only `RX` is sent, until the radio answers that.
    CatUncertain,
    McpReady,
    RecoveryRequired,
    Retired,
}

/// The firmware and the type of a radio that this crate changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WriteTarget {
    firmware: &'static str,
    radio_type: &'static str,
}

impl WriteTarget {
    /// What the radio answers to `FV`.
    #[must_use]
    pub const fn firmware(self) -> &'static str {
        self.firmware
    }

    /// What the radio answers to `TY`.
    #[must_use]
    pub const fn radio_type(self) -> &'static str {
        self.radio_type
    }

    /// Whether `identity` is a TM-D750 with this firmware and type.
    #[must_use]
    pub fn matches(self, identity: &Identity) -> bool {
        identity.model == RadioModel::TmD750
            && identity.firmware.as_str() == self.firmware
            && identity.radio_type.as_str() == self.radio_type
    }
}

impl fmt::Display for WriteTarget {
    /// As in `TM-D750 / 1.02 / K,2,1`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} / {} / {}",
            RadioModel::TmD750,
            self.firmware,
            self.radio_type
        )
    }
}

/// The radios that this crate changes, transmits with, and writes the memory
/// of.
///
/// Everything that does so checks the radio first and returns
/// [`Error::UnsupportedWriteTarget`] for any other, before the command is sent.
/// What only reads is sent to every TM-D750.
pub const WRITE_TARGETS: &[WriteTarget] = &[
    WriteTarget {
        firmware: "1.02",
        radio_type: "K,2,1",
    },
    WriteTarget {
        firmware: "1.03",
        radio_type: "K,2,1",
    },
];

/// How far a transfer of several pages is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Pages transferred.
    pub done: usize,
    /// Pages in total.
    pub total: usize,
}

/// The model, the firmware and the type of a radio: its answers to `ID`, `FV`
/// and `TY`.
///
/// [`Radio::identify`] reads them. Its text is `TM-D750 / 1.02 / K,2,1`. Two
/// radios of the same type with the same firmware have the same identity;
/// [`Radio::get_serial_information`] tells them apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// The model, always the TM-D750.
    pub model: RadioModel,
    /// The firmware version.
    pub firmware: FirmwareIdentity,
    /// The type. What its three parts mean is not known.
    pub radio_type: RadioType,
}

impl Identity {
    /// Whether this crate changes such a radio: whether it is one of
    /// [`WRITE_TARGETS`].
    #[must_use]
    pub fn is_write_target(&self) -> bool {
        WRITE_TARGETS.iter().any(|target| target.matches(self))
    }
}

/// [`WRITE_TARGETS`] with commas in between.
pub(crate) fn write_targets_list() -> String {
    WRITE_TARGETS
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

impl fmt::Display for Identity {
    /// As in `TM-D750 / 1.02 / K,2,1`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} / {} / {}",
            self.model, self.firmware, self.radio_type
        )
    }
}

/// A connection to a TM-D750 that sends its commands.
///
/// [`UsbRadio::connect`](crate::UsbRadio::connect) finds the radio on USB and
/// returns one. [`Self::new`] and [`Self::new_bluetooth`] take a connection
/// that the program has opened itself, as [`transport`](crate::transport)
/// shows.
///
/// The radio takes commands on both USB ports and on Bluetooth at the same
/// time, and answers each on the port that it came from. It takes none on a
/// port that carries packets in KISS mode ([`kiss`]) or that Terminal Mode uses
/// ([`terminal`]).
///
/// # What a change does
///
/// A method that changes something
///
/// 1. asks the radio for its [identity](Self::identify) if this has not been
///    done yet, and returns [`Error::UnsupportedWriteTarget`] for a radio that
///    is not in [`WRITE_TARGETS`],
/// 2. sends the command and compares the value in the reply with the one it
///    sent,
/// 3. reads the setting back and compares it again.
///
/// So after `Ok` the radio reports the new value. Nothing is sent twice, and
/// nothing is taken back after an error. The methods that do something else,
/// such as transmitting, say what `Ok` means there.
///
/// # What stays
///
/// The radio keeps what was changed when it is turned off and on, except for
/// the volume and the squelch level, which it takes from the controls on its
/// panel at every start. (Frequency, mode, tuning mode, power and attenuator
/// were tried, with the firmware running in an emulator.) While PM1 to PM5 is
/// in use, see also [`Setting::PmAutoStore`](crate::Setting::PmAutoStore).
///
/// # Errors
///
/// | Error | What happened | The connection |
/// |---|---|---|
/// | [`ProtocolError::Rejected`] | the radio answered `?`: it does not take the command or the value | goes on |
/// | [`ProtocolError::NotAvailable`] | the radio answered `N`: it does not take the command in its present state | goes on |
/// | [`ProtocolError::EchoMismatch`], [`ProtocolError::ReadbackMismatch`] | the radio reports another value than was sent, and may have set that | goes on |
/// | [`ProtocolError::FieldParse`], [`ProtocolError::FieldCount`] from a method that only reads | the reply holds something that this crate does not know | goes on |
/// | [`Error::UnsupportedWriteTarget`] | this crate does not change this radio; the command was not sent | goes on |
/// | [`Error::Timeout`] | the command or its reply took too long; the radio may have carried it out | has ended |
/// | [`Error::Transport`] | the port or the Bluetooth connection failed | has ended |
/// | any other [`ProtocolError`] | what came is no reply to the command | has ended |
/// | [`McpError::RecoveryRequired`] | the connection had ended before; nothing was sent | has ended |
/// | [`McpError::SessionActive`] | the radio is in programming mode; nothing was sent | goes on with [`Self::mcp_session`] |
/// | [`McpError::ConnectionRetired`] | the radio left programming mode or was reset; nothing was sent | has ended |
///
/// When the connection has ended, take the transport back with
/// [`Self::into_transport`], close it and open a new one. A new `Radio` around
/// the old transport does not help. There is one exception, so that a program
/// can always end a transmission: [`Self::receive`] is sent even after a
/// command failed, and when the radio answers it, the connection goes on.
///
/// # Time limits and dropped futures
///
/// Each write and each reply may take [`DEFAULT_TIMEOUT`], or what
/// [`Self::set_timeout`] sets. Await every method to its end: dropping its
/// future while a command is on its way ends the connection like a timeout.
/// Only [`Self::next_output`] may be dropped at any time.
///
/// # What else arrives
///
/// A command reads until its reply comes. A reply to another command, left over
/// from a program that used the port before, is discarded; [`MAX_STALE_LINES`]
/// of them make the command fail.
///
/// GPS data, received packets and waypoints arrive without a command when the
/// radio is set to send them ([`PcOutput`]), also before a reply. They are
/// never taken for one, and [`Self::next_output`] returns them. A program that
/// leaves them switched on has to keep reading, with commands or with
/// [`Self::next_output`], because the operating system holds only so much until
/// then.
#[derive(Debug)]
pub struct Radio<T: Transport> {
    transport: T,
    timeout: Duration,
    next_reply_timeout: Option<Duration>,
    identity: Option<Identity>,
    receive_buffer: VecDeque<u8>,
    /// What the radio sent by itself while a command waited for its reply.
    output: VecDeque<PcOutput>,
    protocol_state: ProtocolState,
    mcp_entry_reply: Option<Vec<u8>>,
    settle_commands: u8,
    last_step: Option<tokio::time::Instant>,
    /// When the last exchange in programming mode was complete.
    last_mcp_exchange: Option<tokio::time::Instant>,
    /// How long nothing was sent before the exchange in programming mode that is
    /// under way.
    silence: Duration,
}

impl<T: Transport> Radio<T> {
    /// Use a connection that is already open. Nothing is sent.
    ///
    /// The radio has to be in normal operation: this does not end programming mode.
    /// [`Self::end_kiss`] ends a KISS mode that another program has left on.
    pub const fn new(transport: T) -> Self {
        Self {
            transport,
            timeout: DEFAULT_TIMEOUT,
            next_reply_timeout: None,
            identity: None,
            receive_buffer: VecDeque::new(),
            output: VecDeque::new(),
            protocol_state: ProtocolState::CatReady,
            mcp_entry_reply: None,
            settle_commands: 0,
            last_step: None,
            last_mcp_exchange: None,
            silence: Duration::ZERO,
        }
    }

    /// Use a Bluetooth connection that was just opened. Nothing is sent.
    ///
    /// The first reply may take [`BLUETOOTH_FIRST_REPLY_TIMEOUT`], because the
    /// radio holds it back for some seconds after an earlier connection. Every
    /// later one may take [`DEFAULT_TIMEOUT`].
    pub const fn new_bluetooth(transport: T) -> Self {
        let mut radio = Self::new(transport);
        radio.set_next_reply_timeout(BLUETOOTH_FIRST_REPLY_TIMEOUT);
        radio
    }

    /// Use a Bluetooth connection that was opened `since_exit` after the radio left
    /// programming mode. Nothing is sent.
    ///
    /// The first reply may take [`bluetooth_first_reply_timeout_after_exit`]. Every
    /// later one may take [`DEFAULT_TIMEOUT`].
    pub const fn new_bluetooth_after_exit(transport: T, since_exit: Duration) -> Self {
        let mut radio = Self::new(transport);
        radio.set_next_reply_timeout(bluetooth_first_reply_timeout_after_exit(since_exit));
        radio
    }

    /// Set how long each write and each reply may take.
    ///
    /// A method that sends several commands gives this time to each of them. A
    /// reply that has begun to arrive by then is still read to its end. The reply
    /// to [`Self::set_bluetooth`] gets at least [`BLUETOOTH_WRITE_TIMEOUT`].
    pub const fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// The deadline that [`Self::set_timeout`] sets.
    pub(crate) const fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Give the reply to the next command up to `timeout`, if that is longer than
    /// usual.
    ///
    /// This holds for one command, whatever its outcome, and never in programming
    /// mode. [`Self::new_bluetooth`] and [`Self::new_bluetooth_after_exit`] use it.
    pub const fn set_next_reply_timeout(&mut self, timeout: Duration) {
        self.next_reply_timeout = Some(timeout);
    }

    /// What the last successful [`Self::identify`] read, without asking the radio.
    /// A later error does not clear it.
    #[must_use]
    pub const fn identity(&self) -> Option<&Identity> {
        self.identity.as_ref()
    }

    /// Take the connection back, to close it.
    ///
    /// This sends nothing. It does not leave programming mode, and it does not make
    /// a connection usable again that [has ended](Self#errors).
    #[must_use]
    pub fn into_transport(self) -> T {
        self.transport
    }

    /// Read the model, the firmware and the type of the radio (`ID`, `FV`, `TY`),
    /// and remember them for [`Self::identity`].
    ///
    /// Nothing is remembered unless all three are answered.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::UnexpectedIdentity`] for another model, and the
    /// [errors of every command](Self#errors).
    pub async fn identify(&mut self) -> Result<Identity, Error> {
        tracing::debug!("identifying radio");
        let model = self
            .query(Command::Identify, |response| match response {
                Response::Identity { model } => Some(*model),
                _ => None,
            })
            .await?;
        let firmware = self
            .query(Command::FirmwareVersion, |response| match response {
                Response::FirmwareVersion { version } => Some(version.clone()),
                _ => None,
            })
            .await?;
        let radio_type = self
            .query(Command::RadioType, |response| match response {
                Response::RadioType(radio_type) => Some(radio_type.clone()),
                _ => None,
            })
            .await?;
        let identity = Identity {
            model,
            firmware,
            radio_type,
        };
        tracing::debug!(
            firmware = %identity.firmware,
            radio_type = %identity.radio_type,
            "radio identified"
        );
        self.identity = Some(identity.clone());
        Ok(identity)
    }

    /// Read the mode of `band`, such as FM or DV (`MD`).
    ///
    /// While the band uses the D-STAR repeater list, this is [`OperatingMode::Dr`].
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_operating_mode(&mut self, band: Band) -> Result<OperatingMode, Error> {
        self.query(
            Command::GetOperatingMode { band },
            |response| match response {
                Response::OperatingMode { mode, .. } => Some(*mode),
                _ => None,
            },
        )
        .await
    }

    /// Set the mode of `band` to FM, DV, AM or NFM (`MD`).
    ///
    /// The radio refuses it ([`ProtocolError::NotAvailable`]) while the band is not
    /// in VFO mode, and refuses a mode that the band does not have at its
    /// frequency. DR is a tuning mode: [`Self::set_tuning_mode`] with
    /// [`TuningMode::DStarRepeater`](crate::types::TuningMode::DStarRepeater).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn set_operating_mode(
        &mut self,
        band: Band,
        mode: SelectableMode,
    ) -> Result<(), Error> {
        self.apply(
            Command::SetOperatingMode { band, mode },
            Command::GetOperatingMode { band },
            OperatingMode::from(mode),
            |response| match response {
                Response::OperatingMode { mode, .. } => Some(*mode),
                _ => None,
            },
        )
        .await
    }

    /// Set `band` to DV, the digital voice mode of D-STAR.
    ///
    /// This is [`Self::set_operating_mode`] with [`SelectableMode::Dv`]. It does
    /// not switch on DV Gateway Mode (Menu 650).
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn enter_dstar(&mut self, band: Band) -> Result<(), Error> {
        self.set_operating_mode(band, SelectableMode::Dv).await
    }

    /// Read DV Gateway Mode (Menu 650, `GW`).
    ///
    /// No command changes it; [`terminal`] does so in programming mode.
    ///
    /// # Errors
    ///
    /// Returns the [errors of every command](Self#errors).
    pub async fn get_dv_gateway_mode(&mut self) -> Result<DvGatewayMode, Error> {
        self.query(Command::GetGatewayMode, |response| match response {
            Response::GatewayMode(mode) => Some(*mode),
            _ => None,
        })
        .await
    }

    /// Send one command and return the reply that answers it.
    pub(crate) async fn command(&mut self, command: &Command) -> Result<Response, Error> {
        self.require_cat()?;
        self.exchange(command).await
    }

    /// Send `RX`, also after a command that was not answered, and return its reply.
    ///
    /// The reply makes the connection usable again. In every other state this
    /// returns the error of [`Self::require_cat`], so no command gets into
    /// programming mode.
    pub(crate) async fn release_command(&mut self) -> Result<Response, Error> {
        if self.protocol_state != ProtocolState::CatUncertain {
            self.require_cat()?;
        }
        self.exchange(&Command::Receive).await
    }

    /// Write `command` and read until a line answers it.
    async fn exchange(&mut self, command: &Command) -> Result<Response, Error> {
        let timeout = self.send(command).await?;
        self.await_reply(command, timeout).await
    }

    /// Write `command` and return how long its reply may take.
    ///
    /// The connection is not usable until [`Self::await_reply`] has returned a
    /// reply.
    async fn send(&mut self, command: &Command) -> Result<Duration, Error> {
        self.protocol_state = ProtocolState::CatUncertain;
        let timeout = self.reply_timeout(command);
        self.write_all(&command.encode()).await?;
        Ok(timeout)
    }

    /// Send one command and take the value out of its reply.
    ///
    /// `?` becomes [`ProtocolError::Rejected`] and `N`
    /// [`ProtocolError::NotAvailable`]. A reply that `extract` takes nothing out of
    /// becomes [`ProtocolError::UnexpectedResponse`].
    pub(crate) async fn query<V>(
        &mut self,
        command: Command,
        extract: fn(&Response) -> Option<V>,
    ) -> Result<V, Error> {
        match self.command(&command).await? {
            Response::Rejected => Err(ProtocolError::Rejected {
                command: command.name(),
            }
            .into()),
            Response::NotAvailable => Err(ProtocolError::NotAvailable {
                command: command.name(),
            }
            .into()),
            other => extract(&other).ok_or_else(|| unexpected(command.name(), &other)),
        }
    }

    /// Change a setting: check the radio, send `write`, compare the value in the
    /// reply with `requested`, and read the setting back with `read`.
    ///
    /// After [`ProtocolError::EchoMismatch`] nothing is read back.
    pub(crate) async fn apply<V>(
        &mut self,
        write: Command,
        read: Command,
        requested: V,
        extract: fn(&Response) -> Option<V>,
    ) -> Result<(), Error>
    where
        V: PartialEq + fmt::Display + Send + Sync,
    {
        self.require_write_target().await?;
        let command = write.name();
        let echoed = self.query(write, extract).await?;
        if echoed != requested {
            return Err(ProtocolError::EchoMismatch {
                command,
                requested: requested.to_string(),
                echoed: echoed.to_string(),
            }
            .into());
        }
        self.confirm(read, &requested, extract).await
    }

    /// Read a setting back and compare it with `requested`.
    pub(crate) async fn confirm<V>(
        &mut self,
        read: Command,
        requested: &V,
        extract: fn(&Response) -> Option<V>,
    ) -> Result<(), Error>
    where
        V: PartialEq + fmt::Display + Send + Sync,
    {
        let command = read.name();
        let observed = self.query(read, extract).await?;
        if observed == *requested {
            Ok(())
        } else {
            Err(ProtocolError::ReadbackMismatch {
                command,
                requested: requested.to_string(),
                observed: observed.to_string(),
            }
            .into())
        }
    }

    /// Check that the radio is one of [`WRITE_TARGETS`], after reading its identity
    /// if this has not been done yet.
    pub(crate) async fn require_write_target(&mut self) -> Result<(), Error> {
        let identity = match self.identity().cloned() {
            Some(identity) => identity,
            None => self.identify().await?,
        };
        if identity.is_write_target() {
            Ok(())
        } else {
            Err(Error::UnsupportedWriteTarget { actual: identity })
        }
    }

    /// How long the reply to `command` may take. Uses up what
    /// [`Self::set_next_reply_timeout`] has set.
    fn reply_timeout(&mut self, command: &Command) -> Duration {
        let regular = if matches!(command, Command::SetBluetooth { .. }) {
            self.timeout.max(BLUETOOTH_WRITE_TIMEOUT)
        } else {
            self.timeout
        };
        self.next_reply_timeout
            .take()
            .map_or(regular, |next| next.max(regular))
    }

    pub(crate) async fn write_all(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let timeout = self.timeout;
        tokio::time::timeout(timeout, self.transport.write(bytes))
            .await
            .map_err(|_| Error::Timeout {
                operation: TimeoutOperation::SerialWrite,
                timeout,
            })?
            .map_err(Error::Transport)
    }

    pub(crate) fn require_cat(&self) -> Result<(), Error> {
        match self.protocol_state {
            ProtocolState::CatReady => Ok(()),
            ProtocolState::McpReady => Err(McpError::SessionActive.into()),
            ProtocolState::CatUncertain | ProtocolState::RecoveryRequired => {
                Err(McpError::RecoveryRequired.into())
            }
            ProtocolState::Retired => Err(McpError::ConnectionRetired.into()),
        }
    }

    pub(crate) fn require_mcp_ready(&self) -> Result<(), Error> {
        match self.protocol_state {
            ProtocolState::McpReady => Ok(()),
            ProtocolState::CatReady => Err(McpError::SessionNotActive.into()),
            ProtocolState::CatUncertain | ProtocolState::RecoveryRequired => {
                Err(McpError::RecoveryRequired.into())
            }
            ProtocolState::Retired => Err(McpError::ConnectionRetired.into()),
        }
    }

    pub(crate) fn mark_cat_ready(&mut self) {
        self.protocol_state = ProtocolState::CatReady;
        self.mcp_entry_reply = None;
    }

    /// Note that an exchange in programming mode is complete.
    pub(crate) fn mark_mcp_ready(&mut self) {
        self.protocol_state = ProtocolState::McpReady;
        self.last_mcp_exchange = Some(tokio::time::Instant::now());
    }

    /// Note that an exchange in programming mode begins. Until it is complete,
    /// nothing else may be sent.
    pub(crate) fn mark_mcp_uncertain(&mut self) {
        self.protocol_state = ProtocolState::RecoveryRequired;
        self.silence = self.last_mcp_exchange().elapsed();
    }

    /// When the last exchange in programming mode was complete; now, when there
    /// was none.
    pub(crate) fn last_mcp_exchange(&self) -> tokio::time::Instant {
        self.last_mcp_exchange
            .unwrap_or_else(tokio::time::Instant::now)
    }

    /// Note that the radio has left programming mode or was reset, which ends this
    /// connection.
    pub(crate) const fn mark_retired(&mut self) {
        self.protocol_state = ProtocolState::Retired;
    }

    pub(crate) const fn mcp_ready(&self) -> bool {
        matches!(self.protocol_state, ProtocolState::McpReady)
    }

    pub(crate) fn record_mcp_entry_reply(&mut self, reply: Vec<u8>) {
        self.mcp_entry_reply = Some(reply);
    }

    pub(crate) fn mcp_entry_reply(&self) -> Option<&[u8]> {
        self.mcp_entry_reply.as_deref()
    }

    pub(crate) fn set_baud(&mut self, baud: NonZeroU32) -> Result<(), Error> {
        self.transport.set_baud_rate(baud).map_err(Error::Transport)
    }
}

fn unexpected(expected: CommandName, actual: &Response) -> Error {
    Error::Protocol(ProtocolError::UnexpectedResponse {
        expected,
        actual: format!("{actual:?}"),
    })
}
