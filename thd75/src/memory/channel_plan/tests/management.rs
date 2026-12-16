//! Batch, duplicate and label guards, including verified undo.

use super::*;
use crate::memory::backup::{BackupDelta, ChannelOrder};
use crate::types::ChannelMode;

#[tokio::test(start_paused = true)]
async fn swap_retires_both_slots_and_verifies_opaque_records_in_both_directions() -> TestResult {
    let mut original = blank()?;
    let first = RegularChannel::new(0)?;
    let second = RegularChannel::new(1)?;
    original.channels_mut().set(&entry(0, "A")?)?;
    original.channels_mut().set(&entry(1, "B")?)?;
    original.write_region(0x2000, &[0x08, 0x80, 0x07, 0x52])?;
    original.write_region(0x400C, &[0xC0, 0x80, 0xCC])?;
    let swap = ChannelPlan::reorder(&original, &[(first, second), (second, first)])?;
    let mut expected = original.clone();
    swap.apply_to_image(&mut expected)?;
    let left = original.channels().get(first)?;
    let moved = expected.channels().get(second)?;
    assert_eq!(left.name(), moved.name());
    assert_eq!(left.flag(), moved.flag());
    assert_eq!(left.data(), moved.data());
    assert_eq!(expected.channels().name(first)?.as_str(), "B");
    assert_eq!(
        expected.read_region(0x40F0, 16),
        Some([0xA5; 16].as_slice())
    );

    let [flags, data, names] = channel_pages(first);
    let retired = blank()?;
    let mut mock = MockTransport::new();
    begin(&mut mock, &original, &[flags, data, names]);
    write(&mut mock, flags, &retired, &retired);
    write(&mut mock, data, &expected, &expected);
    write(&mut mock, names, &expected, &expected);
    write(&mut mock, flags, &expected, &expected);
    exit(&mut mock);
    begin(&mut mock, &expected, &[flags, names, data]);
    write(&mut mock, flags, &retired, &retired);
    write(&mut mock, names, &original, &original);
    write(&mut mock, data, &original, &original);
    write(&mut mock, flags, &original, &original);
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    let receipt = swap.apply(&mut radio).await?;
    assert_eq!(receipt.written_pages(), [flags, data, names, flags]);
    assert_eq!(
        receipt.rollback(&mut radio).await?,
        [flags, names, data, flags]
    );
    complete(&radio);
    Ok(())
}

#[test]
fn simultaneous_move_chain_rejects_collisions_and_repeated_endpoints() -> TestResult {
    let mut image = blank()?;
    let a = RegularChannel::new(1)?;
    let b = RegularChannel::new(8)?;
    let c = RegularChannel::new(999)?;
    image.channels_mut().set(&entry(1, "ONE")?)?;
    image.channels_mut().set(&entry(8, "EIGHT")?)?;
    assert_eq!(
        ChannelPlan::reorder(&image, &[(a, b)]),
        Err(ChannelPlanError::Occupied(b))
    );
    assert_eq!(
        ChannelPlan::reorder(&image, &[(c, a)]),
        Err(ChannelPlanError::Empty(c))
    );
    assert_eq!(
        ChannelPlan::reorder(&image, &[(a, b), (a, c)]),
        Err(ChannelPlanError::RepeatedChannel(a))
    );
    assert_eq!(
        ChannelPlan::reorder(&image, &[(a, c), (b, c)]),
        Err(ChannelPlanError::RepeatedChannel(c))
    );
    let plan = ChannelPlan::reorder(&image, &[(a, b), (b, c)])?;
    let original = image.clone();
    plan.apply_to_image(&mut image)?;
    assert!(!image.channels().is_used(a)?, "source must be vacant");
    assert_eq!(image.channels().name(b)?.as_str(), "ONE");
    assert_eq!(image.channels().name(c)?.as_str(), "EIGHT");
    image
        .channels_mut()
        .set_group_name(MemoryGroup::new(29)?, &ChannelDisplayName::new("CITY")?)?;
    let delta = original.backup_delta(&image)?;
    assert_eq!(
        delta,
        BackupDelta {
            added: 1,
            removed: 1,
            edited: 1,
            group_names: 1,
            pages: 2 + 2 + 2 + 1,
        }
    );
    Ok(())
}

