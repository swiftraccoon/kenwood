//! Edit one channel without rebuilding the fields that the edit leaves alone.

use super::{
    Channels, ChannelsError, MemoryGroup, check_lockout, flag_region, name_region, of, of_mut,
    record_region,
};
use crate::error::ValidationError;
use crate::memory::gateway_destination::set_kind_of_destination;
use crate::protocol::mcp::regions::pages_holding;
use crate::types::{
    BandCode, CatChannelRecord, ChannelName, ChannelRepeater, ChannelTone, ChannelTransmit,
    CrossTone, DigitalCode, DigitalSquelch, Frequency, MemoryChannelAddress, OperatingMode, Page,
    PhysicalChannel, SelectableMode, StepSize, StoredCallsign, StoredChannel, StoredMode, ToneMode,
    Tuning, UrCallsign,
};

/// Store the signaling and its codes in `channel`.
fn set_tone(channel: &mut StoredChannel, tone: ChannelTone) {
    channel.tone_mode = match tone {
        ChannelTone::Off => ToneMode::Off,
        ChannelTone::Tone(tone) => {
            channel.tone = tone.into();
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
            channel.tone = tone.into();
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
            channel.tone = send.into();
            channel.ctcss_code = receive;
            channel.cross_tone = CrossTone::ToneCtcss.into();
            ToneMode::CrossTone
        }
    };
}

/// One change to a memory channel, applied by [`Channels::edit`].
///
/// What the edit does not name stays as it is in the channel. An empty channel
/// needs a [`frequency`](Self::frequency) or a [`source`](Self::source). With a
/// frequency alone it becomes an FM channel without an offset and without a
/// tone.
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
///         transmit: Some(ChannelTransmit::Minus(OffsetFrequency::from_mhz_str("0.6")?)),
///         tone: Some(ChannelTone::Tone(ToneCode::from_hz_str("100.0")?)),
///         name: Some("Club".parse()?),
///         ..ChannelEdit::default()
///     };
///     channels.edit(MemoryChannelAddress::regular(40)?, &edit)?;
///     Ok(())
/// }
/// ```
///
/// A D-STAR channel has the callsigns of its repeater too. This one uses the
/// repeater W1AW B and the reflector that it is linked to:
///
/// ```
/// use kenwood_tmd750::memory::{ChannelEdit, Channels};
/// use kenwood_tmd750::types::{
///     ChannelRepeater, ChannelTransmit, Frequency, MemoryChannelAddress, OffsetFrequency,
///     OperatingMode, StoredCallsign,
/// };
///
/// fn dstar(channels: &mut Channels) -> Result<(), Box<dyn std::error::Error>> {
///     let edit = ChannelEdit {
///         frequency: Some(Frequency::from_mhz_str("442.100")?),
///         transmit: Some(ChannelTransmit::Plus(OffsetFrequency::from_mhz_str("5")?)),
///         mode: Some(OperatingMode::Dv),
///         repeater: Some(ChannelRepeater::Gateway {
///             repeater: StoredCallsign::new("W1AW   B")?,
///             gateway: StoredCallsign::new("W1AW   G")?,
///         }),
///         ..ChannelEdit::default()
///     };
///     channels.edit(MemoryChannelAddress::regular(41)?, &edit)?;
///     Ok(())
/// }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelEdit {
    /// The record to start from in place of the stored one: that of another
    /// channel or of a VFO. The lockout, the name and the group stay those of the
    /// changed channel.
    pub source: Option<StoredChannel>,
    /// Receive frequency. The band code follows this frequency.
    ///
    /// Alone it leaves reverse as it is, and the channel transmits at the same
    /// distance from it as before, or still on a frequency of its own.
    pub frequency: Option<Frequency>,
    /// Shift and offset, or a transmit frequency of its own. Reverse goes off
    /// unless the edit names it, too.
    /// [`ChannelTransmit::Simplex`] keeps an offset in the record.
    pub transmit: Option<ChannelTransmit>,
    /// Step on receive.
    pub receive_step: Option<StepSize>,
    /// Step on transmit for a split channel.
    pub transmit_step: Option<StepSize>,
    /// Operating mode. A channel in the mode [`OperatingMode::Dr`] is one that the
    /// radio would store from its DR mode, and needs a repeater.
    pub mode: Option<OperatingMode>,
    /// Whether reverse is on. Switching it exchanges where the channel receives and
    /// transmits, as the key `[REV]` does, and nothing changes when it is so
    /// already.
    ///
    /// The `frequency` and the `transmit` of the same edit are those without
    /// reverse. With 146.940 MHz, an offset of -0.6 MHz and reverse on, the channel
    /// receives on 146.340 MHz and transmits on 146.940 MHz.
    ///
    /// A channel with a transmit frequency of its own has no reverse: exchange its
    /// two frequencies instead.
    pub reverse: Option<bool>,
    /// Analog signaling.
    pub tone: Option<ChannelTone>,
    /// D-STAR destination. An empty callsign becomes `CQCQCQ`.
    pub ur_call: Option<UrCallsign>,
    /// The repeaters of a D-STAR channel.
    pub repeater: Option<ChannelRepeater>,
    /// D-STAR squelch mode.
    pub digital_squelch: Option<DigitalSquelch>,
    /// D-STAR code, retained even with code squelch off.
    pub digital_code: Option<DigitalCode>,
    /// Exclude the channel from a scan. Only the channels 000 to 999 can have
    /// this; a weather channel has [`Channels::set_weather_lockout`].
    pub scan_lockout: Option<bool>,
    /// The name, or [`ChannelName::EMPTY`] to remove it.
    pub name: Option<ChannelName>,
    /// Group of a regular memory channel.
    pub group: Option<MemoryGroup>,
}

