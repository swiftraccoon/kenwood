//! Commands to the radio, and its programming mode.
//!
//! [`Radio`] is a connection to one radio. It sends commands, which the radio
//! carries out while it stays in operation. [`Radio::enter_mcp`] puts the radio
//! into programming mode, in which a program reads and writes its memory.
//!
//! ```rust,no_run
//! use kenwood_tmd750::types::{Band, Frequency, PowerLevel, SelectableMode, Tuning};
//! use kenwood_tmd750::{Error, Radio};
//! use kenwood_transport::Transport;
//!
//! async fn tune<T: Transport>(radio: &mut Radio<T>) -> Result<(), Error> {
//!     let simplex = Tuning::new(Frequency::from_mhz_str("146.520")?, SelectableMode::Fm);
//!     println!("{}", radio.tune(Band::A, &simplex).await?);
//!     radio.set_power_level(Band::A, PowerLevel::Low).await
//! }
//! ```
//!
//! | To | Use |
//! |---|---|
//! | tune a band, with its mode, offset and tone | [`Radio::tune`] |
//! | step to the next frequency or channel | [`Radio::step`] |
//! | scan | no command starts a scan. Call [`Radio::step`] or [`Radio::recall_channel`], and [`Radio::get_busy`] after each |
//! | read or change one thing | the `get_*` and `set_*` methods of [`Radio`] |
//! | set the clock | [`Radio::set_real_time_clock`] |
//! | see everything at once, or follow it | [`Radio::read_status`], [`Radio::watch`] |
//! | use memory channels | [`Radio::recall_channel`], [`Radio::get_memory_channel`], [`Radio::write_memory_channel`], [`Radio::program_memory_channels`] |
//! | transmit | [`Radio::transmit_for`], [`Radio::transmit_until`] |
//! | find out whether the radio transmits, and on which band | [`Radio::transmitting_band`] |
//! | send one APRS beacon, or turn the automatic ones on or off | [`Radio::send_aprs_beacon`], [`Radio::toggle_aprs_beacons`] |
//! | send an APRS message, repeated until it is acknowledged | [`AprsMessages::send`](crate::memory::aprs_messages::AprsMessages::send) |
//! | get the position, packets, waypoints and D-STAR data | [`Radio::read_position`], [`Radio::next_output`] |
//! | send a command that has no method | [`Radio::send_cat_line`] |
//! | read and write the memory | [`programming`] |
//! | save the settings, channels and lists | [`backup`] |
//! | know when the radio answers again after programming mode | [`readiness`] |
//! | use the radio as a D-STAR modem for a reflector | [`TmD750::run_terminal`](crate::TmD750::run_terminal) |
//! | exchange data with other stations over D-STAR | [`dstar_data`] |
//! | use the radio as a packet modem, for APRS and others | [`kiss`] |
//! | hear the radio at the computer | [its sound device](#sound) |
//! | see what needs the keys of the radio | [this list](#what-only-the-radio-can-do) |
//!
//! [`TmD750`](crate::TmD750) opens and closes the connection for each of its
//! calls and does most of this with one of them.
//!
//! [`WRITE_TARGETS`] lists the firmware versions and radio types the library
//! accepts for writes.
//! [Hardware checks](https://github.com/swiftraccoon/kenwood/blob/main/crates/tmd750/HARDWARE.md)
//! list the operations tried on each version and interface.
//!
//! # Sound
//!
//! On USB the main unit is also a sound device of the computer, with one
//! channel each way, 16 bits and 48 kHz. The panel is none. A program plays and
//! records through the sound system of the computer; this crate has the
//! settings:
//!
//! - [`Setting::UsbAudioInOut`] (Menu 981) is `Off` in a new radio, and then no
//!   sound comes or goes. `AF` gives the computer what both bands receive,
//!   mixed. `Ext. Data` is the sound from and to the band of
//!   [`Setting::ExternalDataBand`] (Menu 987).
//! - [`Setting::UsbAudioOutputLevel`] (Menu 913) is how loud the computer gets
//!   it.
//! - [`Setting::UsbFunction`] (Menu 980) has to be `COM+AF In/Out`, as in a new
//!   radio.
//!
//! [`Radio::set_vox`] can let sound from the computer start a transmission. The
//! device was seen with firmware 1.02. What it carries is from the user manual
//! and was not tried.
//!
//! # What only the radio can do
//!
//! No command does these, so this crate has no call for them:
//!
//! - press a key. [`Setting::Pf1Key`] and its like choose what a key does, and
//!   [`Setting::KeyLock`] locks the keys
//! - scan for signals or tones, and the visual scan
//! - change the tone, the shift or Reverse of a recalled channel for the
//!   moment. [Copy the channel to the VFO](Radio::set_channel_record) for that
//! - open the squelch for a moment with MONITOR. [`Radio::set_squelch`] with
//!   [`SquelchLevel::OPEN`] opens it, too
//! - record and play what is received (Menus 300 and 301)
//! - record, play, send or erase a voice message (Menu 310)
//! - send DTMF tones or the 1750 Hz tone
//! - turn on Break Call (Menu 619), EMR or the Repeater Monitor
//! - start as a repeater, or for the wireless remote control
//! - look for Wi-Fi networks and Bluetooth devices, pair one, or connect at
//!   once (Menus 711 and 931 to 934), and show the MAC address (Menu 706)
//! - ask a time server at once (Menu 953). [`Radio::set_real_time_clock`] sets
//!   the clock
//! - save the settings to a microSD card or read them from it together with the
//!   voice messages (Menus 801 and 811)
//! - save the screen or the packet monitor to a card, unmount or format it
//!   (Menus 820 to 831), show its free space (Menus 840 and 841), and delete
//!   files such as a track log (Menu 411). [`Setting::UsbFunction`] can make
//!   the card a drive of the computer
//! - read out the state with VOICE, turn the display off, and show the screens
//!   for satellites, the position and a target
//! - switch off. [`Setting::AutoPowerOff`] (Menu 991) does so after a time
//!   without use
//! - update the firmware
//!
//! [`Menu::access`](crate::settings::Menu::access) says for every menu number
//! how this crate reaches it, and
//! [`status`](crate::status#what-it-can-and-cannot-show) what no command tells
//! about the radio.
//!
//! [`Setting::AutoPowerOff`]: crate::Setting::AutoPowerOff
//! [`Setting::ExternalDataBand`]: crate::Setting::ExternalDataBand
//! [`Setting::KeyLock`]: crate::Setting::KeyLock
//! [`Setting::Pf1Key`]: crate::Setting::Pf1Key
//! [`Setting::UsbAudioInOut`]: crate::Setting::UsbAudioInOut
//! [`Setting::UsbAudioOutputLevel`]: crate::Setting::UsbAudioOutputLevel
//! [`Setting::UsbFunction`]: crate::Setting::UsbFunction
//! [`SquelchLevel::OPEN`]: crate::types::SquelchLevel::OPEN

