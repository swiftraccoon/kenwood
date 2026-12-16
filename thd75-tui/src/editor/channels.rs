//! Build a complete memory preview without opening a radio.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use kenwood_thd75::MemoryImage;
use kenwood_thd75::memory::ChannelEntry;
use kenwood_thd75::memory::backup::ChannelOrder;
use kenwood_thd75::memory::channel_plan::ChannelPlan;
use kenwood_thd75::memory::repeaterbook::{Correction, CsvLine, RepeaterBook};
use kenwood_thd75::types::{ChannelDisplayName, MemoryGroup, RegularChannel};

use super::{Action, Failure, Sheet, fields, pair, text};

fn slot(value: &str) -> Result<RegularChannel, Failure> {
    Ok(RegularChannel::new(value.parse()?)?)
}

fn group(value: &str) -> Result<MemoryGroup, Failure> {
    Ok(MemoryGroup::new(value.parse()?)?)
}

fn slots(input: &[&str]) -> Result<Vec<RegularChannel>, Failure> {
    let mut seen = BTreeSet::new();
    for token in input.iter().flat_map(|item| item.split(',')) {
        let (first, last) = token.split_once('-').unwrap_or((token, token));
        let (start, end) = (slot(first)?, slot(last)?);
        if start > end {
            return Err("Use ascending ranges such as 5-12.".into());
        }
        for raw in start.as_raw()..=end.as_raw() {
            let number = RegularChannel::new(raw)?;
            if !seen.insert(number) {
                return Err(format!("Duplicate channel {number}").into());
            }
        }
    }
    if seen.is_empty() {
        return Err("Select at least one channel.".into());
    }
    Ok(seen.into_iter().collect())
}

fn pairs<T>(
    items: &[&str],
    convert: impl Fn(&str, &str) -> Result<T, Failure>,
) -> Result<Vec<T>, Failure> {
    if items.is_empty() {
        return Err("Supply at least one pair.".into());
    }
    items
        .iter()
        .map(|item| {
            let (left, right) = pair(item)?;
            convert(left, right)
        })
        .collect()
}

fn book(path: &str) -> Result<RepeaterBook, Failure> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let mut contents = String::new();
    let size = File::open(text(path))?
        .take(LIMIT + 1)
        .read_to_string(&mut contents)?;
    if u64::try_from(size)? > LIMIT {
        return Err("Choose a CSV file up to 8 MiB.".into());
    }
    Ok(RepeaterBook::parse(&contents)?)
}

fn rows(book: &RepeaterBook) -> Vec<String> {
    book.rows()
        .iter()
        .map(|row| {
            format!(
                "Line {}  {}  {:?}  {} / {} Hz  {} / {}  {}",
                row.line().get(),
                row.call(),
                row.location(),
                row.output().as_hz(),
                row.input().as_hz(),
                row.uplink(),
                row.downlink(),
                if row.importable() {
                    "FM"
                } else {
                    "unavailable"
                },
            )
        })
        .collect()
}

fn compare(image: &MemoryImage, book: &RepeaterBook) -> Result<Vec<String>, Failure> {
    let mut lines = Vec::new();
    for item in book.compare(image)? {
        let number = item.channel();
        let name = image.channels().name(number)?;
        lines.push(format!("{number}  {name}  {:?}", item.status()));
        if let Some(row) = item.line().and_then(|line| book.row(line)) {
            let input = item
                .input()
                .map_or_else(|| "?".into(), |hz| hz.as_hz().to_string());
            lines.push(format!(
                "  Current  {input} Hz  {} / {}",
                item.uplink(),
                item.downlink()
            ));
            lines.push(format!(
                "  Line {}  {} Hz  {} / {}",
                row.line().get(),
                row.input().as_hz(),
                row.uplink(),
                row.downlink()
            ));
        }
    }
    Ok(lines)
}