impl ChannelEdit {
    /// The record that an empty channel starts from: the frequency with the mode,
    /// as [`Channels::set`] stores them. `None` without a frequency.
    fn new_record(&self) -> Result<Option<StoredChannel>, ValidationError> {
        self.frequency
            .map(|frequency| {
                let mut channel =
                    CatChannelRecord::from(Tuning::new(frequency, SelectableMode::Fm));
                channel.mode = self.mode.unwrap_or(channel.mode);
                StoredChannel::from_cat_record(&channel.into())
            })
            .transpose()
    }

    /// Set where the channel receives and transmits.
    fn set_frequencies(&self, record: &mut StoredChannel) -> Result<(), ValidationError> {
        // An edit that names reverse gives the frequency and the offset without it.
        // It starts from there, so that it leads to the same channel each time.
        if self.reverse.is_some() {
            if self.frequency.is_some() {
                record.duplex.drop_reverse();
            } else if self.transmit.is_some() {
                record.set_reverse(false)?;
            }
        }
        if let Some(frequency) = self.frequency {
            record.receive_frequency = frequency;
        }
        if let Some(transmit) = self.transmit {
            record.set_transmit(transmit);
        }
        if self.frequency.is_some() || self.transmit.is_some() {
            let _is_in_range = record.transmit_frequency()?;
        }
        self.reverse
            .map_or(Ok(()), |reverse| record.set_reverse(reverse))
    }

    fn apply(&self, record: &mut StoredChannel) -> Result<(), ValidationError> {
        let before = (record.mode, record.ur_call, record.route);
        self.set_frequencies(record)?;
        if let Some(mode) = self.mode {
            record.change_mode(StoredMode::new(mode)?);
        }
        if let Some(tone) = self.tone {
            set_tone(record, tone);
        }
        if let Some(call) = &self.ur_call {
            record.ur_call = StoredCallsign::new(call.as_str())?;
        }
        if let Some(repeater) = self.repeater {
            record.set_repeater(repeater);
        }
        record.receive_step = self.receive_step.unwrap_or(record.receive_step);
        record.transmit_step = self.transmit_step.unwrap_or(record.transmit_step);
        record.digital_squelch = self.digital_squelch.unwrap_or(record.digital_squelch);
        record.digital_code = self.digital_code.unwrap_or(record.digital_code);
        record.keep();
        // A channel from DR mode has the kind of its destination for a cross tone.
        let has_kind =
            record.mode.mode() == OperatingMode::Dr || record.cross_tone.combination().is_none();
        if has_kind && before != (record.mode, record.ur_call, record.route) {
            set_kind_of_destination(record);
        }
        Ok(())
    }
}