use std::collections::VecDeque;
use std::fmt;
use std::num::NonZeroU32;
use std::time::Duration;

use crate::error::{CommandName, Error, McpError, ProtocolError, TimeoutOperation};
use crate::pc_output::PcOutput;
use crate::protocol::cat::{Command, Response};
use crate::transport::RadioPort;
use crate::types::{
    Band, DvGatewayMode, FirmwareIdentity, OperatingMode, RadioModel, RadioType, SelectableMode,
};
use kenwood_transport::{Transport, TransportError};

pub use channel_batch::{ChannelBatchError, ChannelWrite, ProgrammedChannels};
pub use position::POSITION_TIMEOUT;
pub use transmit::VOX_SETTLE;

pub(crate) use roles::ToPutBack;
pub(crate) use transmit::is_refusal;

use beacon::Beacon;
use programming::TRANSMISSION_LIMIT;
use roles::BeaconByPtt;

pub mod backup;
mod beacon;
mod cat;
mod channel_batch;
pub mod dstar_data;
mod exchange;
#[cfg(test)]
mod exchange_tests;
#[cfg(test)]
mod fixture;
#[cfg(test)]
mod identity_tests;
#[cfg(test)]
mod io_tests;
#[doc(alias = "IGate")]
pub mod kiss;
#[cfg(test)]
mod kiss_tests;
#[cfg(test)]
mod output_tests;
mod position;
pub mod probe;
pub mod programming;
pub mod readiness;
mod receive;
mod reset;
mod roles;
#[cfg(test)]
mod roles_tests;
pub(crate) mod session;
mod tnc;
mod transmit;
#[cfg(test)]
mod transmit_tests;

