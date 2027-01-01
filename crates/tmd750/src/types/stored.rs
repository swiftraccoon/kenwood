//! What the memory holds for a channel: a record of 40 bytes
//! ([`StoredChannel`]), four bytes of flags ([`StoredChannelFlag`]) and a name
//! of 16 bytes ([`ChannelName`]).

use std::fmt;

use checked_newtype::{checked_integer_traits, forward_formats};

pub use name::{CHANNEL_NAME_SIZE, ChannelName};
pub use repeater::{ChannelRepeater, RepeaterRoute, StoredTone};

use crate::error::{SettingName, ValidationError};
use crate::types::{
    CatChannelRecord, CatMemoryChannelRecord, ChannelTransmit, CrossToneField,
    CurrentMemorySelector, DcsCode, DigitalCode, DigitalSquelch, DstarCallsign, Duplex, Frequency,
    MemoryChannelAddress, OperatingMode, ProgramScanIndex, SelectableMode, ShiftDirection,
    StepSize, ToneCode, ToneMode, TransmitSetting, UrCallsign,
};

mod name;
mod repeater;

/// How many bytes the record of a channel has.
pub const CHANNEL_RECORD_SIZE: usize = 40;
/// The record of an empty channel: fifteen bytes of `0xFF`, then `CQCQCQ`,
/// `DIRECT` and `DIRECT`, and the digital code 0. The command `ME` writes the
/// same when it clears a channel.
pub(crate) const EMPTY_CHANNEL_RECORD: [u8; CHANNEL_RECORD_SIZE] = *b"\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFFCQCQCQ\0\0DIRECT\0\0DIRECT\0\0\0";
/// The bit of byte 9 of a record that holds [`StoredChannel::narrow_fm`].
const NARROW_FM: u8 = 0x08;
/// How many bytes the flags of a channel have.
pub const FLAG_RECORD_SIZE: usize = 4;
/// How many channels a [`PhysicalChannel`] can be: 1,000 memory channels, 100
/// limits for Program Scan, the priority channel and the APRS channel.
pub const PHYSICAL_CHANNEL_COUNT: u16 = 1102;

/// Where a channel is in the tables of the memory, counted from 0.
///
/// | Place | Channel |
/// |---|---|
/// | 0 to 999 | the regular channels |
/// | 1000 to 1099 | the limits of the program scan, in pairs: `L00`, `U00`, `L01`, `U01`, … |
/// | 1100 | the channel of the priority scan |
/// | 1101 | the APRS channel |
///
/// The weather channels and the CALL channels come after these. They have types
/// of their own, [`WeatherChannel`](crate::types::WeatherChannel) and
/// [`CallChannel`](crate::memory::CallChannel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PhysicalChannel(u16);

checked_integer_traits!(PhysicalChannel, u16, index, ValidationError);

impl PhysicalChannel {
    /// The number of the first limit for Program Scan, `L00`.
    pub const FIRST_PROGRAM_SCAN: u16 = 1000;
    /// The priority channel.
    pub const PRIORITY: Self = Self(1100);
    /// The APRS channel.
    pub const APRS: Self = Self(1101);

    /// The channel with this number.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] from
    /// [`PHYSICAL_CHANNEL_COUNT`] on.
    pub const fn new(index: u16) -> Result<Self, ValidationError> {
        if index >= PHYSICAL_CHANNEL_COUNT {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::PhysicalChannel,
                value: index as u64,
                max: (PHYSICAL_CHANNEL_COUNT - 1) as u64,
            })
        } else {
            Ok(Self(index))
        }
    }

    /// The channel as the command `MR` names it.
    #[must_use]
    pub fn selector(self) -> CurrentMemorySelector {
        match self.0 {
            index @ 0..=999 => CurrentMemorySelector::Address(
                MemoryChannelAddress::regular(index)
                    .unwrap_or_else(|_| unreachable!("regular physical channel")),
            ),
            1100 => CurrentMemorySelector::Address(MemoryChannelAddress::Priority),
            1101 => CurrentMemorySelector::Aprs,
            index => {
                let pair = u8::try_from((index - Self::FIRST_PROGRAM_SCAN) / 2)
                    .unwrap_or_else(|_| unreachable!("physical program-scan pair fits a byte"));
                if (index - Self::FIRST_PROGRAM_SCAN) % 2 == 0 {
                    CurrentMemorySelector::Address(
                        MemoryChannelAddress::program_scan_lower(pair)
                            .unwrap_or_else(|_| unreachable!("physical program-scan lower index")),
                    )
                } else {
                    CurrentMemorySelector::Address(
                        MemoryChannelAddress::program_scan_upper(pair)
                            .unwrap_or_else(|_| unreachable!("physical program-scan upper index")),
                    )
                }
            }
        }
    }

    /// The number.
    #[must_use]
    pub const fn index(self) -> u16 {
        self.0
    }

    /// All of them, in order.
    pub fn all() -> impl Iterator<Item = Self> {
        (0..PHYSICAL_CHANNEL_COUNT).map(Self)
    }
}

impl From<MemoryChannelAddress> for PhysicalChannel {
    fn from(address: MemoryChannelAddress) -> Self {
        let limit = |pair: ProgramScanIndex| Self::FIRST_PROGRAM_SCAN + 2 * u16::from(pair.get());
        match address {
            MemoryChannelAddress::Regular(channel) => Self(channel.get()),
            MemoryChannelAddress::ProgramScanLower(pair) => Self(limit(pair)),
            MemoryChannelAddress::ProgramScanUpper(pair) => Self(limit(pair) + 1),
            MemoryChannelAddress::Priority => Self::PRIORITY,
        }
    }
}

impl fmt::Display for PhysicalChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.selector().fmt(formatter)
    }
}

/// A D-STAR callsign as the radio stores it in a channel, a repeater or an
/// entry of the callsign list: eight bytes, filled up with zeros.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredCallsign([u8; 8]);

impl StoredCallsign {
    /// `DIRECT`, which stands for no repeater. Empty channels and those that the
    /// command `ME` stores have it as RPT1 and RPT2.
    pub const DIRECT: Self = Self(*b"DIRECT\0\0");
    /// `CQCQCQ`, a call to everybody. Empty channels have it as URCALL.
    pub const CQCQCQ: Self = Self(*b"CQCQCQ\0\0");
    /// `U` after seven spaces: as URCALL, the command to a repeater to end its link
    /// to a reflector.
    pub const UNLINK: Self = Self(*b"       U");
    /// `E` after seven spaces: as URCALL, the command to a repeater to send back
    /// what it receives.
    pub const ECHO_TEST: Self = Self(*b"       E");
    /// `I` after seven spaces: as URCALL, the command to a repeater to say what it
    /// is linked to.
    pub const REFLECTOR_INFO: Self = Self(*b"       I");

