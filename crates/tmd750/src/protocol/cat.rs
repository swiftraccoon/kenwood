//! The commands of the radio, and its replies.
//!
//! A command is two characters, then a space and its values, if it has any, and
//! a carriage return. [`Command`] has all that this crate knows, and
//! [`Response`] the replies:
//!
//! ```
//! use kenwood_tmd750::protocol::cat::{Command, Response};
//! use kenwood_tmd750::types::{Band, Frequency};
//!
//! let frequency = Frequency::from_mhz_str("146.52")?;
//! let command = Command::SetFrequency { band: Band::A, frequency };
//! assert_eq!(command.encode(), b"FQ 0,0146520000\r");
//!
//! let reply = Response::from_bytes(b"FQ 0,0146520000\r")?;
//! assert!(command.correlates(&reply));
//! assert_eq!(reply, Response::Frequency { band: Band::A, frequency });
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! | The radio answers | When |
//! |---|---|
//! | the two characters and the values | it was asked for them, or has set them |
//! | `?` | it does not take the command or the value |
//! | `N` | it does not take the command in its present state |
//!
//! The methods of [`Radio`](crate::Radio) send these commands. They say what
//! each one does and when the radio refuses it.
//!
//! # Commands without a method
//!
//! These are all other commands of the radio. They do nothing in normal
//! operation, or a program should not send them:
//!
//! | Command | What the radio does |
//! |---|---|
//! | `AI`, `BL`, `BS`, `FS`, `FT`, `FR`, `GM` | It answers `?`, whatever values follow |
//! | `PS 0` | It answers `?`. No command switches it off |
//! | `SD 1` | It answers `SD 1,0`. What the `0` says is not known |
//! | `8C`, `8D`, `8F`, `8G`, `8L`, `8S`, `8V`, `8W` | It answers `?`. They are for a test mode, which `0G` begins |
//! | `0E` | It answers `N`. The command ends the test mode |
//! | `GE` | It does not answer |
//! | `0G`, `US` | [`CatLine`] refuses them and says why |

use std::borrow::Cow;

use crate::error::{CommandName, ProtocolError, ReplyField, ReplyFieldError};
use crate::types::{
    AmHighCut, AprsCallsign, BacklightControl, Band, BandControl, BandDisplay, BeaconMethod,
    CHANNEL_FIELD_COUNT, CatChannelRecord, CatMemoryChannelRecord, ChannelSelector,
    CurrentMemorySelector, DstarCallsignEntry, DstarCallsignText, DstarSlot, DvGatewayMode,
    FirmwareIdentity, Frequency, GpsSettings, MemoryChannelAddress, MyPositionSelection,
    NmeaSentences, OperatingMode, PacketDataRate, PowerLevel, RadioModel, RadioType, RealTimeClock,
    ResetKind, SMeterReading, SelectableMode, SelectableTncMode, SelectableVoxMode,
    SerialInformation, SquelchLevel, StepCount, StepDirection, StepSize, TncMode, TuningMode,
    VolumeLevel, VoxDelay, VoxGain, VoxMode,
};

use super::channel::{parse_channel_fields, parse_memory_channel};
use super::fields::{band, boolean, decimal_u8, field_error, fixed_decimal_u8, split_exact};
use super::line::CatLine;

/// The byte that ends every line: a carriage return.
pub const LINE_TERMINATOR: u8 = b'\r';

/// What an `RT` reply has instead of a date and a time when the clock has none.
pub const RT_UNAVAILABLE: &str = "------------";

/// A command for the radio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `ID`: read the model.
    Identify,
    /// `FV`: read the firmware version.
    FirmwareVersion,
    /// `TY`: read the type of the radio.
    RadioType,
    /// `AE`: read the serial number.
    SerialInformation,
    /// `PS`: read whether the radio is switched on.
    PowerStatus,
    /// `RT`: read the clock.
    RealTimeClock,
    /// `RT <YYMMDDHHMMSS>`: set the clock.
    SetRealTimeClock {
        /// The date and the time to set.
        clock: RealTimeClock,
    },
    /// `MD <band>`: read the mode, such as FM or DV.
    GetOperatingMode {
        /// Band to query.
        band: Band,
    },
    /// `MD <band>,<mode>`: set the mode.
    SetOperatingMode {
        /// Band to change.
        band: Band,
        /// Mode to select.
        mode: SelectableMode,
    },
    /// `GW`: read DV Gateway Mode (Menu 650).
    GetGatewayMode,
    /// `FQ <band>`: read the frequency.
    GetFrequency {
        /// Band to query.
        band: Band,
    },
    /// `FQ <band>,<hz>`: tune the VFO. The frequency always has ten digits.
    ///
    /// The radio also tunes a band in Memory or DR mode, which then goes on
    /// reporting that mode.
    SetFrequency {
        /// Band to tune.
        band: Band,
        /// Frequency to tune to.
        frequency: Frequency,
    },
    /// `FO <band>`: read what the band is tuned to, with all that belongs to it.
    GetChannelRecord {
        /// Band to query.
        band: Band,
    },
    /// `FO <band>,<18 values>`: tune the VFO, with all that belongs to it.
    SetChannelRecord {
        /// Band to change.
        band: Band,
        /// Record to set.
        record: CatChannelRecord,
    },
    /// `PC <band>`: read the transmit power.
    GetPowerLevel {
        /// Band to query.
        band: Band,
    },
    /// `PC <band>,<level>`: set the transmit power.
    SetPowerLevel {
        /// Band to change.
        band: Band,
        /// Level to set.
        level: PowerLevel,
    },
    /// `VM <band>`: read whether the band is in VFO, Memory, CALL or DR mode.
    GetTuningMode {
        /// Band to query.
        band: Band,
    },
    /// `VM <band>,<mode>`: put the band into one of these modes.
    SetTuningMode {
        /// Band to change.
        band: Band,
        /// Mode to select.
        mode: TuningMode,
    },
    /// `SQ <band>`: read the squelch level.
    GetSquelch {
        /// Band to query.
        band: Band,
    },
    /// `SQ <band>,<level>`: set the squelch level.
    SetSquelch {
        /// Band to change.
        band: Band,
        /// Level to set.
        level: SquelchLevel,
    },
    /// `AG <band>`: read the volume.
    GetVolume {
        /// Band to query.
        band: Band,
    },
    /// `AG <band>,<nnn>`: set the volume, which always has three digits.
    SetVolume {
        /// Band to change.
        band: Band,
        /// Level to set.
        level: VolumeLevel,
    },
    /// `SM <band>`: read the signal strength.
    GetSmeter {
        /// Band to query.
        band: Band,
    },
    /// `BY <band>`: read whether the squelch is open.
    GetBusy {
        /// Band to query.
        band: Band,
    },
    /// `RA <band>`: read the attenuator.
    GetAttenuator {
        /// Band to query.
        band: Band,
    },
    /// `RA <band>,<0|1>`: switch the attenuator.
    SetAttenuator {
        /// Band to change.
        band: Band,
        /// Whether the attenuator is on.
        enabled: bool,
    },
    /// `SF <band>`: read the step size.
    GetStepSize {
        /// Band to query.
        band: Band,
    },
    /// `SF <band>,<step>`: set the step size.
    SetStepSize {
        /// Band to change.
        band: Band,
        /// Step size to set.
        step: StepSize,
    },
    /// `SH 0`: read the highest audio frequency in AM.
    GetAmHighCut,
    /// `SH 0,<cut>`: set the highest audio frequency in AM.
    SetAmHighCut {
        /// Frequency to set.
        cut: AmHighCut,
    },
    /// `UP <nnn>` or `DW <nnn>`: step the control band. The count always has three
    /// digits.
    ///
    /// The radio goes so many steps in VFO and CALL mode, and so many repeaters in
    /// DR mode. In Memory mode it goes to the next channel, whatever the count is.
    Step {
        /// `UP` or `DW`.
        direction: StepDirection,
        /// How many steps.
        count: StepCount,
    },
    /// `MR <band>`: read which channel the band is on.
    GetCurrentChannel {
        /// Band to query.
        band: Band,
    },
    /// `MR <band>,<channel>`: go to a memory channel or a weather channel.
    RecallChannel {
        /// Band to change.
        band: Band,
        /// Channel to go to.
        channel: ChannelSelector,
    },
    /// `ME <channel>`: read a memory channel or a weather channel.
    GetMemoryChannel {
        /// Channel to read.
        channel: ChannelSelector,
    },
    /// `ME <address>,<20 values>`: store a memory channel.
    WriteMemoryChannel {
        /// Channel to store.
        address: MemoryChannelAddress,
        /// Record to store.
        record: CatMemoryChannelRecord,
    },
    /// `ME <address>,`: erase a memory channel.
    ClearMemoryChannel {
        /// Channel to erase.
        address: MemoryChannelAddress,
    },
    /// `DC <slot>`: read one of the six callsigns MY for D-STAR.
    GetDstarCallsign {
        /// Which of the six.
        slot: DstarSlot,
    },
    /// `DC <slot>,<callsign>,<memo>`: store one of the six callsigns MY.
    ///
    /// An empty callsign and an empty memo erase it.
    SetDstarCallsign {
        /// The callsign, its memo, and which of the six it is.
        entry: DstarCallsignEntry,
    },
    /// `BC`: read which band is the control band and which the PTT band.
    GetBandControl,
    /// `BC <control>,<ptt>`: choose the control band and the PTT band.
    SetBandControl {
        /// The two bands.
        roles: BandControl,
    },
    /// `DL`: read whether the panel shows both bands or one.
    GetBandDisplay,
    /// `DL <0|1>`: show both bands or one.
    SetBandDisplay {
        /// Display to select.
        display: BandDisplay,
    },
    /// `DS`: read which of the six callsigns MY is in use.
    GetDstarSlot,
    /// `DS <slot>`: choose which of them is in use.
    SetDstarSlot {
        /// Which of the six.
        slot: DstarSlot,
    },
    /// `LC`: read the setting for the light of the panel.
    GetBacklightControl,
    /// `LC <value>`: set it.
    SetBacklightControl {
        /// Value to set.
        control: BacklightControl,
    },
    /// `MS`: read which position APRS transmits.
    GetMyPositionSelection,
    /// `MS <selection>`: choose which position APRS transmits.
    SetMyPositionSelection {
        /// Position to transmit.
        selection: MyPositionSelection,
    },
    /// `AS`: read the speed of packet data for APRS.
    GetPacketDataRate,
    /// `AS <rate>`: set the speed of packet data for APRS.
    SetPacketDataRate {
        /// Speed to set.
        rate: PacketDataRate,
    },
    /// `EB`: read which band the DATA connector uses.
    GetExternalDataBand,
    /// `EB <band>`: choose which band the DATA connector uses.
    SetExternalDataBand {
        /// Band to select.
        band: Band,
    },
    /// `ES`: read the speed of the DATA connector.
    GetExternalDataRate,
    /// `ES <rate>`: set the speed of the DATA connector.
    SetExternalDataRate {
        /// Speed to set.
        rate: PacketDataRate,
    },
    /// `PT`: read what makes the radio transmit an APRS beacon.
    GetBeaconMethod,
    /// `PT <method>`: choose what makes the radio transmit an APRS beacon.
    SetBeaconMethod {
        /// Method to set.
        method: BeaconMethod,
    },
    /// `TN`: read what the TNC does, and on which band.
    GetTncMode,
    /// `TN <mode>,<band>`: choose what the TNC does, and on which band.
    SetTncMode {
        /// What it does.
        mode: SelectableTncMode,
        /// Band on which it receives and transmits.
        data_band: Band,
    },
    /// `TN 2,<band>`: begin KISS mode. After the reply, the port that Menu 984
    /// names carries packets and takes no commands.
    EnterKiss {
        /// Band on which the radio receives and transmits the packets.
        data_band: Band,
    },
    /// `VD`: read the VOX delay.
    GetVoxDelay,
    /// `VD <index>`: set the VOX delay.
    SetVoxDelay {
        /// Delay to set.
        delay: VoxDelay,
    },
    /// `VG`: read the VOX gain.
    GetVoxGain,
    /// `VG <gain>`: set the VOX gain.
    SetVoxGain {
        /// Gain to set.
        gain: VoxGain,
    },
    /// `VX`: read whether VOX is on, and for which sound.
    GetVox,
    /// `VX <0|1|2>`: switch VOX off, or on for the microphone or for data.
    SetVox {
        /// Off, or the sound that starts it.
        mode: SelectableVoxMode,
    },
    /// `GP`: read whether the GPS receiver is on, and whether its data goes to the
    /// computer.
    GetGpsSettings,
    /// `GP <gps>,<pc>`: switch the GPS receiver and its data for the computer.
    SetGpsSettings {
        /// What is on.
        settings: GpsSettings,
    },
    /// `GS`: read which sentences of the GPS receiver go to the computer.
    GetGpsSentences,
    /// `GS <six flags>`: choose which of them go to the computer.
    SetGpsSentences {
        /// Sentences that go to the computer.
        sentences: NmeaSentences,
    },
    /// `BT`: read whether Bluetooth is on.
    GetBluetooth,
    /// `BT <0|1>`: switch Bluetooth.
    SetBluetooth {
        /// Whether Bluetooth is on.
        enabled: bool,
    },
    /// `SD 0`: read whether the microSD card can be used.
    GetMemoryCard,
    /// `CS`: read the callsign that APRS transmits.
    GetAprsCallsign,
    /// `CS <callsign>`: set the callsign that APRS transmits.
    SetAprsCallsign {
        /// Callsign to set.
        callsign: AprsCallsign,
    },
    /// `TX`: begin to transmit on the PTT band.
    Transmit,
    /// `RX`: stop transmitting.
    Receive,
    /// `BE`: do what the BCON key does. With the beacon method Manual the radio
    /// transmits one APRS beacon, and with the others it turns the beacons on or
    /// off.
    PressBeaconKey,
    /// `SR <0|1|2>`: reset the radio, which then starts again. There is no reply.
    Reset {
        /// What is reset.
        kind: ResetKind,
    },
    /// A line that the caller has written.
    Raw {
        /// The line to send.
        line: CatLine,
    },
}