/// How long a command, and the reply to it, may take until
/// [`Radio::set_timeout`] sets something else.
///
/// The radio answers most commands within some milliseconds. While it switches
/// its Bluetooth on for a program at another port, it answers nobody for up to
/// 2.2 seconds.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a reply may take when the radio has not answered yet on this
/// connection, or has not answered the last command. [`Radio::set_timeout`]
/// replaces this one, too.
///
/// A port in KISS mode never answers, and so it takes this long to find that
/// out.
pub const FIRST_REPLY_TIMEOUT: Duration = Duration::from_millis(1500);

/// How long the reply to [`Radio::set_bluetooth`] may take.
///
/// The radio starts its Bluetooth anew when it is switched on, and answers
/// after 1.6 to 2.2 seconds.
pub const BLUETOOTH_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the reply to [`Radio::receive`] may take, which ends a
/// transmission.
///
/// In FM the radio answers at once. In DV and DR it answers when its signal
/// processor has ended the call. It waits four to seven seconds for that, by
/// how many sentences Menu 631 selects. This was tried with the firmware
/// running in an emulator.
pub const RELEASE_TIMEOUT: Duration = Duration::from_secs(8);

/// How long [`Radio::reset`] waits at least for the end of the connection
/// before it asks whether the radio is still there.
///
/// The USB ports go away 1 to 1.5 seconds after a VFO reset.
pub const RESET_TIMEOUT: Duration = Duration::from_secs(3);

/// How long the first reply on a new Bluetooth connection may take.
///
/// The radio holds it back until about five seconds after the previous
/// Bluetooth connection was closed. The command is not lost. [`Radio::new`]
/// gives the first reply this time on a connection over Bluetooth.
pub const BLUETOOTH_FIRST_REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// How long after the end of programming mode the first reply on a new
/// Bluetooth connection may take.
///
/// It comes 20 to 24 seconds after the end, however early the command was sent.
pub const BLUETOOTH_EXIT_REPLY_BOUND: Duration = Duration::from_secs(30);

/// How long to wait for the first reply on a Bluetooth connection that was
/// opened `since_exit` after the end of programming mode.
///
/// This is the time left until [`BLUETOOTH_EXIT_REPLY_BOUND`], and at least
/// [`BLUETOOTH_FIRST_REPLY_TIMEOUT`]. Give it to
/// [`Radio::set_next_reply_timeout`] before the first command. Measure
/// `since_exit` from the moment the radio acknowledged the exit, or a later
/// one: a value that is too large gives the reply too little time.
#[must_use]
pub const fn bluetooth_first_reply_timeout_after_exit(since_exit: Duration) -> Duration {
    let remaining = BLUETOOTH_EXIT_REPLY_BOUND.saturating_sub(since_exit);
    if remaining.as_nanos() > BLUETOOTH_FIRST_REPLY_TIMEOUT.as_nanos() {
        remaining
    } else {
        BLUETOOTH_FIRST_REPLY_TIMEOUT
    }
}

/// The greatest length of a line, in bytes without its carriage return.
///
/// [`CatLine`](crate::protocol::line::CatLine) takes no longer one. When more
/// bytes come from the radio without a line end, they are
/// [D-STAR data](PcOutput::DvData), which is returned in pieces of about this
/// length.
pub const MAX_CAT_LINE_BYTES: usize = 1024;

/// How many lines that the radio sent by itself [`Radio`] keeps for
/// [`Radio::next_output`] and [`Radio::take_output`]. A further one takes the
/// place of the oldest.
pub const OUTPUT_LINES_KEPT: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProtocolState {
    CatReady,
    /// A command was not answered. Only `ID`, `RX` and the end of KISS mode are
    /// sent, until the radio answers one of them.
    CatUncertain,
    McpReady,
    RecoveryRequired,
    Retired,
}

