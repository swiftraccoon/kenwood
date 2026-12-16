//! Batch selections share the single-channel preview and guarded apply path.

use std::collections::BTreeSet;
use std::path::Path;

use kenwood_thd75::memory::backup::ChannelOrder;
use kenwood_thd75::types::{ChannelDisplayName, MemoryGroup};
use thd75_repl::aprintln;

use super::{AppResult, ChannelPlan, MemoryImage, RegularChannel, backup, fields, number, show};

fn selection(values: &[&str]) -> AppResult<Vec<RegularChannel>> {
    let mut selected = BTreeSet::new();
    for text in values.iter().flat_map(|value| value.split(',')) {
        let (start, end) = text.split_once('-').unwrap_or((text, text));
        let first = number(start)?;
        let last = number(end)?;
        if first > last {
            return Err("Use ascending channel ranges such as 20-25.".into());
        }
        for raw in first.as_raw()..=last.as_raw() {
            let slot = RegularChannel::new(raw)?;
            if !selected.insert(slot) {
                return Err(format!("Channel {slot} appears twice in the selection.").into());
            }
        }
    }
    if selected.is_empty() {
        return Err("Select one or more regular channels.".into());
    }
    Ok(selected.into_iter().collect())
}

fn moves(values: &[&str]) -> AppResult<Vec<(RegularChannel, RegularChannel)>> {
    values
        .iter()
        .map(|pair| {
            let (source, destination) = pair
                .split_once('=')
                .ok_or("Supply moves as source=destination.")?;
            Ok((number(source)?, number(destination)?))
        })
        .collect()
}

fn labels(values: &[&str]) -> AppResult<Vec<(MemoryGroup, ChannelDisplayName)>> {
    values
        .iter()
        .map(|pair| {
            let (group, name) = pair
                .split_once('=')
                .ok_or("Supply labels as group=name. Use group= to clear a name.")?;
            Ok((
                backup::memory_group(group)?,
                ChannelDisplayName::new(&fields::text(name))?,
            ))
        })
        .collect()
}

fn groups(image: &MemoryImage) -> AppResult<()> {
    let entries = image.channels().all()?;
    for (group, name) in MemoryGroup::all().zip(image.channels().group_names()?) {
        let count = entries
            .iter()
            .filter(|entry| entry.flag().group() == Some(group))
            .count();
        aprintln!(
            "Group {group} {:?} contains {count} channels.",
            name.as_str()
        );
    }
    Ok(())
}

fn duplicates(image: &MemoryImage) -> AppResult<()> {
    let groups = image.channels().duplicate_groups()?;
    aprintln!(
        "Found {} duplicate sets by receive frequency and mode.",
        groups.len()
    );
    for (index, group) in groups.iter().enumerate() {
        aprintln!("Duplicate set {} has {} members.", index + 1, group.len());
        for entry in group {
            show(entry, "candidate");
        }
    }
    Ok(())
}

pub(super) fn plan(image: &MemoryImage, args: &[&str]) -> AppResult<Option<ChannelPlan>> {
    let plan = match args {
        ["move", source, destination] => {
            ChannelPlan::reorder(image, &[(number(source)?, number(destination)?)])?
        }
        ["reorder", pairs @ ..] if !pairs.is_empty() => {
            ChannelPlan::reorder(image, &moves(pairs)?)?
        }
        ["sort", key, slots @ ..] => {
            let order = match *key {
                "name" => ChannelOrder::Name,
                "frequency" => ChannelOrder::Frequency,
                "group" => ChannelOrder::Group,
                _ => return Err("Sort by name, frequency or group.".into()),
            };
            ChannelPlan::sort(image, &selection(slots)?, order)?
        }
        ["bulk", fields_and_slots @ ..] => {
            let split = fields_and_slots
                .iter()
                .position(|word| word.contains('='))
                .ok_or("Supply channel numbers followed by key=value settings.")?;
            let (slots, values) = fields_and_slots.split_at(split);
            fields::edit_many(image, &selection(slots)?, values)?
        }
        ["delete", slots @ ..] => ChannelPlan::delete_many(image, &selection(slots)?)?,
        ["duplicates"] => {
            duplicates(image)?;
            return Ok(None);
        }
        ["resolve", "keep", keeper, "remove", slots @ ..] => {
            let keep = number(keeper)?;
            let plan = ChannelPlan::resolve_duplicates(image, keep, &selection(slots)?)?;
            show(&image.channels().get(keep)?, "keep");
            plan
        }
        ["groups"] => {
            groups(image)?;
            return Ok(None);
        }
        ["group", pairs @ ..] if !pairs.is_empty() => {
            ChannelPlan::rename_groups(image, &labels(pairs)?)?
        }
        ["group-restore", path, values @ ..] if !values.is_empty() => {
            let selected = values
                .iter()
                .map(|value| backup::memory_group(value))
                .collect::<AppResult<Vec<_>>>()?;
            ChannelPlan::restore_groups(image, &backup::load(Path::new(path))?, &selected)?
        }
        _ => return Err("Invalid channel operation. See help channel.".into()),
    };
    Ok(Some(plan))
}
