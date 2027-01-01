//! What can go wrong.
//!
//! [`Error`] is what the methods of [`Radio`](crate::Radio) return. The other
//! types are its parts:
//!
//! | Type | What it is about |
//! |---|---|
//! | [`ValidationError`] | a value from the program that its type does not take |
//! | [`ProtocolError`] | the answer of the radio |
//! | [`McpError`] | programming mode |
//! | [`SchemaError`] | a menu setting |
//! | [`FileError`] | a `.d750` file |
//!
//! [`ProtocolError::NotAvailable`] is the one that a program expects most
//! often: the radio does not take the command in its present state.
//!
//! ```
//! use kenwood_tmd750::error::ProtocolError;
//! use kenwood_tmd750::types::SelectableMode;
//! use kenwood_tmd750::{Band, Error, Radio};
//! use kenwood_transport::Transport;
//!
//! /// Set band A to FM. This is `false` while the band is not in VFO mode.
//! async fn set_fm<T: Transport>(radio: &mut Radio<T>) -> Result<bool, Error> {
//!     match radio.set_operating_mode(Band::A, SelectableMode::Fm).await {
//!         Ok(()) => Ok(true),
//!         Err(Error::Protocol(ProtocolError::NotAvailable { .. })) => Ok(false),
//!         Err(error) => Err(error),
//!     }
//! }
//! ```
//!
//! [`TmD750`](crate::TmD750) has an error of its own,
//! [`TmD750Error`](crate::TmD750Error).

use kenwood_transport::TransportError;
use kiss_link::KissLinkError;

use crate::memory::NotRead;

pub use labels::{
    AckStage, CommandName, McpWriteOperation, ReplyField, ReplyFieldError, SettingName,
    TimeoutOperation,
};

mod labels;

/// Give errors the `Debug` form `Name("message")`.
macro_rules! debug_is_message {
    ($($error:ident),+ $(,)?) => {
        $(
            /// Writes the message too, because a `main` function that returns the
            /// error prints this form.
            impl std::fmt::Debug for $error {
                fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    formatter
                        .debug_tuple(stringify!($error))
                        .field(&self.to_string())
                        .finish()
                }
            }
        )+
    };
}
pub(crate) use debug_is_message;

