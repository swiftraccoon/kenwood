//! Editable fields and exact per-field picker domains.

use std::collections::BTreeSet;

use kenwood_thd75::memory::ChannelEntry;
use kenwood_thd75::memory::channel_plan::ChannelDraft;
use kenwood_thd75::types::{
    ChannelDisplayName, ChannelMode, CrossToneType, CtcssCode, DcsCode, DigitalSquelchCode,
    DigitalSquelchType, DstarCallsign, FineStep, Frequency, MemoryChannelBand, MemoryGroup,
    RegularChannel, ShiftDirection, StepSize, ToneCode, ToneMode,
};

use super::{AutomationError, invalid};

/// Picker on a regular memory form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, uniffi::Enum)]
pub enum MemoryField {
    /// Band marker in the channel flags.
    Band,
    /// Group number for group scan.
    Group,
    /// Exclude this channel from scans.
    Lockout,
    /// Operating mode.
    Mode,
    /// Receive frequency step.
    ReceiveStep,
    /// Transmit frequency step.
    TransmitStep,
    /// Fine tuning enable.
    Fine,
    /// Fine tuning step.
    FineStep,
    /// Interpret transmit MHz as an absolute frequency.
    Split,
    /// Repeater shift direction.
    Shift,
    /// Repeater reverse.
    Reverse,
    /// Active signaling mode.
    Signaling,
    /// Transmit tone index.
    Tone,
    /// Receive decoder index.
    Ctcss,
    /// DCS index.
    Dcs,
    /// Cross-tone combination.
    Cross,
    /// D-STAR squelch type.
    Squelch,
    /// D-STAR squelch code.
    DigitalCode,
}

/// Editable selection. The value must match a choice for this field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct MemorySelection {
    /// Semantic field identifier.
    pub field: MemoryField,
    /// Candidate checked against the field's model domain at preview time.
    pub value: u8,
}

/// A selectable code and display label.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MemoryChoice {
    /// Code to store in the selection.
    pub value: u8,
    /// Readable value with units where applicable.
    pub title: String,
}

fn title(field: MemoryField, value: u8) -> Option<String> {
    Some(match field {
        MemoryField::Band => match MemoryChannelBand::from_wire_code(value).ok()? {
            MemoryChannelBand::Vhf => "VHF",
            MemoryChannelBand::Uhf => "UHF",
            MemoryChannelBand::Band220 => "220 MHz",
            MemoryChannelBand::Band50MHz => "50 MHz",
        }
        .to_owned(),
        MemoryField::Group => MemoryGroup::new(value).ok()?.to_string(),
        MemoryField::Mode => ChannelMode::try_from(value).ok()?.to_string(),
        MemoryField::ReceiveStep | MemoryField::TransmitStep => {
            StepSize::try_from(value).ok()?.to_string()
        }
        MemoryField::FineStep => FineStep::try_from(value).ok()?.to_string(),
        MemoryField::Lockout | MemoryField::Fine | MemoryField::Split | MemoryField::Reverse => {
            match value {
                0 => "Off".to_owned(),
                1 => "On".to_owned(),
                _ => return None,
            }
        }
        MemoryField::Shift => ShiftDirection::try_from(value).ok()?.to_string(),
        MemoryField::Signaling => ToneMode::try_from(value).ok()?.to_string(),
        MemoryField::Tone => format!("{} Hz", ToneCode::new(value).ok()?.as_hz()),
        MemoryField::Ctcss => format!("{} Hz", CtcssCode::new(value).ok()?.as_hz()),
        MemoryField::Dcs => DcsCode::new(value).ok()?.to_string(),
        MemoryField::Cross => match CrossToneType::try_from(value).ok()? {
            CrossToneType::DcsOff => "DCS / Off",
            CrossToneType::ToneDcs => "Tone / DCS",
            CrossToneType::DcsCtcss => "DCS / CTCSS",
            CrossToneType::ToneCtcss => "Tone / CTCSS",
        }
        .to_owned(),
        MemoryField::Squelch => match DigitalSquelchType::try_from(value).ok()? {
            DigitalSquelchType::Off => "Off",
            DigitalSquelchType::CodeSquelch => "Code",
            DigitalSquelchType::CallsignSquelch => "Callsign",
        }
        .to_owned(),
        MemoryField::DigitalCode => DigitalSquelchCode::new(value).ok()?.to_string(),
    })
}

/// Return all allowed codes for a field. Codes can be noncontiguous.
#[must_use]
#[uniffi::export]
pub fn memory_choices(field: MemoryField) -> Vec<MemoryChoice> {
    (0..=u8::MAX)
        .filter_map(|value| {
            Some(MemoryChoice {
                value,
                title: title(field, value)?,
            })
        })
        .collect()
}

/// An editable candidate for one regular memory. All strings and codes are
/// checked against the model before a preview can be produced.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MemoryForm {
    /// Destination slot, 0 through 999.
    pub number: u16,
    /// Display name, up to 16 printable ASCII bytes.
    pub name: String,
    /// Decimal receive frequency in MHz.
    pub receive_mhz: String,
    /// Decimal offset in MHz, or absolute transmit MHz for a split.
    pub transmit_mhz: String,
    /// D-STAR destination.
    pub ur_call: String,
    /// First repeater callsign.
    pub rpt1: String,
    /// Second repeater callsign.
    pub rpt2: String,
    /// Exactly one candidate for each picker.
    pub selections: Vec<MemorySelection>,
}

