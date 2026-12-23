//! The CAT commands: the texts with which a computer controls the radio.
//!
//! A program uses the methods of [`Radio`](crate::radio::Radio), which send the
//! commands and check the answers. This module only makes the text of a
//! [`Command`] and reads that of a [`Response`], for tools that work with
//! recorded traffic:
//!
//! ```rust
//! use kenwood_thd75::protocol::{Command, Response, parse, serialize};
//! use kenwood_thd75::types::{Band, SquelchLevel};
//!
//! let command = Command::SetSquelch {
//!     band: Band::A,
//!     level: SquelchLevel::new(3)?,
//! };
//! assert_eq!(serialize(&command), b"SQ 0,3\r");
//!
//! let Response::Frequency { frequency, .. } = parse(b"FQ 0,0145230000")? else {
//!     return Err("not a frequency".into());
//! };
//! assert_eq!(frequency.as_hz(), 145_230_000);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! [`Codec`] cuts the received bytes into answers. [`programming`] has the
//! other language of the radio, with which programs read and write its memory.
//!
//! # Form
//!
//! A command is two letters, then a space and values with commas between them
//! if it has any, and a carriage return. A band is 0 for A and 1 for B. The
//! radio answers with the same letters and the values: `SQ 0` gives `SQ 0,3`,
//! and `SQ 0,5` gives `SQ 0,5` when it is done.
//!
//! There are two other answers: `?` if the radio refuses the command, and `N`
//! if it cannot do it in its present state.
//!
//! # Commands
//!
//! | Command | What | Read | Set | Values |
//! |---|---|---|---|---|
//! | `AE` | serial number and model code | `AE` | | [`SerialInformation`] |
//! | `AG` | volume, with three digits | `AG` | `AG 015` | [`AfGainLevel`] |
//! | `AI` | reports of changes, without a question | `AI` | `AI 1` | 0 off, 1 on |
//! | `AS` | speed of packet data | `AS` | `AS 0` | [`PacketDataRate`] |
//! | `BC` | operation band | `BC` | `BC 0` | [`Band`] |
//! | `BE` | transmits an APRS beacon | | `BE` | |
//! | `BL` | charge of the battery | `BL` | | [`BatteryLevel`](crate::types::BatteryLevel) |
//! | `BS` | antenna for medium and short wave | `BS` | `BS 0` | [`AntennaInput`] |
//! | `BT` | Bluetooth | `BT` | `BT 1` | 0 off, 1 on |
//! | `BY` | squelch open | `BY 0` | | 0 no, 1 yes |
//! | `CS` | own APRS callsign | `CS` | `CS N0CALL-9` | [`AprsCallsign`] |
//! | `DC` | one of six own D-STAR callsigns, with its memo | `DC 1` | `DC 1,N0CALL  ,D75A` | [`DstarSlot`], [`DstarCallsign`], [`DstarMemo`] |
//! | `DL` | one or both bands on the display | `DL` | `DL 0` | [`BandMode`] |
//! | `DS` | own D-STAR callsign in use | `DS` | `DS 1` | [`DstarSlot`] |
//! | `DW` | goes one step down | | `DW` | |
//! | `FO` | frequency with all settings | `FO 0` | | [`CatChannelRecord`] |
//! | `FQ` | frequency | `FQ 0` | `FQ 0,0145230000` | [`Frequency`] |
//! | `FR` | FM broadcast receiver | `FR` | | 0 off, 1 on |
//! | `FS` | step of fine tuning | `FS` | | [`FineStep`] |
//! | `FT` | fine tuning | `FT` | `FT 1` | 0 off, 1 on |
//! | `FV` | firmware version | `FV` | | [`FirmwareIdentity`] |
//! | `GM` | transceiver or GPS receiver | `GM` | | [`GpsRadioMode`] |
//! | `GP` | GPS receiver and its output | `GP` | `GP 1,0` | [`GpsSettings`] |
//! | `GS` | sentences of the GPS output | `GS` | `GS 1,0,0,0,1,0` | [`NmeaSentences`] |
//! | `GW` | DV Gateway mode | `GW` | | [`DvGatewayMode`] |
//! | `ID` | model | `ID` | | [`RadioModel`] |
//! | `IO` | signal for the computer over USB | `IO` | `IO 0` | [`UsbAudioOutput`] |
//! | `LC` | light of the display | `LC` | `LC 2` | [`BacklightControl`] |
//! | `MD` | mode | `MD 0` | `MD 0,1` | [`OperatingMode`] |
//! | `ME` | a channel | `ME 021` | | [`CatMemoryChannelRecord`] |
//! | `MR` | recalled channel | `MR 0` | `MR 0,021` | [`CurrentMemorySelector`], [`MemoryChannelAddress`] |
//! | `MS` | position that the radio sends | `MS` | `MS 0` | [`MyPositionSelection`] |
//! | `PC` | transmit power | `PC 0` | `PC 0,1` | [`PowerLevel`] |
//! | `PS` | power | `PS` | | 0 off, 1 on |
//! | `PT` | when the radio sends beacons | `PT` | `PT 0` | [`BeaconMode`] |
//! | `RA` | attenuator | `RA 0` | `RA 0,1` | 0 off, 1 on |
//! | `RT` | clock | `RT` | | [`RadioClock`] |
//! | `RX` | ends a transmission | | `RX` | |
//! | `SD` | microSD card in the radio | `SD` | | 0 no, 1 yes |
//! | `SF` | tuning step | `SF 0` | `SF 0,A` | [`StepSize`] |
//! | `SH` | width of a receive filter | `SH 0` | `SH 0,2` | [`FilterMode`], [`FilterWidthIndex`] |
//! | `SM` | strength of the signal | `SM 0` | | [`SMeterReading`] |
//! | `SQ` | squelch | `SQ 0` | `SQ 0,3` | [`SquelchLevel`] |
//! | `TN` | mode and band of the TNC | `TN` | `TN 2,0` | [`TncMode`], [`TncDataBand`] |
//! | `TX` | transmits | | `TX` | |
//! | `TY` | region and hardware variant | `TY` | | [`RadioType`] |
//! | `UP` | goes one step up | | `UP` | |
//! | `VD` | delay of VOX | `VD` | `VD 1` | [`VoxDelay`] |
//! | `VG` | sensitivity of VOX | `VG` | `VG 4` | [`VoxGain`] |
//! | `VM` | VFO, memory, call or D-STAR repeater | `VM 0` | `VM 0,1` | [`TuningMode`] |
//! | `VX` | VOX | `VX` | `VX 1` | 0 off, 1 on |
//!
//! The patched firmware `1.03.AZM` uses `GM` and `GW` for other things, so
//! their values cannot be read there.
//!
//! These commands are left out:
//!
//! - `0M PROGRAM` switches to [`programming`] mode.
//! - `0G` and `0E` enter and leave the service mode of the factory.
//! - `US` writes something of unknown meaning.
//! - `SR` with 0, 1 or 2 sets how a scan resumes: time, carrier or seek. This
//!   is unverified; a published list of the commands calls it a reset. The
//!   library writes Menus 130 and 131 instead.