    /// The callsign with these stored bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 8]) -> Self {
        Self(bytes)
    }

    /// The callsign with this text.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidCallsignText`] for a text with more than
    /// eight characters, or with one that is not printable ASCII.
    pub fn new(text: &str) -> Result<Self, ValidationError> {
        if text.len() > 8
            || !text
                .bytes()
                .all(|byte| byte.is_ascii_graphic() || byte == b' ')
        {
            return Err(ValidationError::InvalidCallsignText {
                text: text.to_owned(),
            });
        }
        let mut bytes = [0; 8];
        bytes
            .iter_mut()
            .zip(text.bytes())
            .for_each(|(slot, byte)| *slot = byte);
        Ok(Self(bytes))
    }

    /// A call to everybody who hears the repeater `area`, by way of the gateway: as
    /// URCALL, `/`, the callsign and the module of that repeater.
    ///
    /// ```
    /// use kenwood_tmd750::types::{DstarCallsign, StoredCallsign};
    ///
    /// let area = DstarCallsign::with_module("W1AW", 'B')?;
    /// assert_eq!(StoredCallsign::gateway_cq(area)?.text(), "/W1AW  B");
    /// # Ok::<(), kenwood_tmd750::error::ValidationError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidCallsignText`] for a callsign without a
    /// module, and for one that has more than the six characters for which there is
    /// room.
    #[doc(alias = "Area Repeater")]
    pub fn gateway_cq(area: DstarCallsign) -> Result<Self, ValidationError> {
        let parts = area.as_str().split_at_checked(6);
        match parts.and_then(|(station, rest)| Some((station, rest.strip_prefix(' ')?))) {
            Some((station, module)) if area.module().is_some() => {
                Self::new(&format!("/{station}{module}"))
            }
            _ => Err(ValidationError::InvalidCallsignText {
                text: area.to_string(),
            }),
        }
    }

    /// The stored bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 8] {
        &self.0
    }

    /// The text up to the first zero, with U+FFFD for what is not UTF-8. A
    /// callsign that was never stored, `0xFF` in every byte, has no text.
    #[must_use]
    pub fn text(&self) -> String {
        if self.0 == [0xFF; 8] {
            return String::new();
        }
        let end = self.0.iter().position(|&byte| byte == 0).unwrap_or(8);
        String::from_utf8_lossy(self.0.get(..end).unwrap_or_default()).into_owned()
    }

    /// Whether the bytes are such as [`Self::new`] makes: printable ASCII, then
    /// only zeros.
    pub(crate) fn is_padded_text(self) -> bool {
        let end = self.0.iter().position(|&byte| byte == 0).unwrap_or(8);
        let (text, padding) = self.0.split_at(end);
        text.iter()
            .all(|&byte| byte.is_ascii_graphic() || byte == b' ')
            && padding.iter().all(|&byte| byte == 0)
    }
}

impl fmt::Display for StoredCallsign {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text())
    }
}

packed_byte!(
    /// Three bits of a stored channel, `0` to `7`, whose meaning is unknown.
    ChannelModeBits, 7
);

/// The mode of a stored channel, which has four bits for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredMode(OperatingMode);

impl StoredMode {
    /// The mode for a stored channel.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::PackedValueOutOfRange`] for a mode with a
    /// number above 15.
    pub fn new(mode: OperatingMode) -> Result<Self, ValidationError> {
        let value = u8::from(mode);
        if value <= 15 {
            Ok(Self(mode))
        } else {
            Err(ValidationError::PackedValueOutOfRange { value, maximum: 15 })
        }
    }

    /// The mode.
    #[must_use]
    pub const fn mode(self) -> OperatingMode {
        self.0
    }

    /// Its number, `0` to `15`.
    #[must_use]
    pub fn get(self) -> u8 {
        u8::from(self.0)
    }
}

impl TryFrom<OperatingMode> for StoredMode {
    type Error = ValidationError;
    fn try_from(value: OperatingMode) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<u8> for StoredMode {
    type Error = ValidationError;
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::new(OperatingMode::from(value))
    }
}

impl From<StoredMode> for OperatingMode {
    fn from(value: StoredMode) -> Self {
        value.mode()
    }
}

impl From<StoredMode> for u8 {
    fn from(value: StoredMode) -> Self {
        value.get()
    }
}

forward_formats!(StoredMode, get: Binary, Octal, LowerHex, UpperHex);
forward_formats!(StoredMode, mode: Display);