#[test]
fn sort_is_stable_and_bulk_edit_preserves_each_slots_opaque_bits() -> TestResult {
    let mut image = blank()?;
    let a = RegularChannel::new(0)?;
    let b = RegularChannel::new(1)?;
    let c = RegularChannel::new(9)?;
    let spare = RegularChannel::new(5)?;
    image.channels_mut().set(&entry(0, "Z")?)?;
    image.channels_mut().set(&entry(1, "B")?)?;
    image.channels_mut().set(&entry(9, "B")?)?;
    image.channels_mut().set(&entry(5, "NOT SELECTED")?)?;
    image.write_region(0x2004, &[0x08, 0x80, 0x07, 0x52])?;
    let sort = ChannelPlan::sort(&image, &[c, b, a], ChannelOrder::Name)?;
    sort.apply_to_image(&mut image)?;
    assert_eq!(image.channels().name(a)?.as_str(), "B");
    assert_eq!(image.channels().name(c)?.as_str(), "Z");
    assert_eq!(image.channels().name(spare)?.as_str(), "NOT SELECTED");
    assert_eq!(
        image.read_region(0x2000, 4),
        Some([0x08, 0x80, 0x07, 0x52].as_slice())
    );
    assert!(
        ChannelPlan::sort(&image, &[a, b, c], ChannelOrder::Name)?.is_empty(),
        "sorted"
    );
    let edits = [entry(9, "FIRST")?, entry(0, "LAST")?];
    let edit = ChannelPlan::edit_many(&image, &edits)?;
    assert_eq!(edit.changes().first().ok_or("change")?.before().number(), a);
    edit.apply_to_image(&mut image)?;
    assert_eq!(
        image.read_region(0x2000, 4),
        Some([0x08, 0x80, 0x02, 0x52].as_slice())
    );
    assert_eq!(
        ChannelPlan::delete_many(&image, &[a, a]),
        Err(ChannelPlanError::RepeatedChannel(a))
    );
    let duplicate = [entry(0, "FIRST")?, entry(0, "SECOND")?];
    assert_eq!(
        ChannelPlan::edit_many(&image, &duplicate),
        Err(ChannelPlanError::RepeatedChannel(a))
    );
    Ok(())
}