use crate::error::ProtocolError;
use crate::types::{
    AfGainLevel, AntennaInput, AprsCallsign, BacklightControl, Band, BandMode, BeaconMode,
    CatChannelRecord, CatMemoryChannelRecord, CurrentMemorySelector, DstarCallsign, DstarMemo,
    DstarSlot, DvGatewayMode, FilterMode, FilterWidthIndex, FineStep, FirmwareIdentity, Frequency,
    GpsRadioMode, GpsSettings, MemoryChannelAddress, MemoryReadOffset, MyPositionSelection,
    NmeaSentence, NmeaSentences, OperatingMode, PacketDataRate, PowerLevel, RadioClock, RadioModel,
    RadioType, ReadLen, SMeterReading, SerialInformation, SquelchLevel, StepSize, TncDataBand,
    TncMode, TuningMode, UsbAudioOutput, VoxDelay, VoxGain,
};

pub use codec::Codec;
pub use frequency::VfoFrequencyChange;

mod aprs;
mod bluetooth;
pub mod codec;
mod control;
mod core;
mod dstar;
mod fields;
pub(crate) mod frequency;
mod gps;
mod memory;
pub mod memread;
pub mod programming;
mod scan;
mod sd;
mod tone;
mod user;
mod vfo;

/// A CAT command with its values.
///
/// [`serialize`] makes its text. To send a command, use the methods of
/// [`Radio`](crate::radio::Radio), which check the state of the radio before it
/// and the answer after it.
#[derive(Debug, Clone)]
pub enum Command {
    // Frequency, power and band
    /// Reads the frequency of a band, in every tuning mode: `FQ band`.
    GetFrequency {
        /// The band.
        band: Band,
    },
    /// Sets the frequency of a VFO: `FQ band,frequency`, with ten digits.
    ///
    /// [`Radio::direct_tune`](crate::radio::Radio::direct_tune) makes this command
    /// after it has read the settings of the VFO.
    #[non_exhaustive]
    SetFrequency {
        /// The band and the new frequency.
        change: VfoFrequencyChange,
    },
    /// Reads the frequency of a band with its tones, offset and steps, in every
    /// tuning mode: `FO band`.
    GetFrequencyFull {
        /// The band.
        band: Band,
    },
    /// Reads the firmware version: `FV`.
    GetFirmwareVersion,
    /// Reads whether the radio is on: `PS`.
    GetPowerStatus,
    /// Reads the model: `ID`.
    GetRadioId,
    /// Reads the transmit power of a band: `PC band`.
    GetPowerLevel {
        /// The band.
        band: Band,
    },
    /// Sets the transmit power of a band: `PC band,level`.
    SetPowerLevel {
        /// The band.
        band: Band,
        /// The power.
        level: PowerLevel,
    },
    /// Reads the operation band, on which the keys and the commands `UP`, `DW` and
    /// `TX` act: `BC`.
    GetBand,
    /// Sets the operation band: `BC band`.
    SetBand {
        /// The band.
        band: Band,
    },
    /// Reads whether a band is in VFO, memory, call or D-STAR repeater mode:
    /// `VM band`.
    GetTuningMode {
        /// The band.
        band: Band,
    },
    /// Puts a band into VFO, memory, call or D-STAR repeater mode: `VM band,mode`.
    ///
    /// [`Radio::tune_channel`](crate::radio::Radio::tune_channel) recalls a channel
    /// in any mode, [`Radio::direct_tune`](crate::radio::Radio::direct_tune) sets a
    /// frequency.
    SetTuningMode {
        /// The band.
        band: Band,
        /// The mode.
        mode: TuningMode,
    },
    /// Reads whether the FM broadcast receiver is on: `FR`.
    GetFmRadio,

    // Receiver
    /// Reads the volume, which both bands share: `AG`. The radio refuses `AG band`.
    GetAfGain,
    /// Sets the volume, with three digits: `AG 015`.
    SetAfGain {
        /// The volume, 0 to 200.
        level: AfGainLevel,
    },
    /// Reads the squelch of a band: `SQ band`.
    GetSquelch {
        /// The band.
        band: Band,
    },
    /// Sets the squelch of a band: `SQ band,level`.
    SetSquelch {
        /// The band.
        band: Band,
        /// The squelch, 0 to 6.
        level: SquelchLevel,
    },
    /// Reads the strength of the signal on a band: `SM band`.
    GetSmeter {
        /// The band.
        band: Band,
    },
    /// Reads the mode of a band: `MD band`.
    GetOperatingMode {
        /// The band.
        band: Band,
    },
    /// Sets the mode of a band, which must be in VFO mode: `MD band,mode`.
    SetOperatingMode {
        /// The band.
        band: Band,
        /// The mode.
        mode: OperatingMode,
    },
    /// Reads the step of fine tuning: `FS`, without a band.
    GetFineStep,
    /// Reads whether fine tuning is on: `FT`, without a band.
    GetFineTune,
    /// Switches fine tuning on or off: `FT 1`. It works on Band B in LSB, USB, CW
    /// and AM.
    SetFineTune {
        /// Whether it is to be on.
        enabled: bool,
    },
    /// Reads the width of a receive filter: `SH filter`, with 0 for SSB (Menu 120),
    /// 1 for CW (Menu 121) and 2 for AM (Menu 122).
    GetFilterWidth {
        /// The filter.
        mode: FilterMode,
    },
    /// Sets the width of a receive filter: `SH filter,width`.
    SetFilterWidth {
        /// The filter and its width.
        width: FilterWidthIndex,
    },
    /// Goes one step up on the operation band: `UP`, without a band. In memory mode
    /// this is the next channel.
    FrequencyUp,
    /// Goes one step down on the operation band: `DW`, without a band.
    FrequencyDown,
    /// Reads whether the attenuator of a band is on: `RA band`.
    GetAttenuator {
        /// The band.
        band: Band,
    },
    /// Switches the attenuator of a band on or off: `RA band,1`.
    SetAttenuator {
        /// The band.
        band: Band,
        /// Whether it is to be on.
        enabled: bool,
    },