impl Channels {
    /// The pages holding the flags, record and name of a channel, for
    /// [`Configuration::guarded_replacements`](super::Configuration::guarded_replacements).
    #[must_use]
    pub fn entry_pages(address: MemoryChannelAddress) -> Vec<Page> {
        let slot = PhysicalChannel::from(address).index();
        pages_holding(&[flag_region(slot), record_region(slot), name_region(slot)])
    }

    /// Apply all fields of an edit together. The repeaters, the route and the
    /// bits of unknown meaning stay unless the edit has a source or a repeater.
    ///
    /// # Errors
    ///
    /// On error nothing changes. Returns
    ///
    /// - [`ChannelsError::Empty`] for an empty channel and an edit without a
    ///   frequency and without a source,
    /// - [`ChannelsError::GroupFixed`] for a group and
    ///   [`ChannelsError::NoLockout`] for a lockout of another channel than 000 to
    ///   999,
    /// - [`ChannelsError::NoRepeater`] for the mode DR when neither the edit nor
    ///   the record has a repeater,
    /// - [`ChannelsError::Channel`] for a stored record that cannot be read, when
    ///   the shift would lead to a transmit frequency outside [`Frequency`], and
    ///   for reverse on a channel with a transmit frequency of its own.
    pub fn edit(
        &mut self,
        address: MemoryChannelAddress,
        edit: &ChannelEdit,
    ) -> Result<(), ChannelsError> {
        let channel = PhysicalChannel::from(address);
        if edit.group.is_some() && !matches!(address, MemoryChannelAddress::Regular(_)) {
            return Err(ChannelsError::GroupFixed { channel });
        }
        check_lockout(address, edit.scan_lockout == Some(true))?;
        let invalid = |source| ChannelsError::Channel { channel, source };
        let mut record = if let Some(source) = &edit.source {
            // It also replaces a record that cannot be read.
            source.clone()
        } else if let Some(stored) = self.entry(address)?.record() {
            stored.clone()
        } else {
            let new = edit.new_record().map_err(invalid)?;
            new.ok_or(ChannelsError::Empty { channel })?
        };
        let received = record.receive_frequency;
        edit.apply(&mut record).map_err(invalid)?;
        if edit.mode == Some(OperatingMode::Dr) && !has_repeater(&record) {
            return Err(ChannelsError::NoRepeater { channel });
        }
        let [stored_code, stored_lockout, ..] = *of(&self.flags, channel.index());
        let lockout = matches!(address, MemoryChannelAddress::Regular(_))
            && edit.scan_lockout.unwrap_or(stored_lockout == 1);
        // A code that this crate does not compute stays while the frequency does.
        let has_new_code = edit.source.is_some()
            || edit.frequency.is_some()
            || record.receive_frequency != received;
        let code = if has_new_code {
            BandCode::for_frequency(record.receive_frequency).as_raw()
        } else {
            stored_code
        };
        self.put(channel, code, lockout, record.to_bytes());
        if let Some(group) = edit.group {
            let [_code, _lockout, stored, _other] = of_mut(&mut self.flags, channel.index());
            *stored = group.index();
        }
        if let Some(name) = edit.name {
            self.set_name(channel, name);
        }
        Ok(())
    }
}

/// Whether the record names a repeater as RPT1.
fn has_repeater(record: &StoredChannel) -> bool {
    record.rpt1 != StoredCallsign::DIRECT && !record.rpt1.text().trim().is_empty()
}
