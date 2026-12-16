//! Typed settings for creating and editing a regular memory.

use std::collections::BTreeMap;

use kenwood_thd75::memory::channel_plan::ChannelDraft;
use kenwood_thd75::memory::repeaterbook::AccessTone;
use kenwood_thd75::types::{
    ChannelDisplayName, CrossToneType, CtcssCode, DigitalSquelchCode, DigitalSquelchType,
    DstarCallsign, FineStep, Frequency, MemoryChannelBand, ShiftDirection, StepSize, StoredChannel,
    ToneCode, ToneMode,
};

use super::{AppResult, ChannelPlan, MemoryImage, RegularChannel, backup};

type Settings<'a> = BTreeMap<&'a str, &'a str>;

fn settings<'a>(values: &[&'a str]) -> AppResult<Settings<'a>> {
    if values.is_empty() {
        return Err("Supply one or more channel settings as key=value.".into());
    }
    let mut fields = Settings::new();
    for field in values {
        let (key, value) = field
            .split_once('=')
            .ok_or("Use key=value for channel settings.")?;
        if fields.insert(key, value).is_some() {
            return Err(format!("Repeated channel setting {key:?}.").into());
        }
    }
    if fields.contains_key("tx") && (fields.contains_key("offset") || fields.contains_key("shift"))
    {
        return Err("Use either a split TX frequency or a shift and offset.".into());
    }
    Ok(fields)
}

pub(super) fn create(
    image: &MemoryImage,
    slot: RegularChannel,
    values: &[&str],
) -> AppResult<ChannelPlan> {
    let mut fields = settings(values)?;
    let hz = fields
        .remove("hz")
        .ok_or("Set hz to the receive frequency in hertz.")?;
    let marker = fields
        .remove("band")
        .ok_or("Set band to vhf, 220, uhf or 50.")?;
    let draft = ChannelDraft::new(
        slot,
        ChannelDisplayName::new("")?,
        backup::receive_frequency(hz)?,
        band(marker)?,
    )?;
    let entry = update(draft, &fields)?.into_entry()?;
    Ok(ChannelPlan::create(image, &entry)?)
}

pub(super) fn edit(
    image: &MemoryImage,
    slot: RegularChannel,
    values: &[&str],
) -> AppResult<ChannelPlan> {
    edit_many(image, &[slot], values)
}

pub(super) fn edit_many(
    image: &MemoryImage,
    slots: &[RegularChannel],
    values: &[&str],
) -> AppResult<ChannelPlan> {
    let fields = settings(values)?;
    let mut replacements = Vec::with_capacity(slots.len());
    for &slot in slots {
        let draft = ChannelDraft::from_entry(&image.channels().get(slot)?)?;
        replacements.push(update(draft, &fields)?.into_entry()?);
    }
    Ok(ChannelPlan::edit_many(image, &replacements)?)
}

fn band(value: &str) -> AppResult<MemoryChannelBand> {
    match value {
        "vhf" => Ok(MemoryChannelBand::Vhf),
        "220" => Ok(MemoryChannelBand::Band220),
        "uhf" => Ok(MemoryChannelBand::Uhf),
        "50" => Ok(MemoryChannelBand::Band50MHz),
        _ => Err("Use vhf, 220, uhf or 50 for band.".into()),
    }
}

fn enabled(value: &str) -> AppResult<bool> {
    match value {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("Use on or off.".into()),
    }
}

fn step(value: &str) -> AppResult<StepSize> {
    let hz = value.parse::<u32>()?;
    StepSize::ALL
        .into_iter()
        .find(|step| step.as_hz() == hz)
        .ok_or_else(|| "Unknown channel step in hertz.".into())
}

fn tone(value: &str) -> AppResult<ToneCode> {
    if let Some(AccessTone::Analog(code)) = AccessTone::parse(value) {
        Ok(code)
    } else {
        Err("Supply a supported tone in hertz.".into())
    }
}

pub(super) fn text(value: &str) -> String {
    value.replace("%20", " ").replace("%25", "%")
}