/// The record of a channel: what it receives and transmits.
///
/// [`Channels`](crate::memory::Channels) reads and changes it. Commands carry a
/// channel in another form, a [`CatMemoryChannelRecord`].
///
/// The radio stores it in 40 bytes. Bits whose meaning is unknown are kept as
/// they were read. The two frequencies are in hertz, with the lowest byte
/// first:
///
/// | Byte | Bits | Field |
/// |---|---|---|
/// | 0 to 3 | | receive frequency |
/// | 4 to 7 | | offset, or the transmit frequency with split on |
/// | 8 | 7 to 4 | step for receiving |
/// | 8 | 3 to 0 | step for transmitting |
/// | 9 | 7 to 4 | mode |
/// | 9 | 3 | [`narrow_fm`](Self::narrow_fm) |
/// | 9 | 2 to 0 | [`mode_low_bits`](Self::mode_low_bits) |
/// | 10 | 7 to 4 | tone mode: 8 tone, 4 CTCSS, 2 DCS, 1 cross tone |
/// | 10 | 3 | reverse |
/// | 10 | 2 | split |
/// | 10 | 1 to 0 | shift |
/// | 11 | | number of the tone, or the list of the repeater ([`StoredTone`]) |
/// | 12 | | number of the CTCSS tone |
/// | 13 | | number of the DCS code |
/// | 14 | 7 to 4 | [cross tone](Self::cross_tone), or the kind of the destination |
/// | 14 | 3 to 2 | [`route`](Self::route) |
/// | 14 | 1 to 0 | digital squelch |
/// | 15 to 22 | | URCALL |
/// | 23 to 30 | | RPT1 |
/// | 31 to 38 | | RPT2 |
/// | 39 | | digital code |
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StoredChannel {
    /// Where it receives. With another frequency here everything else stays, as in
    /// [`CatChannelRecord::receive_frequency`].
    pub receive_frequency: Frequency,
    /// Where it transmits.
    pub(crate) duplex: Duplex,
    /// The tuning step for receiving.
    pub receive_step: StepSize,
    /// The tuning step for transmitting.
    pub transmit_step: StepSize,
    /// The mode, for which there is [`Self::set_mode`]. A channel that the radio
    /// stored from its DR mode has [`OperatingMode::Dr`].
    pub mode: StoredMode,
    /// Whether FM becomes narrow FM when the VFO of band B is tuned to another
    /// frequency and takes the mode FM for it, as
    /// [`VfoMemory::frequency_record`](crate::memory::vfo::VfoMemory::frequency_record)
    /// says. The radio is not known to use it anywhere else: a channel in the mode
    /// FM is in FM with both values.
    ///
    /// The commands `FO` and `ME` turn it on with narrow FM and off with FM, and
    /// leave it as it is with DV and AM. The command `MD` turns it off with FM and
    /// leaves it as it is with every other mode, so narrow FM that was selected
    /// with `MD` on band B ends with the next frequency. It is on in an empty
    /// channel, and off in the APRS channel, the weather channels and the CALL
    /// channels of a new radio.
    pub narrow_fm: bool,
    /// Three bits whose meaning is unknown: 0 in the channels that the command
    /// `ME` stores and in the APRS channel, 1 in the weather and CALL channels.
    pub mode_low_bits: ChannelModeBits,
    /// Which of the tones and codes below is in use.
    pub tone_mode: ToneMode,
    /// The tone that is sent, as in [`CatChannelRecord::tone_code`], or the list of
    /// a D-STAR repeater.
    pub tone: StoredTone,
    /// The CTCSS tone, as in [`CatChannelRecord::ctcss_code`].
    pub ctcss_code: ToneCode,
    /// The DCS code, as in [`CatChannelRecord::dcs_code`].
    pub dcs_code: DcsCode,
    /// The cross tone, as in [`CatChannelRecord::cross_tone`].
    ///
    /// In DR mode and in a channel that was stored from it, this is the kind of
    /// [`Self::ur_call`] instead: the choice of the radio's Reflector menu, or 8
    /// for any other destination. The radio shows a choice in its own words.
    ///
    /// | Number | Choice | URCALL |
    /// |---|---|---|
    /// | 9 | Use Reflector | `CQCQCQ` |
    /// | 10 | Link to Reflector | such as `REF030CL` |
    /// | 11 | Unlink Reflector | [`StoredCallsign::UNLINK`] |
    /// | 12 | Echo Test | [`StoredCallsign::ECHO_TEST`] |
    /// | 13 | Reflector Info. | [`StoredCallsign::REFLECTOR_INFO`] |
    ///
    /// [`DrSelection`](crate::memory::dr::DrSelection) and
    /// [`Channels::edit`](crate::memory::Channels::edit) set it with the
    /// destination.
    pub cross_tone: CrossToneField,
    /// The D-STAR route. [`Self::set_repeater`] sets it together with the two
    /// repeaters.
    pub route: RepeaterRoute,
    /// The callsign that a D-STAR transmission is addressed to (URCALL).
    pub ur_call: StoredCallsign,
    /// The D-STAR repeater that receives the transmission (RPT1).
    pub rpt1: StoredCallsign,
    /// The D-STAR repeater or gateway that passes it on (RPT2).
    pub rpt2: StoredCallsign,
    /// What the D-STAR squelch compares.
    pub digital_squelch: DigitalSquelch,
    /// The code for [`DigitalSquelch::Code`].
    pub digital_code: DigitalCode,
}

impl StoredChannel {
    /// Whether the channel has a frequency of its own for transmitting.
    #[must_use]
    pub const fn split(&self) -> bool {
        self.duplex.split()
    }

    /// Give the channel another mode, as the commands `FO` and `ME` do: FM and
    /// narrow FM also set [`Self::narrow_fm`], which stays as it is for the others.
    pub fn set_mode(&mut self, mode: SelectableMode) {
        self.change_mode(StoredMode(mode.into()));
    }

    /// Give the channel any mode. The radio stores channels from its DR mode with
    /// [`Self::narrow_fm`] off.
    pub(crate) const fn change_mode(&mut self, mode: StoredMode) {
        self.mode = mode;
        match mode.0 {
            OperatingMode::Fm | OperatingMode::Dr => self.narrow_fm = false,
            OperatingMode::Nfm => self.narrow_fm = true,
            OperatingMode::Dv | OperatingMode::Am | OperatingMode::Unnamed(_) => {}
        }
    }

    /// The channel with this stored record.
    ///
    /// # Errors
    ///
    /// Returns the error of the type concerned for a value that it does not take,
    /// such as the frequency of an empty channel.
    pub fn from_bytes(record: &[u8; CHANNEL_RECORD_SIZE]) -> Result<Self, ValidationError> {
        let word = |offset: usize| -> u32 {
            let mut value = [0; 4];
            value.copy_from_slice(record.get(offset..offset + 4).unwrap_or_default());
            u32::from_le_bytes(value)
        };
        let byte = |offset: usize| -> u8 { record.get(offset).copied().unwrap_or_default() };
        let callsign = |offset: usize| -> StoredCallsign {
            let mut value = [0; 8];
            value.copy_from_slice(record.get(offset..offset + 8).unwrap_or_default());
            StoredCallsign::from_bytes(value)
        };
        let split = byte(10) & 0x04 != 0;
        let transmit_hz = word(4);
        let transmit = if split {
            TransmitSetting::Split(Frequency::new(transmit_hz)?)
        } else {
            TransmitSetting::Offset(crate::types::OffsetFrequency::new(transmit_hz)?)
        };
        let tone_nibble = byte(10) >> 4;
        let tone_mode = ToneMode::from_flags([
            tone_nibble & 0x8 != 0,
            tone_nibble & 0x4 != 0,
            tone_nibble & 0x2 != 0,
            tone_nibble & 0x1 != 0,
        ])?;
        Ok(Self {
            receive_frequency: Frequency::new(word(0))?,
            duplex: Duplex::new(
                transmit,
                ShiftDirection::try_from(byte(10) & 0x03)?,
                byte(10) & 0x08 != 0,
            ),
            receive_step: StepSize::try_from(byte(8) >> 4)?,
            transmit_step: StepSize::try_from(byte(8) & 0x0F)?,
            mode: StoredMode(OperatingMode::from(byte(9) >> 4)),
            narrow_fm: byte(9) & NARROW_FM != 0,
            mode_low_bits: ChannelModeBits(byte(9) & 0x07),
            tone_mode,
            tone: StoredTone::from_byte(byte(11))?,
            ctcss_code: ToneCode::new(byte(12))?,
            dcs_code: DcsCode::new(byte(13))?,
            cross_tone: CrossToneField::new(byte(14) >> 4)?,
            route: RepeaterRoute::from_low_bits(byte(14) >> 2),
            ur_call: callsign(15),
            rpt1: callsign(23),
            rpt2: callsign(31),
            digital_squelch: DigitalSquelch::try_from(byte(14) & 0x03)?,
            digital_code: DigitalCode::new(byte(39))?,
        })
    }