/// Why a method of [`Radio`](crate::Radio) failed.
///
/// [`Radio`](crate::Radio#errors) lists after which errors the connection goes
/// on.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The port or the Bluetooth connection failed.
    #[error(transparent)]
    Transport(#[from] TransportError),
    /// The radio refused the command, or did not answer as expected.
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    /// A value that its type does not take. It was not sent.
    #[error(transparent)]
    Validation(#[from] ValidationError),
    /// A step in programming mode was refused or failed.
    #[error(transparent)]
    Mcp(#[from] McpError),
    /// A menu setting does not take the value, or cannot be read.
    #[error(transparent)]
    Schema(#[from] SchemaError),
    /// A `.d750` file cannot be read or made.
    #[error(transparent)]
    File(#[from] FileError),
    /// Sending something, or the answer to it, took too long.
    ///
    /// It is not known whether the radio has received it and has carried it out.
    /// After a command, [`Radio::identify`](crate::Radio::identify) brings the
    /// connection back if the radio answers it.
    #[error("{operation} timed out after {timeout:?}")]
    Timeout {
        /// What took too long.
        operation: TimeoutOperation,
        /// How long it was waited for.
        timeout: std::time::Duration,
    },
    /// The radio answers nothing at this port.
    ///
    /// - It may be off.
    /// - In D-STAR data mode, the port of Menu 985
    ///   ([`Setting::DvInterface`](crate::Setting::DvInterface)) takes no commands.
    /// - If a program was stopped while it read or wrote the memory, the radio
    ///   answers nothing until it is turned off and on. The same can happen when
    ///   someone [tunes the radio](crate::Radio#while-others-use-the-radio) in the
    ///   moment in which it gets a command.
    #[error(
        "the radio does not answer at this port; check that it is on. In D-STAR data mode (F, \
         then FROM) the port of Menu 985 takes no commands. If a program was stopped while it \
         read or wrote the memory, or someone tuned the radio while it got a command, turn it \
         off and on"
    )]
    Silent,
    /// The radio is still starting.
    ///
    /// The USB port of the operation panel is there some seconds before the radio
    /// answers. For a moment it sends back what it gets then, and that is how this
    /// is known. [`TmD750::wait_until_ready`](crate::TmD750::wait_until_ready)
    /// waits until the radio answers.
    #[error(
        "the port sends back what it gets, as that of the operation panel does while the radio \
         starts; try again in some seconds"
    )]
    Starting,
    /// This port of the radio is a D-STAR modem now and takes no commands.
    ///
    /// Terminal Mode
    /// ([`Setting::DvGatewayMode`](crate::Setting::DvGatewayMode), Menu 650) does
    /// this to the port that Menu 986 names
    /// ([`Setting::DvGatewayInterface`](crate::Setting::DvGatewayInterface)).
    #[error(
        "this port is a D-STAR modem now: Terminal Mode (Menu 650) is on and Menu 986 names this \
         port; use another port of the radio, or turn Menu 650 off at the radio"
    )]
    ModemOnThisPort,
    /// The radio tuned the band to another frequency than the one asked for.
    ///
    /// The band has a step that does not lead to it, and `tuned` is
    /// `requested.rounded_to(step)`. Otherwise the frequency is outside the limits
    /// of the band's VFO (Menu 100). [`Radio::tune`](crate::Radio::tune) takes a
    /// step that leads to it, and goes beyond the limits.
    #[error(
        "band {band} tuned {tuned}, not {requested}, because {}",
        adjustment_cause(*.requested, *.tuned, *.step)
    )]
    FrequencyAdjusted {
        /// The band.
        band: crate::types::Band,
        /// The frequency that was asked for.
        requested: crate::types::Frequency,
        /// The frequency that the band has now.
        tuned: crate::types::Frequency,
        /// The step that the band has there.
        step: crate::types::StepSize,
    },
    /// The band does not receive the frequency, so it stays as it was.
    ///
    /// [`Band::receives`](crate::types::Band::receives) says what each band
    /// receives.
    #[error("band {band} does not receive {frequency}")]
    NotReceived {
        /// The band.
        band: crate::types::Band,
        /// The frequency.
        frequency: crate::types::Frequency,
    },
    /// A band cannot be tuned to the frequency with this step. Nothing was sent.
    #[error("a step of {step} does not lead to {frequency}")]
    StepDoesNotFit {
        /// The frequency.
        frequency: crate::types::Frequency,
        /// The step.
        step: crate::types::StepSize,
    },
    /// Reverse would take the band to a frequency in another of its ranges, such as
    /// from the 144 MHz band to the air band. The key `[REV]` does nothing there
    /// either, so nothing was sent.
    ///
    /// [`VfoBand::range_mhz`](crate::memory::vfo::VfoBand::range_mhz) has the
    /// ranges.
    #[error("band {band} has no reverse here, because {frequency} is in another of its ranges")]
    ReverseLeavesRange {
        /// The band.
        band: crate::types::Band,
        /// Where the band transmits now, and would receive then.
        frequency: crate::types::Frequency,
    },
    /// A band cannot be tuned to the frequency, because it is between the multiples
    /// of all steps. Nothing was sent.
    ///
    /// A memory channel can have it.
    #[error("no step of the radio leads to {frequency}")]
    NoStepFits {
        /// The frequency.
        frequency: crate::types::Frequency,
    },
    /// A band in VFO mode was to transmit on a frequency of its own. The radio
    /// takes the number for an offset there, so nothing was sent.
    ///
    /// A memory channel can have such a frequency. Store one with
    /// [`Radio::write_memory_channel`](crate::Radio::write_memory_channel), and go
    /// to it with [`Radio::recall_channel`](crate::Radio::recall_channel).
    #[error(
        "band {band} can only transmit at an offset in VFO mode, not on {transmit}; a memory \
         channel can have a transmit frequency of its own"
    )]
    SplitNeedsChannel {
        /// The band.
        band: crate::types::Band,
        /// The transmit frequency.
        transmit: crate::types::Frequency,
    },
    /// The band is not in VFO mode, and only its VFO takes this change. Nothing was
    /// sent.
    ///
    /// [`Radio::set_tuning_mode`](crate::Radio::set_tuning_mode) goes to VFO mode.
    #[error("band {band} has to be in VFO mode for this change; it is in {mode} mode")]
    NotInVfoMode {
        /// The band.
        band: crate::types::Band,
        /// The mode that it is in.
        mode: crate::types::TuningMode,
    },
    /// Nothing is stored in the channel, so the band did not go to it.
    #[error("channel {channel} is empty")]
    ChannelEmpty {
        /// The channel.
        channel: crate::types::ChannelSelector,
    },
    /// A band is on the memory channel and cannot follow a change of it, because
    /// it is hidden or does not receive the new frequency. The channel stays as it
    /// was.
    ///
    /// The radio would take the change, and stop answering at every port until it
    /// is switched off. So take the band off the channel first:
    /// [`Radio::set_band_display`](crate::Radio::set_band_display) shows both
    /// bands, and [`Radio::set_tuning_mode`](crate::Radio::set_tuning_mode) puts
    /// the band into VFO mode. In CALL mode a band is still on the channel that it
    /// was on before.
    #[error(
        "band {band} is on channel {channel} and cannot follow the change, because it is hidden \
         or does not receive the new frequency; show both bands and put it into VFO mode first"
    )]
    ChannelInUse {
        /// The band.
        band: crate::types::Band,
        /// The channel.
        channel: crate::types::MemoryChannelAddress,
    },
    /// The radio steps only its control band, and `band` is the other one.
    ///
    /// [`Radio::set_band_control`](crate::Radio::set_band_control) makes `band` the
    /// control band.
    #[error(
        "band {band} is not the control band (band {control}); select it with \
         Radio::set_band_control first"
    )]
    NotControlBand {
        /// The band that was to be stepped.
        band: crate::types::Band,
        /// The control band.
        control: crate::types::Band,
    },
    /// Someone went on tuning the radio for a second or selected a band, or another
    /// program did. The radio was not told to transmit: it would do so elsewhere,
    /// or could [stop answering](crate::Radio#while-others-use-the-radio).
    ///
    /// Try again when nobody uses the radio.
    #[error(
        "someone tunes the radio or selects a band, so it was not told to transmit; try again \
         when nobody uses it"
    )]
    BeingTuned,
    /// The radio has transmitted, but on another band or frequency than it was to:
    /// just before, someone tuned it or selected a band or a mode, or another
    /// program did. The transmission has ended.
    ///
    /// Tune the band again, and then try again.
    #[error(
        "the radio has transmitted on another band or frequency, because someone changed it just \
         before; it receives again; tune it, and then try again"
    )]
    TransmittedElsewhere,
    /// The radio has begun to transmit, and has ended that by itself within a tenth
    /// of a second. It does so when another program gives it a packet at that
    /// moment in [KISS mode](crate::radio::kiss), and sends that in its place.
    ///
    /// Try again.
    #[error(
        "the radio has ended the transmission right after its beginning, as it does to send a \
         packet of another program; try again"
    )]
    TransmissionEnded,
    /// Single band display hides the band, so it is switched off: it does not
    /// transmit and has no packets. Nothing was sent on it, and nothing was
    /// changed.
    ///
    /// Show both bands with
    /// [`Radio::set_band_display`](crate::Radio::set_band_display), or use the one
    /// that is shown. To show the hidden one in its place, make it the control band
    /// and the PTT band with
    /// [`Radio::set_band_control`](crate::Radio::set_band_control).
    #[error(
        "single band display hides band {band}, so it is switched off; show both bands, or use \
         the other one"
    )]
    BandHidden {
        /// The band.
        band: crate::types::Band,
    },
    /// In Direct Mode (Menu 650) band A has the calls over the network, and only
    /// the PTT key begins one. The radio was not told to transmit.
    ///
    /// Band B transmits as usual.
    /// [`Setting::DvGatewayMode`](crate::Setting::DvGatewayMode) turns Direct Mode
    /// off.
    #[error(
        "in Direct Mode (Menu 650) only the PTT key begins a call on band A; transmit on band B, \
         or turn the mode off"
    )]
    DirectModeNeedsPtt,
    /// The radio sends a single beacon only with the beacon method Manual (Menu
    /// 510), and has another one. It was not told to transmit.
    ///
    /// [`Radio::set_beacon_method`](crate::Radio::set_beacon_method) sets the
    /// method.
    #[error("the beacon method (Menu 510) is {method} and has to be Manual to send one beacon")]
    BeaconsNotManual {
        /// The method that the radio has.
        method: crate::types::BeaconMethod,
    },
    /// The radio has taken the command to send a beacon, and was not seen to
    /// transmit one.
    ///
    /// It sends none while its callsign for APRS is `NOCALL`
    /// ([`Radio::set_aprs_callsign`](crate::Radio::set_aprs_callsign)), while its
    /// GPS receiver is selected and has no position, and with TX Inhibit on
    /// ([`Setting::TxInhibit`](crate::Setting::TxInhibit), Menu 110). On a slow
    /// connection a short beacon at 9600 bps can have gone out all the same.
    #[error(
        "the radio was not seen to send the beacon; check its callsign for APRS, its position and \
         TX Inhibit (Menu 110)"
    )]
    BeaconNotSent,
    /// The radio has taken the command to send a beacon, and waits because band
    /// `band` stays busy. It sends the beacon as soon as the band is free.
    ///
    /// Until then the next method that changes something waits for the beacon, too,
    /// and can return this. With an open squelch the band is always busy:
    /// [`Radio::set_squelch`](crate::Radio::set_squelch) closes it, and does not
    /// wait.
    #[error(
        "band {band} stays busy, so the radio has not sent the beacon yet; it will as soon as the \
         band is free"
    )]
    BeaconWaits {
        /// The band of the TNC.
        band: crate::types::Band,
    },
    /// With the beacon method Manual (Menu 510) the radio sends no beacons by
    /// itself that could be turned on or off. Nothing was changed.
    ///
    /// [`Radio::set_beacon_method`](crate::Radio::set_beacon_method) sets the
    /// method.
    #[error("the beacon method (Menu 510) is Manual, so the radio sends no beacons by itself")]
    BeaconsManual,
    /// The GPS receiver of the radio is off (Menu 400), so it has no position.
    #[error("the GPS receiver of the radio is off (Menu 400)")]
    GpsOff,
    /// The radio sent none of the GPS data that it was told to send.
    ///
    /// It sends them to one port, which
    /// [`Setting::GpsOutputInterface`](crate::Setting::GpsOutputInterface) names.
    /// The user manual says that it sends none in DV, DR and KISS mode.
    #[error("no GPS data came within {timeout:?}; Menu 982 names the port that gets it")]
    NoGpsData {
        /// How long it was waited for them.
        timeout: std::time::Duration,
    },
    /// KISS mode was not turned on, because Menu 984 names another port of the
    /// radio for the packets than the one of this connection.
    ///
    /// Connect to the port that the menu names, or set the menu
    /// ([`Setting::KissInterface`](crate::Setting::KissInterface)) to this one.
    #[error(
        "KISS mode uses the port that Menu 984 names, and that is not this one; set the menu to \
         USB (Main Unit), USB (Panel) or Bluetooth, whichever the computer is connected to"
    )]
    KissOnOtherPort,
    /// KISS mode was to be turned on for a program at another port, but Menu 984
    /// names the port of this connection, or one that has the data of
    /// [D-STAR data mode](crate::radio::dstar_data).
    ///
    /// Set the menu ([`Setting::KissInterface`](crate::Setting::KissInterface)) to
    /// the port of that program.
    #[error(
        "KISS mode uses the port that Menu 984 names, and that is this one or has the data of \
         D-STAR data mode; set the menu to the port of the program that sends and receives the \
         packets"
    )]
    KissOnThisPort,
    /// The display was not changed, because KISS mode is on for a band that it
    /// shows.
    ///
    /// A program can send a packet at any time then, and the radio can stop
    /// answering when the display changes just before that
    /// ([more](crate::Radio#as-a-transmission-begins)). End KISS mode first, with
    /// [`KissSession::exit`](crate::radio::kiss::KissSession::exit) or
    /// [`Radio::set_tnc_mode`](crate::Radio::set_tnc_mode).
    ///
    /// Besides [`Radio::set_band_display`], this comes from [`Radio::transmit`] and
    /// [`Radio::set_band_control`] while one band is shown. They need the other one
    /// as well, or in its place. The radio has not transmitted then.
    ///
    /// [`Radio::set_band_control`]: crate::Radio::set_band_control
    /// [`Radio::set_band_display`]: crate::Radio::set_band_display
    /// [`Radio::transmit`]: crate::Radio::transmit
    #[error(
        "the display cannot change while KISS mode is on, because the radio could stop answering; \
         end KISS mode first"
    )]
    KissModeOn,
    /// The band is in DV, DR or AM, and so the radio refused to use its packet
    /// modem, the TNC, on it. Nothing was changed.
    ///
    /// [`Radio::set_operating_mode`](crate::Radio::set_operating_mode) sets the
    /// mode.
    #[error("band {band} has to be in FM or NFM for the TNC, and it is in another mode")]
    TncNeedsFm {
        /// The band.
        band: crate::types::Band,
    },
    /// APRS or KISS mode has not begun, and the TNC does not do what it did before
    /// any more.
    ///
    /// The TNC is off for a moment before either mode begins. When a transmission
    /// begins just then and goes on for some seconds, the radio refuses the mode,
    /// and also the one from before.
    /// [`Radio::set_tnc_mode`](crate::Radio::set_tnc_mode) sets that again when the
    /// transmission is over. The KISS mode of a program at another port stays off
    /// after any refusal, until
    /// [`Radio::start_kiss_on_other_port`](crate::Radio::start_kiss_on_other_port).
    #[error("{reason}; the TNC is {now} now, and was {before} before")]
    TncChanged {
        /// What the TNC did before the call.
        before: crate::types::TncState,
        /// What it does now.
        now: crate::types::TncState,
        /// Why the mode has not begun.
        reason: Box<Self>,
    },
    /// The band is neither in DV nor in DR, so it cannot send D-STAR data. Nothing
    /// was sent.
    ///
    /// [`Radio::tune`](crate::Radio::tune) and
    /// [`Radio::set_operating_mode`](crate::Radio::set_operating_mode) set the
    /// mode.
    #[error("band {band} has to be in DV or DR to send D-STAR data, and it is in another mode")]
    DataNeedsDv {
        /// The band.
        band: crate::types::Band,
    },
    /// The selected callsign MY (Menu 610) is empty, and without one the radio
    /// sends no D-STAR data. Nothing was sent.
    ///
    /// [`Radio::set_dstar_callsign`](crate::Radio::set_dstar_callsign) stores one,
    /// and [`Radio::set_dstar_slot`](crate::Radio::set_dstar_slot) selects it.
    #[error("the radio sends D-STAR data only with a callsign, and the selected MY is empty")]
    NoDstarCallsign,
    /// The radio was not seen to transmit the D-STAR data.
    ///
    /// It drops data when TX Inhibit is on
    /// ([`Setting::TxInhibit`](crate::Setting::TxInhibit), Menu 110), and when it
    /// does not transmit on the frequency
    /// ([`Radio::transmit`](crate::Radio::transmit) says on which it does). It also
    /// does so while it sends packets or receives a call, and it does not always
    /// show that call.
    /// [`DataSession::send`](crate::radio::dstar_data::DataSession::send) tries
    /// again for [`CHANNEL_LIMIT`](crate::radio::dstar_data::CHANNEL_LIMIT) before
    /// it returns this.
    ///
    /// On a slow connection it can have transmitted the data all the same, and this
    /// comes at once. The data can go out twice then when it is sent again.
    #[error(
        "the radio was not seen to transmit the D-STAR data; check TX Inhibit (Menu 110), whether \
         it transmits on this frequency, and whether it is busy with packets"
    )]
    DataNotTaken,
    /// The band stayed busy, so the D-STAR data was not sent. Another station
    /// transmits there, or the squelch of the band is open.
    ///
    /// [`DataSession::send`](crate::radio::dstar_data::DataSession::send) waits for
    /// the end of a call that the band receives, for
    /// [`CHANNEL_LIMIT`](crate::radio::dstar_data::CHANNEL_LIMIT) at most. With an
    /// open squelch every channel is busy, so it does not wait then.
    /// [`Radio::set_squelch`](crate::Radio::set_squelch) closes it.
    #[error(
        "band {band} stays busy, so the D-STAR data was not sent: another station transmits there, \
         or the squelch of the band is open"
    )]
    ChannelBusy {
        /// The band.
        band: crate::types::Band,
    },
    /// The D-STAR data came to the radio at the moment at which the band began to
    /// receive a call, and
    /// [has blocked it](crate::radio::dstar_data#a-blocked-radio). The data did not
    /// go out and will not.
    ///
    /// The radio transmits nothing now, takes no data and refuses every change. It
    /// still answers questions, and gives the program what it receives. The next
    /// call that the band receives ends this. So does the end of
    /// [`TmD750::run_dstar_data`](crate::TmD750::run_dstar_data), which makes the
    /// radio start again: return from the program to send more soon.
    #[error(
        "the D-STAR data came just as band {band} began to receive a call, and was not sent; the \
         radio sends nothing until that band receives another call or the data mode ends"
    )]
    DataBlocked {
        /// The band.
        band: crate::types::Band,
    },
    /// The connection was lost while KISS mode began.
    ///
    /// KISS mode may be on. Connect again, and call
    /// [`Radio::end_kiss`](crate::Radio::end_kiss) before the next try.
    #[error(
        "the connection was lost while KISS mode began; connect again and end KISS mode before \
         the next try"
    )]
    LostEnteringKiss(#[source] TransportError),
    /// The connection failed in KISS mode.
    #[error(transparent)]
    Kiss(#[from] KissLinkError),
    /// The radio is another one than expected, or has another firmware, so
    /// programming mode was not entered.
    #[error("the radio reports {actual}, not {expected}, the identity the plan was prepared from")]
    IdentityMismatch {
        /// The radio that was expected.
        expected: crate::radio::Identity,
        /// The radio that answered.
        actual: crate::radio::Identity,
    },
    /// The radio acknowledged a step four times, but the band is still where it
    /// was, as it is while the radio is locked
    /// ([`Setting::KeyLock`](crate::Setting::KeyLock)).
    #[error("band {band} is still on {position} after a step {direction}; is the key lock on?")]
    StepNotApplied {
        /// The band.
        band: crate::types::Band,
        /// Which way it was to go.
        direction: crate::types::StepDirection,
        /// Where it was before the step, and still is.
        position: crate::types::Stepped,
    },
    /// The radio ignored a reset three times, but answers other commands. Nothing
    /// was reset.
    ///
    /// Menu 999 resets it at the radio.
    #[error(
        "the radio answers, but ignored the reset three times; try again, or use Menu 999 at the \
         radio"
    )]
    ResetIgnored,
    /// The radio may still transmit, because it did not confirm the end (`RX`) of a
    /// transmission.
    ///
    /// [`Radio::receive`](crate::Radio::receive) sends the end again.
    #[error("the transmitter may still be keyed: {release}")]
    ReleaseUnconfirmed {
        /// Why the call that was to begin a transmission failed. `None` when it had
        /// not failed, or when an earlier call was dropped or has not ended the
        /// transmission.
        transmit: Option<Box<Self>>,
        /// Why the end failed.
        release: Box<Self>,
    },
    /// This crate does not change this radio: it is not one of
    /// [`WRITE_TARGETS`](crate::radio::WRITE_TARGETS). Nothing was sent.
    #[error(
        "writes support only {targets}; the radio reports {actual}",
        targets = crate::radio::write_targets_list()
    )]
    UnsupportedWriteTarget {
        /// The radio that is connected.
        actual: crate::radio::Identity,
    },
}

