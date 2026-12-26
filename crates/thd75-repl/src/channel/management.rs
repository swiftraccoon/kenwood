//! Changes of several channels at once, and of the names of the groups.

use cli_console::aprintln;
use kenwood_thd75::memory::channel_plan::unescape_word;
use kenwood_thd75::types::{ChannelDisplayName, MemoryGroup};

use super::{AppResult, ChannelFields, ChannelPlan, MemoryImage, RegularChannel, show};

fn moves(values: &[&str]) -> AppResult<Vec<(RegularChannel, RegularChannel)>> {
    values
        .iter()
        .map(|pair| {
            let (source, destination) = pair
                .split_once('=')
                .ok_or("Supply moves as source=destination.")?;
            Ok((source.parse()?, destination.parse()?))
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
                group.parse()?,
                ChannelDisplayName::new(&unescape_word(name))?,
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
            ChannelPlan::reorder(image, &[(source.parse()?, destination.parse()?)])?
        }
        ["reorder", pairs @ ..] if !pairs.is_empty() => {
            ChannelPlan::reorder(image, &moves(pairs)?)?
        }
        ["sort", order, slots @ ..] => ChannelPlan::sort(
            image,
            &RegularChannel::parse_selection(slots)?,
            order.parse()?,
        )?,
        ["bulk", slots_and_values @ ..] => {
            let split = slots_and_values
                .iter()
                .position(|word| word.contains('='))
                .ok_or("Supply channel numbers followed by key=value settings.")?;
            let (slots, values) = slots_and_values.split_at(split);
            ChannelFields::parse(values)?.edit(image, &RegularChannel::parse_selection(slots)?)?
        }
        ["delete", slots @ ..] => {
            ChannelPlan::delete_many(image, &RegularChannel::parse_selection(slots)?)?
        }
        ["duplicates"] => {
            duplicates(image)?;
            return Ok(None);
        }
        ["resolve", "keep", keeper, "remove", slots @ ..] => {
            let keep = keeper.parse()?;
            let remove = RegularChannel::parse_selection(slots)?;
            let plan = ChannelPlan::resolve_duplicates(image, keep, &remove)?;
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
                .map(|group| group.parse())
                .collect::<Result<Vec<_>, _>>()?;
            ChannelPlan::restore_groups(image, &MemoryImage::open(path)?, &selected)?
        }
        _ => return Err("Invalid channel operation. See help channel.".into()),
    };
    Ok(Some(plan))
}