    /// The record that the radio stores.
    #[must_use]
    pub fn to_bytes(&self) -> [u8; CHANNEL_RECORD_SIZE] {
        let mut bytes = [0; CHANNEL_RECORD_SIZE];
        let transmit_hz = match self.transmit() {
            TransmitSetting::Offset(offset) => offset.as_hz(),
            TransmitSetting::Split(frequency) => frequency.as_hz(),
        };
        let [tone, ctcss, dcs, cross] = self.tone_mode.to_flags();
        let tone_nibble =
            u8::from(tone) << 3 | u8::from(ctcss) << 2 | u8::from(dcs) << 1 | u8::from(cross);
        let fields: [(usize, &[u8]); 5] = [
            (0, &self.receive_frequency.as_hz().to_le_bytes()),
            (4, &transmit_hz.to_le_bytes()),
            (15, self.ur_call.as_bytes()),
            (23, self.rpt1.as_bytes()),
            (31, self.rpt2.as_bytes()),
        ];
        for (offset, value) in fields {
            if let Some(target) = bytes.get_mut(offset..offset + value.len()) {
                target.copy_from_slice(value);
            }
        }
        let scalars = [
            (
                8,
                self.receive_step.as_raw() << 4 | self.transmit_step.as_raw(),
            ),
            (
                9,
                u8::from(self.mode) << 4 | u8::from(self.narrow_fm) << 3 | self.mode_low_bits.get(),
            ),
            (
                10,
                tone_nibble << 4
                    | u8::from(self.reverse()) << 3
                    | u8::from(self.split()) << 2
                    | self.shift().as_raw(),
            ),
            (11, self.tone.to_byte()),
            (12, self.ctcss_code.as_raw()),
            (13, self.dcs_code.as_raw()),
            (
                14,
                self.cross_tone.as_raw() << 4
                    | self.route.as_raw() << 2
                    | self.digital_squelch.as_raw(),
            ),
            (39, self.digital_code.as_raw()),
        ];
        for (offset, value) in scalars {
            if let Some(target) = bytes.get_mut(offset) {
                *target = value;
            }
        }
        bytes
    }

    /// The channel as the commands `FO` and `ME` report it: without its repeaters,
    /// its route, [`Self::narrow_fm`] and the bits of unknown meaning, and with
    /// [`StoredTone::reported`] as the tone.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::InvalidCallsignText`] for a URCALL with a
    /// character that no command can send.
    pub fn cat_record(&self) -> Result<CatChannelRecord, ValidationError> {
        Ok(CatChannelRecord {
            receive_frequency: self.receive_frequency,
            duplex: self.duplex,
            receive_step: self.receive_step,
            transmit_step: self.transmit_step,
            mode: self.mode.mode(),
            tone_mode: self.tone_mode,
            tone_code: self.tone.reported(),
            ctcss_code: self.ctcss_code,
            dcs_code: self.dcs_code,
            cross_tone: self.cross_tone,
            ur_call: UrCallsign::from_wire_str(&self.ur_call.text())?,
            digital_squelch: self.digital_squelch,
            digital_code: self.digital_code,
        })
    }

    /// The channel that the command `ME` stores for `record` in an empty channel.
    ///
    /// The command has no repeaters, so the channel gets
    /// [`ChannelRepeater::Direct`]. [`Self::narrow_fm`] is on for every mode but
    /// FM, reverse is off for a channel with a transmit frequency of its own, and
    /// an empty URCALL becomes `CQCQCQ`.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::PackedValueOutOfRange`] for a mode above 15,
    /// and the errors of [`StoredCallsign::new`].
    pub fn from_cat_record(record: &CatMemoryChannelRecord) -> Result<Self, ValidationError> {
        Self::replacing(&EMPTY_CHANNEL_RECORD, record)
    }

    /// The channel that the command `ME` stores for `record` in one with the stored
    /// record `before`. With DV and AM, [`Self::narrow_fm`] stays as it was there.
    pub(crate) fn replacing(
        before: &[u8; CHANNEL_RECORD_SIZE],
        record: &CatMemoryChannelRecord,
    ) -> Result<Self, ValidationError> {
        let channel = &record.channel;
        let mode = StoredMode::new(channel.mode)?;
        let mut stored = Self {
            receive_frequency: channel.receive_frequency,
            duplex: channel.duplex,
            receive_step: channel.receive_step,
            transmit_step: channel.transmit_step,
            mode,
            narrow_fm: before.get(9).is_some_and(|byte| byte & NARROW_FM != 0),
            mode_low_bits: ChannelModeBits::ZERO,
            tone_mode: channel.tone_mode,
            tone: channel.tone_code.into(),
            ctcss_code: channel.ctcss_code,
            dcs_code: channel.dcs_code,
            cross_tone: channel.cross_tone,
            route: RepeaterRoute::DirectInput,
            ur_call: StoredCallsign::new(channel.ur_call.as_str())?,
            rpt1: StoredCallsign::DIRECT,
            rpt2: StoredCallsign::DIRECT,
            digital_squelch: channel.digital_squelch,
            digital_code: channel.digital_code,
        };
        stored.change_mode(mode);
        stored.keep();
        Ok(stored)
    }

    /// Where it transmits, with the offset, the shift and reverse, as in
    /// [`CatChannelRecord::transmit_frequency`].
    ///
    /// # Errors
    ///
    /// Returns the error of [`Frequency::new`] when an offset leads out of the
    /// range of that type.
    pub const fn transmit_frequency(&self) -> Result<Frequency, ValidationError> {
        self.duplex.transmit_frequency(self.receive_frequency)
    }

    /// The offset, or a transmit frequency of its own (split).
    #[must_use]
    pub const fn transmit(&self) -> TransmitSetting {
        self.duplex.transmit()
    }