#[test]
fn duplicate_removal_requires_matching_frequency_mode_and_unchanged_keeper() -> TestResult {
    let mut image = blank()?;
    let keep = RegularChannel::new(0)?;
    let remove = RegularChannel::new(999)?;
    let unselected = RegularChannel::new(5)?;
    image.channels_mut().set(&entry(0, "KEEP")?)?;
    image.channels_mut().set(&entry(5, "UNSELECTED")?)?;
    image.channels_mut().set(&entry(999, "REMOVE")?)?;
    let mut other = ChannelDraft::from_entry(&entry(6, "OTHER")?)?;
    other.record.mode = ChannelMode::Am;
    let mode = other.number;
    image.channels_mut().set(&other.clone().into_entry()?)?;
    other.number = RegularChannel::new(7)?;
    other.record.mode = ChannelMode::Fm;
    other.record.receive_frequency = Frequency::new(146_520_000);
    let frequency = other.number;
    image.channels_mut().set(&other.into_entry()?)?;
    let sets = image.channels().duplicate_groups()?;
    assert_eq!(sets.len(), 1);
    let members = sets.first().ok_or("duplicate group")?;
    assert_eq!(
        members.iter().map(ChannelEntry::number).collect::<Vec<_>>(),
        [keep, unselected, remove]
    );
    for mismatch in [mode, frequency] {
        assert_eq!(
            ChannelPlan::resolve_duplicates(&image, keep, &[mismatch]),
            Err(ChannelPlanError::NotDuplicate {
                keep,
                remove: mismatch
            })
        );
    }
    assert_eq!(
        ChannelPlan::resolve_duplicates(&image, keep, &[keep]),
        Err(ChannelPlanError::RepeatedChannel(keep))
    );
    assert_eq!(
        ChannelPlan::resolve_duplicates(&image, keep, &[]),
        Err(ChannelPlanError::NoDuplicatesSelected)
    );
    let plan = ChannelPlan::resolve_duplicates(&image, keep, &[remove])?;
    assert_eq!(plan.changes().len(), 1);
    let mut stale = image.clone();
    stale.channels_mut().set(&entry(0, "REPLACED")?)?;
    let result = plan.apply_to_image(&mut stale);
    assert!(
        matches!(result, Err(ChannelPlanError::StalePage(_))),
        "{result:?}"
    );
    plan.apply_to_image(&mut image)?;
    assert!(image.channels().is_used(keep)?, "keeper retained");
    assert!(
        image.channels().is_used(unselected)?,
        "other duplicate retained"
    );
    assert!(!image.channels().is_used(remove)?, "selected removal");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn group_names_guard_neighboring_bytes_and_rollback_with_verified_readback() -> TestResult {
    let initial = blank()?;
    let low = MemoryGroup::new(0)?;
    let high = MemoryGroup::new(29)?;
    let label = ChannelDisplayName::new("REGIONAL")?;
    let labels = [(high, label.clone()), (low, ChannelDisplayName::new("")?)];
    let plan = ChannelPlan::rename_groups(&initial, &labels)?;
    assert!(!plan.is_empty(), "group-only plan");
    assert!(plan.changes().is_empty(), "no channel edits");
    assert_eq!(plan.group_changes().len(), 1);
    let mut preview = initial.clone();
    plan.apply_to_image(&mut preview)?;
    assert_eq!(preview.channels().group_name(high)?, label);
    assert!(
        ChannelPlan::rename_groups(&preview, &labels)?.is_empty(),
        "idempotent labels"
    );
    let restore = ChannelPlan::restore_groups(&preview, &initial, &[high, low])?;
    let mut restored = preview.clone();
    restore.apply_to_image(&mut restored)?;
    assert_eq!(restored.as_raw(), initial.as_raw());
    let first_page = WritableMcpPage::new(0x148)?;
    let last_page = WritableMcpPage::new(0x149)?;
    restored
        .channels_mut()
        .set_group_name(MemoryGroup::new(1)?, &label)?;
    assert_eq!(
        plan.apply_to_image(&mut restored),
        Err(ChannelPlanError::StalePage(first_page))
    );
    let mut mock = MockTransport::new();
    begin(&mut mock, &initial, &[first_page, last_page]);
    write(&mut mock, last_page, &preview, &preview);
    exit(&mut mock);
    begin(&mut mock, &preview, &[last_page, first_page]);
    write(&mut mock, last_page, &initial, &initial);
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    let receipt = plan.apply(&mut radio).await?;
    assert_eq!(receipt.written_pages(), [last_page]);
    assert_eq!(receipt.rollback(&mut radio).await?, [last_page]);
    complete(&radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn group_refresh_reads_only_the_distinct_selected_pages() -> TestResult {
    let mut original = blank()?;
    let mut remote = original.clone();
    let high = MemoryGroup::new(29)?;
    let nearby = MemoryGroup::new(28)?;
    let label = ChannelDisplayName::new("CITY")?;
    remote.channels_mut().set_group_name(nearby, &label)?;
    let mut mock = MockTransport::new();
    begin(&mut mock, &remote, &[WritableMcpPage::new(0x149)?]);
    exit(&mut mock);
    let mut radio = Radio::new(mock);
    original.refresh_group_pages(&mut radio, &[]).await?;
    original
        .refresh_group_pages(&mut radio, &[high, high, nearby])
        .await?;
    assert_eq!(original.as_raw(), remote.as_raw());
    let conflict = ChannelPlan::rename_groups(&original, &[(high, label.clone()), (high, label)]);
    assert_eq!(conflict, Err(ChannelPlanError::RepeatedGroup(high)));
    complete(&radio);
    Ok(())
}