fn update(mut draft: ChannelDraft, fields: &Settings<'_>) -> AppResult<ChannelDraft> {
    let record = &mut draft.record;
    if record.split && fields.contains_key("shift") && !fields.contains_key("offset") {
        return Err("Set offset when replacing a split with a shift.".into());
    }
    for (&key, &value) in fields {
        match key {
            "name" => draft.name = ChannelDisplayName::new(&text(value))?,
            "group" => draft.group = backup::memory_group(value)?,
            "lockout" => draft.scan_lockout = enabled(value)?,
            "band" => draft.band = band(value)?,
            "hz" => record.receive_frequency = backup::receive_frequency(value)?,
            "mode" => record.mode = backup::channel_mode(value)?,
            "rx-step" => record.receive_step = step(value)?,
            "tx-step" => record.transmit_step = step(value)?,
            "fine" => record.fine_tuning = enabled(value)?,
            "fine-step" => {
                record.fine_step = match value {
                    "20" => FineStep::Hz20,
                    "100" => FineStep::Hz100,
                    "500" => FineStep::Hz500,
                    "1000" => FineStep::Hz1000,
                    _ => return Err("Use 20, 100, 500 or 1000 hertz for fine-step.".into()),
                }
            }
            "reverse" => record.reverse = enabled(value)?,
            "shift" => {
                record.shift = match value {
                    "simplex" => ShiftDirection::Simplex,
                    "plus" => ShiftDirection::Plus,
                    "minus" => ShiftDirection::Minus,
                    "minus7.6" => ShiftDirection::Minus7Point6MHz,
                    _ => return Err("Use simplex, plus, minus or minus7.6 for shift.".into()),
                }
            }
            "offset" => {
                record.split = false;
                record.transmit_offset_or_frequency = Frequency::new(value.parse()?);
            }
            "tx" => {
                record.split = true;
                record.shift = ShiftDirection::Simplex;
                record.transmit_offset_or_frequency = backup::receive_frequency(value)?;
            }
            _ => signaling(record, key, value)?,
        }
    }
    Ok(draft)
}

fn signaling(record: &mut StoredChannel, key: &str, value: &str) -> AppResult<()> {
    match key {
        "signaling" => {
            record.tone_mode = match value {
                "off" => ToneMode::Off,
                "tone" => ToneMode::Tone,
                "ctcss" => ToneMode::Ctcss,
                "dcs" => ToneMode::Dcs,
                "cross" => ToneMode::CrossTone,
                _ => return Err("Use off, tone, ctcss, dcs or cross for signaling.".into()),
            }
        }
        "tone" => record.tone_code = tone(value)?,
        "ctcss" => record.ctcss_code = CtcssCode::try_from(tone(value)?)?,
        "dcs" => {
            let Some(AccessTone::Dcs(code)) = AccessTone::parse(value) else {
                return Err("Supply a DCS code such as D023.".into());
            };
            record.dcs_code = code;
        }
        "cross" => {
            let kind = match value {
                "d/o" => CrossToneType::DcsOff,
                "t/d" => CrossToneType::ToneDcs,
                "d/c" => CrossToneType::DcsCtcss,
                "t/c" => CrossToneType::ToneCtcss,
                _ => return Err("Use d/o, t/d, d/c or t/c for cross.".into()),
            };
            record.cross_tone = kind.into();
        }
        "ur" => record.ur_call = DstarCallsign::new(&text(value))?,
        "rpt1" => record.rpt1 = DstarCallsign::new(&text(value))?,
        "rpt2" => record.rpt2 = DstarCallsign::new(&text(value))?,
        "digital" => {
            record.digital_squelch = match value {
                "off" => DigitalSquelchType::Off,
                "code" => DigitalSquelchType::CodeSquelch,
                "call" => DigitalSquelchType::CallsignSquelch,
                _ => return Err("Use off, code or call for digital.".into()),
            }
        }
        "code" => record.digital_squelch_code = DigitalSquelchCode::new(value.parse()?)?,
        _ => return Err(format!("Unknown channel setting {key:?}.").into()),
    }
    Ok(())
}