    // The radio as a whole
    /// Reads whether the radio reports changes by itself: `AI`.
    GetAutoInfo,
    /// Switches the reports of changes on or off: `AI 1`. The answer is `AI 1` or
    /// only `AI`.
    SetAutoInfo {
        /// Whether they are to be on.
        enabled: bool,
    },
    /// Reads whether the squelch of a band is open: `BY band`.
    GetBusy {
        /// The band.
        band: Band,
    },
    /// Reads whether the radio shows one or both bands: `DL`.
    GetBandMode,
    /// Shows one or both bands: `DL mode`.
    SetBandMode {
        /// One or both.
        mode: BandMode,
    },
    /// Ends a transmission: `RX`.
    Receive,
    /// **Transmits** on the operation band: `TX`.
    ///
    /// The radio goes on until [`Receive`](Self::Receive) or its time-out timer
    /// (Menu 111) ends it. Make sure that you may transmit there.
    Transmit,
    /// Reads when the display is lit: `LC`.
    GetBacklightControl,
    /// Sets when the display is lit: `LC mode`.
    SetBacklightControl {
        /// When it is lit.
        mode: BacklightControl,
    },
    /// Reads which signal goes to the computer over USB: `IO`.
    GetUsbAudioOutput,
    /// Sets which signal goes to the computer over USB: `IO output`.
    SetUsbAudioOutput {
        /// The signal.
        output: UsbAudioOutput,
    },
    /// Reads the charge of the battery: `BL`.
    GetBatteryLevel,
    /// Reads the delay of VOX: `VD`. While VOX is off, the radio answers `N`.
    GetVoxDelay,
    /// Sets the delay of VOX: `VD delay`. While VOX is off, the radio answers `N`;
    /// switch it on first with [`SetVox`](Self::SetVox).
    SetVoxDelay {
        /// The delay, one of seven.
        delay: VoxDelay,
    },
    /// Reads the sensitivity of VOX: `VG`. While VOX is off, the radio answers `N`.
    GetVoxGain,
    /// Sets the sensitivity of VOX: `VG gain`. While VOX is off, the radio answers
    /// `N`; switch it on first with [`SetVox`](Self::SetVox).
    SetVoxGain {
        /// The sensitivity, 0 to 9.
        gain: VoxGain,
    },
    /// Reads whether VOX is on: `VX`.
    GetVox,
    /// Switches VOX on or off: `VX 1`.
    SetVox {
        /// Whether it is to be on.
        enabled: bool,
    },

    // Channels
    /// Reads which channel a band has recalled: `MR band`. The answer does not name
    /// the band.
    GetCurrentChannel {
        /// The band.
        band: Band,
    },
    /// Reads a channel: `ME channel`, with three characters such as `007` or `L00`.
    GetMemoryChannel {
        /// The channel.
        selector: MemoryChannelAddress,
    },
    /// Recalls a channel on a band, which must be in memory mode:
    /// `MR band,channel`.
    ///
    /// [`Radio::tune_channel`](crate::radio::Radio::tune_channel) also changes the
    /// mode.
    RecallMemoryChannel {
        /// The band.
        band: Band,
        /// The channel.
        selector: MemoryChannelAddress,
    },

    // TNC, D-STAR callsigns and clock
    /// Reads the mode and the band of the TNC: `TN`. The radio refuses `TN band`.
    GetTncMode,
    /// Sets the mode and the band of the TNC: `TN mode,band`.
    SetTncMode {
        /// The mode.
        mode: TncMode,
        /// The band.
        data_band: TncDataBand,
    },
    /// Reads one of the six own callsigns for D-STAR (Menu 610): `DC slot`. To
    /// `DC 0` the radio answers `N`.
    GetDstarCallsign {
        /// The slot, 1 to 6.
        slot: DstarSlot,
    },
    /// Sets one of the six own callsigns for D-STAR (Menu 610):
    /// `DC slot,callsign,memo`, filled up with spaces to 8 and 4 characters. An
    /// empty callsign with an empty memo erases the slot.
    SetDstarCallsign {
        /// The slot, 1 to 6.
        slot: DstarSlot,
        /// The callsign.
        callsign: DstarCallsign,
        /// Its memo.
        memo: DstarMemo,
    },
    /// Reads the clock: `RT`. The radio refuses `RT band`.
    GetRealTimeClock,

    // Tuning step and antenna
    /// Reads the tuning step of a band: `SF band`.
    GetStepSize {
        /// The band.
        band: Band,
    },
    /// Sets the tuning step of a band: `SF band,step`, with a digit from `0` to
    /// `B`.
    SetStepSize {
        /// The band.
        band: Band,
        /// The step.
        step: StepSize,
    },
    /// Reads the antenna for medium and short wave: `BS`.
    GetAntennaInput,
    /// Sets the antenna for medium and short wave: `BS input`.
    SetAntennaInput {
        /// The antenna.
        input: AntennaInput,
    },

    // APRS and serial number
    /// Reads the speed of packet data: `AS`.
    GetPacketDataRate,
    /// Sets the speed of packet data: `AS rate`.
    SetPacketDataRate {
        /// The speed.
        data_rate: PacketDataRate,
    },
    /// Reads the serial number and the model code: `AE`.
    GetSerialInfo,
    /// Reads when the radio sends beacons: `PT`.
    GetBeaconMode,
    /// Sets when the radio sends beacons: `PT mode`. In all modes but manual it
    /// then **transmits** by itself.
    SetBeaconMode {
        /// When it sends them.
        mode: BeaconMode,
    },
    /// Reads which position the radio sends: `MS`.
    GetMyPositionSelection,
    /// Sets which position the radio sends: `MS position`.
    SetMyPositionSelection {
        /// 0 for GPS, 1 to 5 for a stored position.
        selection: MyPositionSelection,
    },
    /// Reads the own APRS callsign: `CS`.
    GetAprsCallsign,
    /// Sets the own APRS callsign: `CS callsign`.
    SetAprsCallsign {
        /// The callsign, with or without an SSID.
        callsign: AprsCallsign,
    },
    /// **Transmits** an APRS beacon: `BE`. While its TNC is not ready, the radio
    /// answers `N`.
    TransmitAprsBeacon,