impl From<&ChannelDraft> for MemoryForm {
    fn from(draft: &ChannelDraft) -> Self {
        let record = &draft.record;
        let selections = [
            (MemoryField::Band, draft.band.to_wire_code()),
            (MemoryField::Group, draft.group.as_raw()),
            (MemoryField::Lockout, u8::from(draft.scan_lockout)),
            (MemoryField::Mode, record.mode.into()),
            (MemoryField::ReceiveStep, record.receive_step.into()),
            (MemoryField::TransmitStep, record.transmit_step.into()),
            (MemoryField::Fine, u8::from(record.fine_tuning)),
            (MemoryField::FineStep, record.fine_step.into()),
            (MemoryField::Split, u8::from(record.split)),
            (MemoryField::Shift, record.shift.into()),
            (MemoryField::Reverse, u8::from(record.reverse)),
            (MemoryField::Signaling, record.tone_mode.into()),
            (MemoryField::Tone, record.tone_code.as_raw()),
            (MemoryField::Ctcss, record.ctcss_code.as_raw()),
            (MemoryField::Dcs, record.dcs_code.as_raw()),
            (MemoryField::Cross, record.cross_tone.tone_type().into()),
            (MemoryField::Squelch, record.digital_squelch.into()),
            (
                MemoryField::DigitalCode,
                record.digital_squelch_code.as_raw(),
            ),
        ]
        .into_iter()
        .map(|(field, value)| MemorySelection { field, value })
        .collect();
        Self {
            number: draft.number.as_raw(),
            name: draft.name.as_str().to_owned(),
            receive_mhz: format!("{:.6}", record.receive_frequency.as_mhz()),
            transmit_mhz: format!("{:.6}", record.transmit_offset_or_frequency.as_mhz()),
            ur_call: record.ur_call.as_str().to_owned(),
            rpt1: record.rpt1.as_str().to_owned(),
            rpt2: record.rpt2.as_str().to_owned(),
            selections,
        }
    }
}

impl MemoryForm {
    pub(super) fn new(slot: RegularChannel) -> Result<Self, AutomationError> {
        let draft = ChannelDraft::new(
            slot,
            ChannelDisplayName::default(),
            Frequency::new(145_000_000),
            MemoryChannelBand::Vhf,
        )
        .map_err(invalid)?;
        let mut form = Self::from(&draft);
        form.receive_mhz.clear();
        Ok(form)
    }

    pub(super) fn from_entry(entry: &ChannelEntry) -> Result<Option<Self>, AutomationError> {
        if !entry.is_programmed() {
            return Ok(None);
        }
        let draft = ChannelDraft::from_entry(entry).map_err(invalid)?;
        Ok(Some(Self::from(&draft)))
    }

    pub(super) fn entry(&self) -> Result<ChannelEntry, AutomationError> {
        let mut draft = ChannelDraft::new(
            RegularChannel::new(self.number).map_err(invalid)?,
            ChannelDisplayName::new(&self.name).map_err(invalid)?,
            Frequency::from_mhz_str(&self.receive_mhz).map_err(invalid)?,
            MemoryChannelBand::Vhf,
        )
        .map_err(invalid)?;
        let mut expected: BTreeSet<_> = Self::from(&draft)
            .selections
            .iter()
            .map(|selection| selection.field)
            .collect();
        let record = &mut draft.record;
        record.transmit_offset_or_frequency =
            Frequency::from_mhz_str(&self.transmit_mhz).map_err(invalid)?;
        record.ur_call = DstarCallsign::new(&self.ur_call).map_err(invalid)?;
        record.rpt1 = DstarCallsign::new(&self.rpt1).map_err(invalid)?;
        record.rpt2 = DstarCallsign::new(&self.rpt2).map_err(invalid)?;
        for &MemorySelection { field, value } in &self.selections {
            if !expected.remove(&field) || title(field, value).is_none() {
                return Err(invalid(format_args!(
                    "Invalid or repeated {field:?} selection."
                )));
            }
            match field {
                MemoryField::Band => {
                    draft.band = MemoryChannelBand::from_wire_code(value).map_err(invalid)?;
                }
                MemoryField::Group => draft.group = MemoryGroup::new(value).map_err(invalid)?,
                MemoryField::Lockout => draft.scan_lockout = value == 1,
                MemoryField::Mode => record.mode = ChannelMode::try_from(value).map_err(invalid)?,
                MemoryField::ReceiveStep => {
                    record.receive_step = StepSize::try_from(value).map_err(invalid)?;
                }
                MemoryField::TransmitStep => {
                    record.transmit_step = StepSize::try_from(value).map_err(invalid)?;
                }
                MemoryField::Fine => record.fine_tuning = value == 1,
                MemoryField::FineStep => {
                    record.fine_step = FineStep::try_from(value).map_err(invalid)?;
                }
                MemoryField::Split => record.split = value == 1,
                MemoryField::Shift => {
                    record.shift = ShiftDirection::try_from(value).map_err(invalid)?;
                }
                MemoryField::Reverse => record.reverse = value == 1,
                MemoryField::Signaling => {
                    record.tone_mode = ToneMode::try_from(value).map_err(invalid)?;
                }
                MemoryField::Tone => record.tone_code = ToneCode::new(value).map_err(invalid)?,
                MemoryField::Ctcss => record.ctcss_code = CtcssCode::new(value).map_err(invalid)?,
                MemoryField::Dcs => record.dcs_code = DcsCode::new(value).map_err(invalid)?,
                MemoryField::Cross => {
                    record.cross_tone = CrossToneType::try_from(value).map_err(invalid)?.into();
                }
                MemoryField::Squelch => {
                    record.digital_squelch =
                        DigitalSquelchType::try_from(value).map_err(invalid)?;
                }
                MemoryField::DigitalCode => {
                    record.digital_squelch_code =
                        DigitalSquelchCode::new(value).map_err(invalid)?;
                }
            }
        }
        if !expected.is_empty() {
            return Err(invalid("Missing memory selections."));
        }
        draft.into_entry().map_err(invalid)
    }
}
