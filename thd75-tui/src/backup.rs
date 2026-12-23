//! Comparison of a backup with the memory of the radio.

use kenwood_schema::DecodedFieldValue;
use kenwood_thd75::MemoryImage;
use kenwood_thd75::memory::backup::MenuChange;
use kenwood_thd75::memory::{ChannelEntry, MenuField};

/// The differences between the memory and a backup.
#[derive(Debug)]
pub(crate) struct Comparison {
    backup: MemoryImage,
    /// One line for each difference: the memory, then the backup.
    pub(crate) rows: Vec<String>,
    /// The first line on the screen.
    pub(crate) selected: usize,
}

impl Comparison {
    /// Compare `backup` with the memory, if there is a copy of it.
    pub(crate) fn new(backup: MemoryImage, current: Option<&MemoryImage>) -> Self {
        let mut comparison = Self {
            backup,
            rows: Vec::new(),
            selected: 0,
        };
        comparison.refresh(current);
        comparison
    }

    /// Compare again, after the copy of the memory has changed. If channels,
    /// groups or settings cannot be compared, a line says so.
    pub(crate) fn refresh(&mut self, current: Option<&MemoryImage>) {
        self.rows.clear();
        self.selected = 0;
        let Some(current) = current else {
            self.rows
                .push("Read the memory to compare it: press r.".into());
            return;
        };
        match current.channel_changes(&self.backup) {
            Ok(changes) => self.rows.extend(changes.iter().map(|change| {
                let before = channel_label(change.before());
                let after = channel_label(change.after());
                let number = change.before().number();
                if before == after {
                    format!("Ch {number}  {before} (other settings differ)")
                } else {
                    format!("Ch {number}  {before} → {after}")
                }
            })),
            Err(error) => self
                .rows
                .push(format!("The channels cannot be compared: {error}")),
        }
        match current.group_name_changes(&self.backup) {
            Ok(changes) => self.rows.extend(changes.iter().map(|change| {
                format!(
                    "Group {}  {:?} → {:?}",
                    change.group.as_raw(),
                    change.before.as_str(),
                    change.after.as_str()
                )
            })),
            Err(error) => self
                .rows
                .push(format!("The groups cannot be compared: {error}")),
        }
        match current.menu_changes(&self.backup) {
            Ok(changes) => self.rows.extend(changes.iter().map(menu_change)),
            Err(error) => self
                .rows
                .push(format!("The settings cannot be compared: {error}")),
        }
        if self.rows.is_empty() {
            self.rows
                .push("Channels, groups and settings are the same.".into());
        }
    }
}

/// A setting with its value in the memory and in the backup.
fn menu_change(change: &MenuChange) -> String {
    let field = change.field();
    let name = field.descriptor.name;
    match (change.before(), change.after()) {
        (DecodedFieldValue::Bytes(before), DecodedFieldValue::Bytes(after)) => {
            let count = before.iter().zip(after).filter(|(a, b)| a != b).count();
            format!("{name}  {count} of {} bytes differ", before.len())
        }
        (before, after) => format!(
            "{name}  {} → {}",
            setting_value(field, before),
            setting_value(field, after)
        ),
    }
}

/// A value with its name in the menu, if it has one.
fn setting_value(field: &MenuField, value: &DecodedFieldValue) -> String {
    match value {
        DecodedFieldValue::Bool(true) => "on".to_owned(),
        DecodedFieldValue::Bool(false) => "off".to_owned(),
        DecodedFieldValue::Text(text) => format!("{text:?}"),
        DecodedFieldValue::Signed(number) => number.to_string(),
        DecodedFieldValue::Unsigned(number) => field
            .option(*number)
            .and_then(|option| option.label)
            .map_or_else(|| number.to_string(), |label| format!("{label} ({number})")),
        DecodedFieldValue::Bytes(bytes) => format!("{} bytes", bytes.len()),
    }
}

fn channel_label(entry: &ChannelEntry) -> String {
    entry.programmed().map_or_else(
        || "empty".to_owned(),
        |record| {
            format!(
                "{} {} {}",
                entry.name(),
                record.receive_frequency,
                record.mode
            )
        },
    )
}