pub(super) fn preview(image: &MemoryImage, args: &[&str]) -> Result<Sheet, Failure> {
    let plan = match args {
        ["create", number, values @ ..] => fields::create(image, slot(number)?, values)?,
        ["edit", number, values @ ..] => fields::bulk(image, &[slot(number)?], values)?,
        ["bulk", items @ ..] => {
            let split = items
                .iter()
                .position(|entry| entry.contains('='))
                .ok_or("Supply settings after the selection.")?;
            let (numbers, values) = items.split_at(split);
            fields::bulk(image, &slots(numbers)?, values)?
        }
        ["delete", numbers @ ..] => ChannelPlan::delete_many(image, &slots(numbers)?)?,
        ["copy", from, to] => ChannelPlan::copy(image, slot(from)?, slot(to)?)?,
        ["move", from, to] => ChannelPlan::reorder(image, &[(slot(from)?, slot(to)?)])?,
        ["reorder", items @ ..] => ChannelPlan::reorder(
            image,
            &pairs(items, |from, to| Ok((slot(from)?, slot(to)?)))?,
        )?,
        ["sort", key, numbers @ ..] => {
            let order = match *key {
                "frequency" => ChannelOrder::Frequency,
                "name" => ChannelOrder::Name,
                "group" => ChannelOrder::Group,
                _ => return Err("Sort by name, frequency or group.".into()),
            };
            ChannelPlan::sort(image, &slots(numbers)?, order)?
        }
        ["resolve", "keep", keep, "remove", numbers @ ..] => {
            ChannelPlan::resolve_duplicates(image, slot(keep)?, &slots(numbers)?)?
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
                    format!("Group {group}  {name}  {count} channels")
                })
                .collect();
            return Ok(Sheet::report(lines));
        }
        ["group", items @ ..] => {
            let names = pairs(items, |id, name| {
                Ok((group(id)?, ChannelDisplayName::new(&text(name))?))
            })?;
            ChannelPlan::rename_groups(image, &names)?
        }
        ["group-restore", path, groups @ ..] if !groups.is_empty() => {
            let source = crate::backup::load(Path::new(&text(path)))?;
            let selected = groups
                .iter()
                .map(|id| group(id))
                .collect::<Result<Vec<_>, _>>()?;
            ChannelPlan::restore_groups(image, &source, &selected)?
        }
        ["restore", path, numbers @ ..] => {
            let source = crate::backup::load(Path::new(&text(path)))?;
            ChannelPlan::restore(image, &source, &slots(numbers)?)?
        }
        ["rows", path] => return Ok(Sheet::report(rows(&book(path)?))),
        ["compare", path] => return Ok(Sheet::report(compare(image, &book(path)?)?)),
        ["import", path, items @ ..] => {
            let targets = pairs(items, |line, number| {
                Ok((CsvLine::new(line.parse()?)?, slot(number)?))
            })?;
            book(path)?.import(image, &targets)?
        }
        ["correct", path, items @ ..] => {
            let targets = pairs(items, |number, field| {
                let how = match field {
                    "input" => Correction::Input,
                    "tone" => Correction::Tone,
                    "both" => Correction::Both,
                    _ => return Err("Use input, tone or both.".into()),
                };
                Ok((slot(number)?, how))
            })?;
            book(path)?.correct(image, &targets)?
        }
        _ => return Err("Unknown operation. Check the examples.".into()),
    };
    describe(plan)
}

fn describe(plan: ChannelPlan) -> Result<Sheet, Failure> {
    if plan.is_empty() {
        return Err("No changes.".into());
    }
    let mut lines = vec![format!(
        "{} channel changes  |  {} group names  |  {} page writes",
        plan.changes().len(),
        plan.group_changes().len(),
        plan.writes().count(),
    )];
    for change in plan.changes() {
        details(&mut lines, "-", change.before());
        details(&mut lines, "+", change.after());
    }
    for change in plan.group_changes() {
        lines.push(format!(
            "Group {}  {:?} -> {:?}",
            change.group,
            change.before.as_str(),
            change.after.as_str()
        ));
    }
    lines.push("Pages in write order".into());
    lines.extend(plan.writes().map(|page| format!("  0x{page:04X}")));
    Ok(Sheet::confirm(Action::Channels(Box::new(plan)), lines))
}

fn details(lines: &mut Vec<String>, sign: &str, entry: &ChannelEntry) {
    let number = entry.number();
    let Some(record) = entry.programmed() else {
        lines.push(format!("{sign} {number}  empty"));
        return;
    };
    let flag = entry.flag();
    lines.extend([
        format!(
            "{sign} {number}  {:?}  {} Hz  {}  {:?}",
            entry.name().as_str(),
            record.receive_frequency.as_hz(),
            record.mode,
            flag.band()
        ),
        format!(
            "{sign}   Group {:?}  Lockout {:?}  Steps {} / {} Hz",
            flag.group(),
            flag.scan_lockout(),
            record.receive_step.as_hz(),
            record.transmit_step.as_hz()
        ),
        format!(
            "{sign}   {} {} Hz  {:?}  Reverse {}  Fine {} {:?}",
            if record.split { "TX" } else { "Offset" },
            record.transmit_offset_or_frequency.as_hz(),
            record.shift,
            record.reverse,
            record.fine_tuning,
            record.fine_step
        ),
        format!(
            "{sign}   {}  Tone {}  CTCSS {}  DCS D{:03}  {:?}",
            record.tone_mode,
            record.tone_code.as_hz(),
            record.ctcss_code.as_hz(),
            record.dcs_code.code_value(),
            record.cross_tone.tone_type()
        ),
        format!(
            "{sign}   Digital {:?} {}  UR {:?}  RPT {:?} / {:?}",
            record.digital_squelch,
            record.digital_squelch_code.as_raw(),
            record.ur_call.as_str(),
            record.rpt1.as_str(),
            record.rpt2.as_str()
        ),
    ]);
}
