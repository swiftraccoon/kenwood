//! Edit one channel without rebuilding the fields that the edit leaves alone.

use super::{
    ChannelNameText, Channels, ChannelsError, MemoryGroup, flag_region, name_region, of_mut,
    record_region,
};
use crate::error::ValidationError;
use crate::protocol::mcp::regions::pages_holding;
use crate::types::{
    BandCode, CatMemoryChannelRecord, ChannelTone, ChannelTransmit, CrossTone, DigitalCode,
    DigitalSquelch, Frequency, MemoryChannelAddress, OffsetFrequency, OperatingMode, Page,
    PhysicalChannel, SelectableMode, ShiftDirection, StepSize, StoredCallsign, StoredChannel,
    StoredMode, ToneMode, TransmitSetting, UrCallsign,
};

/// Store the signaling and its codes in `channel`.
fn set_tone(channel: &mut StoredChannel, tone: ChannelTone) {
    channel.tone_mode = match tone {
        ChannelTone::Off => ToneMode::Off,
        ChannelTone::Tone(tone) => {
            channel.tone_code = tone;
            ToneMode::Tone
        }
        ChannelTone::Ctcss(tone) => {
            channel.ctcss_code = tone;
            ToneMode::Ctcss
        }
        ChannelTone::Dcs(code) => {
            channel.dcs_code = code;
            ToneMode::Dcs
        }
        ChannelTone::DcsOff(code) => {
            channel.dcs_code = code;
            channel.cross_tone = CrossTone::DcsOff.into();
            ToneMode::CrossTone
        }
        ChannelTone::ToneDcs(tone, code) => {
            channel.tone_code = tone;
            channel.dcs_code = code;
            channel.cross_tone = CrossTone::ToneDcs.into();
            ToneMode::CrossTone
        }
        ChannelTone::DcsCtcss(code, tone) => {
            channel.dcs_code = code;
            channel.ctcss_code = tone;
            channel.cross_tone = CrossTone::DcsCtcss.into();
            ToneMode::CrossTone
        }
        ChannelTone::ToneCtcss(send, receive) => {
            channel.tone_code = send;
            channel.ctcss_code = receive;
            channel.cross_tone = CrossTone::ToneCtcss.into();
            ToneMode::CrossTone
        }
    };
}

/// A change to the name of a memory channel.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChannelNameEdit {
    /// Replace the name.
    Set(ChannelNameText),
    /// Empty all sixteen bytes of the name.
    Clear,
}

/// One change to a memory channel, applied by [`Channels::edit`].
///
/// Each omitted field keeps its value. With a source, the record and lockout
/// start with its values and the name and group start with the destination's.
/// Without one, the destination must already hold a channel.
///
/// ```
/// use kenwood_tmd750::memory::{ChannelEdit, Channels};
/// use kenwood_tmd750::types::{
///     ChannelTone, ChannelTransmit, Frequency, MemoryChannelAddress, OffsetFrequency, ToneCode,
/// };
///
/// fn repeater(channels: &mut Channels) -> Result<(), Box<dyn std::error::Error>> {
///     let edit = ChannelEdit {
///         frequency: Some(Frequency::from_mhz_str("146.940")?),
///         transmit: Some(ChannelTransmit::Minus(OffsetFrequency::new(600_000)?)),
///         tone: Some(ChannelTone::Tone(ToneCode::from_decihertz(885).ok_or("tone")?)),
///         ..ChannelEdit::default()
///     };
///     channels.edit(MemoryChannelAddress::regular(40)?, &edit)?;
///     Ok(())
/// }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelEdit {
    /// A replacement record, as in [`Channels::set`]. For a VFO use
    /// [`CatMemoryChannelRecord::from_channel`] with its [`StoredChannel::cat_record`].
    pub source: Option<CatMemoryChannelRecord>,
    /// Receive frequency. The band code follows this frequency.
    pub frequency: Option<Frequency>,
    /// Shift and offset or independent transmit frequency.
    pub transmit: Option<ChannelTransmit>,
    /// Step on receive.
    pub receive_step: Option<StepSize>,
    /// Step on transmit for a split channel.
    pub transmit_step: Option<StepSize>,
    /// Operating mode.
    pub mode: Option<SelectableMode>,
    /// Exchange the receive and transmit frequencies.
    pub reverse: Option<bool>,
    /// Analog signaling.
    pub tone: Option<ChannelTone>,
    /// D-STAR destination. An empty callsign becomes `CQCQCQ`.
    pub ur_call: Option<UrCallsign>,
    /// D-STAR squelch mode.
    pub digital_squelch: Option<DigitalSquelch>,
    /// D-STAR code, retained even with code squelch off.
    pub digital_code: Option<DigitalCode>,
    /// Exclude the channel from a scan.
    pub scan_lockout: Option<bool>,
    /// Set or remove the name.
    pub name: Option<ChannelNameEdit>,
    /// Group of a regular memory channel.
    pub group: Option<MemoryGroup>,
}

