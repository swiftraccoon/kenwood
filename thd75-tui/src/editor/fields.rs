//! Checked regular-channel settings. All edits share the same draft path.

use std::collections::BTreeMap;

use kenwood_thd75::memory::channel_plan::{ChannelDraft, ChannelPlan};
use kenwood_thd75::memory::repeaterbook::AccessTone;
use kenwood_thd75::types::{
    ChannelDisplayName, ChannelMode, CrossToneType, CtcssCode, DigitalSquelchCode,
    DigitalSquelchType, DstarCallsign, FineStep, Frequency, MemoryChannelBand, MemoryGroup,
    ShiftDirection, StepSize, StoredChannel, ToneCode, ToneMode,
};
use kenwood_thd75::{MemoryImage, RegularChannel};

use super::{Failure, pair, text};

type Fields<'a> = BTreeMap<&'a str, &'a str>;

fn parse<'a>(input: &[&'a str]) -> Result<Fields<'a>, Failure> {
    if input.is_empty() {
        return Err("Enter at least one field as key=value.".into());
    }
    let mut fields = Fields::new();
    for item in input {
        let (key, value) = pair(item)?;
        if fields.insert(key, value).is_some() {
            return Err(format!("Duplicate field {key:?}").into());
        }
    }
    if fields.contains_key("tx") && (fields.contains_key("shift") || fields.contains_key("offset"))
    {
        return Err("Choose split tx or shift and offset.".into());
    }
    Ok(fields)
}

pub(super) fn create(
    image: &MemoryImage,
    slot: RegularChannel,
    input: &[&str],
) -> Result<ChannelPlan, Failure> {
    let fields = parse(input)?;
    let mut draft = ChannelDraft::new(
        slot,
        ChannelDisplayName::new("")?,
        frequency(fields.get("hz").ok_or("Supply hz in hertz.")?)?,
        band(
            fields
                .get("band")
                .ok_or("Supply band=vhf, uhf, 220 or 50.")?,
        )?,
    )?;
    edit(&mut draft, &fields)?;
    Ok(ChannelPlan::create(image, &draft.into_entry()?)?)
}

pub(super) fn bulk(
    image: &MemoryImage,
    slots: &[RegularChannel],
    input: &[&str],
) -> Result<ChannelPlan, Failure> {
    let fields = parse(input)?;
    let mut replacements = Vec::with_capacity(slots.len());
    for &slot in slots {
        let mut draft = ChannelDraft::from_entry(&image.channels().get(slot)?)?;
        edit(&mut draft, &fields)?;
        replacements.push(draft.into_entry()?);
    }
    Ok(ChannelPlan::edit_many(image, &replacements)?)
}

fn band(input: &str) -> Result<MemoryChannelBand, Failure> {
    Ok(match input {
        "vhf" => MemoryChannelBand::Vhf,
        "uhf" => MemoryChannelBand::Uhf,
        "220" => MemoryChannelBand::Band220,
        "50" => MemoryChannelBand::Band50MHz,
        _ => return Err("Band must be vhf, uhf, 220 or 50.".into()),
    })
}

fn enabled(input: &str) -> Result<bool, Failure> {
    match input {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("Use on or off.".into()),
    }
}

fn frequency(input: &str) -> Result<Frequency, Failure> {
    match input.parse()? {
        0 | u32::MAX => Err("Empty channel marker is not a frequency.".into()),
        hz => Ok(Frequency::new(hz)),
    }
}

fn step(input: &str) -> Result<StepSize, Failure> {
    let hz = input.parse::<u32>()?;
    StepSize::ALL
        .into_iter()
        .find(|value| value.as_hz() == hz)
        .ok_or_else(|| "Unsupported step in hertz.".into())
}

fn tone(input: &str) -> Result<ToneCode, Failure> {
    match AccessTone::parse(input) {
        Some(AccessTone::Analog(value)) => Ok(value),
        _ => Err("Use a supported tone in hertz.".into()),
    }
}

