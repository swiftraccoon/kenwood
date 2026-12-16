//! Compare, preview and export local TH-D75 backups as JSON Lines.
//!
//! Accepts raw MCP images and complete `.d75` configurations. The output
//! can include callsigns, positions and other private settings. No command
//! opens a radio or updates either input file.
//!
//! `diff` emits and flushes all changed pages before decoding settings,
//! groups and channels. If decoding fails, stdout retains those JSON Lines
//! and the command returns the decoding error with a nonzero exit status.
//!
//! ```text
//! cargo run -p kenwood-thd75 --example backup -- diff before.bin after.d75
//! cargo run -p kenwood-thd75 --example backup -- preview current.bin backup.bin radio.Beep
//! cargo run -p kenwood-thd75 --example backup -- channels backup.bin --mode FM --sort frequency
//! cargo run -p kenwood-thd75 --example backup -- channels backup.bin --duplicates
//! ```

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::Path;

use kenwood_schema::DecodedFieldValue;
use kenwood_thd75::MemoryImage;
use kenwood_thd75::memory::backup::{ChannelOrder, ChannelQuery, MenuChange, MenuRestore};
use kenwood_thd75::memory::{ChannelEntry, MenuField, menu_field};
use kenwood_thd75::protocol::programming::TOTAL_SIZE;
use kenwood_thd75::sdcard::config::HEADER_SIZE;
use kenwood_thd75::types::{
    ChannelDisplayName, ChannelMode, Frequency, MemoryChannelBand, MemoryGroup,
};
use serde_json::{Value, json};

use aprs as _;
use aprs_is as _;
use ax25_codec as _;
use dstar_gateway_core as _;
use encoding_rs as _;
use kenwood_transport as _;
use kiss_tnc as _;
use mmdvm as _;
use mmdvm_core as _;
use proptest as _;
use thiserror as _;
use tokio as _;
use tokio_serial as _;
use tracing as _;

type Failure = Box<dyn std::error::Error>;

const USAGE: &str = "Use diff BEFORE AFTER, preview CURRENT BACKUP FIELD..., or channels IMAGE \
[--name TEXT] [--group N] [--mode MODE] [--hz HZ] [--duplicates] \
[--sort number|name|frequency|group]";

fn load(path: &Path) -> Result<MemoryImage, Failure> {
    let mut bytes = Vec::new();
    let _size = std::fs::File::open(path)?
        .take(u64::try_from(HEADER_SIZE + TOTAL_SIZE + 1)?)
        .read_to_end(&mut bytes)?;
    Ok(MemoryImage::from_backup_bytes(path, bytes)?)
}

fn parse_query(options: &[OsString]) -> Result<ChannelQuery, Failure> {
    let mut query = ChannelQuery::default();
    let mut args = options.iter();
    let mut seen = BTreeSet::new();
    while let Some(option) = args.next() {
        let name = option.to_str().ok_or(USAGE)?;
        if !seen.insert(name) {
            return Err(format!("repeated channel option {name:?}").into());
        }
        if name == "--duplicates" {
            query.duplicates_only = true;
            continue;
        }
        let value = args.next().and_then(|s| s.to_str()).ok_or(USAGE)?;
        match name {
            "--name" => query.name_contains = Some(ChannelDisplayName::new(value)?),
            "--mode" => {
                query.mode = Some(
                    ChannelMode::ALL
                        .into_iter()
                        .find(|m| m.to_string().eq_ignore_ascii_case(value))
                        .ok_or("unknown stored channel mode")?,
                );
            }
            "--group" => query.group = Some(MemoryGroup::new(value.parse()?)?),
            "--hz" => query.frequency = Some(Frequency::new(value.parse()?)),
            "--sort" => {
                query.order = match value {
                    "number" => ChannelOrder::Number,
                    "name" => ChannelOrder::Name,
                    "frequency" => ChannelOrder::Frequency,
                    "group" => ChannelOrder::Group,
                    _ => return Err(USAGE.into()),
                };
            }
            _ => return Err(USAGE.into()),
        }
    }
    Ok(query)
}