impl ChannelEdit {
    fn apply(&self, record: &mut StoredChannel) -> Result<(), ValidationError> {
        if let Some(frequency) = self.frequency {
            record.receive_frequency = frequency;
        }
        if let Some(transmit) = self.transmit {
            use ShiftDirection::{Minus, Plus, Simplex};
            use TransmitSetting::{Offset, Split};
            (record.shift, record.transmit) = match transmit {
                ChannelTransmit::Simplex => (Simplex, Offset(OffsetFrequency::new(0)?)),
                ChannelTransmit::Plus(offset) => (Plus, Offset(offset)),
                ChannelTransmit::Minus(offset) => (Minus, Offset(offset)),
                ChannelTransmit::Split(frequency) => (Simplex, Split(frequency)),
            };
        }
        if self.frequency.is_some() || self.transmit.is_some() {
            check_shift(record)?;
        }
        if let Some(mode) = self.mode {
            let mode = OperatingMode::from(mode);
            record.mode = StoredMode::new(mode)?;
            record.mode_flag = mode != OperatingMode::Fm;
        }
        if let Some(tone) = self.tone {
            set_tone(record, tone);
        }
        if let Some(call) = &self.ur_call {
            record.ur_call = StoredCallsign::new(call.kept().as_str())?;
        }
        record.receive_step = self.receive_step.unwrap_or(record.receive_step);
        record.transmit_step = self.transmit_step.unwrap_or(record.transmit_step);
        record.reverse = self.reverse.unwrap_or(record.reverse);
        record.digital_squelch = self.digital_squelch.unwrap_or(record.digital_squelch);
        record.digital_code = self.digital_code.unwrap_or(record.digital_code);
        Ok(())
    }
}

/// The largest offset is smaller than the minimum frequency, and the sum of
/// the two maxima fits in a u32.
fn check_shift(record: &StoredChannel) -> Result<(), ValidationError> {
    if let TransmitSetting::Offset(offset) = record.transmit {
        let receive = record.receive_frequency.as_hz();
        let hz = match record.shift {
            ShiftDirection::Simplex => receive,
            ShiftDirection::Plus => receive + offset.as_hz(),
            ShiftDirection::Minus => receive - offset.as_hz(),
        };
        let _frequency = Frequency::new(hz)?;
    }
    Ok(())
}

impl Channels {
    /// The pages holding the flags, record and name of a channel, for
    /// [`Configuration::guarded_replacements`](super::Configuration::guarded_replacements).
    #[must_use]
    pub fn entry_pages(address: MemoryChannelAddress) -> Vec<Page> {
        let slot = PhysicalChannel::from(address).index();
        pages_holding(&[flag_region(slot), record_region(slot), name_region(slot)])
    }

    /// Apply all fields of an edit together. Editing a stored channel in place
    /// preserves its route, repeater callsigns and unknown mode bits. A source
    /// initializes those fields as [`StoredChannel::from_cat_record`] does.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelsError::Empty`] without a record, [`ChannelsError::GroupFixed`]
    /// for a group outside channels 000 to 999, and [`ChannelsError::Channel`]
    /// for an invalid record or a changed frequency or offset that puts the
    /// shifted frequency outside [`Frequency`]. On error nothing changes.
    pub fn edit(
        &mut self,
        address: MemoryChannelAddress,
        edit: &ChannelEdit,
    ) -> Result<(), ChannelsError> {
        let channel = PhysicalChannel::from(address);
        let slot = channel.index();
        if edit.group.is_some() && slot >= PhysicalChannel::FIRST_PROGRAM_SCAN {
            return Err(ChannelsError::GroupFixed { channel });
        }
        let invalid = |source| ChannelsError::Channel { channel, source };
        let (mut record, lockout, band) = if let Some(source) = &edit.source {
            (
                StoredChannel::from_cat_record(source).map_err(invalid)?,
                source.scan_lockout,
                None,
            )
        } else {
            let entry = self.entry(address)?;
            let record = entry.record().ok_or(ChannelsError::Empty { channel })?;
            (
                record.clone(),
                entry.flag().scan_lockout(),
                entry.flag().band(),
            )
        };
        edit.apply(&mut record).map_err(invalid)?;
        let code = band
            .filter(|_| edit.frequency.is_none())
            .unwrap_or_else(|| BandCode::for_frequency(record.receive_frequency));
        self.put(
            channel,
            code.as_raw(),
            edit.scan_lockout.unwrap_or(lockout),
            record.to_bytes(),
        );
        if let Some(group) = edit.group {
            let [_, _, stored, _] = of_mut(&mut self.flags, slot);
            *stored = group.index();
        }
        match &edit.name {
            Some(ChannelNameEdit::Set(name)) => self.set_name(channel, name),
            Some(ChannelNameEdit::Clear) => self.clear_name(channel),
            None => {}
        }
        Ok(())
    }
}