fn edit(draft: &mut ChannelDraft, fields: &Fields<'_>) -> Result<(), Failure> {
    let record = &mut draft.record;
    if record.split && fields.contains_key("shift") && !fields.contains_key("offset") {
        return Err("Supply offset when changing split to shift.".into());
    }
    for (&key, &value) in fields {
        match key {
            "name" => draft.name = ChannelDisplayName::new(&text(value))?,
            "band" => draft.band = band(value)?,
            "group" => draft.group = MemoryGroup::new(value.parse()?)?,
            "lockout" => draft.scan_lockout = enabled(value)?,
            "hz" => record.receive_frequency = frequency(value)?,
            "mode" => {
                record.mode = ChannelMode::ALL
                    .into_iter()
                    .find(|mode| mode.to_string().eq_ignore_ascii_case(value))
                    .ok_or("Unknown channel mode.")?;
            }
            "rx-step" => record.receive_step = step(value)?,
            "tx-step" => record.transmit_step = step(value)?,
            "fine" => record.fine_tuning = enabled(value)?,
            "fine-step" => {
                record.fine_step = match value {
                    "20" => FineStep::Hz20,
                    "100" => FineStep::Hz100,
                    "500" => FineStep::Hz500,
                    "1000" => FineStep::Hz1000,
                    _ => return Err("Use 20, 100, 500 or 1000 for fine-step.".into()),
                }
            }
            "reverse" => record.reverse = enabled(value)?,
            "offset" => {
                record.split = false;
                record.transmit_offset_or_frequency = Frequency::new(value.parse()?);
            }
            "shift" => {
                record.shift = match value {
                    "simplex" => ShiftDirection::Simplex,
                    "minus" => ShiftDirection::Minus,
                    "plus" => ShiftDirection::Plus,
                    "minus7.6" => ShiftDirection::Minus7Point6MHz,
                    _ => return Err("Use simplex, plus, minus or minus7.6.".into()),
                }
            }
            "tx" => {
                record.split = true;
                record.shift = ShiftDirection::Simplex;
                record.transmit_offset_or_frequency = frequency(value)?;
            }
            _ => signaling(record, key, value)?,
        }
    }
    Ok(())
}

fn signaling(record: &mut StoredChannel, key: &str, value: &str) -> Result<(), Failure> {
    match key {
        "signaling" => {
            record.tone_mode = match value {
                "off" => ToneMode::Off,
                "tone" => ToneMode::Tone,
                "ctcss" => ToneMode::Ctcss,
                "dcs" => ToneMode::Dcs,
                "cross" => ToneMode::CrossTone,
                _ => return Err("Use off, tone, ctcss, dcs or cross.".into()),
            }
        }
        "tone" => record.tone_code = tone(value)?,
        "ctcss" => record.ctcss_code = CtcssCode::try_from(tone(value)?)?,
        "dcs" => {
            let Some(AccessTone::Dcs(code)) = AccessTone::parse(value) else {
                return Err("Use a DCS code such as D023.".into());
            };
            record.dcs_code = code;
        }
        "cross" => {
            record.cross_tone = match value {
                "d/o" => CrossToneType::DcsOff,
                "d/c" => CrossToneType::DcsCtcss,
                "t/c" => CrossToneType::ToneCtcss,
                "t/d" => CrossToneType::ToneDcs,
                _ => return Err("Use d/o, d/c, t/c or t/d.".into()),
            }
            .into();
        }
        "ur" => record.ur_call = DstarCallsign::new(&text(value))?,
        "rpt1" => record.rpt1 = DstarCallsign::new(&text(value))?,
        "rpt2" => record.rpt2 = DstarCallsign::new(&text(value))?,
        "digital" => {
            record.digital_squelch = match value {
                "off" => DigitalSquelchType::Off,
                "code" => DigitalSquelchType::CodeSquelch,
                "call" => DigitalSquelchType::CallsignSquelch,
                _ => return Err("Use off, code or call.".into()),
            }
        }
        "code" => record.digital_squelch_code = DigitalSquelchCode::new(value.parse()?)?,
        _ => return Err(format!("Unknown channel field {key:?}.").into()),
    }
    Ok(())
}
