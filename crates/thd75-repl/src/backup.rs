//! The command `backup`: what is in backups and what differs between them.

use std::path::PathBuf;

use cli_console::aprintln;
use kenwood_schema::DecodedFieldValue;
use kenwood_thd75::memory::backup::{ChannelOrder, ChannelQuery, MenuChange, MenuRestore};
use kenwood_thd75::memory::{ChannelEntry, MenuField, menu_field};
use kenwood_thd75::types::{ChannelDisplayName, ChannelMode, Frequency, MemoryGroup};
use kenwood_thd75::{MemoryImage, RegularChannel};

use crate::{AppResult, output};

mod history;
pub(super) use history::{archive_path, history};

#[derive(Debug, clap::Subcommand)]
pub(super) enum Command {
    /// List the backups of a directory and what changed between them.
    History {
        /// Where the .bin and .d75 files are, or directories with memory.bin.
        directory: PathBuf,
        /// Show this channel in each backup, 0 to 999.
        #[arg(long)]
        channel: Option<RegularChannel>,
    },
    /// Show what a channel command would change; see `help channel`.
    Plan {
        /// The backup, a .bin or .d75 file.
        image: PathBuf,
        /// The command without `channel`, such as `edit 42 group=2`.
        #[arg(required = true)]
        operation: Vec<String>,
    },
    /// Show what differs between two backups.
    Diff {
        /// The older backup, a .bin or .d75 file.
        before: PathBuf,
        /// The newer backup.
        after: PathBuf,
    },
    /// Show what it would change to go back to single menu settings.
    Preview {
        /// Backup with the settings as they are now.
        current: PathBuf,
        /// Backup with the settings to go back to.
        backup: PathBuf,
        /// Settings by their names in `backup diff`, such as radio.Beep.
        #[arg(required = true, value_parser = setting)]
        fields: Vec<&'static MenuField>,
    },
    /// List the channels that match all options.
    Channels {
        /// The backup, a .bin or .d75 file.
        image: PathBuf,
        /// Part of the name; capital letters do not matter.
        #[arg(long, value_parser = ChannelDisplayName::new)]
        name: Option<ChannelDisplayName>,
        /// Group, 0 to 29.
        #[arg(long)]
        group: Option<MemoryGroup>,
        /// Mode, such as FM, DV, AM or NFM.
        #[arg(long)]
        mode: Option<ChannelMode>,
        /// Receive frequency in hertz.
        #[arg(long = "hz", value_parser = receive_frequency)]
        frequency: Option<Frequency>,
        /// Only channels with the frequency and mode of another.
        #[arg(long)]
        duplicates: bool,
        /// By number, frequency, name or group.
        #[arg(long, value_name = "ORDER", default_value = "number")]
        sort: ChannelOrder,
    },
}

fn setting(name: &str) -> Result<&'static MenuField, String> {
    menu_field(name).ok_or_else(|| format!("unknown menu setting {name:?}"))
}

fn receive_frequency(text: &str) -> AppResult<Frequency> {
    let value: u32 = text.parse()?;
    if matches!(value, 0 | u32::MAX) {
        return Err("this number marks an empty channel".into());
    }
    Ok(Frequency::new(value))
}

impl Command {
    pub(super) fn run(&self) -> AppResult<()> {
        match self {
            Self::History { directory, channel } => history(directory, *channel),
            Self::Plan { image, operation } => {
                let args = operation.iter().map(String::as_str).collect::<Vec<_>>();
                let _preview = crate::channel::preview(&MemoryImage::open(image)?, &args)?;
                Ok(())
            }
            Self::Diff { before, after } => {
                compare(&MemoryImage::open(before)?, &MemoryImage::open(after)?)
            }
            Self::Preview {
                current,
                backup,
                fields,
            } => {
                let snapshot = MemoryImage::open(current)?.menu_snapshot(fields)?;
                let plan = MenuRestore::plan(&snapshot, &MemoryImage::open(backup)?, fields)?;
                aprintln!("Nothing is written. This would change:");
                menu_changes(plan.changes());
                aprintln!(
                    "Selected changes: {}. Pages affected: {}.",
                    plan.changes().len(),
                    plan.patches().len()
                );
                Ok(())
            }
            Self::Channels {
                image,
                name,
                group,
                mode,
                frequency,
                duplicates,
                sort,
            } => {
                let query = ChannelQuery {
                    name_contains: name.clone(),
                    group: *group,
                    mode: *mode,
                    frequency: *frequency,
                    duplicates_only: *duplicates,
                    order: *sort,
                };
                let entries = MemoryImage::open(image)?.channels().search(&query)?;
                for entry in &entries {
                    aprintln!("Channel {}: {}", entry.number(), channel_summary(entry));
                }
                aprintln!("Matching channels: {}", entries.len());
                Ok(())
            }
        }
    }
}

