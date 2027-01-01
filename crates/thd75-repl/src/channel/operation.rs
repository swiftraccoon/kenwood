//! The operations of `channel` that need only a loaded backup. `backup plan`
//! takes the same words.

use cli_console::aprintln;
use kenwood_thd75::memory::channel_plan::{ChannelEdit, ChannelOperation, ChannelOperationError};
use kenwood_thd75::memory::repeaterbook::RepeaterBook;
use kenwood_thd75::types::MemoryGroup;

use super::{AppResult, ChannelPlan, MemoryImage, display, repeater, show};

/// Read the words after `channel`. No file is opened.
pub(crate) fn parse(words: &[&str]) -> AppResult<ChannelOperation> {
    ChannelOperation::parse(words).map_err(|error| match error {
        ChannelOperationError::Unknown(_) => format!("{error}; see help channel").into(),
        error => error.into(),
    })
}

/// Print what an operation shows, or would change in `image`, and return the
/// change.
pub(crate) fn preview(
    operation: &ChannelOperation,
    image: &MemoryImage,
) -> AppResult<Option<ChannelPlan>> {
    match operation {
        ChannelOperation::Show(channel) => show(&image.channels().get(*channel)?, "current"),
        ChannelOperation::Groups => groups(image)?,
        ChannelOperation::Duplicates => duplicates(image)?,
        ChannelOperation::Rows(list) => repeater::rows(&RepeaterBook::open(list)?),
        ChannelOperation::Compare(list) => repeater::compare(image, &RepeaterBook::open(list)?)?,
        ChannelOperation::Change(edit) => {
            let plan = edit.plan(image)?;
            if let ChannelEdit::Resolve { keep, .. } = edit {
                show(&image.channels().get(*keep)?, "keep");
            }
            display(&plan);
            return Ok((!plan.is_empty()).then_some(plan));
        }
    }
    Ok(None)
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
