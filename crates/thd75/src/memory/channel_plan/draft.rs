//! A channel with all its settings, to fill in or to change.

use super::{ChannelEntry, ChannelPlanError, MemoryError, RegularChannel};
use crate::error::ValidationError;
use crate::types::{
    ChannelByte0eBits3To2, ChannelCodeUnidentifiedBits, ChannelDisplayName, ChannelMode,
    CrossToneType, CtcssCode, DcsCode, DigitalSquelchCode, DigitalSquelchType, DstarCallsign,
    FineStep, Frequency, MemoryChannelBand, MemoryGroup, ShiftDirection, StepSize, StoredChannel,
    StoredChannelFlag, ToneCode, ToneMode,
};

/// A channel to fill in or to change.
///
/// [`new`](Self::new) begins a new one, [`from_entry`](Self::from_entry) takes
/// one that exists. When it is ready, [`into_entry`](Self::into_entry) makes
/// the entry for [`ChannelPlan::create`](super::ChannelPlan::create) or
/// [`ChannelPlan::edit`](super::ChannelPlan::edit).
///
/// ```rust
/// use kenwood_thd75::memory::channel_plan::ChannelDraft;
/// use kenwood_thd75::types::{
///     ChannelDisplayName, Frequency, MemoryChannelBand, RegularChannel, ShiftDirection, ToneMode,
/// };
///
/// let mut repeater = ChannelDraft::new(
///     RegularChannel::new(42)?,
///     ChannelDisplayName::new("LOCAL")?,
///     Frequency::new(145_230_000),
///     MemoryChannelBand::Vhf,
/// )?;
/// repeater.record.shift = ShiftDirection::Minus;
/// repeater.record.transmit_offset_or_frequency = Frequency::new(600_000);
/// repeater.record.tone_mode = ToneMode::Tone; // 100 Hz
/// let entry = repeater.into_entry()?;
/// assert!(entry.is_programmed());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelDraft {
    /// Number of the channel.
    pub number: RegularChannel,
    /// Name of the channel, which may be empty.
    pub name: ChannelDisplayName,
    /// Frequencies, mode, tones and D-STAR callsigns.
    pub record: StoredChannel,
    /// Frequency range of the receive frequency.
    pub band: MemoryChannelBand,
    /// Group of the channel.
    pub group: MemoryGroup,
    /// Whether scans skip the channel.
    pub scan_lockout: bool,
    original_flag: Option<StoredChannelFlag>,
}

impl ChannelDraft {
    /// A new channel for FM, without repeater offset, tone and scan lockout.
    ///
    /// Its steps are 5 kHz. Its group is the hundreds digit of the number, so
    /// channel 342 goes into group 3. The tone and the CTCSS tone are 100 Hz, once
    /// [`tone_mode`](StoredChannel::tone_mode) switches one on. The D-STAR
    /// destination is `CQCQCQ`.
    ///
    /// # Errors
    ///
    /// [`ValidationError`] if the receive frequency is 0 or [`u32::MAX`].
    pub fn new(
        number: RegularChannel,
        name: ChannelDisplayName,
        receive_frequency: Frequency,
        band: MemoryChannelBand,
    ) -> Result<Self, ValidationError> {
        let record = StoredChannel {
            receive_frequency,
            transmit_offset_or_frequency: Frequency::new(0),
            receive_step: StepSize::Hz5000,
            transmit_step: StepSize::Hz5000,
            mode: ChannelMode::Fm,
            fine_tuning: false,
            fine_step: FineStep::Hz20,
            tone_mode: ToneMode::Off,
            reverse: false,
            split: false,
            shift: ShiftDirection::Simplex,
            tone_code: ToneCode::TONE_100HZ,
            ctcss_code: CtcssCode::TONE_100HZ,
            dcs_code: DcsCode::new(0)?,
            cross_tone: CrossToneType::DcsOff.into(),
            byte_0e_bits_3_to_2: ChannelByte0eBits3To2::new(0)?,
            digital_squelch: DigitalSquelchType::Off,
            ur_call: DstarCallsign::cqcqcq(),
            rpt1: DstarCallsign::new("")?,
            rpt2: DstarCallsign::new("")?,
            digital_squelch_code: DigitalSquelchCode::new(0)?,
            unidentified_code_bits: ChannelCodeUnidentifiedBits::new(0, false, false)?,
        };
        record.validate_programmed()?;
        let [hundreds, _] = (number.as_raw() / 100).to_le_bytes();
        Ok(Self {
            number,
            name,
            record,
            band,
            group: MemoryGroup::new(hundreds)?,
            scan_lockout: false,
            original_flag: None,
        })
    }

    /// Takes a channel in use, with its unknown bits.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::Empty`] if the entry is empty.
    pub fn from_entry(entry: &ChannelEntry) -> Result<Self, ChannelPlanError> {
        let number = entry.number();
        let flag = entry.flag();
        let empty = || ChannelPlanError::Empty(number);
        Ok(Self {
            number,
            name: entry.name().clone(),
            record: entry.programmed().ok_or_else(empty)?.clone(),
            band: flag.band().ok_or_else(empty)?,
            group: flag.group().ok_or_else(empty)?,
            scan_lockout: flag.scan_lockout().ok_or_else(empty)?,
            original_flag: Some(flag),
        })
    }

    /// The entry for a plan or an image.
    ///
    /// # Errors
    ///
    /// [`ChannelPlanError::Memory`] if the receive frequency is 0 or [`u32::MAX`].
    pub fn into_entry(self) -> Result<ChannelEntry, ChannelPlanError> {
        let entry = ChannelEntry::new_programmed(
            self.number,
            self.name,
            self.record,
            self.band,
            self.group,
            self.scan_lockout,
        )
        .map_err(|error| MemoryError::InvalidChannelEntry {
            channel: self.number,
            detail: error.to_string(),
        })?;
        Ok(match self.original_flag {
            Some(flag) => entry.with_flag_bits(flag),
            None => entry,
        })
    }
}