/// Why the radio tuned `tuned` when it was asked for `requested`.
fn adjustment_cause(
    requested: crate::types::Frequency,
    tuned: crate::types::Frequency,
    step: crate::types::StepSize,
) -> String {
    if requested.rounded_to(step) == tuned {
        format!("its step is {step}")
    } else {
        "of the limits of its VFO (Menu 100)".to_owned()
    }
}

/// A value that its type does not take.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ValidationError {
    /// A number is larger than its bits in the memory can hold.
    #[error("packed field value {value} exceeds its maximum {maximum}")]
    PackedValueOutOfRange {
        /// The number.
        value: u8,
        /// The highest number.
        maximum: u8,
    },
    /// The number has a variant with a name, so it is not an unnamed one.
    #[error("wire value {value} has a named variant and cannot be unnamed")]
    NamedWireValue {
        /// The number.
        value: u8,
    },
    /// A line of the caller does not begin with a command, is too long, or has a
    /// character that is not printable ASCII.
    #[error("CAT line {line:?} is not a two-character command followed by printable ASCII")]
    InvalidCatLine {
        /// The line.
        line: String,
    },
    /// A command that [`CatLine`](crate::protocol::line::CatLine) refuses. It says
    /// what to use instead.
    #[error("{mnemonic} cannot be sent as a caller-written CAT line")]
    ReservedCatCommand {
        /// The command.
        mnemonic: String,
    },
    /// A model other than `TM-D750`.
    #[error("unsupported radio model {model:?}; this crate speaks only TM-D750")]
    UnsupportedRadioModel {
        /// The model.
        model: String,
    },
    /// A firmware version is empty or too long.
    #[error("firmware identity length {len} outside 1..={max}")]
    FirmwareIdentityLength {
        /// Its length.
        len: usize,
        /// The greatest length.
        max: usize,
    },
    /// A firmware version has a space, or a character that is not printable ASCII.
    #[error("firmware identity byte 0x{value:02X} at offset {offset} is not graphic ASCII")]
    InvalidFirmwareIdentityByte {
        /// The place of the character.
        offset: usize,
        /// The character.
        value: u8,
    },
    /// The type of a radio is empty, has a space, or has a character that is not
    /// printable ASCII.
    #[error("invalid TY radio-type payload {payload:?}; expected non-empty graphic ASCII")]
    InvalidRadioTypePayload {
        /// The text.
        payload: String,
    },
    /// The number of a band is neither 0 (A) nor 1 (B).
    #[error("band index {value} is not 0 (A) or 1 (B)")]
    InvalidBand {
        /// The number.
        value: u8,
    },
    /// An address is beyond the end of the memory.
    #[error("address {address} is outside the {image_length}-byte image")]
    AddressOutOfRange {
        /// The address.
        address: u64,
        /// The size of the memory in bytes.
        image_length: usize,
    },
    /// A region of the memory is empty, ends before it begins, or reaches beyond
    /// the end of the memory.
    #[error("region {start}..{end} is not a non-empty range inside the {image_length}-byte image")]
    InvalidRegion {
        /// Its first address.
        start: u32,
        /// The first address after it.
        end: u32,
        /// The size of the memory in bytes.
        image_length: usize,
    },
    /// A page does not have 1 to 256 bytes.
    #[error("page length {len} outside 1..=256")]
    InvalidPageLength {
        /// The length.
        len: usize,
    },
    /// A number is none of the six profiles.
    #[error("profile number {index} outside 0 (PM Off) to 5 (PM5)")]
    ProfileOutOfRange {
        /// The number.
        index: u8,
    },
    /// A frequency is below 108 MHz or above 524 MHz.
    #[error("frequency {hz} Hz is outside 108-524 MHz")]
    FrequencyOutOfRange {
        /// The frequency in hertz.
        hz: u32,
    },
    /// An offset is above 29.95 MHz.
    #[error("offset {hz} Hz exceeds 29.95 MHz")]
    OffsetOutOfRange {
        /// The offset in hertz.
        hz: u32,
    },
    /// What a channel has for transmitting is neither an offset up to 29.95 MHz nor
    /// a frequency from 108 to 524 MHz.
    #[error(
        "transmit field {hz} Hz is neither an offset up to 29.95 MHz nor a 108-524 MHz frequency"
    )]
    TransmitFieldOutOfRange {
        /// The value in hertz.
        hz: u32,
    },
    /// A text does not have the right number of digits, or has something else.
    #[error("wire field {text:?} is not exactly {digits} ASCII digits")]
    InvalidWireDigits {
        /// The text.
        text: String,
        /// How many digits it must have.
        digits: usize,
    },
    /// A text is no frequency in megahertz with at most six digits after the point,
    /// such as `446.00625`.
    #[error("{text:?} is no frequency in MHz such as 145.19 or 446.00625")]
    InvalidMegahertzText {
        /// The text.
        text: String,
    },
    /// A text is none of the CTCSS tones in hertz.
    /// [`CTCSS_DECIHERTZ`](kenwood_schema::CTCSS_DECIHERTZ) lists them.
    #[error("{text:?} is none of the CTCSS tones in Hz, such as 88.5 or 100.0")]
    UnknownTone {
        /// The text.
        text: String,
    },
    /// A text is none of the DCS codes. [`DCS_CODES`](kenwood_schema::DCS_CODES)
    /// lists them.
    #[error("{text:?} is none of the DCS codes, such as 023 or 754")]
    UnknownDcsCode {
        /// The text.
        text: String,
    },
    /// A number of seconds since 1970 is outside the years 2000 to 2099, which the
    /// clock of the radio has.
    #[error("{seconds} seconds after 1970-01-01 are outside the years 2000 to 2099")]
    UnixTimeOutOfRange {
        /// The seconds.
        seconds: i64,
    },
    /// A step size is not one digit from `0` to `9` or from `A` to `C`.
    #[error("step size {value:?} is not one hexadecimal digit from 0 to C")]
    InvalidStepSize {
        /// The text or the number.
        value: String,
    },
    /// The number for a setting is outside its range.
    #[error("{setting} {value} is outside its domain (maximum {max})")]
    SettingOutOfRange {
        /// The setting.
        setting: SettingName,
        /// The number.
        value: u64,
        /// The highest number.
        max: u64,
    },
    /// A latitude or a longitude in decimal degrees is beyond its limit, or is no
    /// number.
    #[error("{angle} {degrees} is not from -{max} to {max}")]
    DegreesOutOfRange {
        /// [`SettingName::LatitudeDegrees`] or [`SettingName::LongitudeDegrees`].
        angle: SettingName,
        /// The degrees.
        degrees: String,
        /// The most degrees.
        max: u8,
    },
    /// A text does not name a channel of the type. Memory channels are `000` to
    /// `999`, `L00` to `L49`, `U00` to `U49` and `Pri`; weather channels are `A01`
    /// to `A10`.
    #[error(
        "{text:?} does not name the kind of channel that is needed: memory channels are 000-999, \
         L00-L49, U00-U49 and Pri, weather channels A01-A10"
    )]
    InvalidMemoryAddress {
        /// The text.
        text: String,
    },
    /// A channel has more than one kind of tone switched on.
    #[error(
        "channel record enables more than one tone function: tone={tone}, CTCSS={ctcss}, DCS={dcs}, cross tone={cross_tone}"
    )]
    MultipleToneModes {
        /// Whether the tone is on.
        tone: bool,
        /// Whether CTCSS is on.
        ctcss: bool,
        /// Whether DCS is on.
        dcs: bool,
        /// Whether the cross tone is on.
        cross_tone: bool,
    },
    /// A text is not one digit from `0` to `9` or from `A` to `F`.
    #[error("{text:?} is not one uppercase hexadecimal digit")]
    InvalidHexDigit {
        /// The text.
        text: String,
    },
    /// A callsign or its memo is too long, or has a character that it cannot have.
    ///
    /// - A callsign for D-STAR has at most 8 capital letters, digits, spaces and
    ///   `/`.
    /// - Its memo has at most 4 printable ASCII characters, and no comma.
    /// - A callsign for APRS has 1 to 6 capital letters and digits, and can have an
    ///   SSID from 1 to 15, such as `N0CALL-9`.
    #[error(
        "{text:?} is not allowed here: a callsign for D-STAR has at most 8 capital letters, digits, \
         spaces and slashes, its memo at most 4 ASCII characters and no comma, and a callsign for \
         APRS 1 to 6 capital letters and digits, with an SSID from 1 to 15 or none"
    )]
    InvalidCallsignText {
        /// The text.
        text: String,
    },
    /// A callsign has no character, or spaces alone.
    #[error("the callsign is empty")]
    EmptyCallsign,
    /// A part of the serial number has the wrong length, a space, or a character
    /// that is not printable ASCII.
    #[error("serial information field {text:?} has the wrong length or a non-graphic byte")]
    InvalidSerialText {
        /// The text.
        text: String,
    },
    /// Reverse was to be switched on in a stored channel with a transmit
    /// frequency of its own. The radio stores no reverse for one.
    #[error(
        "a channel with a transmit frequency of its own has no reverse; exchange its two \
         frequencies instead"
    )]
    SplitHasNoReverse,
}

