//! The operations on channels and groups, and what their previews show.

use std::fs::File;
use std::io::Read as _;

use kenwood_thd75::MemoryImage;
use kenwood_thd75::memory::ChannelEntry;
use kenwood_thd75::memory::channel_plan::{ChannelFields, ChannelPlan, unescape_word};
use kenwood_thd75::memory::repeaterbook::{CsvLine, MatchStatus, RepeaterBook};
use kenwood_thd75::types::{
    ChannelDisplayName, CrossToneType, DigitalSquelchType, MemoryChannelBand, MemoryGroup,
    RegularChannel, ShiftDirection, ToneMode,
};

use super::{Action, Failure, Sheet};
use crate::journal::memory_pages;

/// Read words such as `2=42`.
fn pairs<T>(
    items: &[&str],
    convert: impl Fn(&str, &str) -> Result<T, Failure>,
) -> Result<Vec<T>, Failure> {
    if items.is_empty() {
        return Err("At least one pair is missing, such as 2=42.".into());
    }
    items
        .iter()
        .map(|item| {
            let (left, right) = item
                .split_once('=')
                .ok_or_else(|| format!("{item} is no pair such as 2=42."))?;
            convert(left, right)
        })
        .collect()
}

/// Read a list of repeaters.
fn book(path: &str) -> Result<RepeaterBook, Failure> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let mut contents = String::new();
    let size = File::open(unescape_word(path))?
        .take(LIMIT + 1)
        .read_to_string(&mut contents)?;
    if u64::try_from(size)? > LIMIT {
        return Err("The list is larger than 8 MiB.".into());
    }
    Ok(RepeaterBook::parse(&contents)?)
}

/// Two lines for each repeater.
fn rows(book: &RepeaterBook) -> Vec<String> {
    book.rows()
        .iter()
        .flat_map(|row| {
            [
                format!(
                    "Line {}  {}  {}{}",
                    row.line().get(),
                    row.call(),
                    row.location(),
                    if row.importable() {
                        ""
                    } else {
                        "  (cannot be imported)"
                    },
                ),
                format!(
                    "  Output {} Hz  input {} Hz  uplink {}  downlink {}",
                    row.output().as_hz(),
                    row.input().as_hz(),
                    row.uplink(),
                    row.downlink()
                ),
            ]
        })
        .collect()
}

/// One line for each channel and, if one repeater belongs to it, the transmit
/// frequency and the tones of both.
fn compare(image: &MemoryImage, book: &RepeaterBook) -> Result<Vec<String>, Failure> {
    let mut lines = Vec::new();
    for item in book.compare(image)? {
        let number = item.channel();
        let name = image.channels().name(number)?;
        let status = match item.status() {
            MatchStatus::Unique => "one repeater",
            MatchStatus::Ambiguous => "several repeaters",
            MatchStatus::NotFm => "not FM, not compared",
            MatchStatus::Unmatched => "not in the list",
        };
        lines.push(format!("{number}  {name}  {status}"));
        if let Some(row) = item.line().and_then(|line| book.row(line)) {
            let input = item
                .input()
                .map_or_else(|| "?".into(), |hz| hz.as_hz().to_string());
            lines.push(format!(
                "  Channel  input {input} Hz  uplink {}  downlink {}",
                item.uplink(),
                item.downlink()
            ));
            lines.push(format!(
                "  Line {}  input {} Hz  uplink {}  downlink {}",
                row.line().get(),
                row.input().as_hz(),
                row.uplink(),
                row.downlink()
            ));
        }
    }
    Ok(lines)
}

/// What an operation shows, or would change in `image`.
pub(super) fn preview(image: &MemoryImage, args: &[&str]) -> Result<Sheet, Failure> {
    let plan = match args {
        ["create", number, values @ ..] => {
            ChannelFields::parse(values)?.create(image, number.parse()?)?
        }
        ["edit", number, values @ ..] => {
            ChannelFields::parse(values)?.edit(image, &[number.parse()?])?
        }
        ["bulk", items @ ..] => {
            let split = items
                .iter()
                .position(|entry| entry.contains('='))
                .ok_or("After the channels come settings, such as group=2.")?;
            let (numbers, values) = items.split_at(split);
            ChannelFields::parse(values)?.edit(image, &RegularChannel::parse_selection(numbers)?)?
        }
        ["delete", numbers @ ..] => {
            ChannelPlan::delete_many(image, &RegularChannel::parse_selection(numbers)?)?
        }
        ["copy", from, to] => ChannelPlan::copy(image, from.parse()?, to.parse()?)?,
        ["move", from, to] => ChannelPlan::reorder(image, &[(from.parse()?, to.parse()?)])?,
        ["reorder", items @ ..] => ChannelPlan::reorder(
            image,
            &pairs(items, |from, to| Ok((from.parse()?, to.parse()?)))?,
        )?,
        ["sort", order, numbers @ ..] => ChannelPlan::sort(
            image,
            &RegularChannel::parse_selection(numbers)?,
            order.parse()?,
        )?,
        ["resolve", "keep", keep, "remove", numbers @ ..] => {
            let remove = RegularChannel::parse_selection(numbers)?;
            ChannelPlan::resolve_duplicates(image, keep.parse()?, &remove)?
        }
        ["groups"] => {
            let names = image.channels().group_names()?;
            let channels = image.channels().all()?;
            let lines = MemoryGroup::all()
                .zip(names)
                .map(|(group, name)| {
                    let count = channels
                        .iter()
                        .filter(|entry| entry.flag().group() == Some(group))
                        .count();
                    format!("Group {group}  channels {count}  {name}")
                })
                .collect();
            return Ok(Sheet::report(lines));
        }
        ["group", items @ ..] => {
            let names = pairs(items, |group, name| {
                Ok((
                    group.parse()?,
                    ChannelDisplayName::new(&unescape_word(name))?,
                ))
            })?;
            ChannelPlan::rename_groups(image, &names)?
        }
        ["group-restore", path, groups @ ..] if !groups.is_empty() => {
            let source = MemoryImage::open(unescape_word(path))?;
            let selected = groups
                .iter()
                .map(|group| group.parse())
                .collect::<Result<Vec<_>, _>>()?;
            ChannelPlan::restore_groups(image, &source, &selected)?
        }
        ["restore", path, numbers @ ..] => {
            let selected = RegularChannel::parse_selection(numbers)?;
            let source = MemoryImage::open(unescape_word(path))?;
            ChannelPlan::restore(image, &source, &selected)?
        }
        ["rows", path] => return Ok(Sheet::report(rows(&book(path)?))),
        ["compare", path] => return Ok(Sheet::report(compare(image, &book(path)?)?)),
        ["import", path, items @ ..] => {
            let targets = pairs(items, |line, number| {
                Ok((CsvLine::new(line.parse()?)?, number.parse()?))
            })?;
            book(path)?.import(image, &targets)?
        }
        ["correct", path, items @ ..] => {
            let targets = pairs(items, |number, correction| {
                Ok((number.parse()?, correction.parse()?))
            })?;
            book(path)?.correct(image, &targets)?
        }
        _ => return Err("This is no operation. See the examples.".into()),
    };
    describe(plan)
}