    // D-STAR
    /// Reads which own callsign for D-STAR the radio transmits: `DS`.
    GetDstarSlot,
    /// Sets which own callsign for D-STAR the radio transmits: `DS slot`.
    SetDstarSlot {
        /// The slot, 1 to 6.
        slot: DstarSlot,
    },
    /// Reads the DV Gateway mode: `GW`.
    GetGateway,

    // GPS
    /// Reads whether the GPS receiver and its output are on: `GP`.
    GetGpsSettings,
    /// Switches the GPS receiver and its output on or off: `GP receiver,output`.
    SetGpsSettings {
        /// Both.
        settings: GpsSettings,
    },
    /// Reads whether the radio is a transceiver or a GPS receiver: `GM`.
    ///
    /// The library has no command to set it: `GM 1` restarts the radio as a GPS
    /// receiver, which answers no command.
    GetGpsMode,
    /// Reads which sentences the GPS output has: `GS`.
    GetGpsSentences,
    /// Sets which sentences the GPS output has: `GS gga,gll,gsa,gsv,rmc,vtg`, each
    /// 0 or 1.
    SetGpsSentences {
        /// The sentences, at least one.
        sentences: NmeaSentences,
    },

    // Bluetooth
    /// Reads whether Bluetooth is on: `BT`.
    GetBluetooth,
    /// Switches Bluetooth on or off: `BT 1`.
    SetBluetooth {
        /// Whether it is to be on.
        enabled: bool,
    },

    // microSD card
    /// Reads whether a microSD card is in the radio: `SD`.
    GetSdCard,

    // Patched firmware
    /// Reads the memory of a radio with a patched firmware: `GM offset,length`. See
    /// [`memread`].
    ReadMemory {
        /// The first byte, counted from the start of the memory.
        offset: MemoryReadOffset,
        /// Number of bytes, 1 to 256.
        len: ReadLen,
    },

    // Region
    /// Reads the region and the hardware variant: `TY`.
    GetRadioType,
}

/// An answer of the radio, as [`parse`] reads it.
///
/// After `AI 1` the radio also sends these without a question, when something
/// changes on it.
#[derive(Debug, Clone)]
pub enum Response {
    // Frequency, power and band
    /// The frequency of a band: `FQ 0,0145230000`.
    Frequency {
        /// The band.
        band: Band,
        /// The receive frequency.
        frequency: Frequency,
    },
    /// The frequency of a band with all its settings: `FO` and 21 values.
    FrequencyFull {
        /// The band.
        band: Band,
        /// The settings.
        channel: CatChannelRecord,
    },
    /// The firmware version: `FV 1.03`.
    FirmwareVersion {
        /// The version.
        version: FirmwareIdentity,
    },
    /// Whether the radio is on: `PS 1`.
    PowerStatus {
        /// Whether it is on.
        on: bool,
    },
    /// The model: `ID TH-D75`.
    RadioId {
        /// The model.
        model: RadioModel,
    },
    /// The transmit power of a band: `PC 0,1`.
    PowerLevel {
        /// The band.
        band: Band,
        /// The power.
        level: PowerLevel,
    },
    /// The operation band: `BC 0`.
    Band {
        /// The band.
        band: Band,
    },
    /// Whether a band is in VFO, memory, call or D-STAR repeater mode: `VM 0,1`.
    TuningMode {
        /// The band.
        band: Band,
        /// The mode.
        mode: TuningMode,
    },
    /// Whether the FM broadcast receiver is on: `FR 0`.
    FmRadio {
        /// Whether it is on.
        enabled: bool,
    },

    // Receiver
    /// The volume of both bands: `AG 015`.
    AfGain {
        /// The volume, 0 to 200.
        level: AfGainLevel,
    },
    /// The squelch of a band: `SQ 0,3`.
    Squelch {
        /// The band.
        band: Band,
        /// The squelch, 0 to 6.
        level: SquelchLevel,
    },
    /// The strength of the signal on a band: `SM 0,5`.
    Smeter {
        /// The band.
        band: Band,
        /// The strength, 0 to 5.
        level: SMeterReading,
    },
    /// The mode of a band: `MD 0,1`.
    OperatingMode {
        /// The band.
        band: Band,
        /// The mode.
        mode: OperatingMode,
    },
    /// The step of fine tuning: `FS 0`.
    FineStep {
        /// The step.
        step: FineStep,
    },
    /// Whether fine tuning is on: `FT 0`.
    FineTune {
        /// Whether it is on.
        enabled: bool,
    },
    /// The width of a receive filter: `SH 0,1`.
    FilterWidth {
        /// The filter and its width.
        width: FilterWidthIndex,
    },
    /// Whether the attenuator of a band is on: `RA 0,1`.
    Attenuator {
        /// The band.
        band: Band,
        /// Whether it is on.
        enabled: bool,
    },

    // The radio as a whole
    /// Whether the radio reports changes by itself: `AI 1`.
    AutoInfo {
        /// Whether it does.
        enabled: bool,
    },
    /// `AI` without a value: some firmware answers a set so. It does not say
    /// whether the reports are on.
    AutoInfoAck,
    /// Whether the squelch of a band is open: `BY 0,1`.
    Busy {
        /// The band.
        band: Band,
        /// Whether it is open.
        busy: bool,
    },
    /// Whether the radio shows one or both bands: `DL 0`.
    BandMode {
        /// One or both.
        mode: BandMode,
    },
    /// The radio went one step down: `DW`.
    FrequencyDownAck,
    /// The radio went one step up: `UP`.
    FrequencyUpAck,
    /// The radio receives: `RX`.
    ReceiveAck,
    /// The radio transmits: `TX`.
    TransmitAck,
    /// When the display is lit: `LC 2`.
    BacklightControl {
        /// When it is lit.
        mode: BacklightControl,
    },
    /// The signal that goes to the computer over USB: `IO 0`.
    UsbAudioOutput {
        /// The signal.
        output: UsbAudioOutput,
    },
    /// The charge of the battery: `BL 3`. As a report it can have a band before it,
    /// `BL 0,3`.
    BatteryLevel {
        /// The charge.
        level: crate::types::BatteryLevel,
    },
    /// The delay of VOX: `VD 1`.
    VoxDelay {
        /// The delay.
        delay: VoxDelay,
    },
    /// The sensitivity of VOX: `VG 4`.
    VoxGain {
        /// The sensitivity, 0 to 9.
        gain: VoxGain,
    },
    /// Whether VOX is on: `VX 0`.
    Vox {
        /// Whether it is on.
        enabled: bool,
    },