/// The radio refused a command, or did not answer as expected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ProtocolError {
    /// A line from the radio has bytes that are not ASCII.
    #[error("CAT line is not ASCII: {}", .line.escape_ascii())]
    NonAsciiLine {
        /// The line.
        line: Vec<u8>,
    },
    /// A line from the radio is empty.
    #[error("CAT line has no mnemonic: {line:?}")]
    EmptyLine {
        /// The line.
        line: String,
    },
    /// A value in a reply is none that this crate knows.
    #[error("{command} reply field {field} could not be parsed: {source}")]
    FieldParse {
        /// The command.
        command: CommandName,
        /// Which value it is.
        field: ReplyField,
        /// What is wrong with it.
        #[source]
        source: ReplyFieldError,
    },
    /// A reply has too few or too many values.
    #[error("{command} reply has {actual} fields, expected {expected}")]
    FieldCount {
        /// The command.
        command: CommandName,
        /// How many it should have.
        expected: usize,
        /// How many it has.
        actual: usize,
    },
    /// The radio sent the reply to another command.
    #[error("expected {expected} reply, got {actual}")]
    UnexpectedResponse {
        /// The command that was sent.
        expected: CommandName,
        /// The reply.
        actual: String,
    },
    /// The reply to a change has another value than the one that was sent.
    ///
    /// The radio may have set that value. It was not asked again.
    #[error("{command} write echoed {echoed}, requested {requested}")]
    EchoMismatch {
        /// The command.
        command: CommandName,
        /// The value that was sent.
        requested: String,
        /// The value in the reply.
        echoed: String,
    },
    /// The radio acknowledged a change, but reports another value afterwards.
    #[error("{command} read back {observed}, requested {requested}")]
    ReadbackMismatch {
        /// The command.
        command: CommandName,
        /// The value that was sent.
        requested: String,
        /// The value that the radio reports.
        observed: String,
    },
    /// The radio answered `?`: it does not take the command or the value.
    #[error("{command} was rejected with ?")]
    Rejected {
        /// The command.
        command: CommandName,
    },
    /// The radio answered `N`: it does not take the command in its present state.
    /// It transmits, scans, does not show the band, or is in a mode that does not
    /// have the setting.
    #[error(
        "{command} answered N: the radio transmits, scans, does not show the band, or is in a \
         mode that does not have this"
    )]
    NotAvailable {
        /// The command.
        command: CommandName,
    },
    /// The radio is no TM-D750.
    #[error("connected radio identified as {reply:?}, not TM-D750")]
    UnexpectedIdentity {
        /// The model that it reports.
        reply: String,
    },
    /// The first byte before a page is not `R`, `W` or `Z`.
    #[error("MCP header command byte 0x{command:02X} is not R, W, or Z")]
    UnknownHeaderCommand {
        /// The byte.
        command: u8,
    },
    /// The radio sent the request for a page back, instead of the page, or more
    /// than the one byte that stands for a page of equal bytes.
    #[error("the MCP answer with the command {command:?} is not a page")]
    UnexpectedPageResponse {
        /// The first byte of the answer.
        command: crate::protocol::mcp::HeaderCommand,
    },
    /// The radio answered with another page than the one asked for.
    #[error("MCP reply header {actual:?} does not echo request {expected:?}")]
    HeaderEcho {
        /// The first five bytes of the request.
        expected: [u8; 5],
        /// The first five bytes of the answer.
        actual: [u8; 5],
    },
    /// The radio did not confirm a page or the end of programming mode.
    #[error("expected ACK 0x06 after {stage}, got 0x{byte:02X}")]
    MissingAck {
        /// What it was to confirm.
        stage: AckStage,
        /// The byte that came instead.
        byte: u8,
    },
    /// The radio did not understand the request for programming mode, and goes on
    /// taking commands. The request was damaged on its way, or came together with
    /// a line of another program.
    #[error("the radio answered {reply:?} to the request for programming mode, not {expected:?}")]
    EntryReply {
        /// The reply of a radio that enters it.
        expected: String,
        /// The reply that came.
        reply: String,
    },
}