fn channel(entry: &ChannelEntry) -> Value {
    let Some(record) = entry.programmed() else {
        return Value::Null;
    };
    let flag = entry.flag();
    let unknown = record.unidentified_code_bits;
    json!({
        "channel": entry.number().as_raw(),
        "name": entry.name().as_str(),
        "group": flag.group().map(MemoryGroup::as_raw),
        "band_code": flag.band().map(MemoryChannelBand::to_wire_code),
        "scan_lockout": flag.scan_lockout(),
        "flags": flag.to_wire_bytes(),
        "mode": record.mode.to_string(),
        "receive_hz": record.receive_frequency.as_hz(),
        "transmit_offset_or_frequency_hz": record.transmit_offset_or_frequency.as_hz(),
        "shift": record.shift.to_string(),
        "split": record.split,
        "reverse": record.reverse,
        "receive_step_hz": record.receive_step.as_hz(),
        "transmit_step_hz": record.transmit_step.as_hz(),
        "fine_tuning": record.fine_tuning,
        "fine_step": record.fine_step.to_string(),
        "tone_mode": record.tone_mode.to_string(),
        "tone_index": record.tone_code.as_raw(),
        "ctcss_index": record.ctcss_code.as_raw(),
        "dcs_index": record.dcs_code.as_raw(),
        "cross_tone": record.cross_tone.as_raw(),
        "digital_squelch": u8::from(record.digital_squelch),
        "digital_squelch_code": record.digital_squelch_code.as_raw(),
        "ur_call": record.ur_call.as_str(),
        "rpt1": record.rpt1.as_str(),
        "rpt2": record.rpt2.as_str(),
        "preserved_bits": {
            "byte_0e_bits_3_to_2": record.byte_0e_bits_3_to_2.as_raw(),
            "ctcss_high": unknown.ctcss_code_bits_7_to_6(),
            "dcs_high": unknown.dcs_code_bit_7(),
            "digital_squelch_high": unknown.digital_squelch_code_bit_7(),
        },
    })
}

fn value(field: &MenuField, stored: &DecodedFieldValue) -> Value {
    match stored {
        DecodedFieldValue::Unsigned(raw) => field
            .option(*raw)
            .and_then(|o| o.label)
            .map_or_else(|| json!(raw), |label| json!({"raw": raw, "label": label})),
        DecodedFieldValue::Signed(raw) => json!(raw),
        DecodedFieldValue::Bool(enabled) => json!(enabled),
        DecodedFieldValue::Text(text) => json!(text),
        DecodedFieldValue::Bytes(bytes) => json!(bytes),
    }
}

fn write_menu(output: &mut impl Write, changes: &[MenuChange]) -> io::Result<()> {
    for change in changes {
        let field = change.field();
        let line = json!({
            "setting": field.descriptor.name,
            "before": value(field, change.before()),
            "after": value(field, change.after()),
        });
        writeln!(output, "{line}")?;
    }
    Ok(())
}

fn diff(output: &mut impl Write, before: &MemoryImage, after: &MemoryImage) -> Result<(), Failure> {
    for change in before.page_changes(after) {
        let line = json!({
            "page": change.page().as_raw(),
            "first_offset": change.first_offset(),
            "changed_bytes": change.changed_bytes(),
        });
        writeln!(output, "{line}")?;
    }
    output.flush()?;
    let menu = before.menu_changes(after)?;
    let groups = before.group_name_changes(after)?;
    let channels = before.channel_changes(after)?;
    write_menu(output, &menu)?;
    for change in groups {
        let line = json!({"group": change.group.as_raw(), "before": change.before.as_str(), "after": change.after.as_str()});
        writeln!(output, "{line}")?;
    }
    for change in channels {
        let mut before = channel(change.before());
        let mut after = channel(change.after());
        if let (Some(a), Some(b)) = (before.as_object_mut(), after.as_object_mut()) {
            a.retain(|key, value| b.get(key) != Some(value));
            b.retain(|key, _| a.contains_key(key));
        }
        let line =
            json!({"channel": change.after().number().as_raw(), "before": before, "after": after});
        writeln!(output, "{line}")?;
    }
    Ok(())
}