impl Command {
    /// The two characters that the command begins with. Errors name it with them.
    #[must_use]
    pub const fn name(&self) -> CommandName {
        match *self {
            Self::Identify => CommandName::Id,
            Self::FirmwareVersion => CommandName::Fv,
            Self::RadioType => CommandName::Ty,
            Self::SerialInformation => CommandName::Ae,
            Self::PowerStatus => CommandName::Ps,
            Self::RealTimeClock | Self::SetRealTimeClock { .. } => CommandName::Rt,
            Self::GetOperatingMode { .. } | Self::SetOperatingMode { .. } => CommandName::Md,
            Self::GetGatewayMode => CommandName::Gw,
            Self::GetFrequency { .. } | Self::SetFrequency { .. } => CommandName::Fq,
            Self::GetChannelRecord { .. } | Self::SetChannelRecord { .. } => CommandName::Fo,
            Self::GetPowerLevel { .. } | Self::SetPowerLevel { .. } => CommandName::Pc,
            Self::GetTuningMode { .. } | Self::SetTuningMode { .. } => CommandName::Vm,
            Self::GetSquelch { .. } | Self::SetSquelch { .. } => CommandName::Sq,
            Self::GetVolume { .. } | Self::SetVolume { .. } => CommandName::Ag,
            Self::GetSmeter { .. } => CommandName::Sm,
            Self::GetBusy { .. } => CommandName::By,
            Self::GetAttenuator { .. } | Self::SetAttenuator { .. } => CommandName::Ra,
            Self::GetStepSize { .. } | Self::SetStepSize { .. } => CommandName::Sf,
            Self::GetAmHighCut | Self::SetAmHighCut { .. } => CommandName::Sh,
            Self::Step { direction, .. } => match direction {
                StepDirection::Up => CommandName::Up,
                StepDirection::Down => CommandName::Dw,
            },
            Self::GetCurrentChannel { .. } | Self::RecallChannel { .. } => CommandName::Mr,
            Self::GetMemoryChannel { .. }
            | Self::WriteMemoryChannel { .. }
            | Self::ClearMemoryChannel { .. } => CommandName::Me,
            Self::GetDstarCallsign { .. } | Self::SetDstarCallsign { .. } => CommandName::Dc,
            Self::GetBandControl | Self::SetBandControl { .. } => CommandName::Bc,
            Self::GetBandDisplay | Self::SetBandDisplay { .. } => CommandName::Dl,
            Self::GetDstarSlot | Self::SetDstarSlot { .. } => CommandName::Ds,
            Self::GetBacklightControl | Self::SetBacklightControl { .. } => CommandName::Lc,
            Self::GetMyPositionSelection | Self::SetMyPositionSelection { .. } => CommandName::Ms,
            Self::GetPacketDataRate | Self::SetPacketDataRate { .. } => CommandName::As,
            Self::GetExternalDataBand | Self::SetExternalDataBand { .. } => CommandName::Eb,
            Self::GetExternalDataRate | Self::SetExternalDataRate { .. } => CommandName::Es,
            Self::GetBeaconMethod | Self::SetBeaconMethod { .. } => CommandName::Pt,
            Self::GetTncMode | Self::SetTncMode { .. } | Self::EnterKiss { .. } => CommandName::Tn,
            Self::GetVoxDelay | Self::SetVoxDelay { .. } => CommandName::Vd,
            Self::GetVoxGain | Self::SetVoxGain { .. } => CommandName::Vg,
            Self::GetVox | Self::SetVox { .. } => CommandName::Vx,
            Self::GetGpsSettings | Self::SetGpsSettings { .. } => CommandName::Gp,
            Self::GetGpsSentences | Self::SetGpsSentences { .. } => CommandName::Gs,
            Self::GetBluetooth | Self::SetBluetooth { .. } => CommandName::Bt,
            Self::GetMemoryCard => CommandName::Sd,
            Self::GetAprsCallsign | Self::SetAprsCallsign { .. } => CommandName::Cs,
            Self::Transmit => CommandName::Tx,
            Self::Receive => CommandName::Rx,
            Self::PressBeaconKey => CommandName::Be,
            Self::Reset { .. } => CommandName::Sr,
            Self::Raw { ref line } => CommandName::Raw(line.mnemonic()),
        }
    }

    /// Whether the command changes something, or transmits.
    ///
    /// [`Self::Raw`] counts as one that does, because this crate does not know what
    /// it does.
    #[must_use]
    pub const fn is_write(&self) -> bool {
        matches!(
            self,
            Self::SetOperatingMode { .. }
                | Self::SetFrequency { .. }
                | Self::SetChannelRecord { .. }
                | Self::SetPowerLevel { .. }
                | Self::SetTuningMode { .. }
                | Self::SetSquelch { .. }
                | Self::SetVolume { .. }
                | Self::SetAttenuator { .. }
                | Self::SetStepSize { .. }
                | Self::SetAmHighCut { .. }
                | Self::SetRealTimeClock { .. }
                | Self::Step { .. }
                | Self::RecallChannel { .. }
                | Self::WriteMemoryChannel { .. }
                | Self::ClearMemoryChannel { .. }
                | Self::SetBandControl { .. }
                | Self::SetBandDisplay { .. }
                | Self::SetDstarCallsign { .. }
                | Self::SetDstarSlot { .. }
                | Self::SetBacklightControl { .. }
                | Self::SetMyPositionSelection { .. }
                | Self::SetPacketDataRate { .. }
                | Self::SetExternalDataBand { .. }
                | Self::SetExternalDataRate { .. }
                | Self::SetBeaconMethod { .. }
                | Self::SetVoxDelay { .. }
                | Self::SetVoxGain { .. }
                | Self::SetGpsSettings { .. }
                | Self::SetGpsSentences { .. }
                | Self::SetBluetooth { .. }
                | Self::SetAprsCallsign { .. }
                | Self::SetTncMode { .. }
                | Self::EnterKiss { .. }
                | Self::SetVox { .. }
                | Self::Transmit
                | Self::Receive
                | Self::PressBeaconKey
                | Self::Reset { .. }
                | Self::Raw { .. }
        )
    }

    /// Whether to send the command once more after this reply.
    ///
    /// - A `?` can be the answer to something that stood at the port in front of
    ///   the command. A reading is sent again.
    /// - An `N` can mean that the radio was scanning. The first change ends the
    ///   scan and is refused, and the second one is taken. This is left to the
    ///   caller for a change of a memory channel, because the scan can have ended
    ///   on that channel.
    /// - Another value than the one to set can be the late answer to an earlier
    ///   reading.
    ///
    /// [`Self::Receive`] is sent again after `?` and `N`, because the radio goes on
    /// transmitting when it has not taken it. A command that
    /// [turns the TNC on](Self::turns_the_tnc_on) is not sent again.
    pub(crate) fn is_sent_again_after(&self, reply: &Response) -> bool {
        let ends_a_transmission = matches!(self, Self::Receive);
        let changes_a_channel = matches!(
            self,
            Self::WriteMemoryChannel { .. } | Self::ClearMemoryChannel { .. }
        );
        let is_set_again = self.sets_a_value() && !changes_a_channel && !self.turns_the_tnc_on();
        match reply {
            Response::Rejected => !self.is_write() || ends_a_transmission,
            Response::NotAvailable => is_set_again || ends_a_transmission,
            other => is_set_again && !self.is_confirmed_by(other),
        }
    }

    /// Whether the command does no more when the radio gets it twice, so that it
    /// can be sent again when its answer was lost.
    pub(crate) const fn may_be_repeated(&self) -> bool {
        let is_set_again = self.sets_a_value() && !self.turns_the_tnc_on();
        !self.is_write() || is_set_again || matches!(self, Self::Receive)
    }

    /// Whether the command turns on APRS or KISS mode.
    ///
    /// Right after a transmission this makes the radio send packets on a wrong
    /// frequency. So each one has to follow a pause with the TNC off, for which its
    /// sender sees to.
    const fn turns_the_tnc_on(&self) -> bool {
        matches!(
            self,
            Self::SetTncMode {
                mode: SelectableTncMode::Aprs,
                ..
            } | Self::EnterKiss { .. }
        )
    }

    /// Whether the radio answers neither this command nor any after it, when it
    /// gets it while someone tunes a band: `TX`, `TN 1`, and an `RA` that switches
    /// the attenuator or an `ME` that erases a channel, these also as
    /// [`Self::Raw`].
    pub(crate) fn needs_a_band_at_rest(&self) -> bool {
        let line = self.encode();
        let switches_the_attenuator = line.starts_with(b"RA ") && line.contains(&b',');
        let erases_a_channel = line.starts_with(b"ME ") && line.ends_with(b",\r");
        line.starts_with(b"TX")
            || line.starts_with(b"TN 1")
            || switches_the_attenuator
            || erases_a_channel
    }

    /// Whether the command waits until a beacon is out that the radio was told to
    /// send. Just before that, some changes stop the TNC or end all answers.
    ///
    /// Every change waits, but not the volume, the end of a transmission, the next
    /// beacon, which waits by itself, and what is sent to see the beacon.
    pub(crate) const fn waits_for_a_beacon(&self) -> bool {
        self.is_write()
            && !matches!(
                self,
                Self::SetVolume { .. }
                    | Self::SetSquelch { .. }
                    | Self::SetVoxDelay { .. }
                    | Self::PressBeaconKey
                    | Self::Receive
            )
    }

    /// Whether the port can stop answering because the radio has carried out the
    /// command.
    pub(crate) const fn can_silence_the_port(&self) -> bool {
        matches!(self, Self::EnterKiss { .. } | Self::Reset { .. })
    }

    /// Whether `reply`, which [answers](Self::correlates) the command, says that
    /// the radio has done just that. It does not when it refuses the command or
    /// names another value than the one to set.
    pub(crate) fn is_confirmed_by(&self, reply: &Response) -> bool {
        match reply {
            Response::Rejected | Response::NotAvailable => false,
            reply => self.echo().is_none_or(|echo| echo == *reply),
        }
    }

    /// The reply of a radio that takes the value that the command sets, or `None`
    /// for a command that sets none.
    fn echo(&self) -> Option<Response> {
        if !self.sets_a_value() {
            return None;
        }
        Response::from_bytes(&self.encode())
            .ok()
            .filter(|echo| self.correlates(echo))
    }

    /// Whether the command sets a value or goes to a channel, so that the radio is
    /// in the same state when it gets it twice.
    ///
    /// This is not so for a step, a transmission, a reset and [`Self::Raw`].
    const fn sets_a_value(&self) -> bool {
        self.is_write()
            && !matches!(
                self,
                Self::Step { .. }
                    | Self::Transmit
                    | Self::Receive
                    | Self::PressBeaconKey
                    | Self::Reset { .. }
                    | Self::Raw { .. }
            )
    }

    /// Whether the command changes a band's volume. The radio answers the command
    /// after it twice, and may carry it out twice.
    pub(crate) fn sets_volume(&self) -> bool {
        match self {
            Self::SetVolume { .. } => true,
            Self::Raw { line } => line.as_str().starts_with("AG") && line.as_str().contains(','),
            _ => false,
        }
    }