/// What went wrong in programming mode.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum McpError {
    /// The radio is in programming mode and takes no commands. Nothing was sent.
    ///
    /// [`Radio::mcp_session`](crate::Radio::mcp_session) goes on with the session.
    #[error(
        "the radio is in programming mode and takes no commands; end the session with \
         McpSession::exit, then open a new connection"
    )]
    SessionActive,
    /// The radio is not in programming mode. Nothing was sent.
    #[error("programming mode is not active")]
    SessionNotActive,
    /// Something that was sent before had no proper answer. Nothing more was sent.
    ///
    /// After a command, [`Radio::identify`](crate::Radio::identify) brings the
    /// connection back if the radio answers it. If the radio was in programming
    /// mode, turn it off and on and open a new connection.
    #[error(
        "an earlier request got no proper answer, so nothing more is sent here; after a command, \
         call Radio::identify; in programming mode, turn the radio off and on and open a new \
         connection"
    )]
    RecoveryRequired,
    /// The radio left programming mode by itself, because nothing was sent for too
    /// long; see [`SESSION_IDLE_LIMIT`].
    ///
    /// The request that showed it changed nothing. Turn the radio off and on, or
    /// wait [`SESSION_RESTART_TIME`].
    ///
    /// [`SESSION_IDLE_LIMIT`]: crate::radio::programming::SESSION_IDLE_LIMIT
    /// [`SESSION_RESTART_TIME`]: crate::radio::programming::SESSION_RESTART_TIME
    #[error(
        "the radio gave up programming mode, because nothing was sent to it for {silence:.1?}; \
         turn the radio off and on"
    )]
    SessionExpired {
        /// How long nothing was sent.
        silence: std::time::Duration,
    },
    /// The radio has ended this connection, because it left programming mode or was
    /// reset. Nothing was sent.
    ///
    /// Close it and open a new one.
    #[error("the radio has ended this connection; open a new one")]
    ConnectionRetired,
    /// The radio answers commands, but has not entered programming mode.
    ///
    /// It does not enter it while it works as a cross-band repeater or is under
    /// wireless remote control: end that at the radio. The request can also have
    /// been lost on its way. The connection goes on, so it can be made again.
    #[error(
        "the radio answers commands but has not entered programming mode; it does not enter it as \
         a cross-band repeater or under wireless remote control"
    )]
    EntryIgnored,
    /// The radio went on transmitting for [`TRANSMISSION_LIMIT`], so it was not
    /// asked to enter programming mode, where its transmitter would stay on. The
    /// connection goes on. [`Radio::receive`] ends a transmission that a program
    /// has begun.
    ///
    /// [`Radio::receive`]: crate::Radio::receive
    /// [`TRANSMISSION_LIMIT`]: crate::radio::programming::TRANSMISSION_LIMIT
    #[error("the radio goes on transmitting, so programming mode was not begun")]
    Transmitting,
    /// The radio refused a request to read or to write a page. The page has not
    /// changed, and the session goes on.
    #[error("the radio refused the request for the page at {address} (len {len})")]
    Refused {
        /// The address in the request.
        address: u32,
        /// The length in the request.
        len: usize,
    },
    /// The radio did not get a write, also when it was sent once more. The page was
    /// read back and has its old bytes, and the session goes on.
    #[error(
        "the radio did not take the write at {address} (len {len}); the old bytes are still there"
    )]
    WriteNotTaken {
        /// The address in the request.
        address: u32,
        /// The length in the request.
        len: usize,
    },
    /// The radio refuses to read a page that touches one of
    /// [`regions::REFUSED`](crate::protocol::mcp::regions::REFUSED). The page was
    /// not asked for.
    #[error("the radio refuses to transfer the page at {address} (len {len})")]
    PageNotReadable {
        /// The address of the page.
        address: u32,
        /// The length of the page.
        len: usize,
    },
    /// This crate does not write the page, because no [writable
    /// region](crate::protocol::mcp::regions::writable_regions) has the whole of
    /// it.
    #[error("page at {address} (len {len}) lies outside the writable regions")]
    PageNotWritable {
        /// The address of the page.
        address: u32,
        /// The length of the page.
        len: u16,
    },
    /// The page is none of those into which the writable regions are divided.
    /// [`writable_page_for`](crate::protocol::mcp::regions::writable_page_for)
    /// returns these.
    #[error("page at {address} (len {len}) is not a canonical writable transfer page")]
    NonCanonicalPage {
        /// The address of the page.
        address: u32,
        /// The length of the page.
        len: usize,
    },
    /// The old or the new bytes do not have the length of the page.
    #[error(
        "replacement at {address} needs {page_len} expected and replacement bytes; \
         received {expected_len} and {replacement_len}"
    )]
    ReplacementLength {
        /// The address of the page.
        address: u32,
        /// The length of the page.
        page_len: usize,
        /// The number of old bytes.
        expected_len: usize,
        /// The number of new bytes.
        replacement_len: usize,
    },
    /// The same page is to be written twice.
    #[error("compare-and-exchange batch repeats the page at {address}")]
    DuplicateReplacement {
        /// The address of the page.
        address: u32,
    },
    /// Two pages that are to be written overlap.
    #[error("compare-and-exchange pages at {first} and {second} overlap")]
    OverlappingReplacements {
        /// The address of the lower page.
        first: u32,
        /// The address of the higher page.
        second: u32,
    },
    /// A page holds neither the bytes that the change expects nor the new ones, so
    /// nothing of the change was written.
    #[error("fresh page at {address} differs from its expected bytes at offset {offset}")]
    CompareMismatch {
        /// The address of the page.
        address: u32,
        /// The place of the first byte that differs from the expected ones.
        offset: usize,
    },
    /// The function `before_write` returned an error, so the page was not written.
    /// Pages before it may have been.
    #[error("journal record for page at {address} failed: {source}")]
    IntentJournal {
        /// The address of the page.
        address: u32,
        /// The error of `before_write`.
        #[source]
        source: std::io::Error,
    },
    /// A page holds other bytes than those that were written to it, also after
    /// what differed was sent once more.
    #[error("read-back of page at {address} differs from the written bytes at offset {offset}")]
    VerifyMismatch {
        /// The address of the page.
        address: u32,
        /// The place of the first byte that differs.
        offset: usize,
    },
    /// A request was damaged on its way inside the radio, which may have changed a
    /// part of its memory because of that: the page itself, when it was to be read,
    /// or another one, when it was to be written.
    ///
    /// The session goes on. A page that was to be written holds its new bytes.
    /// Restore a backup to put the rest right.
    #[error(
        "a request was damaged on its way inside the radio, which may have changed its memory in \
         the wrong place (address {address}, len {len})"
    )]
    DamagedRequest {
        /// The address in the request.
        address: u32,
        /// The length in the request.
        len: usize,
    },
    /// Writing pages failed. Some of them may hold their new bytes already;
    /// [`McpSession::journal`] lists them.
    ///
    /// [`McpSession::journal`]: crate::radio::programming::McpSession::journal
    #[error(
        "{operation} failed after possibly writing {possibly_written} page(s) \
         ({verified} verified): {source}"
    )]
    Interrupted {
        /// What failed.
        operation: McpWriteOperation,
        /// How many pages the session has begun to write.
        possibly_written: usize,
        /// How many of them were read back and hold the new bytes.
        verified: usize,
        /// Why it failed.
        #[source]
        source: Box<Error>,
    },
}