    // Channels
    /// A channel: `ME` and 23 values.
    MemoryChannel {
        /// The channel.
        selector: MemoryChannelAddress,
        /// Its settings.
        record: CatMemoryChannelRecord,
    },
    /// A band has recalled a channel: `MR 0,021`.
    MemoryRecallAck {
        /// The band.
        band: Band,
        /// The channel.
        selector: MemoryChannelAddress,
    },
    /// The channel that a band has recalled: `MR 021`, `MR L00` or `MR Pri`. The
    /// answer does not name the band.
    CurrentChannel {
        /// The channel.
        selector: CurrentMemorySelector,
    },

    // TNC, D-STAR callsigns and clock
    /// The mode and the band of the TNC: `TN 0,0`.
    TncMode {
        /// The mode.
        mode: TncMode,
        /// The band.
        data_band: TncDataBand,
    },
    /// One of the six own callsigns for D-STAR: `DC 1,N0CALL  ,D75A`, or `DC 3,,`
    /// if there is none.
    DstarCallsign {
        /// The slot, 1 to 6.
        slot: DstarSlot,
        /// The callsign, without the spaces at its end.
        callsign: DstarCallsign,
        /// Its memo, without the spaces at its end.
        memo: DstarMemo,
    },
    /// The clock: `RT 240104095700` for 2024-01-04 09:57:00, or `RT ------------`
    /// if it is not set.
    RealTimeClock {
        /// Date and time, or that there are none.
        clock: RadioClock,
    },

    // Tuning step and antenna
    /// The tuning step of a band: `SF 0,0`, with a digit from `0` to `B`.
    StepSize {
        /// The band.
        band: Band,
        /// The step.
        step: StepSize,
    },
    /// The antenna for medium and short wave: `BS 1`.
    AntennaInput {
        /// The antenna.
        input: AntennaInput,
    },

    // APRS and serial number
    /// The speed of packet data: `AS 0`.
    PacketDataRate {
        /// The speed.
        data_rate: PacketDataRate,
    },
    /// The serial number and the model code: `AE SYN00001,K01`.
    SerialInformation(SerialInformation),
    /// When the radio sends beacons: `PT 0`.
    BeaconMode {
        /// When it sends them.
        mode: BeaconMode,
    },
    /// The position that the radio sends: `MS 0`.
    MyPositionSelection {
        /// 0 for GPS, 1 to 5 for a stored position.
        selection: MyPositionSelection,
    },
    /// The own APRS callsign: `CS N0CALL-9`, or `CS` if there is none.
    AprsCallsign {
        /// The callsign, or `None` if there is none.
        callsign: Option<AprsCallsign>,
    },
    /// The radio sends an APRS beacon: `BE`.
    AprsBeaconTransmitAck,

    // D-STAR
    /// The own callsign for D-STAR that the radio transmits: `DS 1`.
    DstarSlot {
        /// The slot, 1 to 6.
        slot: DstarSlot,
    },
    /// The DV Gateway mode: `GW 0`.
    Gateway {
        /// The mode.
        value: DvGatewayMode,
    },

    // GPS
    /// Whether the GPS receiver and its output are on: `GP 1,0`.
    GpsSettings {
        /// Both.
        settings: GpsSettings,
    },
    /// Whether the radio is a transceiver, `GM 0`, or a GPS receiver, `GM 1`.
    GpsMode {
        /// Which of the two.
        mode: GpsRadioMode,
    },
    /// The sentences of the GPS output: `GS 1,0,0,0,1,0` for GGA, GLL, GSA, GSV,
    /// RMC and VTG.
    GpsSentences {
        /// The sentences, at least one.
        sentences: NmeaSentences,
    },

    // Bluetooth
    /// Whether Bluetooth is on: `BT 1`.
    Bluetooth {
        /// Whether it is on.
        enabled: bool,
    },

    // microSD card
    /// Whether a microSD card is in the radio: `SD 1`.
    SdCard {
        /// Whether there is one.
        present: bool,
    },

    // Patched firmware
    /// Bytes from the memory of a radio with a patched firmware. See [`memread`].
    MemoryData {
        /// The first byte, as the radio repeats it. Compare it with the question to
        /// notice a late answer.
        offset: MemoryReadOffset,
        /// The bytes.
        bytes: memread::MemoryReadData,
    },

    // Region
    /// The region and the hardware variant: `TY K,2`.
    RadioType(RadioType),

    // Refusals
    /// `?`: the radio refuses the command.
    Error,
    /// `N`: the radio cannot do this in its present state.
    NotAvailableInCurrentMode,
}

