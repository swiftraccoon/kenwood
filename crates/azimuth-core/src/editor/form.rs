//! A memory as text fields and choices.

use std::collections::BTreeSet;

use kenwood_thd75::memory::ChannelEntry;
use kenwood_thd75::memory::channel_plan::ChannelDraft;
use kenwood_thd75::types::{
    ChannelDisplayName, ChannelMode, CrossToneType, CtcssCode, DcsCode, DigitalSquelchCode,
    DigitalSquelchType, DstarCallsign, FineStep, Frequency, MemoryChannelBand, MemoryGroup,
    RegularChannel, ShiftDirection, StepSize, ToneCode, ToneMode,
};

use super::{AutomationError, invalid};

/// A field of a memory that has a list of choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, uniffi::Enum)]
pub enum MemoryField {
    /// Frequency range of the memory.
    Band,
    /// Memory group.
    Group,
    /// Whether scans skip the memory.
    Lockout,
    /// Mode, such as FM or DV.
    Mode,
    /// Tuning step for receiving.
    ReceiveStep,
    /// Tuning step for transmitting.
    TransmitStep,
    /// Whether fine tuning is on.
    Fine,
    /// Step of the fine tuning.
    FineStep,
    /// Whether [`MemoryForm::transmit_mhz`] is a frequency and not an offset.
    Split,
    /// Direction of the repeater offset.
    Shift,
    /// Whether receive and transmit frequency are exchanged.
    Reverse,
    /// Which of tone, CTCSS, DCS and cross tone is used.
    Signaling,
    /// Tone that is transmitted.
    Tone,
    /// CTCSS frequency.
    Ctcss,
    /// DCS code.
    Dcs,
    /// Kinds of cross tone for transmitting and receiving.
    Cross,
    /// Kind of D-STAR squelch.
    Squelch,
    /// Code of the D-STAR squelch.
    DigitalCode,
}

/// The choice for one field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct MemorySelection {
    /// The field.
    pub field: MemoryField,
    /// Code from [`memory_choices`].
    pub value: u8,
}

/// A choice of a field.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MemoryChoice {
    /// Its code.
    pub value: u8,
    /// Text for a user, with a unit where there is one.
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
        MemoryField::Tone => ToneCode::new(value).ok()?.to_string(),
        MemoryField::Ctcss => CtcssCode::new(value).ok()?.to_string(),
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

/// Return the choices of a field. Their codes can have gaps.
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

/// A memory in the form that a user edits.
///
/// The `preview` methods of [`MemoryBook`](crate::MemoryBook) check it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MemoryForm {
    /// Number of the memory, 0 to 999.
    pub number: u16,
    /// Name of at most 16 printable ASCII characters.
    pub name: String,
    /// Receive frequency in MHz, such as `145.500000`. If
    /// [`MemoryField::Reverse`] is on, this is the frequency without reverse, on
    /// which the radio transmits.
    pub receive_mhz: String,
    /// Offset in MHz, or the transmit frequency if [`MemoryField::Split`] is on.
    pub transmit_mhz: String,
    /// D-STAR destination (URCALL).
    pub ur_call: String,
    /// D-STAR repeater of the own area (RPT1).
    pub rpt1: String,
    /// D-STAR gateway or second repeater (RPT2).
    pub rpt2: String,
    /// One choice for each [`MemoryField`].
    pub selections: Vec<MemorySelection>,
}

impl TryFrom<&ChannelDraft> for MemoryForm {
    type Error = AutomationError;

    fn try_from(draft: &ChannelDraft) -> Result<Self, Self::Error> {
        let record = &draft.record;
        let mut normal = record.clone();
        normal
            .set_reverse(false)
            .map_err(|error| invalid(format_args!("Memory {}: {error}", draft.number)))?;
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
            (MemoryField::Reverse, u8::from(record.reverse())),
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
        Ok(Self {
            number: draft.number.as_raw(),
            name: draft.name.as_str().to_owned(),
            receive_mhz: format!("{:.6}", normal.receive_frequency.as_mhz()),
            transmit_mhz: format!("{:.6}", record.transmit_offset_or_frequency.as_mhz()),
            ur_call: record.ur_call.as_str().to_owned(),
            rpt1: record.rpt1.as_str().to_owned(),
            rpt2: record.rpt2.as_str().to_owned(),
            selections,
        })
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
        let mut form = Self::try_from(&draft)?;
        form.receive_mhz.clear();
        Ok(form)
    }

    pub(super) fn from_entry(entry: &ChannelEntry) -> Result<Option<Self>, AutomationError> {
        if !entry.is_programmed() {
            return Ok(None);
        }
        let draft = ChannelDraft::from_entry(entry).map_err(invalid)?;
        Self::try_from(&draft).map(Some)
    }

    pub(super) fn entry(&self) -> Result<ChannelEntry, AutomationError> {
        let mut draft = ChannelDraft::new(
            RegularChannel::new(self.number).map_err(invalid)?,
            ChannelDisplayName::new(&self.name).map_err(invalid)?,
            Frequency::from_mhz_str(&self.receive_mhz).map_err(invalid)?,
            MemoryChannelBand::Vhf,
        )
        .map_err(invalid)?;
        let mut expected: BTreeSet<_> = Self::try_from(&draft)?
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
        let mut reverse = false;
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
                MemoryField::Reverse => reverse = value == 1,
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
        // The form has the frequencies without reverse.
        record.set_reverse(reverse).map_err(invalid)?;
        draft.into_entry().map_err(invalid)
    }
}