    /// On which side of `receive_frequency` it transmits while reverse is off. With
    /// reverse on, it transmits on the other side.
    #[must_use]
    pub const fn shift(&self) -> ShiftDirection {
        self.duplex.shift()
    }

    /// Whether reverse is on, as in [`CatChannelRecord::reverse`].
    #[must_use]
    pub const fn reverse(&self) -> bool {
        self.duplex.reverse()
    }

    /// Set where it transmits, and switch reverse off, as
    /// [`CatChannelRecord::set_transmit`] does.
    pub const fn set_transmit(&mut self, transmit: ChannelTransmit) {
        self.duplex.set_transmit(transmit);
    }

    /// Switch reverse on or off, and exchange the two frequencies, as
    /// [`CatChannelRecord::set_reverse`] does.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SplitHasNoReverse`] for `true` when the channel
    /// transmits on a frequency of its own, and otherwise the error of
    /// [`Self::transmit_frequency`]. Nothing has changed then.
    pub fn set_reverse(&mut self, reverse: bool) -> Result<(), ValidationError> {
        if reverse && self.split() {
            return Err(ValidationError::SplitHasNoReverse);
        }
        self.duplex
            .set_reverse(&mut self.receive_frequency, reverse)
    }

    /// Change what the radio does not keep in a channel that a command stores: it
    /// turns reverse off when the channel transmits on a frequency of its own, and
    /// makes `CQCQCQ` of an empty URCALL.
    pub(crate) fn keep(&mut self) {
        self.duplex.keep();
        if self.ur_call.text().is_empty() {
            self.ur_call = StoredCallsign::CQCQCQ;
        }
    }
}

/// The part of the radio's range in which a stored channel receives.
///
/// Channels that the command `ME` stored on firmware 1.02 have these codes.
/// Each range includes its lower end and excludes its upper one:
///
/// | Receive frequency | Code |
/// |---|---|
/// | 108 to 136 MHz | `0x04` |
/// | 136 to 174 MHz | `0x05` |
/// | 174 to 216 MHz | `0x06` |
/// | 216 to 260 MHz | `0x02` |
/// | 260 to 410 MHz | `0x07` |
/// | 410 to 470 MHz | `0x08` |
/// | 470 to 524 MHz | `0x09` |
///
/// The APRS channel, the weather channels and the CALL channels have `0x01` for
/// 136 to 174 MHz, `0x02` for 216 to 260 MHz and `0x03` for 410 to 470 MHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BandCode(u8);

checked_integer_traits!(BandCode, u8, as_raw, ValidationError);

impl BandCode {
    /// What an empty channel has in place of a code.
    pub const EMPTY: u8 = 0xFF;

    /// The end of each range below 470 MHz, in hertz, with its code.
    const SEGMENT_ENDS: [(u32, u8); 6] = [
        (136_000_000, 0x04),
        (174_000_000, 0x05),
        (216_000_000, 0x06),
        (260_000_000, 0x02),
        (410_000_000, 0x07),
        (470_000_000, 0x08),
    ];

    /// The code that the command `ME` stores for a channel that receives on
    /// `frequency`.
    #[must_use]
    pub fn for_frequency(frequency: Frequency) -> Self {
        let hz = frequency.as_hz();
        Self(
            Self::SEGMENT_ENDS
                .iter()
                .find(|(end, _)| hz < *end)
                .map_or(0x09, |(_, code)| *code),
        )
    }

    /// The code with this number.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] for [`Self::EMPTY`].
    pub const fn new(value: u8) -> Result<Self, ValidationError> {
        if value == Self::EMPTY {
            Err(ValidationError::SettingOutOfRange {
                setting: SettingName::BandCode,
                value: value as u64,
                max: (Self::EMPTY - 1) as u64,
            })
        } else {
            Ok(Self(value))
        }
    }

    /// The number.
    #[must_use]
    pub const fn as_raw(self) -> u8 {
        self.0
    }
}

/// The flags of a channel, four bytes:
///
/// | Byte | Field | Values |
/// |---|---|---|
/// | 0 | code of the range | a [`BandCode`], or `0xFF` for an empty channel |
/// | 1 | lockout | 0 or 1 |
/// | 2 | group | see below |
/// | 3 | unknown | 0 in a weather channel and in one that the command `ME` stored, `0xFF` in the APRS channel and in an empty one |
///
/// | Channels | Group |
/// |---|---|
/// | 000 to 999 | 0 to 29; the first of their three digits in an empty channel and in one that the command `ME` stored |
/// | the limits for Program Scan | 30 when empty, and 10 when the command `ME` stored them |
/// | the priority channel | 31 |
/// | the weather channels | 32 |
/// | the APRS channel | 35 |
///
/// [`Channels::set_group`](crate::memory::Channels::set_group) changes the
/// group of a memory channel. A CALL channel has `0xFF` as byte 1, so it has a
/// type of its own, [`CallChannelEntry`](crate::memory::CallChannelEntry).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoredChannelFlag {
    band: Option<BandCode>,
    scan_lockout: bool,
    group: u8,
    trailing: u8,
}

impl StoredChannelFlag {
    /// The flags with these stored bytes.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError::SettingOutOfRange`] for a lockout other than 0
    /// and 1.
    pub fn from_bytes(bytes: [u8; FLAG_RECORD_SIZE]) -> Result<Self, ValidationError> {
        let [band, lockout, group, trailing] = bytes;
        let scan_lockout = match lockout {
            0 => false,
            1 => true,
            other => {
                return Err(ValidationError::SettingOutOfRange {
                    setting: SettingName::ScanLockout,
                    value: u64::from(other),
                    max: 1,
                });
            }
        };
        Ok(Self {
            band: BandCode::new(band).ok(),
            scan_lockout,
            group,
            trailing,
        })
    }

    /// The stored bytes.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; FLAG_RECORD_SIZE] {
        let band = match self.band {
            Some(code) => code.as_raw(),
            None => BandCode::EMPTY,
        };
        [band, self.scan_lockout as u8, self.group, self.trailing]
    }

    /// Whether a channel is stored.
    #[must_use]
    pub const fn is_programmed(self) -> bool {
        self.band.is_some()
    }

    /// The code of its range, or `None` for an empty channel.
    #[must_use]
    pub const fn band(self) -> Option<BandCode> {
        self.band
    }

    /// Whether the memory scan skips the channel.
    #[must_use]
    pub const fn scan_lockout(self) -> bool {
        self.scan_lockout
    }

    /// The number of the group.
    #[must_use]
    pub const fn group(self) -> u8 {
        self.group
    }

    /// The last byte, whose meaning is unknown.
    #[must_use]
    pub const fn trailing(self) -> u8 {
        self.trailing
    }
}