/// The preview of a change: each channel before (-) and after (+).
fn describe(plan: ChannelPlan) -> Result<Sheet, Failure> {
    if plan.is_empty() {
        return Err("This changes nothing.".into());
    }
    let mut lines = vec![format!(
        "Changed channels: {}. Changed group names: {}. Before is -, after is +.",
        plan.changes().len(),
        plan.group_changes().len(),
    )];
    for change in plan.changes() {
        details(&mut lines, "-", change.before());
        details(&mut lines, "+", change.after());
    }
    for change in plan.group_changes() {
        lines.push(format!(
            "Group {}  {:?} → {:?}",
            change.group,
            change.before.as_str(),
            change.after.as_str()
        ));
    }
    lines.extend(memory_pages(plan.writes()));
    Ok(Sheet::confirm(Action::Channels(Box::new(plan)), lines))
}

const fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

/// The settings of a channel, in the words that the operations take.
fn details(lines: &mut Vec<String>, sign: &str, entry: &ChannelEntry) {
    let number = entry.number();
    let Some(record) = entry.programmed() else {
        lines.push(format!("{sign} {number}  empty"));
        return;
    };
    let band = match entry.flag().band() {
        Some(MemoryChannelBand::Vhf) => "vhf",
        Some(MemoryChannelBand::Band220) => "220",
        Some(MemoryChannelBand::Uhf) => "uhf",
        Some(MemoryChannelBand::Band50MHz) => "50",
        None => "?",
    };
    let group = entry
        .flag()
        .group()
        .map_or_else(|| "?".to_owned(), |group| group.to_string());
    let lockout = entry.flag().scan_lockout().map_or("?", on_off);
    let shift = match record.shift {
        ShiftDirection::Simplex => "simplex",
        ShiftDirection::Plus => "plus",
        ShiftDirection::Minus => "minus",
        ShiftDirection::Minus7Point6MHz => "minus7.6",
    };
    let signaling = match record.tone_mode {
        ToneMode::Off => "off",
        ToneMode::Tone => "tone",
        ToneMode::Ctcss => "ctcss",
        ToneMode::Dcs => "dcs",
        ToneMode::CrossTone => "cross",
    };
    let cross = match record.cross_tone.tone_type() {
        CrossToneType::DcsOff => "d/o",
        CrossToneType::ToneDcs => "t/d",
        CrossToneType::DcsCtcss => "d/c",
        CrossToneType::ToneCtcss => "t/c",
    };
    let digital = match record.digital_squelch {
        DigitalSquelchType::Off => "off",
        DigitalSquelchType::CodeSquelch => "code",
        DigitalSquelchType::CallsignSquelch => "call",
    };
    lines.extend([
        format!(
            "{sign} {number}  {:?}  {} Hz  {}",
            entry.name().as_str(),
            record.receive_frequency.as_hz(),
            record.mode
        ),
        format!("{sign}   band {band}  group {group}  lockout {lockout}"),
        format!(
            "{sign}   shift {shift}  {} {} Hz  reverse {}",
            if record.split { "tx" } else { "offset" },
            record.transmit_offset_or_frequency.as_hz(),
            on_off(record.reverse)
        ),
        format!(
            "{sign}   rx-step {} Hz  tx-step {} Hz  fine {}  fine-step {}",
            record.receive_step.as_hz(),
            record.transmit_step.as_hz(),
            on_off(record.fine_tuning),
            record.fine_step
        ),
        format!(
            "{sign}   signaling {signaling}  tone {}  ctcss {}  dcs {}  cross {cross}",
            record.tone_code, record.ctcss_code, record.dcs_code
        ),
        format!(
            "{sign}   digital {digital}  code {}",
            record.digital_squelch_code.as_raw()
        ),
        format!(
            "{sign}   ur {:?}  rpt1 {:?}  rpt2 {:?}",
            record.ur_call.as_str(),
            record.rpt1.as_str(),
            record.rpt2.as_str()
        ),
    ]);
}