/// The two letters of a command, such as `FQ`.
#[must_use]
pub const fn command_name(cmd: &Command) -> &'static str {
    match cmd {
        Command::GetFrequency { .. } | Command::SetFrequency { .. } => "FQ",
        Command::GetFrequencyFull { .. } => "FO",
        Command::GetFirmwareVersion => "FV",
        Command::GetPowerStatus => "PS",
        Command::GetRadioId => "ID",
        Command::GetPowerLevel { .. } | Command::SetPowerLevel { .. } => "PC",
        Command::GetBand | Command::SetBand { .. } => "BC",
        Command::GetTuningMode { .. } | Command::SetTuningMode { .. } => "VM",
        Command::GetFmRadio => "FR",
        Command::GetAfGain | Command::SetAfGain { .. } => "AG",
        Command::GetSquelch { .. } | Command::SetSquelch { .. } => "SQ",
        Command::GetSmeter { .. } => "SM",
        Command::GetOperatingMode { .. } | Command::SetOperatingMode { .. } => "MD",
        Command::GetFineStep => "FS",
        Command::GetFineTune | Command::SetFineTune { .. } => "FT",
        Command::GetFilterWidth { .. } | Command::SetFilterWidth { .. } => "SH",
        Command::FrequencyUp => "UP",
        Command::FrequencyDown => "DW",
        Command::GetAttenuator { .. } | Command::SetAttenuator { .. } => "RA",
        Command::GetAutoInfo | Command::SetAutoInfo { .. } => "AI",
        Command::GetBusy { .. } => "BY",
        Command::GetBandMode | Command::SetBandMode { .. } => "DL",
        Command::Receive => "RX",
        Command::Transmit => "TX",
        Command::GetBacklightControl | Command::SetBacklightControl { .. } => "LC",
        Command::GetUsbAudioOutput | Command::SetUsbAudioOutput { .. } => "IO",
        Command::GetBatteryLevel => "BL",
        Command::GetVoxDelay | Command::SetVoxDelay { .. } => "VD",
        Command::GetVoxGain | Command::SetVoxGain { .. } => "VG",
        Command::GetVox | Command::SetVox { .. } => "VX",
        Command::GetCurrentChannel { .. } | Command::RecallMemoryChannel { .. } => "MR",
        Command::GetMemoryChannel { .. } => "ME",
        Command::GetTncMode | Command::SetTncMode { .. } => "TN",
        Command::GetDstarCallsign { .. } | Command::SetDstarCallsign { .. } => "DC",
        Command::GetRealTimeClock => "RT",
        Command::GetStepSize { .. } | Command::SetStepSize { .. } => "SF",
        Command::GetAntennaInput | Command::SetAntennaInput { .. } => "BS",
        Command::GetPacketDataRate | Command::SetPacketDataRate { .. } => "AS",
        Command::GetSerialInfo => "AE",
        Command::GetBeaconMode | Command::SetBeaconMode { .. } => "PT",
        Command::GetMyPositionSelection | Command::SetMyPositionSelection { .. } => "MS",
        Command::GetAprsCallsign | Command::SetAprsCallsign { .. } => "CS",
        Command::TransmitAprsBeacon => "BE",
        Command::GetDstarSlot | Command::SetDstarSlot { .. } => "DS",
        Command::GetGateway => "GW",
        Command::GetGpsSettings | Command::SetGpsSettings { .. } => "GP",
        Command::GetGpsMode => "GM",
        Command::GetGpsSentences | Command::SetGpsSentences { .. } => "GS",
        Command::GetBluetooth | Command::SetBluetooth { .. } => "BT",
        Command::GetSdCard => "SD",
        Command::ReadMemory { .. } => memread::MEM_READ_MNEMONIC,
        Command::GetRadioType => "TY",
    }
}