fn preview(
    output: &mut impl Write,
    current: &MemoryImage,
    backup: &MemoryImage,
    names: &[OsString],
) -> Result<(), Failure> {
    let mut fields = Vec::new();
    for name in names {
        let name = name.to_str().ok_or(USAGE)?;
        let field = menu_field(name).ok_or_else(|| format!("unknown menu setting {name:?}"))?;
        fields.push(field);
    }
    let snapshot = current.menu_snapshot(&fields)?;
    let plan = MenuRestore::plan(&snapshot, backup, &fields)?;
    write_menu(output, plan.changes())?;
    Ok(())
}

fn main() -> Result<(), Failure> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut output = io::BufWriter::new(io::stdout().lock());
    match args.as_slice() {
        [cmd, before, after] if cmd == "diff" => {
            diff(&mut output, &load(before.as_ref())?, &load(after.as_ref())?)?;
        }
        [cmd, current, backup, names @ ..] if cmd == "preview" && !names.is_empty() => {
            preview(
                &mut output,
                &load(current.as_ref())?,
                &load(backup.as_ref())?,
                names,
            )?;
        }
        [cmd, input, options @ ..] if cmd == "channels" => {
            let query = parse_query(options)?;
            for entry in load(input.as_ref())?.channels().search(&query)? {
                writeln!(output, "{}", channel(&entry))?;
            }
        }
        _ => return Err(USAGE.into()),
    }
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_or_repeated_options_are_rejected() -> Result<(), Failure> {
        let query =
            parse_query(&["--group", "29", "--mode", "fm", "--duplicates"].map(OsString::from))?;
        assert_eq!(query.group, Some(MemoryGroup::new(29)?));
        assert_eq!(query.mode, Some(ChannelMode::Fm));
        assert!(query.duplicates_only, "duplicates filter was ignored");
        for args in [
            ["--group", "30"],
            ["--sort", "random"],
            ["--mode", "invalid"],
            ["--duplicates", "--duplicates"],
        ] {
            assert!(parse_query(&args.map(OsString::from)).is_err(), "{args:?}");
        }
        Ok(())
    }

    #[test]
    fn diff_flushes_page_records_before_returning_a_typed_decode_error() -> Result<(), Failure> {
        use kenwood_schema::CodecError;
        use kenwood_thd75::memory::SchemaError;

        let before = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
        let mut after = before.clone();
        after.write_region(0x639, &[0x40])?;
        after.write_region(0x1071, &[2])?;
        let mut output = io::BufWriter::new(Vec::new());
        let result = diff(&mut output, &before, &after);
        assert!(
            matches!(
                result
                    .as_ref()
                    .err()
                    .and_then(|error| error.downcast_ref::<SchemaError>()),
                Some(SchemaError::Codec {
                    field: "radio.Beep",
                    source: CodecError::NonCanonicalBoolean { value: 2 },
                })
            ),
            "{result:?}"
        );
        let pages = std::str::from_utf8(output.get_ref())?
            .lines()
            .map(serde_json::from_str::<Value>)
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(
            pages,
            [
                json!({"page": 6, "first_offset": 0x639, "changed_bytes": 1}),
                json!({"page": 16, "first_offset": 0x1071, "changed_bytes": 1}),
            ]
        );
        Ok(())
    }

    #[test]
    fn preview_only_emits_selected_changes() -> Result<(), Failure> {
        let current = MemoryImage::from_raw(vec![0; TOTAL_SIZE])?;
        let mut backup = current.clone();
        backup.write_region(0x1071, &[1, 3])?;
        let mut output = Vec::new();
        preview(&mut output, &current, &backup, &["radio.Beep".into()])?;
        let change: Value = serde_json::from_slice(&output)?;
        assert_eq!(
            change,
            json!({"setting": "radio.Beep", "before": false, "after": true})
        );
        assert_eq!(current.read_region(0x1071, 2), Some([0, 0].as_slice()));
        Ok(())
    }
}