/// What became of the last transmission that a [`Radio`] has begun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transmission {
    /// The radio has confirmed its end, or there was none.
    Ended,
    /// Whoever called [`Radio::transmit`] ends it.
    Begun,
    /// An `RX` has to be sent first, because the radio may transmit and nobody
    /// waits for the end.
    EndOwed,
    /// The radio got D-STAR data. It ends that call by itself, and no `RX` may be
    /// sent before [`Radio::await_data`] has said what became of it.
    Data(dstar_data::GivenData),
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
/// What only reads is sent to every TM-D750. So is [`Radio::enter_mcp`], which
/// sends a setting back as it is to find out whether the radio transmits.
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
    /// The type: the market that the radio was made for, a code for its model,
    /// and whether it has the repeater functions.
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
/// [`TmD750::connect`](crate::TmD750::connect) returns one for the radio that
/// it has found. [`Self::new`] takes a connection that the program has opened
/// itself, as [`transport`](crate::transport) shows. [`Self::close`] closes it.
///
/// The radio takes commands on both USB ports and on Bluetooth at the same
/// time. It answers each command on the port that it came from. The `?` for a
/// line that it does not know goes to the port that used a known command last.
/// It takes no commands on a port that carries packets in KISS mode ([`kiss`])
/// or that Terminal Mode uses
/// ([`TmD750::start_terminal`](crate::TmD750::start_terminal)).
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
/// So after `Ok` the radio reports the new value. Nothing is taken back after
/// an error. The methods that do something else, such as transmitting, say what
/// `Ok` means there.
///
/// A radio that scans refuses the first change (`N`) and ends the scan. So a
/// method that sets something or goes to a channel sends its command once more
/// after an `N`. It does so after another value, too, because that can be the
/// late answer to an earlier reading.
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
/// | [`ProtocolError::NotAvailable`] | the radio answered `N`: it transmits, scans, [does not show the band](Self::set_band_display), or is in a mode that does not have the setting | goes on |
/// | [`ProtocolError::EchoMismatch`], [`ProtocolError::ReadbackMismatch`] | the radio reports another value than was sent, and may have set that | goes on |
/// | [`ProtocolError::UnexpectedIdentity`] | the radio is another model | takes no commands |
/// | [`Error::Starting`] | the radio is still starting, and its port sent the command back | takes no commands before [`Self::identify`] |
/// | any other [`ProtocolError`] | the reply holds something that this crate does not know | goes on |
/// | [`Error::UnsupportedWriteTarget`] | this crate does not change this radio; the command was not sent | goes on |
/// | [`Error::Timeout`] | the command or its reply took too long, or the reply was lost | may take no commands before [`Self::identify`] |
/// | [`McpError::RecoveryRequired`] | an earlier command was not answered; nothing was sent | takes no commands before [`Self::identify`] |
/// | [`Error::Transport`] | the port or the Bluetooth connection failed | has ended |
/// | [`McpError::SessionActive`] | the radio is in programming mode; nothing was sent | goes on with [`Self::mcp_session`] |
/// | [`McpError::ConnectionRetired`] | the radio left programming mode or was reset; nothing was sent | has ended |
///
/// After an [`Error::Timeout`], [`Self::identify`] brings the connection back
/// if the radio answers it. A write that timed out may have been carried out,
/// so read it back. [`Self::receive`], which ends a transmission, is sent after
/// a timeout, too. When the connection has ended, close it and open a new one.
///
/// # Time limits
///
/// Each command and each reply may take [`DEFAULT_TIMEOUT`], and the first
/// reply on a connection [`FIRST_REPLY_TIMEOUT`], or
/// [`BLUETOOTH_FIRST_REPLY_TIMEOUT`] when the transport says that it
/// [uses Bluetooth](Transport::uses_bluetooth). [`Self::set_timeout`] sets
/// another limit.
///
/// # Dropped futures
///
/// A future may be dropped, as `tokio::select!` does. The radio carries out a
/// command that it has got all the same, so a setting can be changed or not
/// after this. The next method first waits for the reply to the dropped
/// command, and discards it. When the dropped method was to begin or to end a
/// transmission, it first ends that, and puts the control band back that
/// [`Self::transmit`] has changed. [`Self::finish`] and [`Self::close`] do this
/// when no other method follows. After a dropped
/// [`Self::start_kiss_on_other_port`] or [`Self::end_kiss`], call
/// [`Self::end_kiss`] before any other method.
///
/// [`Self::next_output`] and [`LiveStatus::next`](crate::LiveStatus::next) lose
/// nothing when they are dropped. In [programming mode](programming), await
/// every method to its end.
///
/// # While others use the radio
///
/// The radio carries out one command after the other, also those of programs at
/// its other ports. So a reply can take longer than usual, and someone else can
/// change a setting between two commands.
///
/// When a program at another port sets the volume, the radio can carry out the
/// next command twice and answer it twice, or put it aside until another one
/// comes. A `?` can be for the line of another program. So an `ID` follows each
/// command whose reply does not confirm it or takes longer than 300 ms, or a
/// `TY` while the answer to an earlier `ID` can still come. What comes before
/// the answer to that belongs to the command. When nothing did, the command is
/// sent again. If the radio would do more the second time, as for a step or a
/// transmission, the other of the two is sent instead, and [`Error::Timeout`]
/// is returned when still nothing comes before its answer.
///
/// The radio stops answering at every port, until it is switched off, when it
/// gets one of four commands while someone tunes it: `TX`, `TN 1`, an `RA` that
/// switches the attenuator, and an `ME` that erases a channel. So a method that
/// sends one of them first waits until the control band has stayed the same and
/// has kept its frequency for 80 ms, for one second at most. It can still
/// happen when someone turns the tuning dial, or another program tunes the
/// radio, within some milliseconds of the command. This was seen with firmware
/// 1.02 and 1.03 in an emulator.
///
/// With [`Setting::WxAlert`] (Menu 107) or [`Setting::PriorityScan`] (Menu 134)
/// on, the radio tunes band B again and again, with the same effect while that
/// is the control band. That wait does not see it, and no command says that one
/// of them is on. [`Self::transmit`] makes band A the control band meanwhile,
/// with one exception that it names. Do so with [`Self::set_band_control`]
/// before the other three. An `RA` for band B can silence the radio with either
/// control band.
///
/// # As a transmission begins
///
/// The radio can also stop answering when a new frequency, tuning mode or
/// display comes in the last 0.14 seconds before it sends a packet or an APRS
/// beacon. That is so for [`Self::set_frequency`] and [`Self::set_tuning_mode`]
/// of the band on which the TNC sends, and for [`Self::set_band_display`].
/// Other methods that tune that band or change the display may do the same.
/// Every port is silent then. After a new frequency it helped to press `[VFO]`
/// at the radio, and otherwise only to switch it off and on. This was seen with
/// firmware 1.02 and 1.03 in an emulator, and not on a radio.
///
/// Nothing shows this moment before. A beacon of [`Self::send_aprs_beacon`] is
/// over before the next change goes out. The display does not change in KISS
/// mode, and in APRS mode it waits until an answer to a received packet has had
/// its time. But the radio also sends beacons by itself, and the packets of a
/// program in KISS mode, for which it takes a random time. So do not tune the
/// band of such a program after a packet until that is out, and turn off
/// automatic beacons ([`Self::toggle_aprs_beacons`]) in a program that often
/// tunes the radio or changes the display.
///
/// # What else arrives
///
/// GPS data, received packets, waypoints and the data of D-STAR calls arrive
/// without a command, also in front of a reply. [`PcOutput`] says when, and
/// [`Self::next_output`] returns them. A program that leaves them switched on
/// has to keep reading, with commands or with [`Self::next_output`], because
/// the operating system holds only so much until then.
///
/// [`Setting::PriorityScan`]: crate::Setting::PriorityScan
/// [`Setting::WxAlert`]: crate::Setting::WxAlert
#[derive(Debug)]
pub struct Radio<T: Transport = RadioPort> {
    transport: T,
    /// What [`Self::set_timeout`] has set.
    timeout: Option<Duration>,
    /// The least time for the reply to the next command.
    next_reply_timeout: Option<Duration>,
    identity: Option<Identity>,
    receive_buffer: VecDeque<u8>,
    /// What the radio sent by itself while a command waited for its reply.
    output: VecDeque<PcOutput>,
    protocol_state: ProtocolState,
    /// Whether the radio has not answered yet, or has not answered the last
    /// command.
    is_silent: bool,
    /// The command that a dropped future has left without its reply.
    unanswered: Option<Box<exchange::Unanswered>>,
    /// What follows a command whose reply is uncertain or late.
    question: exchange::Question,
    transmission: Transmission,
    /// Whether a packet can have ended the last transmission, so that the radio may
    /// still prepare that packet.
    may_prepare_a_packet: bool,
    beacon: Beacon,
    beacon_by_ptt: BeaconByPtt,
    /// The control band and the display from before the last transmission, as far
    /// as the radio does not have them again.
    to_put_back: ToPutBack,
    /// Whether the connection has failed.
    has_failed: bool,
    /// What the radio has answered when it entered programming mode, until it
    /// confirms the end of that.
    mcp_entry_reply: Option<Vec<u8>>,
    /// When the radio entered programming mode.
    mcp_entry: Option<tokio::time::Instant>,
    last_step: Option<tokio::time::Instant>,
    /// The bands when they were last looked at, and when the first look that has
    /// shown the same was over.
    tuned_since: Option<(exchange::Look, tokio::time::Instant)>,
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
    ///
    /// On a connection [over Bluetooth](Transport::uses_bluetooth), the first reply
    /// may take [`BLUETOOTH_FIRST_REPLY_TIMEOUT`]. When the radio has just left
    /// programming mode, it can take longer:
    /// [`bluetooth_first_reply_timeout_after_exit`] says how long, and
    /// [`Self::set_next_reply_timeout`] sets it.
    pub fn new(transport: T) -> Self {
        let next_reply_timeout = transport
            .uses_bluetooth()
            .then_some(BLUETOOTH_FIRST_REPLY_TIMEOUT);
        Self {
            transport,
            timeout: None,
            next_reply_timeout,
            identity: None,
            receive_buffer: VecDeque::new(),
            output: VecDeque::new(),
            protocol_state: ProtocolState::CatReady,
            is_silent: true,
            unanswered: None,
            question: exchange::Question::Model,
            transmission: Transmission::Ended,
            may_prepare_a_packet: false,
            beacon: Beacon::Over,
            beacon_by_ptt: BeaconByPtt::NotSeen,
            to_put_back: ToPutBack::NOTHING,
            has_failed: false,
            mcp_entry_reply: None,
            mcp_entry: None,
            last_step: None,
            tuned_since: None,
            last_mcp_exchange: None,
            silence: Duration::ZERO,
        }
    }