/// The text of a command, with the carriage return at its end.
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "Dispatch table over every CAT Command variant: one match arm per command is the \
              clearest mapping of the Command enum to its wire format. Splitting by submodule \
              would hide the complete command inventory."
)]
pub fn serialize(cmd: &Command) -> Vec<u8> {
    let cmd_mnemonic = command_name(cmd);
    tracing::debug!(command = %cmd_mnemonic, "serializing command");

    let body = match cmd {
        // Frequency, power and band
        Command::GetFrequency { band } => {
            format!("FQ {}", u8::from(*band))
        }
        Command::SetFrequency { change } => {
            format!(
                "FQ {},{}",
                u8::from(change.band()),
                change.target().to_wire_string()
            )
        }
        Command::GetFrequencyFull { band } => {
            format!("FO {}", u8::from(*band))
        }
        Command::GetFirmwareVersion => "FV".to_owned(),
        Command::GetPowerStatus => "PS".to_owned(),
        Command::GetRadioId => "ID".to_owned(),
        Command::GetPowerLevel { band } => format!("PC {}", u8::from(*band)),
        Command::SetPowerLevel { band, level } => {
            format!("PC {},{}", u8::from(*band), u8::from(*level))
        }
        Command::GetBand => "BC".to_owned(),
        Command::SetBand { band } => format!("BC {}", u8::from(*band)),
        Command::GetTuningMode { band } => format!("VM {}", u8::from(*band)),
        Command::SetTuningMode { band, mode } => {
            format!("VM {},{}", u8::from(*band), u8::from(*mode))
        }
        Command::GetFmRadio => "FR".to_owned(),

        // Receiver
        Command::GetAfGain => "AG".to_owned(),
        Command::SetAfGain { level } => {
            // Three digits and no band: the radio refuses `AG band,level`.
            format!("AG {:03}", level.as_raw())
        }
        Command::GetSquelch { band } => format!("SQ {}", u8::from(*band)),
        Command::SetSquelch { band, level } => {
            format!("SQ {},{}", u8::from(*band), level.as_raw())
        }
        Command::GetSmeter { band } => format!("SM {}", u8::from(*band)),
        Command::GetOperatingMode { band } => format!("MD {}", u8::from(*band)),
        Command::SetOperatingMode { band, mode } => {
            format!("MD {},{}", u8::from(*band), u8::from(*mode))
        }
        Command::GetFineStep => "FS".to_owned(),
        Command::GetFineTune => "FT".to_owned(),
        Command::SetFineTune { enabled } => format!("FT {}", u8::from(*enabled)),
        Command::GetFilterWidth { mode } => format!("SH {}", u8::from(*mode)),
        Command::SetFilterWidth { width } => {
            format!("SH {},{}", u8::from(width.mode()), width.as_raw())
        }
        Command::FrequencyUp => "UP".to_owned(),
        Command::FrequencyDown => "DW".to_owned(),
        Command::GetAttenuator { band } => format!("RA {}", u8::from(*band)),
        Command::SetAttenuator { band, enabled } => {
            format!("RA {},{}", u8::from(*band), u8::from(*enabled))
        }

        // The radio as a whole
        Command::GetAutoInfo => "AI".to_owned(),
        Command::SetAutoInfo { enabled } => format!("AI {}", u8::from(*enabled)),
        Command::GetBusy { band } => format!("BY {}", u8::from(*band)),
        Command::GetBandMode => "DL".to_owned(),
        Command::SetBandMode { mode } => format!("DL {}", mode.as_raw()),
        Command::Receive => "RX".to_owned(),
        Command::Transmit => "TX".to_owned(),
        Command::GetBacklightControl => "LC".to_owned(),
        Command::SetBacklightControl { mode } => format!("LC {}", u8::from(*mode)),
        Command::GetUsbAudioOutput => "IO".to_owned(),
        Command::SetUsbAudioOutput { output } => format!("IO {}", u8::from(*output)),
        Command::GetBatteryLevel => "BL".to_owned(),
        Command::GetVoxDelay => "VD".to_owned(),
        Command::SetVoxDelay { delay } => format!("VD {}", delay.as_raw()),
        Command::GetVoxGain => "VG".to_owned(),
        Command::SetVoxGain { gain } => format!("VG {}", gain.as_raw()),
        Command::GetVox => "VX".to_owned(),
        Command::SetVox { enabled } => format!("VX {}", u8::from(*enabled)),

        // Channels
        Command::GetCurrentChannel { band } => {
            format!("MR {}", u8::from(*band))
        }
        Command::GetMemoryChannel { selector } => {
            format!("ME {selector}")
        }
        Command::RecallMemoryChannel { band, selector } => {
            format!("MR {},{selector}", u8::from(*band))
        }

        // TNC, D-STAR callsigns and clock
        Command::GetTncMode => "TN".to_owned(),
        Command::SetTncMode { mode, data_band } => {
            format!("TN {},{}", u8::from(*mode), u8::from(*data_band))
        }
        Command::GetDstarCallsign { slot } => format!("DC {}", slot.as_raw()),
        Command::SetDstarCallsign {
            slot,
            callsign,
            memo,
        } => format!(
            "DC {},{:<8},{:<4}",
            slot.as_raw(),
            callsign.as_str(),
            memo.as_str()
        ),
        Command::GetRealTimeClock => "RT".to_owned(),

        // Tuning step and antenna
        Command::GetStepSize { band } => format!("SF {}", u8::from(*band)),
        Command::SetStepSize { band, step } => {
            format!("SF {},{:X}", u8::from(*band), u8::from(*step))
        }
        Command::GetAntennaInput => "BS".to_owned(),
        Command::SetAntennaInput { input } => {
            format!("BS {}", input.as_raw())
        }

        // APRS and serial number
        Command::GetPacketDataRate => "AS".to_owned(),
        Command::SetPacketDataRate { data_rate } => format!("AS {}", u8::from(*data_rate)),
        Command::GetSerialInfo => "AE".to_owned(),
        Command::GetBeaconMode => "PT".to_owned(),
        Command::SetBeaconMode { mode } => format!("PT {}", u8::from(*mode)),
        Command::GetMyPositionSelection => "MS".to_owned(),
        Command::SetMyPositionSelection { selection } => {
            format!("MS {}", u8::from(*selection))
        }
        Command::GetAprsCallsign => "CS".to_owned(),
        Command::SetAprsCallsign { callsign } => format!("CS {callsign}"),
        Command::TransmitAprsBeacon => "BE".to_owned(),

        // D-STAR
        Command::GetDstarSlot => "DS".to_owned(),
        Command::SetDstarSlot { slot } => format!("DS {}", slot.as_raw()),
        Command::GetGateway => "GW".to_owned(),

        // GPS
        Command::GetGpsSettings => "GP".to_owned(),
        Command::SetGpsSettings { settings } => format!(
            "GP {},{}",
            u8::from(settings.enabled()),
            u8::from(settings.pc_output())
        ),
        Command::GetGpsMode => "GM".to_owned(),
        Command::GetGpsSentences => "GS".to_owned(),
        Command::SetGpsSentences { sentences } => format!(
            "GS {},{},{},{},{},{}",
            u8::from(sentences.contains(NmeaSentence::Gga)),
            u8::from(sentences.contains(NmeaSentence::Gll)),
            u8::from(sentences.contains(NmeaSentence::Gsa)),
            u8::from(sentences.contains(NmeaSentence::Gsv)),
            u8::from(sentences.contains(NmeaSentence::Rmc)),
            u8::from(sentences.contains(NmeaSentence::Vtg))
        ),

        // Bluetooth
        Command::GetBluetooth => "BT".to_owned(),
        Command::SetBluetooth { enabled } => format!("BT {}", u8::from(*enabled)),

        // microSD card
        Command::GetSdCard => "SD".to_owned(),

        // Patched firmware
        Command::ReadMemory { offset, len } => memread::serialize_read(*offset, *len),

        // Region
        Command::GetRadioType => "TY".to_owned(),
    };

    tracing::trace!(wire = %body, "serialized wire format");
    let mut bytes = body.into_bytes();
    bytes.push(b'\r');
    bytes
}