/// A channel, stored or empty, with its flags and its name, from
/// [`Channels::entry`](crate::memory::Channels::entry).
///
/// ```
/// use kenwood_tmd750::memory::Channels;
/// use kenwood_tmd750::types::MemoryChannelAddress;
///
/// fn show_channel_40(channels: &Channels) -> Result<(), Box<dyn std::error::Error>> {
///     let entry = channels.entry(MemoryChannelAddress::regular(40)?)?;
///     if let Some(channel) = entry.record() {
///         println!("{} {}", channel.receive_frequency, entry.name());
///         println!("D-STAR: to {} by {}", channel.ur_call, channel.rpt1);
///     }
///     Ok(())
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredChannelEntry {
    channel: PhysicalChannel,
    flag: StoredChannelFlag,
    record: Option<StoredChannel>,
    name: ChannelName,
}

impl StoredChannelEntry {
    /// Read what the memory holds for `channel`. The record of an empty one is not
    /// examined.
    pub(crate) fn from_records(
        channel: PhysicalChannel,
        flag: [u8; FLAG_RECORD_SIZE],
        record: &[u8; CHANNEL_RECORD_SIZE],
        name: [u8; CHANNEL_NAME_SIZE],
    ) -> Result<Self, ValidationError> {
        let flag = StoredChannelFlag::from_bytes(flag)?;
        let record = flag
            .is_programmed()
            .then(|| StoredChannel::from_bytes(record))
            .transpose()?;
        Ok(Self {
            channel,
            flag,
            record,
            name: ChannelName::from_bytes(name),
        })
    }

    /// Which channel it is.
    #[must_use]
    pub const fn channel(&self) -> PhysicalChannel {
        self.channel
    }

    /// The flags.
    #[must_use]
    pub const fn flag(&self) -> StoredChannelFlag {
        self.flag
    }

    /// What it holds, or `None` for an empty channel.
    #[must_use]
    pub const fn record(&self) -> Option<&StoredChannel> {
        self.record.as_ref()
    }

    /// Its name.
    #[must_use]
    pub const fn name(&self) -> ChannelName {
        self.name
    }
}

impl fmt::Display for StoredChannelEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.record {
            Some(record) => {
                let name = self.name.text();
                write!(
                    formatter,
                    "{}: {} {}",
                    self.channel, record.receive_frequency, record.mode
                )?;
                if !name.is_empty() {
                    write!(formatter, " \"{name}\"")?;
                }
                if self.flag.scan_lockout {
                    formatter.write_str(" lockout")?;
                }
                Ok(())
            }
            None => write!(formatter, "{}: empty", self.channel),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Channels that a radio with firmware 1.02 has stored on a command (`ME`):
    /// what the command carried, the record and the flags.
    const OBSERVED: [(&str, [u8; 40], [u8; 4]); 5] = [
        (
            "995,0121500000,0000000000,6,6,2,0,0,0,1,0,0,0,00,00,000,5,CQCQCQ,0,00,0",
            [
                0x60, 0xF1, 0x3D, 0x07, 0x00, 0x00, 0x00, 0x00, 0x66, 0x28, 0x10, 0x00, 0x00, 0x00,
                0x5C, 0x43, 0x51, 0x43, 0x51, 0x43, 0x51, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43,
                0x54, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x00,
            ],
            [0x04, 0x00, 0x09, 0x00],
        ),
        (
            "996,0223500000,0001600000,8,8,1,0,0,1,0,0,0,2,20,20,050,0,W1AW/XYZ,2,07,1",
            [
                0xE0, 0x56, 0x52, 0x0D, 0x00, 0x6A, 0x18, 0x00, 0x88, 0x18, 0x22, 0x14, 0x14, 0x32,
                0x0E, 0x57, 0x31, 0x41, 0x57, 0x2F, 0x58, 0x59, 0x5A, 0x44, 0x49, 0x52, 0x45, 0x43,
                0x54, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x07,
            ],
            [0x02, 0x01, 0x09, 0x00],
        ),
        (
            "997,0446000000,0005000000,9,9,0,0,1,0,0,1,0,1,12,15,010,3,W1AW,1,42,0",
            [
                0x80, 0x6B, 0x95, 0x1A, 0x40, 0x4B, 0x4C, 0x00, 0x99, 0x00, 0x49, 0x0C, 0x0F, 0x0A,
                0x3D, 0x57, 0x31, 0x41, 0x57, 0x00, 0x00, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43,
                0x54, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x2A,
            ],
            [0x08, 0x00, 0x09, 0x00],
        ),
        (
            "998,0146520000,0146540000,2,2,0,1,0,0,0,0,1,0,08,08,000,0,CQCQCQ,0,00,1",
            [
                0xC0, 0xB7, 0xBB, 0x08, 0xE0, 0x05, 0xBC, 0x08, 0x22, 0x00, 0x84, 0x08, 0x08, 0x00,
                0x0C, 0x43, 0x51, 0x43, 0x51, 0x43, 0x51, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43,
                0x54, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x00,
            ],
            [0x05, 0x01, 0x09, 0x00],
        ),
        (
            "999,0146520000,0000000000,2,2,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00,0",
            [
                0xC0, 0xB7, 0xBB, 0x08, 0x00, 0x00, 0x00, 0x00, 0x22, 0x00, 0x00, 0x08, 0x08, 0x00,
                0x0C, 0x43, 0x51, 0x43, 0x51, 0x43, 0x51, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43,
                0x54, 0x00, 0x00, 0x44, 0x49, 0x52, 0x45, 0x43, 0x54, 0x00, 0x00, 0x00,
            ],
            [0x05, 0x00, 0x09, 0x00],
        ),
    ];