    /// Set how long each command and each reply may take, also the first one.
    ///
    /// A method that sends several commands gives this time to each of them. A
    /// reply that has begun to arrive by then is still read to its end. The first
    /// reply over Bluetooth gets at least [`BLUETOOTH_FIRST_REPLY_TIMEOUT`], the
    /// one to [`Self::set_bluetooth`] at least [`BLUETOOTH_WRITE_TIMEOUT`], and the
    /// one to [`Self::receive`] at least [`RELEASE_TIMEOUT`]. [`Self::reset`] waits
    /// at least [`RESET_TIMEOUT`]. The answers in [programming mode](programming)
    /// have times of their own.
    pub const fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = Some(timeout);
    }

    /// The time that [`Self::set_timeout`] sets.
    pub(crate) fn timeout(&self) -> Duration {
        self.timeout.unwrap_or(DEFAULT_TIMEOUT)
    }

    /// Give the reply to the next command up to `timeout`, if that is longer than
    /// usual.
    ///
    /// This holds for one command, whatever its outcome, and never in programming
    /// mode.
    pub const fn set_next_reply_timeout(&mut self, timeout: Duration) {
        self.next_reply_timeout = Some(timeout);
    }

    /// Whether this is a connection over Bluetooth.
    pub(crate) fn is_over_bluetooth(&self) -> bool {
        self.transport.uses_bluetooth()
    }

    /// What the last successful [`Self::identify`] read, without asking the radio.
    /// A later error does not clear it.
    #[must_use]
    pub const fn identity(&self) -> Option<&Identity> {
        self.identity.as_ref()
    }

    /// [Finish](Self::finish) what earlier methods have left, and close the
    /// connection. This does not leave programming mode, and it does not end a
    /// transmission that [`Self::transmit`] has begun.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::finish`], and [`Error::Transport`] when
    /// closing fails. The connection is gone after each of them.
    pub async fn close(mut self) -> Result<(), Error> {
        let left = self.finish().await;
        let closed = self.transport.close().await.map_err(Error::Transport);
        left.and(closed)
    }

    /// Do what earlier methods have left to the next one, when there is none.
    ///
    /// - This ends a transmission that a [dropped future](Self#dropped-futures) or
    ///   an error has left without its end. One that [`Self::transmit`] has begun
    ///   goes on.
    /// - It waits for the end of a call with
    ///   [D-STAR data](dstar_data::DataSession::send) and of an
    ///   [APRS beacon](Self::send_aprs_beacon) that the radio still has to send.
    /// - It puts back the control band and the display that a transmission has
    ///   changed, if [`Self::receive`] could not. The radio refuses that while it
    ///   transmits something else, so this can take up to 10 seconds.
    ///
    /// When nothing is left, this sends nothing. [`Self::close`] calls it. Call it
    /// before [`Self::into_transport`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::ReleaseUnconfirmed`] when the radio does not confirm the
    /// end of the transmission, [`Error::DataBlocked`] or [`Error::BeaconWaits`]
    /// when the data or the beacon does not go out, [`ProtocolError::NotAvailable`]
    /// when the radio still does not take the control band or the display, and the
    /// [errors of every command](Self#errors).
    pub async fn finish(&mut self) -> Result<(), Error> {
        let is_over = match self.transmission {
            Transmission::Ended => self.to_put_back == ToPutBack::NOTHING,
            Transmission::Begun => true,
            Transmission::EndOwed | Transmission::Data(_) => false,
        };
        if is_over && self.beacon == Beacon::Over {
            return Ok(());
        }
        if self.protocol_state == ProtocolState::CatUncertain && self.unanswered.is_none() {
            // The radio may answer again after a command that it has not answered.
            let _model = self.read_model().await?;
        }
        let _outcome = self.await_data().await?;
        let _is_out = self.await_beacon().await?;
        if is_over {
            return Ok(());
        }
        self.ready_but_lent().await?;
        self.put_back_within(TRANSMISSION_LIMIT).await
    }

    /// Take the connection back, to use it for something else.
    ///
    /// This sends nothing, and it does not leave programming mode. What
    /// [`Self::finish`] would do is forgotten.
    #[must_use]
    pub fn into_transport(self) -> T {
        self.transport
    }

    /// Read the model, the firmware and the type of the radio (`ID`, `FV`, `TY`),
    /// and remember them for [`Self::identity`].
    ///
    /// Nothing is remembered unless all three are answered.
    ///
    /// This is sent after a command that was not answered, too. When the radio
    /// answers, the connection takes commands again.
    ///
    /// A program that was stopped can leave part of a command at the port, and the
    /// radio refuses that together with the `ID`. This sends a second `ID` then. A
    /// port that was left in KISS mode does not answer;
    /// [`Self::identify_or_end_kiss`] ends that mode.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::UnexpectedIdentity`] for another model,
    /// [`Error::Starting`] for a radio that is still starting, and the
    /// [errors of every command](Self#errors).
    pub async fn identify(&mut self) -> Result<Identity, Error> {
        tracing::debug!("identifying radio");
        let model = self.read_model().await?;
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
    /// in VFO mode, while it transmits, and for the band that single band display
    /// hides ([`Self::set_band_display`]). [`Self::write_memory_channel`] changes a
    /// stored channel. DR is a tuning mode: [`Self::set_tuning_mode`] with
    /// [`TuningMode::DStarRepeater`](crate::types::TuningMode::DStarRepeater).
    ///
    /// If `band` is the data band of the TNC, DV and AM turn APRS and KISS mode
    /// off. FM does not turn them on again; call [`Self::set_tnc_mode`].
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

    /// Read DV Gateway Mode (Menu 650, `GW`).
    ///
    /// No command changes it.
    /// [`TmD750::change_settings`](crate::TmD750::change_settings) does so in
    /// programming mode, with
    /// [`Setting::DvGatewayMode`](crate::Setting::DvGatewayMode).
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

    /// Send one command and take the value out of its reply, as [`value_in`] does.
    pub(crate) async fn query<V>(
        &mut self,
        command: Command,
        extract: fn(&Response) -> Option<V>,
    ) -> Result<V, Error> {
        let response = self.command(&command).await?;
        value_in(&response, command.name(), extract)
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

    pub(crate) async fn write_all(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let timeout = self.timeout();
        let written = tokio::time::timeout(timeout, self.transport.write(bytes))
            .await
            .map_err(|_| Error::Timeout {
                operation: TimeoutOperation::SerialWrite,
                timeout,
            })?;
        written.map_err(|error| self.failed(error))
    }

    /// Note that the connection has failed with this `error`.
    const fn failed(&mut self, error: TransportError) -> Error {
        self.has_failed = true;
        Error::Transport(error)
    }

    /// Check that the radio takes commands: that it has answered the last one, does
    /// not transmit for a dropped future, and is in normal operation.
    pub(crate) fn require_cat(&self) -> Result<(), Error> {
        self.require_normal_operation()?;
        if self.protocol_state == ProtocolState::CatUncertain
            || self.transmission == Transmission::EndOwed
        {
            return Err(McpError::RecoveryRequired.into());
        }
        Ok(())
    }

    /// Check that the radio is not in programming mode and the connection has not
    /// ended, so that a line can be sent, also after a command that was not
    /// answered.
    fn require_normal_operation(&self) -> Result<(), Error> {
        match self.protocol_state {
            ProtocolState::CatReady | ProtocolState::CatUncertain => Ok(()),
            ProtocolState::McpReady => Err(McpError::SessionActive.into()),
            ProtocolState::RecoveryRequired => Err(McpError::RecoveryRequired.into()),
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
    pub(crate) const fn mark_mcp_uncertain(&mut self) {
        self.protocol_state = ProtocolState::RecoveryRequired;
    }

    /// Note that the radio has confirmed the end of programming mode. The
    /// connection can fail from then on, and no session is
    /// [lost](Self::has_lost_a_session).
    pub(crate) fn mark_mcp_ended(&mut self) {
        self.mcp_entry_reply = None;
    }

    /// When the last exchange in programming mode was complete; now, when there
    /// was none.
    pub(crate) fn last_mcp_exchange(&self) -> tokio::time::Instant {
        self.last_mcp_exchange
            .unwrap_or_else(tokio::time::Instant::now)
    }

    /// Note that the radio has left programming mode or was reset. It starts again,
    /// which ends this connection, and a transmission, too.
    pub(crate) const fn mark_retired(&mut self) {
        self.protocol_state = ProtocolState::Retired;
        self.transmission = Transmission::Ended;
        self.beacon = Beacon::Over;
        self.to_put_back = ToPutBack::NOTHING;
    }

    pub(crate) const fn mcp_ready(&self) -> bool {
        matches!(self.protocol_state, ProtocolState::McpReady)
    }

    /// Note that the radio has just entered programming mode, with this `reply`.
    pub(crate) fn record_mcp_entry_reply(&mut self, reply: Vec<u8>) {
        self.mcp_entry_reply = Some(reply);
        self.mcp_entry = Some(tokio::time::Instant::now());
    }

    /// How long ago the radio entered programming mode.
    pub(crate) fn time_in_mcp(&self) -> Duration {
        self.mcp_entry
            .map_or(Duration::ZERO, |entry| entry.elapsed())
    }

    pub(crate) fn mcp_entry_reply(&self) -> Option<&[u8]> {
        self.mcp_entry_reply.as_deref()
    }

    pub(crate) fn set_baud(&mut self, baud: NonZeroU32) -> Result<(), Error> {
        self.transport.set_baud_rate(baud).map_err(Error::Transport)
    }
}

/// Take the value out of the reply to `command`.
///
/// `?` becomes [`ProtocolError::Rejected`] and `N`
/// [`ProtocolError::NotAvailable`]. A reply that `extract` takes nothing out of
/// becomes [`ProtocolError::UnexpectedResponse`].
fn value_in<V>(
    response: &Response,
    command: CommandName,
    extract: fn(&Response) -> Option<V>,
) -> Result<V, Error> {
    match response {
        Response::Rejected => Err(ProtocolError::Rejected { command }.into()),
        Response::NotAvailable => Err(ProtocolError::NotAvailable { command }.into()),
        other => extract(other).ok_or_else(|| unexpected(command, other)),
    }
}

fn unexpected(expected: CommandName, actual: &Response) -> Error {
    Error::Protocol(ProtocolError::UnexpectedResponse {
        expected,
        actual: format!("{actual:?}"),
    })
}