fn compare(before: &MemoryImage, after: &MemoryImage) -> AppResult<()> {
    let mut changed = 0;
    for change in before.page_changes(after) {
        changed += 1;
        aprintln!(
            "Memory page {:04X}. First difference at {:#x}. Changed bytes: {}.",
            change.page().as_raw(),
            change.first_offset(),
            change.changed_bytes()
        );
    }
    aprintln!("Changed pages: {changed}.");
    let menu = before.menu_changes(after)?;
    let groups = before.group_name_changes(after)?;
    let channels = before.channel_changes(after)?;
    menu_changes(&menu);
    for change in &groups {
        aprintln!(
            "Group {} name: {:?} to {:?}",
            change.group,
            change.before.as_str(),
            change.after.as_str()
        );
    }
    for change in &channels {
        let before = change.before();
        let after = change.after();
        let number = before.number();
        let original = channel_summary(before);
        let replacement = channel_summary(after);
        if original != replacement {
            aprintln!("Channel {number} before: {original}");
            aprintln!("Channel {number} after: {replacement}");
        }
        if before.is_programmed() && after.is_programmed() && before.data() != after.data() {
            aprintln!("Channel {number}: Stored tuning or signaling data changed.");
        } else if original == replacement {
            aprintln!("Channel {number}: Stored flags changed.");
        }
    }
    aprintln!(
        "Changed settings: {}. Group names: {}. Channels: {}.",
        menu.len(),
        groups.len(),
        channels.len()
    );
    Ok(())
}

/// Name, frequency, mode, group and lockout of a channel, or `empty`.
pub(super) fn channel_summary(entry: &ChannelEntry) -> String {
    let Some(record) = entry.programmed() else {
        return "empty".to_owned();
    };
    let group = entry
        .flag()
        .group()
        .map_or_else(|| "unknown".to_owned(), |group| group.to_string());
    let lockout = entry
        .flag()
        .scan_lockout()
        .map_or("unknown", output::on_off);
    format!(
        "{:?}, {}, {}, group {group}, scan lockout {lockout}",
        entry.name().as_str(),
        output::freq_mhz(record.receive_frequency),
        record.mode
    )
}

fn menu_changes(changes: &[MenuChange]) {
    for change in changes {
        let field = change.field();
        let name = field.descriptor.name;
        match (change.before(), change.after()) {
            (DecodedFieldValue::Bytes(a), DecodedFieldValue::Bytes(b)) => {
                let count = a.iter().zip(b).filter(|(x, y)| x != y).count();
                aprintln!("{name}: {count} of {} bytes changed.", a.len());
            }
            (before, after) => {
                aprintln!(
                    "{name}: {} to {}",
                    setting_value(field, before),
                    setting_value(field, after)
                );
            }
        }
    }
}

fn setting_value(field: &MenuField, value: &DecodedFieldValue) -> String {
    match value {
        DecodedFieldValue::Bool(enabled) => output::on_off(*enabled).to_owned(),
        DecodedFieldValue::Text(text) => format!("{text:?}"),
        DecodedFieldValue::Signed(number) => number.to_string(),
        DecodedFieldValue::Unsigned(number) => field
            .option(*number)
            .and_then(|option| option.label)
            .map_or_else(|| number.to_string(), |label| format!("{label} ({number})")),
        DecodedFieldValue::Bytes(bytes) => format!("{} bytes", bytes.len()),
    }
}