    /// The APRS channel of the radio.
    const APRS_RECORD: [u8; 40] = [
        0x70, 0x37, 0x9B, 0x08, 0x00, 0x00, 0x00, 0x00, 0x60, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    const APRS_FLAG: [u8; 4] = [0x01, 0x00, 0x23, 0xFF];
    const APRS_NAME: [u8; 16] = *b"APRS Channel\0\0\0\0";

    fn cat_record(payload: &str) -> Result<CatMemoryChannelRecord, Box<dyn std::error::Error>> {
        let (_, record) = crate::protocol::channel::parse_memory_channel(payload)?;
        Ok(record)
    }

    #[test]
    fn observed_records_round_trip_and_match_their_cat_records() -> TestResult {
        for (payload, bytes, flag_bytes) in OBSERVED {
            let stored = StoredChannel::from_bytes(&bytes)?;
            assert_eq!(stored.to_bytes(), bytes, "{payload}");
            let cat = cat_record(payload)?;
            assert_eq!(StoredChannel::from_cat_record(&cat)?, stored, "{payload}");
            assert_eq!(stored.cat_record()?, cat.channel, "{payload}");
            assert_eq!(stored.split(), cat.split(), "{payload}");
            let flag = StoredChannelFlag::from_bytes(flag_bytes)?;
            assert_eq!(flag.to_bytes(), flag_bytes);
            assert!(flag.is_programmed());
            assert_eq!(flag.scan_lockout(), cat.scan_lockout, "{payload}");
            assert_eq!(flag.group(), 9);
        }
        Ok(())
    }

    #[test]
    fn an_empty_destination_is_stored_as_the_general_call() -> TestResult {
        let [(payload, bytes, _flag), ..] = OBSERVED;
        let sent = cat_record(&payload.replace("CQCQCQ", ""))?;
        assert_eq!(sent.channel.ur_call.as_str(), "", "nothing was sent");
        assert_eq!(StoredChannel::from_cat_record(&sent)?.to_bytes(), bytes);
        Ok(())
    }

    #[test]
    fn a_new_mode_changes_the_narrow_bit_only_with_fm() -> TestResult {
        let mut channel = StoredChannel::from_bytes(&APRS_RECORD)?;
        for (mode, byte) in [
            (SelectableMode::Dv, 0x10),
            (SelectableMode::Nfm, 0x38),
            (SelectableMode::Am, 0x28),
            (SelectableMode::Dv, 0x18),
            (SelectableMode::Fm, 0x00),
            (SelectableMode::Am, 0x20),
        ] {
            channel.set_mode(mode);
            assert_eq!(channel.to_bytes().get(9), Some(&byte), "{mode:?}");
        }
        Ok(())
    }

    #[test]
    fn a_split_channel_is_stored_without_reverse() -> TestResult {
        let split = "998,0146520000,0146540000,2,2,0,1,0,0,0,1,1,0,08,08,000,0,CQCQCQ,0,00,1";
        let simplex = "998,0146520000,0000600000,2,2,0,1,0,0,0,1,0,0,08,08,000,0,CQCQCQ,0,00,1";
        for (payload, reverse) in [(split, false), (simplex, true)] {
            let sent = cat_record(payload)?;
            assert!(sent.channel.reverse(), "asked for: {payload}");
            let stored = StoredChannel::from_cat_record(&sent)?;
            assert_eq!(stored.reverse(), reverse, "stored: {payload}");
            assert_eq!(
                (stored.receive_frequency, stored.transmit_frequency()?),
                (
                    sent.channel.receive_frequency,
                    sent.channel.transmit_frequency()?
                ),
                "{payload}"
            );
        }
        Ok(())
    }

    /// The flag means the same in the memory as in `FO` and `ME`, and what was read
    /// is stored again as it was, also a combination that no command can store.
    #[test]
    fn a_stored_channel_keeps_its_reverse() -> TestResult {
        for (transmit_hz, flags, transmits_on) in [
            (600_000_u32, 0x01_u8, 145_600_000),
            (600_000, 0x09, 144_400_000),
            (600_000, 0x02, 144_400_000),
            (600_000, 0x0A, 145_600_000),
            (600_000, 0x08, 145_000_000),
            (0, 0x03, 137_400_000),
            (0, 0x0B, 152_600_000),
            (145_300_000, 0x04, 145_300_000),
            (145_300_000, 0x0C, 145_300_000),
        ] {
            let mut bytes = APRS_RECORD;
            bytes[..4].copy_from_slice(&145_000_000_u32.to_le_bytes());
            bytes[4..8].copy_from_slice(&transmit_hz.to_le_bytes());
            bytes[10] = flags;
            let stored = StoredChannel::from_bytes(&bytes)?;
            assert_eq!(stored.to_bytes(), bytes, "{flags:#04x}");
            assert_eq!(stored.reverse(), flags & 0x08 != 0, "{flags:#04x}");
            assert_eq!(
                stored.transmit_frequency()?.as_hz(),
                transmits_on,
                "{flags:#04x}"
            );
            let reported = stored.cat_record()?;
            assert_eq!(reported.reverse(), stored.reverse(), "{flags:#04x}");
            assert_eq!(
                reported.transmit_frequency()?,
                stored.transmit_frequency()?,
                "{flags:#04x}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_stored_split_takes_no_reverse_and_loses_one() -> TestResult {
        let mut bytes = APRS_RECORD;
        bytes[..4].copy_from_slice(&145_000_000_u32.to_le_bytes());
        bytes[4..8].copy_from_slice(&145_300_000_u32.to_le_bytes());
        bytes[10] = 0x04;
        let mut split = StoredChannel::from_bytes(&bytes)?;
        assert_eq!(
            split.set_reverse(true),
            Err(ValidationError::SplitHasNoReverse)
        );
        split.set_reverse(false)?;
        assert_eq!(split.to_bytes(), bytes, "nothing changed");

        // Another program can store both. The channel receives and transmits there
        // as without reverse.
        bytes[10] = 0x0C;
        let mut reversed = StoredChannel::from_bytes(&bytes)?;
        assert_eq!(
            reversed.set_reverse(true),
            Err(ValidationError::SplitHasNoReverse),
            "the radio would not keep it"
        );
        assert_eq!(reversed.to_bytes(), bytes, "nothing changed");
        reversed.keep();
        split.keep();
        assert_eq!(reversed.to_bytes(), split.to_bytes(), "as the radio stores");
        Ok(())
    }

    #[test]
    fn stored_mode_and_raw_bits_reject_values_the_wire_cannot_retain() -> TestResult {
        for raw in 0..=u8::MAX {
            let mode = StoredMode::try_from(raw);
            let bits = ChannelModeBits::new(raw);
            assert_eq!(
                mode.is_ok(),
                raw <= 15,
                "complete mode {raw} must fit its nibble"
            );
            assert_eq!(
                bits.is_ok(),
                raw <= 7,
                "raw low bits {raw} must fit three bits"
            );
            if let Ok(mode) = mode {
                assert_eq!(u8::from(mode), raw);
                assert_eq!(mode.mode(), OperatingMode::from(raw));
            }
        }
        let mut channel = StoredChannel::from_bytes(&APRS_RECORD)?;
        channel.mode = StoredMode::try_from(15)?;
        channel.mode_low_bits = ChannelModeBits::new(7)?;
        channel.narrow_fm = true;
        assert_eq!(channel.to_bytes().get(9), Some(&u8::MAX));
        assert_eq!(StoredChannel::from_bytes(&channel.to_bytes())?, channel);
        Ok(())
    }

    #[test]
    fn the_aprs_channel_decodes_as_the_radio_reports_it() -> TestResult {
        let entry = StoredChannelEntry::from_records(
            PhysicalChannel::APRS,
            APRS_FLAG,
            &APRS_RECORD,
            APRS_NAME,
        )?;
        let channel = entry.record().ok_or("APRS channel is programmed")?;
        assert_eq!(channel.receive_frequency.as_hz(), 144_390_000);
        assert_eq!(channel.receive_step, StepSize::Hz12500);
        assert_eq!(channel.transmit_step, StepSize::Hz1000);
        assert_eq!(channel.mode.mode(), OperatingMode::Fm);
        assert_eq!(channel.tone_mode, ToneMode::Off);
        assert_eq!(channel.ur_call.text(), "");
        assert_eq!(entry.name().text(), "APRS Channel");
        assert_eq!(entry.flag().group(), 35);
        assert_eq!(entry.flag().trailing(), 0xFF);
        assert_eq!(
            entry.to_string(),
            "APRS: 144.390000 MHz FM \"APRS Channel\""
        );
        assert_eq!(
            channel.cat_record()?.to_wire_fields(),
            "0144390000,0000000000,6,0,0,0,0,0,0,0,0,00,00,000,0,,0,00"
        );
        Ok(())
    }

    /// Receive frequencies and the band codes that a radio with firmware 1.02 has
    /// written for them, at both sides of every limit.
    const SURVEYED_BAND_CODES: [(u32, u8); 22] = [
        (108_000_000, 0x04),
        (118_000_000, 0x04),
        (121_500_000, 0x04),
        (135_995_000, 0x04),
        (136_000_000, 0x05),
        (145_200_000, 0x05),
        (162_550_000, 0x05),
        (173_995_000, 0x05),
        (174_000_000, 0x06),
        (200_000_000, 0x06),
        (215_995_000, 0x06),
        (216_000_000, 0x02),
        (223_500_000, 0x02),
        (259_995_000, 0x02),
        (260_000_000, 0x07),
        (300_000_000, 0x07),
        (409_995_000, 0x07),
        (410_000_000, 0x08),
        (446_000_000, 0x08),
        (469_995_000, 0x08),
        (470_000_000, 0x09),
        (523_995_000, 0x09),
    ];

    #[test]
    fn band_codes_follow_the_surveyed_segments() -> TestResult {
        for (hz, code) in SURVEYED_BAND_CODES {
            assert_eq!(
                BandCode::for_frequency(Frequency::new(hz)?).as_raw(),
                code,
                "{hz} Hz"
            );
        }
        Ok(())
    }

    #[test]
    fn the_record_of_an_empty_slot_is_not_decoded() -> TestResult {
        let mut record = [0xFF; 40];
        record[15..].copy_from_slice(b"CQCQCQ\0\0DIRECT\0\0DIRECT\0\0\0");
        assert_eq!(record, EMPTY_CHANNEL_RECORD);
        let entry = StoredChannelEntry::from_records(
            PhysicalChannel::new(0)?,
            [0xFF, 0x00, 0x00, 0xFF],
            &record,
            [0; 16],
        )?;
        assert!(entry.record().is_none());
        assert!(!entry.flag().is_programmed());
        assert_eq!(entry.to_string(), "000: empty");
        assert!(
            StoredChannel::from_bytes(&record).is_err(),
            "0xFF frequency is out of range"
        );
        Ok(())
    }

    #[test]
    fn physical_indexes_follow_the_observed_slot_order() -> TestResult {
        assert_eq!(
            PhysicalChannel::from(MemoryChannelAddress::program_scan_lower(5)?).index(),
            1010
        );
        assert_eq!(
            PhysicalChannel::from(MemoryChannelAddress::program_scan_upper(5)?).index(),
            1011
        );
        assert_eq!(
            PhysicalChannel::from(MemoryChannelAddress::Priority).index(),
            1100
        );
        assert_eq!(PhysicalChannel::APRS.index(), 1101);
        assert!(PhysicalChannel::new(1102).is_err());
        for index in PhysicalChannel::all() {
            match index.selector() {
                CurrentMemorySelector::Address(address) => {
                    assert_eq!(PhysicalChannel::from(address), index);
                }
                CurrentMemorySelector::Aprs => assert_eq!(index, PhysicalChannel::APRS),
                other => return Err(format!("{index:?} is named {other:?}").into()),
            }
        }
        assert_eq!(PhysicalChannel::new(1011)?.to_string(), "U05");
        assert_eq!(PhysicalChannel::APRS.to_string(), "APRS");
        Ok(())
    }

    #[test]
    fn stored_callsigns_pad_with_nul_and_bound_their_length() -> TestResult {
        assert_eq!(StoredCallsign::new("W1AW")?.as_bytes(), b"W1AW\0\0\0\0");
        assert_eq!(StoredCallsign::DIRECT.text(), "DIRECT");
        assert_eq!(StoredCallsign::from_bytes([0xFF; 8]).text(), "");
        assert_eq!(
            StoredCallsign::from_bytes(*b"\xFFW1AW\0\0\0").text(),
            "\u{fffd}W1AW",
            "only fully erased storage reads as empty"
        );
        assert!(StoredCallsign::new("W1AW/XYZ9").is_err());
        assert!(StoredCallsign::new("W1\rAW").is_err());
        let area = DstarCallsign::with_module("N0CALL", 'B')?;
        assert_eq!(StoredCallsign::gateway_cq(area)?.text(), "/N0CALLB");
        for area in ["W1AW", "DIRECT", "N0CALL 1", "N0CALLAB"] {
            let result = StoredCallsign::gateway_cq(DstarCallsign::new(area)?);
            let text = area.to_owned();
            assert_eq!(result, Err(ValidationError::InvalidCallsignText { text }));
        }
        assert!(BandCode::new(0xFF).is_err());
        let bad_lockout = StoredChannelFlag::from_bytes([0x05, 0x02, 0x09, 0x00]);
        assert!(bad_lockout.is_err());
        Ok(())
    }
}