    /// The bytes to send, with the carriage return.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut text = if let Self::Raw { line } = self {
            line.to_string()
        } else {
            let name = self.name();
            self.argument()
                .map_or_else(|| name.to_string(), |argument| format!("{name} {argument}"))
        }
        .into_bytes();
        text.push(LINE_TERMINATOR);
        text
    }

    /// What follows the two characters, or `None` for a command without arguments.
    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive encoding match keeps every command argument in one place"
    )]
    fn argument(&self) -> Option<String> {
        match *self {
            Self::Identify
            | Self::FirmwareVersion
            | Self::RadioType
            | Self::SerialInformation
            | Self::PowerStatus
            | Self::RealTimeClock
            | Self::GetGatewayMode
            | Self::GetBandControl
            | Self::GetBandDisplay
            | Self::GetDstarSlot
            | Self::GetBacklightControl
            | Self::GetMyPositionSelection
            | Self::GetPacketDataRate
            | Self::GetExternalDataBand
            | Self::GetExternalDataRate
            | Self::GetBeaconMethod
            | Self::GetTncMode
            | Self::GetVoxDelay
            | Self::GetVoxGain
            | Self::GetVox
            | Self::GetGpsSettings
            | Self::GetGpsSentences
            | Self::GetBluetooth
            | Self::GetAprsCallsign
            | Self::Transmit
            | Self::Receive
            | Self::PressBeaconKey
            | Self::Raw { .. } => None,
            Self::GetOperatingMode { band }
            | Self::GetFrequency { band }
            | Self::GetChannelRecord { band }
            | Self::GetPowerLevel { band }
            | Self::GetTuningMode { band }
            | Self::GetSquelch { band }
            | Self::GetVolume { band }
            | Self::GetSmeter { band }
            | Self::GetBusy { band }
            | Self::GetAttenuator { band }
            | Self::GetStepSize { band }
            | Self::GetCurrentChannel { band } => Some(u8::from(band).to_string()),
            Self::SetOperatingMode { band, mode } => Some(format!(
                "{},{}",
                u8::from(band),
                u8::from(OperatingMode::from(mode))
            )),
            Self::SetFrequency { band, frequency } => {
                Some(format!("{},{}", u8::from(band), frequency.to_wire_string()))
            }
            Self::SetChannelRecord { band, ref record } => {
                Some(format!("{},{}", u8::from(band), record.to_wire_fields()))
            }
            Self::SetPowerLevel { band, level } => {
                Some(format!("{},{}", u8::from(band), level.as_raw()))
            }
            Self::SetTuningMode { band, mode } => {
                Some(format!("{},{}", u8::from(band), mode.as_raw()))
            }
            Self::SetSquelch { band, level } => {
                Some(format!("{},{}", u8::from(band), level.as_raw()))
            }
            Self::SetVolume { band, level } => {
                Some(format!("{},{:03}", u8::from(band), level.as_raw()))
            }
            Self::SetAttenuator { band, enabled } => {
                Some(format!("{},{}", u8::from(band), u8::from(enabled)))
            }
            Self::SetStepSize { band, step } => {
                Some(format!("{},{}", u8::from(band), step.wire_char()))
            }
            Self::Step { count, .. } => Some(format!("{count:03}")),
            Self::GetAmHighCut
            | Self::GetMemoryCard
            | Self::SetAmHighCut { .. }
            | Self::SetRealTimeClock { .. }
            | Self::Reset { .. }
            | Self::RecallChannel { .. }
            | Self::GetMemoryChannel { .. }
            | Self::WriteMemoryChannel { .. }
            | Self::ClearMemoryChannel { .. }
            | Self::GetDstarCallsign { .. }
            | Self::SetDstarCallsign { .. }
            | Self::SetDstarSlot { .. }
            | Self::SetBandControl { .. }
            | Self::SetBandDisplay { .. }
            | Self::SetBacklightControl { .. }
            | Self::SetMyPositionSelection { .. }
            | Self::SetPacketDataRate { .. }
            | Self::SetExternalDataBand { .. }
            | Self::SetExternalDataRate { .. }
            | Self::SetBeaconMethod { .. }
            | Self::SetVoxDelay { .. }
            | Self::SetVoxGain { .. }
            | Self::SetGpsSettings { .. }
            | Self::SetGpsSentences { .. }
            | Self::SetBluetooth { .. }
            | Self::SetAprsCallsign { .. }
            | Self::SetTncMode { .. }
            | Self::EnterKiss { .. }
            | Self::SetVox { .. } => self.memory_and_global_argument(),
        }
    }

    /// The arguments of the commands for memory channels and for the whole radio;
    /// `None` for all others.
    fn memory_and_global_argument(&self) -> Option<String> {
        match *self {
            Self::GetAmHighCut | Self::GetMemoryCard => Some("0".to_owned()),
            Self::SetAmHighCut { cut } => Some(format!("0,{}", cut.as_raw())),
            Self::SetRealTimeClock { clock } => Some(clock.to_wire_string()),
            Self::Reset { kind } => Some(kind.as_raw().to_string()),
            Self::RecallChannel { band, channel } => {
                Some(format!("{},{}", u8::from(band), channel.to_wire_string()))
            }
            Self::GetMemoryChannel { channel } => Some(channel.to_wire_string()),
            Self::WriteMemoryChannel {
                address,
                ref record,
            } => Some(format!(
                "{},{}",
                address.to_wire_string(),
                record.to_wire_fields()
            )),
            Self::ClearMemoryChannel { address } => Some(format!("{},", address.to_wire_string())),
            Self::GetDstarCallsign { slot } | Self::SetDstarSlot { slot } => {
                Some(slot.as_raw().to_string())
            }
            Self::SetDstarCallsign { ref entry } => Some(format!(
                "{},{},{}",
                entry.slot.as_raw(),
                entry.callsign(),
                entry.memo()
            )),
            Self::SetBandControl { roles } => Some(format!(
                "{},{}",
                u8::from(roles.control),
                u8::from(roles.ptt)
            )),
            Self::SetBandDisplay { display } => Some(display.as_raw().to_string()),
            Self::SetBacklightControl { control } => Some(control.as_raw().to_string()),
            Self::SetMyPositionSelection { selection } => Some(selection.as_raw().to_string()),
            Self::SetPacketDataRate { rate } | Self::SetExternalDataRate { rate } => {
                Some(rate.as_raw().to_string())
            }
            Self::SetExternalDataBand { band } => Some(u8::from(band).to_string()),
            Self::SetBeaconMethod { method } => Some(method.as_raw().to_string()),
            Self::SetVoxDelay { delay } => Some(delay.as_raw().to_string()),
            Self::SetVoxGain { gain } => Some(gain.as_raw().to_string()),
            Self::SetGpsSettings { settings } => Some(format!(
                "{},{}",
                u8::from(settings.gps_enabled),
                u8::from(settings.pc_output)
            )),
            Self::SetGpsSentences { sentences } => Some(
                sentences
                    .to_flags()
                    .map(|flag| u8::from(flag).to_string())
                    .join(","),
            ),
            Self::SetBluetooth { enabled } => Some(u8::from(enabled).to_string()),
            Self::SetVox { mode } => Some(mode.as_raw().to_string()),
            Self::SetAprsCallsign { ref callsign } => Some(callsign.as_str().to_owned()),
            Self::SetTncMode { mode, data_band } => {
                Some(format!("{},{}", mode.as_raw(), u8::from(data_band)))
            }
            Self::EnterKiss { data_band } => Some(format!("2,{}", u8::from(data_band))),
            _ => None,
        }
    }

    /// Whether `response` is the reply to this command.
    ///
    /// `?` and `N` are a reply to every command. Any other reply has to begin with
    /// the same two characters, and to name the same band, memory channel or
    /// callsign as the command. A reply that names another one is left over from an
    /// earlier command. [`Self::Reset`] has no reply but `?` and `N`.
    #[must_use]
    pub fn correlates(&self, response: &Response) -> bool {
        if matches!(response, Response::Rejected | Response::NotAvailable) {
            return true;
        }
        match *self {
            Self::Identify => matches!(response, Response::Identity { .. }),
            Self::FirmwareVersion => matches!(response, Response::FirmwareVersion { .. }),
            Self::RadioType => matches!(response, Response::RadioType(_)),
            Self::SerialInformation => matches!(response, Response::SerialInformation(_)),
            Self::PowerStatus => matches!(response, Response::PowerStatus { .. }),
            Self::Transmit => matches!(response, Response::TransmitAck { .. }),
            Self::Receive => matches!(response, Response::ReceiveAck),
            Self::PressBeaconKey => matches!(response, Response::BeaconKeyAck),
            Self::RealTimeClock | Self::SetRealTimeClock { .. } => matches!(
                response,
                Response::RealTimeClock(_) | Response::RealTimeClockUnavailable
            ),
            Self::GetGatewayMode => matches!(response, Response::GatewayMode(_)),
            Self::GetAmHighCut | Self::SetAmHighCut { .. } => {
                matches!(response, Response::AmHighCut(_))
            }
            Self::Step { direction, .. } => {
                matches!(response, Response::StepAck { direction: reply } if *reply == direction)
            }
            Self::Reset { .. } => false,
            Self::Raw { ref line } => line.mnemonic().as_str() == response.mnemonic(),
            Self::GetOperatingMode { .. }
            | Self::SetOperatingMode { .. }
            | Self::GetFrequency { .. }
            | Self::SetFrequency { .. }
            | Self::GetChannelRecord { .. }
            | Self::SetChannelRecord { .. }
            | Self::GetPowerLevel { .. }
            | Self::SetPowerLevel { .. }
            | Self::GetTuningMode { .. }
            | Self::SetTuningMode { .. }
            | Self::GetSquelch { .. }
            | Self::SetSquelch { .. }
            | Self::GetVolume { .. }
            | Self::SetVolume { .. }
            | Self::GetSmeter { .. }
            | Self::GetBusy { .. }
            | Self::GetAttenuator { .. }
            | Self::SetAttenuator { .. }
            | Self::GetStepSize { .. }
            | Self::SetStepSize { .. }
            | Self::GetCurrentChannel { .. }
            | Self::RecallChannel { .. }
            | Self::GetMemoryChannel { .. }
            | Self::WriteMemoryChannel { .. }
            | Self::ClearMemoryChannel { .. } => self.correlates_band(response),
            Self::GetDstarCallsign { .. }
            | Self::SetDstarCallsign { .. }
            | Self::GetBandControl
            | Self::SetBandControl { .. }
            | Self::GetBandDisplay
            | Self::SetBandDisplay { .. }
            | Self::GetDstarSlot
            | Self::SetDstarSlot { .. }
            | Self::GetBacklightControl
            | Self::SetBacklightControl { .. }
            | Self::GetMyPositionSelection
            | Self::SetMyPositionSelection { .. }
            | Self::GetPacketDataRate
            | Self::SetPacketDataRate { .. }
            | Self::GetExternalDataBand
            | Self::SetExternalDataBand { .. }
            | Self::GetExternalDataRate
            | Self::SetExternalDataRate { .. }
            | Self::GetBeaconMethod
            | Self::SetBeaconMethod { .. }
            | Self::GetTncMode
            | Self::SetTncMode { .. }
            | Self::EnterKiss { .. }
            | Self::GetVoxDelay
            | Self::SetVoxDelay { .. }
            | Self::GetVoxGain
            | Self::SetVoxGain { .. }
            | Self::GetVox
            | Self::SetVox { .. }
            | Self::GetGpsSettings
            | Self::SetGpsSettings { .. }
            | Self::GetGpsSentences
            | Self::SetGpsSentences { .. }
            | Self::GetBluetooth
            | Self::SetBluetooth { .. }
            | Self::GetMemoryCard
            | Self::GetAprsCallsign
            | Self::SetAprsCallsign { .. } => self.correlates_global(response),
        }
    }

    /// The same for the commands that name a band or a memory channel; `false` for
    /// all others.
    fn correlates_band(&self, response: &Response) -> bool {
        match *self {
            Self::GetOperatingMode { band } | Self::SetOperatingMode { band, .. } => {
                matches!(response, Response::OperatingMode { band: reply, .. } if *reply == band)
            }
            Self::GetFrequency { band } | Self::SetFrequency { band, .. } => {
                matches!(response, Response::Frequency { band: reply, .. } if *reply == band)
            }
            Self::GetChannelRecord { band } | Self::SetChannelRecord { band, .. } => {
                matches!(response, Response::ChannelRecord { band: reply, .. } if *reply == band)
            }
            Self::GetPowerLevel { band } | Self::SetPowerLevel { band, .. } => {
                matches!(response, Response::PowerLevel { band: reply, .. } if *reply == band)
            }
            Self::GetTuningMode { band } | Self::SetTuningMode { band, .. } => {
                matches!(response, Response::TuningMode { band: reply, .. } if *reply == band)
            }
            Self::GetSquelch { band } | Self::SetSquelch { band, .. } => {
                matches!(response, Response::Squelch { band: reply, .. } if *reply == band)
            }
            Self::GetVolume { band } | Self::SetVolume { band, .. } => {
                matches!(response, Response::Volume { band: reply, .. } if *reply == band)
            }
            Self::GetSmeter { band } => {
                matches!(response, Response::Smeter { band: reply, .. } if *reply == band)
            }
            Self::GetBusy { band } => {
                matches!(response, Response::Busy { band: reply, .. } if *reply == band)
            }
            Self::GetAttenuator { band } | Self::SetAttenuator { band, .. } => {
                matches!(response, Response::Attenuator { band: reply, .. } if *reply == band)
            }
            Self::GetStepSize { band } | Self::SetStepSize { band, .. } => {
                matches!(response, Response::StepSize { band: reply, .. } if *reply == band)
            }
            Self::GetCurrentChannel { .. } => matches!(response, Response::CurrentChannel(_)),
            Self::RecallChannel { band, channel } => matches!(
                response,
                Response::RecallAck { band: reply_band, channel: reply_channel }
                    if *reply_band == band && *reply_channel == channel
            ),
            Self::GetMemoryChannel { channel } => matches!(
                response,
                Response::MemoryChannel { channel: reply, .. } if *reply == channel
            ),
            Self::WriteMemoryChannel { address, .. } => matches!(
                response,
                Response::MemoryChannel { channel: ChannelSelector::Memory(reply), .. }
                    if *reply == address
            ),
            Self::ClearMemoryChannel { address } => matches!(
                response,
                Response::MemoryChannelCleared { address: reply } if *reply == address
            ),
            _ => false,
        }
    }

    /// The same for the commands for the whole radio; `false` for all others.
    fn correlates_global(&self, response: &Response) -> bool {
        match *self {
            Self::GetDstarCallsign { slot } => {
                matches!(response, Response::DstarCallsign(entry) if entry.slot == slot)
            }
            Self::SetDstarCallsign { ref entry } => {
                matches!(response, Response::DstarCallsign(reply) if reply.slot == entry.slot)
            }
            Self::GetBandControl | Self::SetBandControl { .. } => {
                matches!(response, Response::BandControl(_))
            }
            Self::GetBandDisplay | Self::SetBandDisplay { .. } => {
                matches!(response, Response::BandDisplay(_))
            }
            Self::GetDstarSlot | Self::SetDstarSlot { .. } => {
                matches!(response, Response::DstarSlot(_))
            }
            Self::GetBacklightControl | Self::SetBacklightControl { .. } => {
                matches!(response, Response::BacklightControl(_))
            }
            Self::GetMyPositionSelection | Self::SetMyPositionSelection { .. } => {
                matches!(response, Response::MyPositionSelection(_))
            }
            Self::GetPacketDataRate | Self::SetPacketDataRate { .. } => {
                matches!(response, Response::PacketDataRate(_))
            }
            Self::GetExternalDataBand | Self::SetExternalDataBand { .. } => {
                matches!(response, Response::ExternalDataBand(_))
            }
            Self::GetExternalDataRate | Self::SetExternalDataRate { .. } => {
                matches!(response, Response::ExternalDataRate(_))
            }
            Self::GetBeaconMethod | Self::SetBeaconMethod { .. } => {
                matches!(response, Response::BeaconMethod(_))
            }
            Self::GetTncMode | Self::SetTncMode { .. } | Self::EnterKiss { .. } => {
                matches!(response, Response::TncMode { .. })
            }
            Self::GetVoxDelay | Self::SetVoxDelay { .. } => {
                matches!(response, Response::VoxDelay(_))
            }
            Self::GetVoxGain | Self::SetVoxGain { .. } => matches!(response, Response::VoxGain(_)),
            Self::GetVox | Self::SetVox { .. } => matches!(response, Response::Vox(_)),
            Self::GetGpsSettings | Self::SetGpsSettings { .. } => {
                matches!(response, Response::GpsSettings(_))
            }
            Self::GetGpsSentences | Self::SetGpsSentences { .. } => {
                matches!(response, Response::GpsSentences(_))
            }
            Self::GetBluetooth | Self::SetBluetooth { .. } => {
                matches!(response, Response::Bluetooth { .. })
            }
            Self::GetMemoryCard => matches!(response, Response::MemoryCard { .. }),
            Self::GetAprsCallsign | Self::SetAprsCallsign { .. } => {
                matches!(response, Response::AprsCallsign(_))
            }
            _ => false,
        }
    }
}