/// Reads an answer without its carriage return, as [`Codec::next_frame`]
/// returns it.
///
/// # Errors
///
/// [`ProtocolError::UnknownCommand`] if no command has these letters.
///
/// [`ProtocolError::MalformedFrame`] if the answer has a character that is not
/// printable ASCII, does not begin with two capital letters or digits, or has
/// no space between them and the values.
///
/// [`ProtocolError::FieldCount`] or [`ProtocolError::FieldParse`] if the values
/// do not fit the command.
///
/// [`ProtocolError::FrameTooLong`] above 64 KiB.
pub fn parse(frame: &[u8]) -> Result<Response, ProtocolError> {
    if frame.len() > Codec::MAX_BUFFERED_BYTES {
        return Err(ProtocolError::FrameTooLong {
            maximum: Codec::MAX_BUFFERED_BYTES,
            buffered: 0,
            incoming: frame.len(),
        });
    }

    if frame == b"?" {
        tracing::debug!(mnemonic = "?", "parsing error response");
        return Ok(Response::Error);
    }

    if frame == b"N" {
        tracing::debug!(mnemonic = "N", "parsing not-available response");
        return Ok(Response::NotAvailableInCurrentMode);
    }

    if frame.iter().any(|byte| !(b' '..=b'~').contains(byte)) {
        tracing::warn!(
            ?frame,
            "CAT frame contains a non-printable or non-ASCII byte"
        );
        return Err(ProtocolError::MalformedFrame(frame.to_vec()));
    }

    let frame_str = std::str::from_utf8(frame).map_err(|_| {
        tracing::warn!("failed to parse frame as UTF-8");
        ProtocolError::MalformedFrame(frame.to_vec())
    })?;

    if frame_str.len() < 2 {
        tracing::warn!(frame = %frame_str, "frame too short to contain mnemonic");
        return Err(ProtocolError::MalformedFrame(frame.to_vec()));
    }

    let Some(mnemonic) = frame_str.get(..2) else {
        tracing::warn!(frame = %frame_str, "frame mnemonic is not two ASCII bytes");
        return Err(ProtocolError::MalformedFrame(frame.to_vec()));
    };
    if !mnemonic
        .bytes()
        .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    {
        tracing::warn!(frame = %frame_str, "frame mnemonic contains an invalid byte");
        return Err(ProtocolError::MalformedFrame(frame.to_vec()));
    }
    tracing::debug!(mnemonic = %mnemonic, "parsing response");

    // One space stands before the values. Anything else is an error: a
    // damaged answer that is repaired here could become another valid one.
    let payload = match frame.get(2..) {
        Some([]) => "",
        Some([b' ', payload @ ..]) => std::str::from_utf8(payload)
            .map_err(|_| ProtocolError::MalformedFrame(frame.to_vec()))?,
        Some(_) | None => return Err(ProtocolError::MalformedFrame(frame.to_vec())),
    };

    // Each parser returns `None` for a command that is not its own.
    let result = core::parse_core(mnemonic, payload)
        .or_else(|| vfo::parse_vfo(mnemonic, payload))
        .or_else(|| control::parse_control(mnemonic, payload))
        .or_else(|| memory::parse_memory(mnemonic, payload))
        .or_else(|| tone::parse_tone(mnemonic, payload))
        .or_else(|| scan::parse_scan(mnemonic, payload))
        .or_else(|| aprs::parse_aprs(mnemonic, payload))
        .or_else(|| dstar::parse_dstar(mnemonic, payload))
        // Before GPS, which takes every `GM`. This parser returns `None` for
        // an answer that does not have the form of a memory read.
        .or_else(|| memread::parse_memread(mnemonic, payload))
        .or_else(|| gps::parse_gps(mnemonic, payload))
        .or_else(|| bluetooth::parse_bluetooth(mnemonic, payload))
        .or_else(|| sd::parse_sd(mnemonic, payload))
        .or_else(|| user::parse_user(mnemonic, payload));

    match result {
        Some(Ok(response)) => {
            tracing::debug!(mnemonic = %mnemonic, "response parsed successfully");
            Ok(response)
        }
        Some(Err(e)) => {
            tracing::warn!(mnemonic = %mnemonic, error = %e, "failed to parse response");
            Err(e)
        }
        None => {
            tracing::warn!(mnemonic = %mnemonic, "unknown command mnemonic");
            Err(ProtocolError::UnknownCommand(mnemonic.to_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn parse_error_response() -> TestResult {
        let r = parse(b"?")?;
        assert!(matches!(r, Response::Error));
        Ok(())
    }

    #[test]
    fn parse_unknown_command() {
        let r = parse(b"ZZ 123");
        assert!(matches!(r, Err(ProtocolError::UnknownCommand(_))));
    }

    #[test]
    fn parse_multibyte_utf8_frame_is_error_not_panic() {
        // `€` has three bytes, so the first two are no whole character.
        let r = parse("€X 1".as_bytes());
        assert!(r.is_err(), "non-ASCII mnemonic must be an error: {r:?}");
    }

    #[test]
    fn parse_mr_multibyte_payload_is_error_not_panic() {
        // `€` stands where the parser expects the number of the band.
        let r = parse("MR €,005".as_bytes());
        assert!(r.is_err(), "non-ASCII MR payload must be an error: {r:?}");
    }

    #[test]
    fn serialize_returns_cr_terminated() {
        let bytes = serialize(&Command::GetRadioId);
        assert!(bytes.ends_with(b"\r"));
    }

    #[test]
    fn serialize_get_radio_id() {
        let bytes = serialize(&Command::GetRadioId);
        assert_eq!(bytes, b"ID\r");
    }

    #[test]
    fn parse_ty_response() -> TestResult {
        let r = parse(b"TY K,2")?;
        let Response::RadioType(radio_type) = r else {
            return Err(format!("expected RadioType, got {r:?}").into());
        };
        assert_eq!(radio_type.region(), crate::types::RadioRegion::UnitedStates);
        assert_eq!(radio_type.hardware_variant().as_raw(), 2);
        Ok(())
    }

    #[test]
    fn serialize_get_radio_type() {
        let bytes = serialize(&Command::GetRadioType);
        assert_eq!(bytes, b"TY\r");
    }

    #[test]
    fn serialize_set_dstar_callsign() -> TestResult {
        let bytes = serialize(&Command::SetDstarCallsign {
            slot: DstarSlot::new(1)?,
            callsign: DstarCallsign::new("N0CALL")?,
            memo: DstarMemo::new("D75A")?,
        });
        assert_eq!(bytes, b"DC 1,N0CALL  ,D75A\r");
        Ok(())
    }

    #[test]
    fn serialize_set_antenna_input() {
        let bytes = serialize(&Command::SetAntennaInput {
            input: AntennaInput::InternalBar,
        });
        assert_eq!(bytes, b"BS 1\r");
    }

    #[test]
    fn serialize_set_tnc_mode() {
        let bytes = serialize(&Command::SetTncMode {
            mode: TncMode::Mmdvm,
            data_band: TncDataBand::A,
        });
        assert_eq!(bytes, b"TN 3,0\r");
    }

    #[test]
    fn all_mnemonics_recognized() -> TestResult {
        let mnemonics = [
            "AI", "AG", "BC", "BY", "DL", "DW", "ME", "MR", "PC", "RX", "SQ", "SH", "TX", "UP",
            "VM", "FQ", "FO", "PS", "FV", "ID", "CS", "TN", "BL", "GP", "GM", "SM", "RA", "BT",
            "FS", "FT", "MD", "SF", "VD", "VG", "VX", "IO", "BS", "LC", "GS", "MS", "PT", "AS",
            "DC", "DS", "RT", "FR", "GW", "SD", "AE", "BE", "TY",
        ];
        assert_eq!(mnemonics.len(), 51);
        for mnemonic in &mnemonics {
            let input = format!("{mnemonic} 0");
            let result = parse(input.as_bytes());
            if let Err(ProtocolError::UnknownCommand(_)) = result {
                return Err(format!("Mnemonic '{mnemonic}' not recognized by parser").into());
            }
            // Other errors are fine: `0` does not fit every command.
        }
        Ok(())
    }
}
