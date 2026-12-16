//! Editable, typed view of a programmed regular channel.

use super::{ChannelEntry, ChannelPlanError, MemoryError, RegularChannel};
use crate::error::ValidationError;
use crate::types::{
    ChannelByte0eBits3To2, ChannelCodeUnidentifiedBits, ChannelDisplayName, ChannelMode,
    CrossToneType, CtcssCode, DcsCode, DigitalSquelchCode, DigitalSquelchType, DstarCallsign,
    FineStep, Frequency, MemoryChannelBand, MemoryGroup, ShiftDirection, StepSize, StoredChannel,
    StoredChannelFlag, ToneCode, ToneMode,
};

/// The decoded fields of a regular slot. Start with [`Self::new`] for an
/// empty slot or [`Self::from_entry`] for an edit. Pass [`Self::into_entry`]
/// to [`super::ChannelPlan::create`] or [`super::ChannelPlan::edit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelDraft {
    /// Destination slot, 0 through 999.
    pub number: RegularChannel,
    /// Display name, at most 16 printable ASCII bytes.
    pub name: ChannelDisplayName,
    /// Tuning, signaling and D-STAR fields.
    pub record: StoredChannel,
    /// Band marker in the channel flag.
    pub band: MemoryChannelBand,
    /// Memory group used during group scans.
    pub group: MemoryGroup,
    /// Whether scans skip this slot.
    pub scan_lockout: bool,
    original_flag: Option<StoredChannelFlag>,
}

impl ChannelDraft {
    /// Start a simplex FM channel with 5 kHz steps, signaling off and
    /// scanning enabled. The initial group is the hundreds digit of
    /// `number`. The initial inactive tone and CTCSS codes select 100 Hz.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationError`] for a zero or erased receive frequency.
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
            ctcss_code: CtcssCode::try_from(ToneCode::TONE_100HZ)?,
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

    /// Decode all settings from a programmed slot, retaining opaque bits.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelPlanError::Empty`] for an unused slot.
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

    /// Validate the edited record and rebuild the three stored fields.
    ///
    /// # Errors
    ///
    /// Returns [`ChannelPlanError::Memory`] for an invalid receive marker.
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