/// Why a field of the radio's memory cannot be read or changed.
///
/// The names of the fields are those of the registry.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SchemaError {
    /// The field cannot hold the value, or its bytes are none of its values.
    #[error("field {field}: {source}")]
    Codec {
        /// The name of the field.
        field: &'static str,
        /// What is wrong with the value.
        #[source]
        source: kenwood_schema::CodecError,
    },
    /// Two changes give the same bits different values.
    #[error(transparent)]
    Patch(#[from] kenwood_schema::PatchError),
    /// The descriptor has the name of a field of the registry, but another
    /// content.
    #[error("field {field} descriptor does not match the compiled registry")]
    CatalogDescriptorMismatch {
        /// The name of the field.
        field: &'static str,
    },
    /// A change of a byte names no bit, or has a value with other bits than it
    /// names.
    #[error("byte patch at offset {offset} has invalid mask 0x{mask:02X} or unmasked value")]
    InvalidBytePatch {
        /// Where the byte is in its page.
        offset: u8,
        /// The bits that it names.
        mask: u8,
    },
    /// A change of a page changes no byte.
    #[error("page patch at {address} contains no bit claims")]
    EmptyPagePatch {
        /// Where the page begins.
        address: u32,
    },
    /// A change of a page names a byte after its end.
    #[error("page patch at {address} has offset {offset} outside its {len}-byte page")]
    PatchOffsetOutOfBounds {
        /// Where the page begins.
        address: u32,
        /// Where the byte is in it.
        offset: u8,
        /// How many bytes the page has.
        len: usize,
    },
    /// A change of a page names the same bit twice.
    #[error("page patch at {address} repeats bits at offset {offset}")]
    OverlappingPatchBits {
        /// Where the page begins.
        address: u32,
        /// Where the byte is in it.
        offset: u8,
    },
    /// The bytes that were given are not those of the whole page.
    #[error("page at {address} requires {expected} bytes, got {actual}")]
    PatchBufferLength {
        /// Where the page begins.
        address: u32,
        /// How many bytes it has.
        expected: usize,
        /// How many were given.
        actual: usize,
    },
    /// The bytes of the field were not read from the radio.
    #[error("field {field}: {source}")]
    NotRead {
        /// The name of the field.
        field: &'static str,
        /// The bytes that are missing.
        #[source]
        source: NotRead,
    },
    /// No profile was named for a setting that has a value in each.
    #[error("field {field} has a value for each profile; name one")]
    ProfileRequired {
        /// The name of the field.
        field: &'static str,
    },
    /// The menu does not offer the value.
    #[error("field {field}: {source}")]
    Choice {
        /// The name of the field.
        field: &'static str,
        /// The value, or its kind if it is no number.
        #[source]
        source: kenwood_schema::ChoiceError,
    },
    /// The text is no callsign: one to six capital letters and digits, then an
    /// optional SSID of 1 to 15 after a hyphen.
    #[error("field {field} takes a callsign in capitals such as N0CALL or N0CALL-9")]
    InvalidCallsign {
        /// The name of the field.
        field: &'static str,
    },
    /// The text has a character that the radio cannot store, or the bytes in the
    /// memory are no text. [`StoredText`](crate::memory::StoredText) names the
    /// characters.
    #[error("field {field}: not a text of characters from U+0020 to U+01FF")]
    NotText {
        /// The name of the field.
        field: &'static str,
    },
    /// The field would reach past the end of the memory.
    #[error("field {field} at {address} (len {len}) exceeds the image ({image_length})")]
    OutOfBounds {
        /// The name of the field.
        field: &'static str,
        /// Where it begins.
        address: u64,
        /// How many bytes it has.
        len: usize,
        /// How many bytes the memory has.
        image_length: usize,
    },
    /// The field has a byte that this crate does not write.
    #[error("field {field} byte {address} lies outside the writable regions")]
    NotWritable {
        /// The name of the field.
        field: &'static str,
        /// Where the byte is.
        address: u32,
    },
    /// The field is the start-up picture, which
    /// [`StartupPicture`](crate::StartupPicture) changes.
    #[error("field {field} is a blob and cannot be patched through the planner")]
    BlobNotPatchable {
        /// The name of the field.
        field: &'static str,
    },
}