/// A line that the radio has sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    /// `ID TM-D750`.
    Identity {
        /// The model.
        model: RadioModel,
    },
    /// `FV <version>`.
    FirmwareVersion {
        /// The firmware version.
        version: FirmwareIdentity,
    },
    /// `TY <type>`.
    RadioType(RadioType),
    /// `AE <serial>,<code>`.
    SerialInformation(SerialInformation),
    /// `PS <0|1>`.
    PowerStatus {
        /// Whether the radio is switched on.
        on: bool,
    },
    /// `RT <YYMMDDHHMMSS>`.
    RealTimeClock(RealTimeClock),
    /// `RT ------------`: the clock has no date and time.
    RealTimeClockUnavailable,
    /// `MD <band>,<mode>`.
    OperatingMode {
        /// Band reported by the radio.
        band: Band,
        /// Current mode.
        mode: OperatingMode,
    },
    /// `GW <mode>`.
    GatewayMode(DvGatewayMode),
    /// `FQ <band>,<hz>`.
    Frequency {
        /// Band reported by the radio.
        band: Band,
        /// Current frequency.
        frequency: Frequency,
    },
    /// `FO <band>,<18 values>`.
    ChannelRecord {
        /// Band reported by the radio.
        band: Band,
        /// What the band is tuned to, with all that belongs to it.
        record: CatChannelRecord,
    },
    /// `PC <band>,<level>`.
    PowerLevel {
        /// Band reported by the radio.
        band: Band,
        /// Current transmit power.
        level: PowerLevel,
    },
    /// `VM <band>,<mode>`.
    TuningMode {
        /// Band reported by the radio.
        band: Band,
        /// Current tuning mode.
        mode: TuningMode,
    },
    /// `SQ <band>,<level>`.
    Squelch {
        /// Band reported by the radio.
        band: Band,
        /// Current squelch level.
        level: SquelchLevel,
    },
    /// `AG <band>,<nnn>`.
    Volume {
        /// Band reported by the radio.
        band: Band,
        /// Current volume.
        level: VolumeLevel,
    },
    /// `SM <band>,<reading>`.
    Smeter {
        /// Band reported by the radio.
        band: Band,
        /// Current signal strength.
        reading: SMeterReading,
    },
    /// `BY <band>,<0|1>`.
    Busy {
        /// Band reported by the radio.
        band: Band,
        /// Whether the squelch is open.
        busy: bool,
    },
    /// `RA <band>,<0|1>`.
    Attenuator {
        /// Band reported by the radio.
        band: Band,
        /// Whether the attenuator is on.
        enabled: bool,
    },
    /// `SF <band>,<step>`.
    StepSize {
        /// Band reported by the radio.
        band: Band,
        /// Current step size.
        step: StepSize,
    },
    /// `SH 0,<cut>`.
    AmHighCut(AmHighCut),
    /// `UP` or `DW`, without the count.
    StepAck {
        /// `UP` or `DW`.
        direction: StepDirection,
    },
    /// `MR <channel>`: the channel that the band is on. The reply does not name the
    /// band.
    CurrentChannel(CurrentMemorySelector),
    /// `MR <band>,<channel>`: the band has gone to this channel.
    RecallAck {
        /// Band reported by the radio.
        band: Band,
        /// The channel.
        channel: ChannelSelector,
    },
    /// `ME <channel>,<record>`.
    MemoryChannel {
        /// Channel reported by the radio.
        channel: ChannelSelector,
        /// The stored channel.
        record: CatMemoryChannelRecord,
    },
    /// `ME <address>` without a record: the channel was erased.
    MemoryChannelCleared {
        /// Address reported by the radio.
        address: MemoryChannelAddress,
    },
    /// `DC <slot>,<callsign>,<memo>`.
    DstarCallsign(DstarCallsignEntry),
    /// `BC <control>,<ptt>`.
    BandControl(BandControl),
    /// `DL <0|1>`.
    BandDisplay(BandDisplay),
    /// `DS <slot>`.
    DstarSlot(DstarSlot),
    /// `LC <value>`.
    BacklightControl(BacklightControl),
    /// `MS <selection>`.
    MyPositionSelection(MyPositionSelection),
    /// `AS <rate>`.
    PacketDataRate(PacketDataRate),
    /// `EB <band>`.
    ExternalDataBand(Band),
    /// `ES <rate>`.
    ExternalDataRate(PacketDataRate),
    /// `PT <method>`.
    BeaconMethod(BeaconMethod),
    /// `TN <mode>,<data band>`.
    TncMode {
        /// What the TNC does.
        mode: TncMode,
        /// Band on which it receives and transmits.
        data_band: Band,
    },
    /// `VD <index>`.
    VoxDelay(VoxDelay),
    /// `VG <gain>`.
    VoxGain(VoxGain),
    /// `VX <state>`.
    Vox(VoxMode),
    /// `GP <gps>,<pc>`.
    GpsSettings(GpsSettings),
    /// `GS <six flags>`.
    GpsSentences(NmeaSentences),
    /// `BT <0|1>`.
    Bluetooth {
        /// Whether Bluetooth is on.
        enabled: bool,
    },
    /// `SD 0,<0|1>`.
    MemoryCard {
        /// Whether the microSD card can be used.
        ready: bool,
    },
    /// `CS <callsign>`.
    AprsCallsign(AprsCallsign),
    /// `TX <band>`: the radio begins to transmit.
    TransmitAck {
        /// The control band. The radio names this one here, not the PTT band, which is
        /// the one that transmits.
        control_band: Band,
    },
    /// `RX`: the radio does not transmit any more.
    ReceiveAck,
    /// `BE`: the radio does what the BCON key does.
    BeaconKeyAck,
    /// `?`: the radio does not take the command or the value.
    Rejected,
    /// `N`: the radio does not take the command in its present state.
    NotAvailable,
    /// Any other line, such as a sentence of the GPS receiver.
    Other {
        /// What stands before the first space.
        mnemonic: String,
        /// What follows it, or nothing.
        payload: String,
    },
}

impl Response {
    /// The two characters that the line begins with, or `?` or `N`.
    ///
    /// For [`Self::Other`] this is all that stands before the first space.
    #[must_use]
    pub fn mnemonic(&self) -> &str {
        match self {
            Self::Identity { .. } => "ID",
            Self::FirmwareVersion { .. } => "FV",
            Self::RadioType(_) => "TY",
            Self::SerialInformation(_) => "AE",
            Self::PowerStatus { .. } => "PS",
            Self::RealTimeClock(_) | Self::RealTimeClockUnavailable => "RT",
            Self::OperatingMode { .. } => "MD",
            Self::GatewayMode(_) => "GW",
            Self::Frequency { .. } => "FQ",
            Self::ChannelRecord { .. } => "FO",
            Self::PowerLevel { .. } => "PC",
            Self::TuningMode { .. } => "VM",
            Self::Squelch { .. } => "SQ",
            Self::Volume { .. } => "AG",
            Self::Smeter { .. } => "SM",
            Self::Busy { .. } => "BY",
            Self::Attenuator { .. } => "RA",
            Self::StepSize { .. } => "SF",
            Self::AmHighCut(_) => "SH",
            Self::StepAck {
                direction: StepDirection::Up,
            } => "UP",
            Self::StepAck {
                direction: StepDirection::Down,
            } => "DW",
            Self::CurrentChannel(_) | Self::RecallAck { .. } => "MR",
            Self::MemoryChannel { .. } | Self::MemoryChannelCleared { .. } => "ME",
            Self::DstarCallsign(_) => "DC",
            Self::BandControl(_) => "BC",
            Self::BandDisplay(_) => "DL",
            Self::DstarSlot(_) => "DS",
            Self::BacklightControl(_) => "LC",
            Self::MyPositionSelection(_) => "MS",
            Self::PacketDataRate(_) => "AS",
            Self::ExternalDataBand(_) => "EB",
            Self::ExternalDataRate(_) => "ES",
            Self::BeaconMethod(_) => "PT",
            Self::TncMode { .. } => "TN",
            Self::VoxDelay(_) => "VD",
            Self::VoxGain(_) => "VG",
            Self::Vox(_) => "VX",
            Self::GpsSettings(_) => "GP",
            Self::GpsSentences(_) => "GS",
            Self::Bluetooth { .. } => "BT",
            Self::MemoryCard { .. } => "SD",
            Self::AprsCallsign(_) => "CS",
            Self::TransmitAck { .. } => "TX",
            Self::ReceiveAck => "RX",
            Self::BeaconKeyAck => "BE",
            Self::Rejected => "?",
            Self::NotAvailable => "N",
            Self::Other { mnemonic, .. } => mnemonic,
        }
    }

    /// Read one line, with or without its carriage return.
    ///
    /// A weather channel has no URCALL: the radio sends eight `0xFF` bytes there,
    /// which read as an empty one.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::EmptyLine`] for an empty line,
    /// [`ProtocolError::NonAsciiLine`] for bytes that are not ASCII,
    /// [`ProtocolError::UnexpectedIdentity`] for the `ID` of another model, and
    /// [`ProtocolError::FieldCount`] or [`ProtocolError::FieldParse`] when a known
    /// reply has the wrong number of values or a value that this crate does not
    /// know.
    pub fn from_bytes(line: &[u8]) -> Result<Self, ProtocolError> {
        let line = line.strip_suffix(&[LINE_TERMINATOR]).unwrap_or(line);
        let line = without_erased_ur_call(line);
        let line = line.as_ref();
        if !line.is_ascii() {
            return Err(ProtocolError::NonAsciiLine {
                line: line.to_vec(),
            });
        }
        let text = String::from_utf8_lossy(line);
        let text = text.as_ref();
        match text {
            "?" => return Ok(Self::Rejected),
            "N" => return Ok(Self::NotAvailable),
            "" => {
                return Err(ProtocolError::EmptyLine {
                    line: String::new(),
                });
            }
            _ => {}
        }
        let (mnemonic, payload) = text.split_once(' ').unwrap_or((text, ""));
        if let Some(response) = parse_identity(mnemonic, payload)? {
            return Ok(response);
        }
        if let Some(response) = parse_band_indexed(mnemonic, payload)? {
            return Ok(response);
        }
        if let Some(response) = parse_band_levels(mnemonic, payload)? {
            return Ok(response);
        }
        if let Some(response) = parse_memory(mnemonic, payload)? {
            return Ok(response);
        }
        if let Some(response) = parse_global(mnemonic, payload)? {
            return Ok(response);
        }
        if let Some(response) = parse_transmit(mnemonic, payload)? {
            return Ok(response);
        }
        Ok(Self::Other {
            mnemonic: mnemonic.to_owned(),
            payload: payload.to_owned(),
        })
    }
}

impl TryFrom<&[u8]> for Response {
    type Error = ProtocolError;
    fn try_from(value: &[u8]) -> Result<Self, Self::Error> {
        Self::from_bytes(value)
    }
}

impl std::str::FromStr for Response {
    type Err = ProtocolError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::from_bytes(value.as_bytes())
    }
}

/// `line` with an empty URCALL in place of the eight `0xFF` bytes that the
/// radio sends for a channel without one.
fn without_erased_ur_call(line: &[u8]) -> Cow<'_, [u8]> {
    const ERASED: &[u8] = b",\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF,";
    if !line.starts_with(b"FO ") && !line.starts_with(b"ME ") {
        return Cow::Borrowed(line);
    }
    line.windows(ERASED.len())
        .position(|field| field == ERASED)
        .and_then(|start| Some((line.get(..start)?, line.get(start + ERASED.len()..)?)))
        .map_or(Cow::Borrowed(line), |(before, after)| {
            Cow::Owned([before, b",,", after].concat())
        })
}

fn parse_identity(mnemonic: &str, payload: &str) -> Result<Option<Response>, ProtocolError> {
    let response = match mnemonic {
        "ID" => RadioModel::try_from(payload)
            .map(|model| Response::Identity { model })
            .map_err(|_| ProtocolError::UnexpectedIdentity {
                reply: payload.to_owned(),
            })?,
        "FV" => FirmwareIdentity::new(payload)
            .map(|version| Response::FirmwareVersion { version })
            .map_err(|error| field_error(CommandName::Fv, ReplyField::Version, error))?,
        "TY" => RadioType::new(payload)
            .map(Response::RadioType)
            .map_err(|error| field_error(CommandName::Ty, ReplyField::RadioType, error))?,
        "AE" => {
            let [serial, code] = split_exact::<2>(payload, CommandName::Ae)?;
            SerialInformation::new(serial, code)
                .map(Response::SerialInformation)
                .map_err(|error| {
                    field_error(CommandName::Ae, ReplyField::SerialInformation, error)
                })?
        }
        "PS" => Response::PowerStatus {
            on: boolean(payload, CommandName::Ps, ReplyField::Power)?,
        },
        "RT" if payload == RT_UNAVAILABLE => Response::RealTimeClockUnavailable,
        "RT" => RealTimeClock::from_wire_str(payload)
            .map(Response::RealTimeClock)
            .map_err(|error| field_error(CommandName::Rt, ReplyField::Clock, error))?,
        "GW" => Response::GatewayMode(DvGatewayMode::from(decimal_u8(
            payload,
            CommandName::Gw,
            ReplyField::Mode,
        )?)),
        _ => return Ok(None),
    };
    Ok(Some(response))
}