/// Why something is no `.d750` file, or why none can be made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FileError {
    /// The file has fewer bytes than a header.
    #[error("file is {actual} bytes; a .d750 header requires {minimum} bytes")]
    HeaderTooShort {
        /// How many it has.
        actual: usize,
        /// How many a header has.
        minimum: usize,
    },
    /// The file begins neither with `MCP-D750` nor with `TM-D750`.
    #[error("invalid .d750 signature: {found:02X?}")]
    InvalidSignature {
        /// The bytes with which it begins.
        found: [u8; 8],
    },
    /// The header does not name the model `TM-D750` at offset 16.
    #[error("invalid .d750 model marker: {found:02X?}")]
    InvalidModel {
        /// The bytes that are there.
        found: [u8; 7],
    },
    /// The header does not have 0 at offset 32.
    #[error("unsupported .d750 reserved byte at offset 32: {value}")]
    NonzeroReservedByte {
        /// The byte that is there.
        value: u8,
    },
    /// The file is not as long as its header says.
    #[error("file is {actual} bytes; its .d750 signature requires exactly {expected} bytes")]
    Length {
        /// How many bytes it has.
        actual: usize,
        /// How many a file with this header has.
        expected: usize,
    },
    /// The memory for a file is not as long as the header says.
    #[error("image is {actual} bytes; its .d750 header requires exactly {expected} image bytes")]
    ImageLength {
        /// How many bytes it has.
        actual: usize,
        /// How many bytes of the memory a file with this header has.
        expected: usize,
    },
    /// The type of the radio is not three characters with commas between them.
    #[error(
        "cannot construct a configuration header from radio type {payload:?}: expected three single-byte components separated by commas"
    )]
    UnsupportedRadioType {
        /// The type.
        payload: String,
    },
    /// The version of the firmware has more than seven characters.
    #[error(
        "cannot construct a radio-export header from firmware {payload:?}: V and the version must fit the eight bytes at offset 8"
    )]
    UnsupportedFirmware {
        /// The version.
        payload: String,
    },
    /// This crate does not know the first byte that MCP-D750 writes for this type
    /// of radio. It knows the one for `K,2,1`.
    #[error(
        "radio type {payload:?} has no pinned .d750 image type code; only K,2,1 (code 0x02) is established"
    )]
    UnknownImageTypeCode {
        /// The type.
        payload: String,
    },
    /// Something that a standard backup reads was not read, and a file holds all
    /// of that.
    #[error("a .d750 file needs everything that a standard backup reads: {0}")]
    NotRead(#[from] NotRead),
}