fn parse_band_indexed(mnemonic: &str, payload: &str) -> Result<Option<Response>, ProtocolError> {
    let response = match mnemonic {
        "MD" => {
            let [band_field, mode] = split_exact::<2>(payload, CommandName::Md)?;
            Response::OperatingMode {
                band: band(band_field, CommandName::Md)?,
                mode: OperatingMode::from(decimal_u8(mode, CommandName::Md, ReplyField::Mode)?),
            }
        }
        "FQ" => {
            let [band_field, hz] = split_exact::<2>(payload, CommandName::Fq)?;
            Response::Frequency {
                band: band(band_field, CommandName::Fq)?,
                frequency: Frequency::from_wire_str(hz)
                    .map_err(|error| field_error(CommandName::Fq, ReplyField::Frequency, error))?,
            }
        }
        "FO" => {
            let (band_field, rest) = payload.split_once(',').ok_or(ProtocolError::FieldCount {
                command: CommandName::Fo,
                expected: CHANNEL_FIELD_COUNT + 1,
                actual: 1,
            })?;
            let fields =
                split_exact::<CHANNEL_FIELD_COUNT>(rest, CommandName::Fo).map_err(|error| {
                    match error {
                        ProtocolError::FieldCount {
                            command,
                            expected,
                            actual,
                        } => ProtocolError::FieldCount {
                            command,
                            expected: expected + 1,
                            actual: actual + 1,
                        },
                        other => other,
                    }
                })?;
            Response::ChannelRecord {
                band: band(band_field, CommandName::Fo)?,
                record: parse_channel_fields(&fields, CommandName::Fo)?,
            }
        }
        "PC" => {
            let [band_field, level] = split_exact::<2>(payload, CommandName::Pc)?;
            Response::PowerLevel {
                band: band(band_field, CommandName::Pc)?,
                level: PowerLevel::try_from(decimal_u8(level, CommandName::Pc, ReplyField::Level)?)
                    .map_err(|error| field_error(CommandName::Pc, ReplyField::Level, error))?,
            }
        }
        "VM" => {
            let [band_field, mode] = split_exact::<2>(payload, CommandName::Vm)?;
            Response::TuningMode {
                band: band(band_field, CommandName::Vm)?,
                mode: TuningMode::try_from(decimal_u8(mode, CommandName::Vm, ReplyField::Mode)?)
                    .map_err(|error| field_error(CommandName::Vm, ReplyField::Mode, error))?,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(response))
}

fn parse_band_levels(mnemonic: &str, payload: &str) -> Result<Option<Response>, ProtocolError> {
    let response = match mnemonic {
        "SQ" => {
            let [band_field, level] = split_exact::<2>(payload, CommandName::Sq)?;
            Response::Squelch {
                band: band(band_field, CommandName::Sq)?,
                level: SquelchLevel::new(decimal_u8(level, CommandName::Sq, ReplyField::Level)?)
                    .map_err(|error| field_error(CommandName::Sq, ReplyField::Level, error))?,
            }
        }
        "AG" => {
            let [band_field, level] = split_exact::<2>(payload, CommandName::Ag)?;
            Response::Volume {
                band: band(band_field, CommandName::Ag)?,
                level: VolumeLevel::new(fixed_decimal_u8::<3>(
                    level,
                    CommandName::Ag,
                    ReplyField::Level,
                )?)
                .map_err(|error| field_error(CommandName::Ag, ReplyField::Level, error))?,
            }
        }
        "SM" => {
            let [band_field, reading] = split_exact::<2>(payload, CommandName::Sm)?;
            Response::Smeter {
                band: band(band_field, CommandName::Sm)?,
                reading: SMeterReading::new(decimal_u8(
                    reading,
                    CommandName::Sm,
                    ReplyField::Reading,
                )?),
            }
        }
        "BY" => {
            let [band_field, busy] = split_exact::<2>(payload, CommandName::By)?;
            Response::Busy {
                band: band(band_field, CommandName::By)?,
                busy: boolean(busy, CommandName::By, ReplyField::Busy)?,
            }
        }
        "RA" => {
            let [band_field, enabled] = split_exact::<2>(payload, CommandName::Ra)?;
            Response::Attenuator {
                band: band(band_field, CommandName::Ra)?,
                enabled: boolean(enabled, CommandName::Ra, ReplyField::Enabled)?,
            }
        }
        "SF" => {
            let [band_field, step] = split_exact::<2>(payload, CommandName::Sf)?;
            Response::StepSize {
                band: band(band_field, CommandName::Sf)?,
                step: StepSize::from_wire_str(step)
                    .map_err(|error| field_error(CommandName::Sf, ReplyField::Step, error))?,
            }
        }
        "SH" => {
            let [filter, cut] = split_exact::<2>(payload, CommandName::Sh)?;
            if filter != "0" {
                return Err(field_error(
                    CommandName::Sh,
                    ReplyField::Filter,
                    ReplyFieldError::FilterIndex {
                        value: filter.to_owned(),
                    },
                ));
            }
            Response::AmHighCut(
                AmHighCut::try_from(decimal_u8(cut, CommandName::Sh, ReplyField::Cut)?)
                    .map_err(|error| field_error(CommandName::Sh, ReplyField::Cut, error))?,
            )
        }
        _ => return Ok(None),
    };
    Ok(Some(response))
}

/// Read the three characters of a memory channel or a weather channel.
fn channel_selector(name: &str, command: CommandName) -> Result<ChannelSelector, ProtocolError> {
    ChannelSelector::from_wire_str(name)
        .map_err(|error| field_error(command, ReplyField::Address, error))
}

/// Read the reply to a step, which has no values.
fn step_ack(direction: StepDirection, payload: &str) -> Result<Response, ProtocolError> {
    if payload.is_empty() {
        return Ok(Response::StepAck { direction });
    }
    Err(field_error(
        match direction {
            StepDirection::Up => CommandName::Up,
            StepDirection::Down => CommandName::Dw,
        },
        ReplyField::Payload,
        ReplyFieldError::UnexpectedPayload {
            value: payload.to_owned(),
        },
    ))
}

fn parse_memory(mnemonic: &str, payload: &str) -> Result<Option<Response>, ProtocolError> {
    let response = match mnemonic {
        "UP" => step_ack(StepDirection::Up, payload)?,
        "DW" => step_ack(StepDirection::Down, payload)?,
        "MR" => match payload.split_once(',') {
            Some((band_field, name)) => Response::RecallAck {
                band: band(band_field, CommandName::Mr)?,
                channel: channel_selector(name, CommandName::Mr)?,
            },
            None => Response::CurrentChannel(
                CurrentMemorySelector::from_wire_str(payload)
                    .map_err(|error| field_error(CommandName::Mr, ReplyField::Selector, error))?,
            ),
        },
        "ME" if !payload.contains(',') => Response::MemoryChannelCleared {
            address: MemoryChannelAddress::from_wire_str(payload)
                .map_err(|error| field_error(CommandName::Me, ReplyField::Address, error))?,
        },
        "ME" => {
            let (name, record) = parse_memory_channel(payload)?;
            let channel = channel_selector(name, CommandName::Me)?;
            Response::MemoryChannel { channel, record }
        }
        "DC" => {
            let [slot, callsign, memo] = split_exact::<3>(payload, CommandName::Dc)?;
            let slot = DstarSlot::new(decimal_u8(slot, CommandName::Dc, ReplyField::Slot)?)
                .map_err(|error| field_error(CommandName::Dc, ReplyField::Slot, error))?;
            Response::DstarCallsign(
                DstarCallsignEntry::new(
                    slot,
                    DstarCallsignText {
                        callsign: callsign.into(),
                        memo: memo.into(),
                    },
                )
                .map_err(|error| field_error(CommandName::Dc, ReplyField::Callsign, error))?,
            )
        }
        _ => return Ok(None),
    };
    Ok(Some(response))
}

fn parse_global(mnemonic: &str, payload: &str) -> Result<Option<Response>, ProtocolError> {
    let response = match mnemonic {
        "BC" => {
            let [control, ptt] = split_exact::<2>(payload, CommandName::Bc)?;
            Response::BandControl(BandControl {
                control: band(control, CommandName::Bc)?,
                ptt: band(ptt, CommandName::Bc)?,
            })
        }
        "DL" => Response::BandDisplay(
            BandDisplay::try_from(decimal_u8(payload, CommandName::Dl, ReplyField::Display)?)
                .map_err(|error| field_error(CommandName::Dl, ReplyField::Display, error))?,
        ),
        "DS" => Response::DstarSlot(
            DstarSlot::new(decimal_u8(payload, CommandName::Ds, ReplyField::Slot)?)
                .map_err(|error| field_error(CommandName::Ds, ReplyField::Slot, error))?,
        ),
        "LC" => Response::BacklightControl(
            BacklightControl::new(decimal_u8(payload, CommandName::Lc, ReplyField::Control)?)
                .map_err(|error| field_error(CommandName::Lc, ReplyField::Control, error))?,
        ),
        "MS" => Response::MyPositionSelection(
            MyPositionSelection::new(decimal_u8(payload, CommandName::Ms, ReplyField::Selection)?)
                .map_err(|error| field_error(CommandName::Ms, ReplyField::Selection, error))?,
        ),
        "AS" => Response::PacketDataRate(
            PacketDataRate::try_from(decimal_u8(payload, CommandName::As, ReplyField::Rate)?)
                .map_err(|error| field_error(CommandName::As, ReplyField::Rate, error))?,
        ),
        "EB" => Response::ExternalDataBand(band(payload, CommandName::Eb)?),
        "ES" => Response::ExternalDataRate(
            PacketDataRate::try_from(decimal_u8(payload, CommandName::Es, ReplyField::Rate)?)
                .map_err(|error| field_error(CommandName::Es, ReplyField::Rate, error))?,
        ),
        "PT" => Response::BeaconMethod(
            BeaconMethod::try_from(decimal_u8(payload, CommandName::Pt, ReplyField::Method)?)
                .map_err(|error| field_error(CommandName::Pt, ReplyField::Method, error))?,
        ),
        "TN" => {
            let [mode, data_band] = split_exact::<2>(payload, CommandName::Tn)?;
            Response::TncMode {
                mode: TncMode::from(decimal_u8(mode, CommandName::Tn, ReplyField::Mode)?),
                data_band: band(data_band, CommandName::Tn)?,
            }
        }
        "VD" => Response::VoxDelay(
            VoxDelay::new(decimal_u8(payload, CommandName::Vd, ReplyField::Delay)?)
                .map_err(|error| field_error(CommandName::Vd, ReplyField::Delay, error))?,
        ),
        "VG" => Response::VoxGain(
            VoxGain::new(decimal_u8(payload, CommandName::Vg, ReplyField::Gain)?)
                .map_err(|error| field_error(CommandName::Vg, ReplyField::Gain, error))?,
        ),
        "VX" => Response::Vox(VoxMode::from(decimal_u8(
            payload,
            CommandName::Vx,
            ReplyField::State,
        )?)),
        "GP" => {
            let [gps, pc] = split_exact::<2>(payload, CommandName::Gp)?;
            Response::GpsSettings(GpsSettings {
                gps_enabled: boolean(gps, CommandName::Gp, ReplyField::Gps)?,
                pc_output: boolean(pc, CommandName::Gp, ReplyField::PcOutput)?,
            })
        }
        "GS" => {
            let [gga, gll, gsa, gsv, rmc, vtg] = split_exact::<6>(payload, CommandName::Gs)?;
            Response::GpsSentences(NmeaSentences::from_flags([
                boolean(gga, CommandName::Gs, ReplyField::Gga)?,
                boolean(gll, CommandName::Gs, ReplyField::Gll)?,
                boolean(gsa, CommandName::Gs, ReplyField::Gsa)?,
                boolean(gsv, CommandName::Gs, ReplyField::Gsv)?,
                boolean(rmc, CommandName::Gs, ReplyField::Rmc)?,
                boolean(vtg, CommandName::Gs, ReplyField::Vtg)?,
            ]))
        }
        "BT" => Response::Bluetooth {
            enabled: boolean(payload, CommandName::Bt, ReplyField::Enabled)?,
        },
        "SD" => match payload.strip_prefix("0,") {
            Some(ready) => Response::MemoryCard {
                ready: boolean(ready, CommandName::Sd, ReplyField::Enabled)?,
            },
            None => return Ok(None),
        },
        "CS" => Response::AprsCallsign(
            AprsCallsign::new(payload)
                .map_err(|error| field_error(CommandName::Cs, ReplyField::Callsign, error))?,
        ),
        _ => return Ok(None),
    };
    Ok(Some(response))
}

fn parse_transmit(mnemonic: &str, payload: &str) -> Result<Option<Response>, ProtocolError> {
    let (command, response) = match mnemonic {
        "TX" => {
            let control_band = band(payload, CommandName::Tx)?;
            return Ok(Some(Response::TransmitAck { control_band }));
        }
        "RX" => (CommandName::Rx, Response::ReceiveAck),
        "BE" => (CommandName::Be, Response::BeaconKeyAck),
        _ => return Ok(None),
    };
    if payload.is_empty() {
        Ok(Some(response))
    } else {
        Err(field_error(
            command,
            ReplyField::Payload,
            ReplyFieldError::UnexpectedPayload {
                value: payload.to_owned(),
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::WeatherChannel;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn assert_encodings(cases: Vec<(Command, &[u8])>) {
        for (command, expected) in cases {
            assert_eq!(command.encode(), expected, "{command:?}");
            assert_eq!(
                Some(command.name().as_str().as_bytes()),
                expected.get(..2),
                "{command:?}"
            );
        }
    }

    #[test]
    fn read_commands_encode_with_a_carriage_return() -> TestResult {
        assert_encodings(vec![
            (Command::Identify, b"ID\r"),
            (Command::FirmwareVersion, b"FV\r"),
            (Command::RadioType, b"TY\r"),
            (Command::SerialInformation, b"AE\r"),
            (Command::PowerStatus, b"PS\r"),
            (Command::RealTimeClock, b"RT\r"),
            (Command::GetOperatingMode { band: Band::A }, b"MD 0\r"),
            (
                Command::SetOperatingMode {
                    band: Band::B,
                    mode: SelectableMode::Dv,
                },
                b"MD 1,1\r",
            ),
            (
                Command::SetOperatingMode {
                    band: Band::A,
                    mode: SelectableMode::Nfm,
                },
                b"MD 0,3\r",
            ),
            (Command::GetGatewayMode, b"GW\r"),
            (Command::GetFrequency { band: Band::B }, b"FQ 1\r"),
            (Command::GetChannelRecord { band: Band::A }, b"FO 0\r"),
            (Command::GetSmeter { band: Band::A }, b"SM 0\r"),
            (Command::GetBusy { band: Band::B }, b"BY 1\r"),
            (Command::GetAmHighCut, b"SH 0\r"),
            (Command::GetCurrentChannel { band: Band::A }, b"MR 0\r"),
            (
                Command::GetMemoryChannel {
                    channel: MemoryChannelAddress::Priority.into(),
                },
                b"ME Pri\r",
            ),
            (
                Command::GetDstarCallsign {
                    slot: DstarSlot::new(6)?,
                },
                b"DC 6\r",
            ),
            (Command::GetBandControl, b"BC\r"),
            (Command::GetTncMode, b"TN\r"),
            (Command::GetVox, b"VX\r"),
            (Command::GetVolume { band: Band::B }, b"AG 1\r"),
            (
                Command::GetMemoryChannel {
                    channel: WeatherChannel::new(1)?.into(),
                },
                b"ME A01\r",
            ),
            (Command::GetExternalDataBand, b"EB\r"),
            (Command::GetExternalDataRate, b"ES\r"),
            (Command::GetMemoryCard, b"SD 0\r"),
        ]);
        assert!(!Command::GetBluetooth.is_write());
        Ok(())
    }

    #[test]
    fn setter_commands_encode_their_arguments() -> TestResult {
        assert_encodings(vec![
            (
                Command::SetFrequency {
                    band: Band::A,
                    frequency: Frequency::new(145_190_000)?,
                },
                b"FQ 0,0145190000\r",
            ),
            (
                Command::SetPowerLevel {
                    band: Band::A,
                    level: PowerLevel::Low,
                },
                b"PC 0,2\r",
            ),
            (
                Command::SetTuningMode {
                    band: Band::A,
                    mode: TuningMode::DStarRepeater,
                },
                b"VM 0,3\r",
            ),
            (
                Command::SetSquelch {
                    band: Band::A,
                    level: SquelchLevel::new(31)?,
                },
                b"SQ 0,31\r",
            ),
            (
                Command::SetAttenuator {
                    band: Band::A,
                    enabled: true,
                },
                b"RA 0,1\r",
            ),
            (
                Command::SetStepSize {
                    band: Band::A,
                    step: StepSize::Hz100000,
                },
                b"SF 0,C\r",
            ),
            (
                Command::SetAmHighCut {
                    cut: AmHighCut::Hz7500,
                },
                b"SH 0,3\r",
            ),
            (
                Command::SetVolume {
                    band: Band::B,
                    level: VolumeLevel::new(7)?,
                },
                b"AG 1,007\r",
            ),
            (
                Command::SetVolume {
                    band: Band::A,
                    level: VolumeLevel::new(200)?,
                },
                b"AG 0,200\r",
            ),
            (Command::SetExternalDataBand { band: Band::B }, b"EB 1\r"),
            (
                Command::SetExternalDataRate {
                    rate: PacketDataRate::Bps9600,
                },
                b"ES 1\r",
            ),
            (
                Command::Reset {
                    kind: ResetKind::Vfo,
                },
                b"SR 0\r",
            ),
            (
                Command::Reset {
                    kind: ResetKind::Partial,
                },
                b"SR 1\r",
            ),
            (
                Command::Reset {
                    kind: ResetKind::Full,
                },
                b"SR 2\r",
            ),
            (
                Command::SetRealTimeClock {
                    clock: RealTimeClock::from_wire_str("260921003607")?,
                },
                b"RT 260921003607\r",
            ),
        ]);
        Ok(())
    }

    #[test]
    fn steps_and_recalls_encode_their_arguments() -> TestResult {
        assert_encodings(vec![
            (
                Command::Step {
                    direction: StepDirection::Up,
                    count: StepCount::ONE,
                },
                b"UP 001\r",
            ),
            (
                Command::Step {
                    direction: StepDirection::Down,
                    count: StepCount::new(100)?,
                },
                b"DW 100\r",
            ),
            (
                Command::RecallChannel {
                    band: Band::A,
                    channel: MemoryChannelAddress::regular(21)?.into(),
                },
                b"MR 0,021\r",
            ),
            (
                Command::RecallChannel {
                    band: Band::B,
                    channel: WeatherChannel::new(10)?.into(),
                },
                b"MR 1,A10\r",
            ),
        ]);
        Ok(())
    }

    #[test]
    fn global_setter_commands_encode_their_arguments() -> TestResult {
        assert_encodings(vec![
            (
                Command::SetBandControl {
                    roles: BandControl {
                        control: Band::B,
                        ptt: Band::A,
                    },
                },
                b"BC 1,0\r",
            ),
            (
                Command::SetBandDisplay {
                    display: BandDisplay::Single,
                },
                b"DL 1\r",
            ),
            (
                Command::SetDstarSlot {
                    slot: DstarSlot::new(2)?,
                },
                b"DS 2\r",
            ),
            (
                Command::SetBacklightControl {
                    control: BacklightControl::new(3)?,
                },
                b"LC 3\r",
            ),
            (
                Command::SetMyPositionSelection {
                    selection: MyPositionSelection::new(5)?,
                },
                b"MS 5\r",
            ),
            (
                Command::SetPacketDataRate {
                    rate: PacketDataRate::Bps9600,
                },
                b"AS 1\r",
            ),
            (
                Command::SetBeaconMethod {
                    method: BeaconMethod::Manual,
                },
                b"PT 0\r",
            ),
            (
                Command::SetVoxDelay {
                    delay: VoxDelay::new(6)?,
                },
                b"VD 6\r",
            ),
            (
                Command::SetVoxGain {
                    gain: VoxGain::new(0)?,
                },
                b"VG 0\r",
            ),
            (
                Command::SetGpsSettings {
                    settings: GpsSettings {
                        gps_enabled: true,
                        pc_output: false,
                    },
                },
                b"GP 1,0\r",
            ),
            (
                Command::SetGpsSentences {
                    sentences: NmeaSentences::from_flags([true, false, false, false, true, false]),
                },
                b"GS 1,0,0,0,1,0\r",
            ),
            (Command::SetBluetooth { enabled: false }, b"BT 0\r"),
        ]);
        assert!(Command::SetBluetooth { enabled: true }.is_write());
        Ok(())
    }

    #[test]
    fn dstar_callsign_writes_encode_and_report_as_writes() -> TestResult {
        assert_encodings(vec![
            (
                Command::SetDstarCallsign {
                    entry: DstarCallsignEntry::new(
                        DstarSlot::new(6)?,
                        DstarCallsignText {
                            callsign: "AB1CDE".into(),
                            memo: "RIG".into(),
                        },
                    )?,
                },
                b"DC 6,AB1CDE,RIG\r",
            ),
            (
                Command::SetDstarCallsign {
                    entry: DstarCallsignEntry::empty(DstarSlot::new(6)?),
                },
                b"DC 6,,\r",
            ),
        ]);
        assert!(
            Command::SetDstarCallsign {
                entry: DstarCallsignEntry::empty(DstarSlot::new(6)?),
            }
            .is_write()
        );
        assert!(
            !Command::GetDstarCallsign {
                slot: DstarSlot::new(6)?,
            }
            .is_write()
        );
        Ok(())
    }

    #[test]
    fn aprs_callsign_encodes_parses_and_correlates() -> TestResult {
        assert_encodings(vec![
            (Command::GetAprsCallsign, b"CS\r"),
            (
                Command::SetAprsCallsign {
                    callsign: AprsCallsign::new("AB1CDE-9")?,
                },
                b"CS AB1CDE-9\r",
            ),
        ]);
        assert!(
            Command::SetAprsCallsign {
                callsign: AprsCallsign::new("AB1CDE")?,
            }
            .is_write()
        );
        assert!(!Command::GetAprsCallsign.is_write());
        assert_eq!(
            Response::from_bytes(b"CS NOCALL\r")?,
            Response::AprsCallsign(AprsCallsign::new("NOCALL")?)
        );
        let get = Command::GetAprsCallsign;
        assert!(get.correlates(&Response::AprsCallsign(AprsCallsign::new("NOCALL")?)));
        assert!(!get.correlates(&Response::Bluetooth { enabled: true }));
        let set = Command::SetAprsCallsign {
            callsign: AprsCallsign::new("AB1CDE-9")?,
        };
        assert!(set.correlates(&Response::AprsCallsign(AprsCallsign::new("AB1CDE-9")?)));
        assert!(!set.correlates(&Response::Bluetooth { enabled: true }));
        Ok(())
    }

    #[test]
    fn identity_replies_parse() -> TestResult {
        assert_eq!(
            Response::from_bytes(b"ID TM-D750\r")?,
            Response::Identity {
                model: RadioModel::TmD750
            }
        );
        assert_eq!(
            Response::from_bytes(b"FV 1.00")?,
            Response::FirmwareVersion {
                version: FirmwareIdentity::new("1.00")?
            }
        );
        assert_eq!(
            Response::from_bytes(b"TY K,2,1")?,
            Response::RadioType(RadioType::new("K,2,1")?)
        );
        assert_eq!(
            Response::from_bytes(b"AE A1234567,K01")?,
            Response::SerialInformation(SerialInformation::new("A1234567", "K01")?)
        );
        assert_eq!(
            Response::from_bytes(b"PS 1")?,
            Response::PowerStatus { on: true }
        );
        assert_eq!(
            Response::from_bytes(b"RT 260921003607")?,
            Response::RealTimeClock(RealTimeClock::from_wire_str("260921003607")?)
        );
        assert_eq!(
            Response::from_bytes(b"RT ------------")?,
            Response::RealTimeClockUnavailable
        );
        assert_eq!(
            Response::from_bytes(b"MD 0,1")?,
            Response::OperatingMode {
                band: Band::A,
                mode: OperatingMode::Dv,
            }
        );
        assert_eq!(
            Response::from_bytes(b"GW 2")?,
            Response::GatewayMode(DvGatewayMode::Terminal),
            "the observed Terminal reply must parse as a named read value"
        );
        assert_eq!(
            Response::from_bytes(b"GW 1")?,
            Response::GatewayMode(DvGatewayMode::Direct),
            "the observed Direct reply must parse as a named read value"
        );
        assert_eq!(Response::from_bytes(b"?")?, Response::Rejected);
        assert_eq!(Response::from_bytes(b"N")?, Response::NotAvailable);
        assert_eq!(
            Response::from_bytes(b"XX 1")?,
            Response::Other {
                mnemonic: "XX".to_owned(),
                payload: "1".to_owned()
            }
        );
        Ok(())
    }

    #[test]
    fn a_channel_record_write_encodes_its_fields_and_correlates_with_its_band() -> TestResult {
        const LINE: &str = "FO 1,0223020000,0001600000,8,8,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00";
        let Response::ChannelRecord { band, record } = Response::from_bytes(LINE.as_bytes())?
        else {
            return Err("FO must parse as a channel record".into());
        };
        let write = Command::SetChannelRecord {
            band,
            record: record.clone(),
        };
        assert_eq!(write.encode(), format!("{LINE}\r").into_bytes());
        assert_eq!(write.name(), CommandName::Fo);
        assert!(write.is_write());
        assert!(write.correlates(&Response::ChannelRecord {
            band: Band::B,
            record: record.clone(),
        }));
        assert!(
            !write.correlates(&Response::ChannelRecord {
                band: Band::A,
                record,
            }),
            "a reply for the other band is a stale line"
        );
        Ok(())
    }

    #[test]
    fn band_indexed_replies_parse() -> TestResult {
        assert_eq!(
            Response::from_bytes(b"FQ 0,0145190000")?,
            Response::Frequency {
                band: Band::A,
                frequency: Frequency::new(145_190_000)?
            }
        );
        let Response::ChannelRecord { band, record } = Response::from_bytes(
            b"FO 1,0121500000,0000000000,6,6,2,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00",
        )?
        else {
            return Err("FO must parse as a channel record".into());
        };
        assert_eq!(band, Band::B);
        assert_eq!(record.mode, OperatingMode::Am);
        assert_eq!(
            Response::from_bytes(b"PC 1,1")?,
            Response::PowerLevel {
                band: Band::B,
                level: PowerLevel::Medium
            }
        );
        assert_eq!(
            Response::from_bytes(b"VM 0,3")?,
            Response::TuningMode {
                band: Band::A,
                mode: TuningMode::DStarRepeater
            }
        );
        assert_eq!(
            Response::from_bytes(b"SQ 1,10")?,
            Response::Squelch {
                band: Band::B,
                level: SquelchLevel::new(10)?
            }
        );
        assert_eq!(
            Response::from_bytes(b"SM 0,9")?,
            Response::Smeter {
                band: Band::A,
                reading: SMeterReading::new(9)
            }
        );
        assert_eq!(
            Response::from_bytes(b"BY 0,1")?,
            Response::Busy {
                band: Band::A,
                busy: true
            }
        );
        assert_eq!(
            Response::from_bytes(b"RA 0,0")?,
            Response::Attenuator {
                band: Band::A,
                enabled: false
            }
        );
        assert_eq!(
            Response::from_bytes(b"SF 1,8")?,
            Response::StepSize {
                band: Band::B,
                step: StepSize::Hz20000
            }
        );
        assert_eq!(
            Response::from_bytes(b"SH 0,2")?,
            Response::AmHighCut(AmHighCut::Hz6000)
        );
        for (line, band, level) in [
            (b"AG 0,000".as_slice(), Band::A, 0),
            (b"AG 0,097", Band::A, 97),
            (b"AG 1,200", Band::B, 200),
        ] {
            assert_eq!(
                Response::from_bytes(line)?,
                Response::Volume {
                    band,
                    level: VolumeLevel::new(level)?
                }
            );
        }
        Ok(())
    }

    #[test]
    fn weather_channel_replies_parse() -> TestResult {
        assert_eq!(
            Response::from_bytes(b"MR 1,A07")?,
            Response::RecallAck {
                band: Band::B,
                channel: WeatherChannel::new(7)?.into()
            }
        );
        assert_eq!(
            Response::from_bytes(b"MR A07")?,
            Response::CurrentChannel(CurrentMemorySelector::Weather(WeatherChannel::new(7)?))
        );
        let Response::MemoryChannel { channel, record } = Response::from_bytes(
            b"ME A07,0162525000,0000000000,2,2,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00,0",
        )?
        else {
            return Err("ME A07 must parse as a channel".into());
        };
        assert_eq!(channel, WeatherChannel::new(7)?.into());
        assert_eq!(record.channel.receive_frequency.as_hz(), 162_525_000);
        for unknown in [
            b"ME A11,0162525000,0000000000,2,2,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00,0"
                .as_slice(),
            b"ME 21,0446000000,0000000000,2,2,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00,0",
            b"MR 0,A11",
        ] {
            let refused = Response::from_bytes(unknown);
            assert!(
                matches!(
                    refused,
                    Err(ProtocolError::FieldParse {
                        field: ReplyField::Address,
                        ..
                    })
                ),
                "{refused:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn an_erased_ur_callsign_reads_as_empty() -> TestResult {
        let stored =
            b"ME A01,0162550000,0000000000,2,2,0,0,0,0,1,0,0,0,08,08,000,7,\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF,0,00,0";
        let Response::MemoryChannel { channel, record } = Response::from_bytes(stored)? else {
            return Err("ME A01 must parse as a channel".into());
        };
        assert_eq!(channel, WeatherChannel::new(1)?.into());
        assert_eq!(record.channel.receive_frequency.as_hz(), 162_550_000);
        assert_eq!(record.channel.ur_call.as_str(), "");
        let current =
            b"FO 1,0162550000,0000000000,2,2,0,0,0,0,1,0,0,08,08,000,7,\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF,0,00";
        let Response::ChannelRecord { band, record } = Response::from_bytes(current)? else {
            return Err("FO 1 must parse as a channel record".into());
        };
        assert_eq!(band, Band::B);
        assert_eq!(record.ur_call.as_str(), "");
        for damaged in [
            b"FO 1,0162550000,0000000000,2,2,0,0,0,0,1,0,0,08,08,000,7,\xFF\xFF\xFF\xFF,0,00"
                .as_slice(),
            b"DC 1,\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF,",
        ] {
            let refused = Response::from_bytes(damaged);
            assert!(
                matches!(refused, Err(ProtocolError::NonAsciiLine { .. })),
                "{refused:?}"
            );
        }
        let elsewhere = Response::from_bytes(
            b"FO 1,\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF,0000000000,2,2,0,0,0,0,1,0,0,08,08,000,7,,0,00",
        );
        assert!(
            matches!(
                elsewhere,
                Err(ProtocolError::FieldParse {
                    field: ReplyField::ReceiveFrequency,
                    ..
                })
            ),
            "only the URCALL field may be erased: {elsewhere:?}"
        );
        Ok(())
    }

    #[test]
    fn memory_replies_parse() -> TestResult {
        for (line, direction) in [
            (b"UP".as_slice(), StepDirection::Up),
            (b"DW", StepDirection::Down),
        ] {
            let reply = Response::from_bytes(line)?;
            assert_eq!(reply, Response::StepAck { direction });
            assert_eq!(reply.mnemonic().as_bytes(), line);
        }
        assert_eq!(
            Response::from_bytes(b"MR AP ")?,
            Response::CurrentChannel(CurrentMemorySelector::Aprs)
        );
        assert_eq!(
            Response::from_bytes(b"MR 0,021")?,
            Response::RecallAck {
                band: Band::A,
                channel: MemoryChannelAddress::regular(21)?.into()
            }
        );
        let Response::MemoryChannel { channel, record } = Response::from_bytes(
            b"ME 021,0446000000,0000000000,2,2,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00,0",
        )?
        else {
            return Err("ME must parse as a memory channel".into());
        };
        assert_eq!(channel, MemoryChannelAddress::regular(21)?.into());
        assert!(!record.split());
        assert_eq!(
            Response::from_bytes(b"DC 1,,")?,
            Response::DstarCallsign(DstarCallsignEntry::empty(DstarSlot::new(1)?))
        );
        assert_eq!(
            Response::from_bytes(b"BC 1,0")?,
            Response::BandControl(BandControl {
                control: Band::B,
                ptt: Band::A
            })
        );
        assert_eq!(
            Response::from_bytes(b"DL 0")?,
            Response::BandDisplay(BandDisplay::Dual)
        );
        assert_eq!(
            Response::from_bytes(b"DS 6")?,
            Response::DstarSlot(DstarSlot::new(6)?)
        );
        assert_eq!(
            Response::from_bytes(b"LC 3")?,
            Response::BacklightControl(BacklightControl::new(3)?)
        );
        assert_eq!(
            Response::from_bytes(b"MS 0")?,
            Response::MyPositionSelection(MyPositionSelection::GPS)
        );
        assert_eq!(
            Response::from_bytes(b"AS 0")?,
            Response::PacketDataRate(PacketDataRate::Bps1200)
        );
        assert_eq!(
            Response::from_bytes(b"PT 2")?,
            Response::BeaconMethod(BeaconMethod::Auto)
        );
        assert_eq!(
            Response::from_bytes(b"TN 0,0")?,
            Response::TncMode {
                mode: TncMode::Off,
                data_band: Band::A
            }
        );
        assert_eq!(
            Response::from_bytes(b"VD 1")?,
            Response::VoxDelay(VoxDelay::new(1)?)
        );
        assert_eq!(
            Response::from_bytes(b"VG 4")?,
            Response::VoxGain(VoxGain::new(4)?)
        );
        assert_eq!(
            Response::from_bytes(b"GP 1,0")?,
            Response::GpsSettings(GpsSettings {
                gps_enabled: true,
                pc_output: false
            })
        );
        assert_eq!(
            Response::from_bytes(b"GS 1,0,0,0,1,0")?,
            Response::GpsSentences(NmeaSentences::from_flags([
                true, false, false, false, true, false
            ]))
        );
        assert_eq!(
            Response::from_bytes(b"BT 1")?,
            Response::Bluetooth { enabled: true }
        );
        Ok(())
    }

    #[test]
    fn only_sd_0_tells_whether_the_memory_card_is_ready() -> TestResult {
        for (line, ready) in [(b"SD 0,1", true), (b"SD 0,0", false)] {
            let reply = Response::from_bytes(line)?;
            assert_eq!(reply, Response::MemoryCard { ready });
            assert!(Command::GetMemoryCard.correlates(&reply), "{reply:?}");
        }
        let other = Response::from_bytes(b"SD 1,0")?;
        assert!(matches!(other, Response::Other { .. }), "{other:?}");
        assert!(!Command::GetMemoryCard.correlates(&other), "{other:?}");
        let unknown = Response::from_bytes(b"SD 0,2");
        assert!(unknown.is_err(), "{unknown:?}");
        Ok(())
    }

    #[test]
    fn foreign_identities_and_bad_bytes_are_errors() {
        for model in ["TH-D75", "EX-5240"] {
            let foreign = Response::from_bytes(format!("ID {model}").as_bytes());
            assert!(
                matches!(foreign, Err(ProtocolError::UnexpectedIdentity { ref reply }) if reply == model),
                "{foreign:?}"
            );
        }
        let empty = Response::from_bytes(b"");
        assert!(
            matches!(empty, Err(ProtocolError::EmptyLine { .. })),
            "{empty:?}"
        );
        let non_ascii = Response::from_bytes(&[b'I', b'D', b' ', 0xFF]);
        assert!(
            matches!(non_ascii, Err(ProtocolError::NonAsciiLine { .. })),
            "{non_ascii:?}"
        );
        let bad_type = Response::from_bytes(b"TY ");
        assert!(
            matches!(
                bad_type,
                Err(ProtocolError::FieldParse {
                    command: CommandName::Ty,
                    ..
                })
            ),
            "{bad_type:?}"
        );
    }

    #[test]
    fn malformed_typed_replies_are_errors() {
        for line in [
            b"MD 0".as_slice(),
            b"MD 2,1",
            b"MD 0,x",
            b"MD 00,1",
            b"MD +0,+1",
            b"GW x",
            b"GW 00",
            b"EB",
            b"EB 2",
            b"EB 00",
            b"ES",
            b"ES 2",
            b"FQ 0,145190000",
            b"PC 0,3",
            b"VM 0,4",
            b"SQ 0,32",
            b"SQ 0,03",
            b"BY 0,2",
            b"SF 0,D",
            b"SH 1,2",
            b"SH 0,4",
            b"SH 00,2",
            b"AG 097",
            b"AG 0,201",
            b"AG 0,97",
            b"AG 0,0097",
            b"AG 2,097",
            b"UP 0",
            b"MR 0,AP ",
            b"MR 2,021",
            b"DC 7,,",
            b"DC 1,",
            b"BC 0",
            b"DL 2",
            b"DS 0",
            b"LC 4",
            b"MS 6",
            b"AS 2",
            b"PT 4",
            b"TN 0",
            b"VD 7",
            b"VG 10",
            b"GP 1",
            b"GS 1,0,0,0,1",
            b"BT 2",
            b"RT 26092100360",
            b"AE A1234567",
        ] {
            let result = Response::from_bytes(line);
            assert!(
                matches!(
                    result,
                    Err(ProtocolError::FieldParse { .. } | ProtocolError::FieldCount { .. })
                ),
                "{}: {result:?}",
                String::from_utf8_lossy(line)
            );
        }
        assert_eq!(
            Response::from_bytes(b"MD 0,7"),
            Ok(Response::OperatingMode {
                band: Band::A,
                mode: OperatingMode::from(7),
            })
        );
        assert_eq!(
            Response::from_bytes(b"GW 3"),
            Ok(Response::GatewayMode(DvGatewayMode::from(3)))
        );
        let short_record = Response::from_bytes(b"FO 0,0145190000");
        assert!(
            matches!(
                short_record,
                Err(ProtocolError::FieldCount {
                    command: CommandName::Fo,
                    expected: 19,
                    actual: 2
                })
            ),
            "{short_record:?}"
        );
    }

    #[test]
    fn memory_channel_writes_encode_parse_and_correlate() -> TestResult {
        let payload = "998,0146520000,0146540000,2,2,0,1,0,0,0,0,1,0,08,08,000,0,CQCQCQ,0,00,1";
        let Response::MemoryChannel { channel, record } =
            Response::from_bytes(format!("ME {payload}").as_bytes())?
        else {
            return Err("ME must parse as a memory channel".into());
        };
        let address = MemoryChannelAddress::regular(998)?;
        assert_eq!(channel, address.into());
        let write = Command::WriteMemoryChannel {
            address,
            record: record.clone(),
        };
        assert_eq!(write.encode(), format!("ME {payload}\r").into_bytes());
        assert!(write.is_write());
        assert!(write.correlates(&Response::MemoryChannel {
            channel,
            record: record.clone()
        }));
        for other in [
            MemoryChannelAddress::regular(997)?.into(),
            WeatherChannel::new(1)?.into(),
        ] {
            let reply = Response::MemoryChannel {
                channel: other,
                record: record.clone(),
            };
            assert!(!write.correlates(&reply), "{reply:?}");
            assert!(!Command::GetMemoryChannel { channel }.correlates(&reply));
            assert!(Command::GetMemoryChannel { channel: other }.correlates(&reply));
        }
        let clear = Command::ClearMemoryChannel { address };
        assert_eq!(clear.encode(), b"ME 998,\r");
        assert_eq!(
            Response::from_bytes(b"ME 998")?,
            Response::MemoryChannelCleared { address }
        );
        assert!(clear.correlates(&Response::MemoryChannelCleared { address }));
        assert!(!clear.correlates(&Response::MemoryChannel { channel, record }));
        assert!(
            Response::from_bytes(b"ME 99").is_err(),
            "a cleared address keeps the three-character form"
        );
        Ok(())
    }

    #[test]
    fn steps_and_recalls_correlate_by_direction_band_and_channel() -> TestResult {
        let stepped = Response::StepAck {
            direction: StepDirection::Up,
        };
        assert!(!Command::GetFrequency { band: Band::A }.correlates(&stepped));
        for direction in [StepDirection::Up, StepDirection::Down] {
            let step = Command::Step {
                direction,
                count: StepCount::ONE,
            };
            assert_eq!(
                step.correlates(&stepped),
                direction == StepDirection::Up,
                "{direction:?}"
            );
        }
        let memory: ChannelSelector = MemoryChannelAddress::regular(3)?.into();
        let weather: ChannelSelector = WeatherChannel::new(3)?.into();
        for (channel, other) in [
            (memory, MemoryChannelAddress::regular(4)?.into()),
            (weather, WeatherChannel::new(4)?.into()),
            (memory, weather),
        ] {
            let recall = Command::RecallChannel {
                band: Band::B,
                channel,
            };
            for (reply, matches) in [
                ((Band::B, channel), true),
                ((Band::A, channel), false),
                ((Band::B, other), false),
            ] {
                let (band, channel) = reply;
                let ack = Response::RecallAck { band, channel };
                assert_eq!(recall.correlates(&ack), matches, "{recall:?}: {ack:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn correlation_requires_matching_identifying_fields() -> TestResult {
        let frequency_a = Response::Frequency {
            band: Band::A,
            frequency: Frequency::new(145_190_000)?,
        };
        let frequency_b = Response::Frequency {
            band: Band::B,
            frequency: Frequency::new(223_000_000)?,
        };
        assert!(Command::GetFrequency { band: Band::A }.correlates(&frequency_a));
        assert!(!Command::GetFrequency { band: Band::A }.correlates(&frequency_b));
        assert!(Command::GetFrequency { band: Band::A }.correlates(&Response::Rejected));
        assert!(Command::GetFrequency { band: Band::A }.correlates(&Response::NotAvailable));
        assert!(
            !Command::GetFrequency { band: Band::A }.correlates(&Response::Other {
                mnemonic: "FQ".to_owned(),
                payload: String::new()
            })
        );
        let slot = Command::GetDstarCallsign {
            slot: DstarSlot::new(2)?,
        };
        assert!(
            slot.correlates(&Response::DstarCallsign(DstarCallsignEntry::empty(
                DstarSlot::new(2)?
            )))
        );
        assert!(
            !slot.correlates(&Response::DstarCallsign(DstarCallsignEntry::empty(
                DstarSlot::new(3)?
            )))
        );
        let write = Command::SetDstarCallsign {
            entry: DstarCallsignEntry::new(
                DstarSlot::new(6)?,
                DstarCallsignText {
                    callsign: "AB1CDE".into(),
                    memo: "RIG".into(),
                },
            )?,
        };
        assert!(
            write.correlates(&Response::DstarCallsign(DstarCallsignEntry::new(
                DstarSlot::new(6)?,
                DstarCallsignText {
                    callsign: "AB1CDE".into(),
                    memo: "RIG".into()
                },
            )?))
        );
        assert!(
            !write.correlates(&Response::DstarCallsign(DstarCallsignEntry::new(
                DstarSlot::new(1)?,
                DstarCallsignText {
                    callsign: "AB1CDE".into(),
                    memo: "RIG".into()
                },
            )?))
        );
        assert!(
            Command::SetBluetooth { enabled: true }
                .correlates(&Response::Bluetooth { enabled: true })
        );
        Ok(())
    }

    #[test]
    fn transmit_capable_commands_encode_report_as_writes_and_correlate() -> TestResult {
        assert_encodings(vec![
            (Command::Transmit, b"TX\r"),
            (Command::Receive, b"RX\r"),
            (Command::PressBeaconKey, b"BE\r"),
            (Command::EnterKiss { data_band: Band::B }, b"TN 2,1\r"),
            (
                Command::SetTncMode {
                    mode: SelectableTncMode::Aprs,
                    data_band: Band::A,
                },
                b"TN 1,0\r",
            ),
            (
                Command::SetTncMode {
                    mode: SelectableTncMode::Off,
                    data_band: Band::A,
                },
                b"TN 0,0\r",
            ),
        ]);
        for command in [Command::Transmit, Command::Receive, Command::PressBeaconKey] {
            assert!(command.is_write(), "{command:?}");
        }
        for (line, control_band) in [(b"TX 0", Band::A), (b"TX 1", Band::B)] {
            let reply = Response::from_bytes(line)?;
            assert_eq!(reply, Response::TransmitAck { control_band });
            assert!(Command::Transmit.correlates(&reply), "{reply:?}");
        }
        assert_eq!(Response::from_bytes(b"RX")?, Response::ReceiveAck);
        assert_eq!(Response::from_bytes(b"BE")?, Response::BeaconKeyAck);
        assert!(!Command::Transmit.correlates(&Response::ReceiveAck));
        assert!(Command::Receive.correlates(&Response::ReceiveAck));
        assert!(Command::PressBeaconKey.correlates(&Response::BeaconKeyAck));
        assert_eq!(
            Response::from_bytes(b"TN 2,1")?,
            Response::TncMode {
                mode: TncMode::Kiss,
                data_band: Band::B
            }
        );
        assert_eq!(
            Response::from_bytes(b"TN 1,0")?,
            Response::TncMode {
                mode: TncMode::Aprs,
                data_band: Band::A
            }
        );
        assert!(
            Command::EnterKiss { data_band: Band::B }.correlates(&Response::TncMode {
                mode: TncMode::Kiss,
                data_band: Band::B
            })
        );
        for malformed in [b"TX".as_slice(), b"TX 2", b"TX 0,1", b"RX 0", b"BE 1"] {
            assert!(
                Response::from_bytes(malformed).is_err(),
                "{}",
                String::from_utf8_lossy(malformed)
            );
        }
        Ok(())
    }

    #[test]
    fn vox_modes_round_trip_and_an_unknown_mode_stays_readable() -> TestResult {
        for (line, mode) in [
            ("VX 0", SelectableVoxMode::Off),
            ("VX 1", SelectableVoxMode::Audio),
            ("VX 2", SelectableVoxMode::Data),
        ] {
            let write = Command::SetVox { mode };
            let reply = Response::from_bytes(line.as_bytes())?;
            assert_eq!(write.encode(), format!("{line}\r").into_bytes());
            assert!(write.is_write());
            assert_eq!(reply, Response::Vox(VoxMode::from(mode)));
            assert!(write.correlates(&reply));
        }
        assert_eq!(
            Response::from_bytes(b"VX 3")?,
            Response::Vox(VoxMode::from(3))
        );
        Ok(())
    }

    #[test]
    fn a_caller_written_line_is_a_write_that_its_own_mnemonic_answers() -> TestResult {
        let raw = Command::Raw {
            line: CatLine::new("EB 1")?,
        };
        assert_eq!(raw.encode(), b"EB 1\r");
        assert!(matches!(raw.name(), CommandName::Raw(_)), "{raw:?}");
        assert_eq!(raw.name().to_string(), "EB", "errors name the line");
        assert!(raw.is_write(), "a line of unknown effect counts as a write");
        assert!(raw.correlates(&Response::ExternalDataBand(Band::B)));
        assert!(raw.correlates(&Response::Rejected));
        assert!(raw.correlates(&Response::NotAvailable));
        assert!(!raw.correlates(&Response::ExternalDataRate(PacketDataRate::Bps1200)));

        let unknown = Command::Raw {
            line: CatLine::new("XX 7")?,
        };
        assert!(unknown.correlates(&Response::from_bytes(b"XX 7")?));
        assert!(!unknown.correlates(&Response::from_bytes(b"YY 7")?));
        Ok(())
    }

    #[test]
    fn a_reply_with_another_value_does_not_confirm_a_change() -> TestResult {
        let band = Band::A;
        let set = Command::SetFrequency {
            band,
            frequency: Frequency::new(145_190_000)?,
        };
        let clear = Command::ClearMemoryChannel {
            address: MemoryChannelAddress::regular(1)?,
        };
        let step = Command::Step {
            direction: StepDirection::Up,
            count: StepCount::new(17)?,
        };
        for (command, reply, is_confirmed) in [
            (&set, "FQ 0,0145190000", true),
            (&set, "FQ 0,0145185000", false),
            (&set, "N", false),
            (&set, "?", false),
            (&clear, "ME 001", true),
            (&clear, "N", false),
            (&step, "UP", true),
            (&Command::GetFrequency { band }, "FQ 0,0145185000", true),
            (&Command::GetFrequency { band }, "N", false),
            (&Command::Receive, "RX", true),
        ] {
            let reply = Response::from_bytes(reply.as_bytes())?;
            assert!(command.correlates(&reply), "{command:?} {reply:?}");
            assert_eq!(
                command.is_confirmed_by(&reply),
                is_confirmed,
                "{command:?} {reply:?}"
            );
        }
        Ok(())
    }

    /// A step would be taken twice, a second `TX` would transmit where a scan has
    /// stopped, and nobody knows what a line of the caller does.
    #[test]
    fn only_what_does_no_more_the_second_time_is_sent_again() -> TestResult {
        let band = Band::A;
        let set = Command::SetFrequency {
            band,
            frequency: Frequency::new(145_190_000)?,
        };
        let recall = Command::RecallChannel {
            band,
            channel: MemoryChannelAddress::regular(1)?.into(),
        };
        let step = |direction| Command::Step {
            direction,
            count: StepCount::ONE,
        };
        let clear = Command::ClearMemoryChannel {
            address: MemoryChannelAddress::regular(1)?,
        };
        let reset = Command::Reset {
            kind: ResetKind::Vfo,
        };
        let raw = Command::Raw {
            line: CatLine::new("FQ 0,0145190000")?,
        };
        let set_tnc_mode = |mode| Command::SetTncMode {
            mode,
            data_band: band,
        };
        // After no answer, `?`, `N`, and an answer that names another value.
        for (command, expected) in [
            // Right after a transmission, the radio would send packets on a wrong
            // frequency.
            (Command::EnterKiss { data_band: band }, [false; 4]),
            (set_tnc_mode(SelectableTncMode::Aprs), [false; 4]),
            (
                set_tnc_mode(SelectableTncMode::Off),
                [true, false, true, true],
            ),
            (Command::GetFrequency { band }, [true, true, false, false]),
            (set, [true, false, true, true]),
            (recall, [true, false, true, true]),
            (clear, [true, false, false, false]),
            (Command::Receive, [true, true, true, false]),
            (step(StepDirection::Up), [false; 4]),
            (step(StepDirection::Down), [false; 4]),
            (Command::Transmit, [false; 4]),
            (Command::PressBeaconKey, [false; 4]),
            (reset, [false; 4]),
            (raw, [false; 4]),
        ] {
            let again = |reply| command.is_sent_again_after(&reply);
            let is_sent_again = [
                command.may_be_repeated(),
                again(Response::Rejected),
                again(Response::NotAvailable),
                again(Response::ReceiveAck),
            ];
            assert_eq!(is_sent_again, expected, "{command:?}");
        }
        Ok(())
    }

    /// The radio stops answering when it gets one of them while someone turns the
    /// tuning dial.
    #[test]
    fn four_commands_need_a_band_at_rest() -> TestResult {
        let band = Band::A;
        let address = MemoryChannelAddress::regular(1)?;
        let channel = address.into();
        let set_tnc_mode = |mode| Command::SetTncMode {
            mode,
            data_band: band,
        };
        let attenuate = Command::SetAttenuator {
            band,
            enabled: false,
        };
        for (command, needs_it) in [
            (Command::Transmit, true),
            (set_tnc_mode(SelectableTncMode::Aprs), true),
            (attenuate, true),
            (Command::ClearMemoryChannel { address }, true),
            (Command::GetAttenuator { band }, false),
            (set_tnc_mode(SelectableTncMode::Off), false),
            (Command::EnterKiss { data_band: band }, false),
            (Command::GetTncMode, false),
            (Command::GetMemoryChannel { channel }, false),
            (Command::PressBeaconKey, false),
            (Command::Receive, false),
        ] {
            assert_eq!(command.needs_a_band_at_rest(), needs_it, "{command:?}");
        }
        for (line, needs_it) in [
            ("RA 1,1", true),
            ("ME 021,", true),
            ("RA 1", false),
            ("TN 0,1", false),
            ("TN", false),
            ("ME 021", false),
            ("DC 1,,", false),
            (
                "ME 021,0145500000,0000600000,0,0,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00,0",
                false,
            ),
        ] {
            let command = Command::Raw {
                line: CatLine::new(line)?,
            };
            assert_eq!(command.needs_a_band_at_rest(), needs_it, "{line}");
        }
        Ok(())
    }

    #[test]
    fn changes_wait_for_a_beacon() -> TestResult {
        let band = Band::A;
        let set_tnc_mode = |mode| Command::SetTncMode {
            mode,
            data_band: band,
        };
        let raw = Command::Raw {
            line: CatLine::new("FQ 0,0145190000")?,
        };
        let level = SquelchLevel::new(3)?;
        for (command, waits) in [
            (set_tnc_mode(SelectableTncMode::Off), true),
            (set_tnc_mode(SelectableTncMode::Aprs), true),
            (Command::EnterKiss { data_band: band }, true),
            (
                Command::SetBandDisplay {
                    display: BandDisplay::Single,
                },
                true,
            ),
            (Command::Transmit, true),
            (raw, true),
            (Command::GetTncMode, false),
            (Command::GetFrequency { band }, false),
            (Command::SetSquelch { band, level }, false),
            (Command::Receive, false),
            (Command::PressBeaconKey, false),
        ] {
            assert_eq!(command.waits_for_a_beacon(), waits, "{command:?}");
        }
        Ok(())
    }

    #[test]
    fn no_typed_reply_answers_a_reset() {
        let reset = Command::Reset {
            kind: ResetKind::Vfo,
        };
        assert!(reset.is_write());
        assert_eq!(reset.name(), CommandName::Sr);
        assert!(reset.correlates(&Response::Rejected));
        assert!(!reset.correlates(&Response::Other {
            mnemonic: "SR".into(),
            payload: "0".into()
        }));
    }

    #[test]
    fn volume_replies_correlate_by_band_and_data_connector_replies_by_command() -> TestResult {
        let level = VolumeLevel::new(100)?;
        for command in [
            Command::GetVolume { band: Band::A },
            Command::SetVolume {
                band: Band::A,
                level,
            },
        ] {
            assert!(command.correlates(&Response::Volume {
                band: Band::A,
                level
            }));
            assert!(!command.correlates(&Response::Volume {
                band: Band::B,
                level
            }));
        }
        let band = Response::from_bytes(b"EB 0")?;
        let rate = Response::from_bytes(b"ES 1")?;
        assert_eq!(band, Response::ExternalDataBand(Band::A));
        assert_eq!(rate, Response::ExternalDataRate(PacketDataRate::Bps9600));
        assert!(Command::GetExternalDataBand.correlates(&band));
        assert!(!Command::GetExternalDataBand.correlates(&rate));
        assert!(Command::GetExternalDataRate.correlates(&rate));
        assert!(!Command::GetExternalDataRate.correlates(&band));
        assert!(
            !Command::GetPacketDataRate.correlates(&rate),
            "the TNC and the DATA connector have separate speeds"
        );
        for command in [
            Command::SetExternalDataBand { band: Band::A },
            Command::SetExternalDataRate {
                rate: PacketDataRate::Bps1200,
            },
            Command::SetVolume {
                band: Band::B,
                level,
            },
        ] {
            assert!(command.is_write(), "{command:?}");
        }
        Ok(())
    }

    #[test]
    fn clock_replies_answer_both_clock_commands() -> TestResult {
        let clock = RealTimeClock::from_wire_str("260921003607")?;
        let set = Command::SetRealTimeClock { clock };
        assert!(set.is_write());
        assert!(!Command::RealTimeClock.is_write());
        for command in [Command::RealTimeClock, set] {
            assert!(command.correlates(&Response::RealTimeClock(clock)));
            assert!(command.correlates(&Response::RealTimeClockUnavailable));
        }
        Ok(())
    }

    #[test]
    fn replies_name_their_command() -> TestResult {
        for (line, mnemonic) in [
            ("ID TM-D750", "ID"),
            ("PS 1", "PS"),
            ("RT ------------", "RT"),
            ("AG 0,001", "AG"),
            ("EB 1", "EB"),
            ("ES 0", "ES"),
            ("TX 1", "TX"),
            ("XX 1", "XX"),
            ("?", "?"),
            ("N", "N"),
        ] {
            assert_eq!(Response::from_bytes(line.as_bytes())?.mnemonic(), mnemonic);
        }
        Ok(())
    }
}
