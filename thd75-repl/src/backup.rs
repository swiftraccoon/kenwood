//! Offline backup comparison, channel search and selective restore preview.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use kenwood_schema::DecodedFieldValue;
use kenwood_thd75::memory::backup::{ChannelOrder, ChannelQuery, MenuChange, MenuRestore};
use kenwood_thd75::memory::{ChannelEntry, MenuField, menu_field};
use kenwood_thd75::protocol::programming::TOTAL_SIZE;
use kenwood_thd75::sdcard::config::HEADER_SIZE;
use kenwood_thd75::types::{ChannelDisplayName, ChannelMode, Frequency, MemoryGroup};
use kenwood_thd75::{MemoryImage, RegularChannel};
use thd75_repl::{aprintln, output};

use crate::AppResult;

mod history;
pub(super) use history::{archive_path, history};

#[derive(Debug, clap::Subcommand)]
pub(super) enum Command {
    /// List local backups oldest first and summarize consecutive image changes.
    History {
        /// Directory of .bin or .d75 files or subdirectories containing memory.bin.
        directory: PathBuf,
        /// Show this regular channel in every snapshot.
        #[arg(long, value_parser = crate::channel::number)]
        channel: Option<RegularChannel>,
    },
    /// Preview one channel operation offline. See the REPL's `help channel`.
    Plan {
        /// Current raw MCP or .d75 image.
        image: PathBuf,
        /// Operation and arguments, for example edit 42 group=2.
        #[arg(required = true)]
        operation: Vec<String>,
    },
    /// Compare menu values, group names and regular channels.
    Diff {
        /// Original raw MCP or .d75 file.
        before: PathBuf,
        /// Replacement raw MCP or .d75 file.
        after: PathBuf,
    },
    /// Preview selected settings from a backup. Leaves both files unchanged.
    Preview {
        /// Image with the current settings.
        current: PathBuf,
        /// Image supplying the desired values.
        backup: PathBuf,
        /// Catalog names such as radio.Beep or radio.BeepVolume.
        #[arg(required = true, value_parser = setting)]
        fields: Vec<&'static MenuField>,
    },
    /// Find populated regular channels matching every supplied filter.
    Channels {
        /// Raw MCP or .d75 file.
        image: PathBuf,
        /// Match part of a display name, ignoring ASCII case.
        #[arg(long, value_parser = ChannelDisplayName::new)]
        name: Option<ChannelDisplayName>,
        /// Exact memory group from 0 through 29.
        #[arg(long, value_parser = memory_group)]
        group: Option<MemoryGroup>,
        /// Stored mode, such as FM, DV, AM or NFM.
        #[arg(long, value_parser = channel_mode)]
        mode: Option<ChannelMode>,
        /// Exact receive frequency in hertz.
        #[arg(long = "hz", value_parser = receive_frequency)]
        frequency: Option<Frequency>,
        /// Keep matches sharing receive frequency and mode with another match.
        #[arg(long)]
        duplicates: bool,
        /// Ascending order, breaking ties by channel number.
        #[arg(long, value_enum, default_value_t = Order::Number)]
        sort: Order,
    },
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub(super) enum Order {
    Number,
    Frequency,
    Name,
    Group,
}

impl From<Order> for ChannelOrder {
    fn from(order: Order) -> Self {
        match order {
            Order::Number => Self::Number,
            Order::Frequency => Self::Frequency,
            Order::Name => Self::Name,
            Order::Group => Self::Group,
        }
    }
}

fn setting(name: &str) -> Result<&'static MenuField, String> {
    menu_field(name).ok_or_else(|| format!("unknown menu setting {name:?}"))
}

pub(super) fn memory_group(text: &str) -> AppResult<MemoryGroup> {
    Ok(MemoryGroup::new(text.parse()?)?)
}

pub(super) fn channel_mode(text: &str) -> Result<ChannelMode, &'static str> {
    ChannelMode::ALL
        .into_iter()
        .find(|mode| mode.to_string().eq_ignore_ascii_case(text))
        .ok_or("unknown stored channel mode")
}

pub(super) fn receive_frequency(text: &str) -> AppResult<Frequency> {
    let value: u32 = text.parse()?;
    if matches!(value, 0 | u32::MAX) {
        return Err("an empty channel marker cannot select a receive frequency".into());
    }
    Ok(Frequency::new(value))
}

pub(super) fn load(path: &Path) -> AppResult<MemoryImage> {
    let mut bytes = Vec::new();
    let _read = File::open(path)?
        .take(u64::try_from(HEADER_SIZE + TOTAL_SIZE + 1)?)
        .read_to_end(&mut bytes)?;
    Ok(MemoryImage::from_backup_bytes(path, bytes)?)
}

impl Command {
    pub(super) fn run(&self) -> AppResult<()> {
        match self {
            Self::History { directory, channel } => history(directory, *channel),
            Self::Plan { image, operation } => {
                let args = operation.iter().map(String::as_str).collect::<Vec<_>>();
                let _preview = crate::channel::preview(&load(image)?, &args)?;
                Ok(())
            }
            Self::Diff { before, after } => compare(&load(before)?, &load(after)?),
            Self::Preview {
                current,
                backup,
                fields,
            } => {
                let snapshot = load(current)?.menu_snapshot(fields)?;
                let plan = MenuRestore::plan(&snapshot, &load(backup)?, fields)?;
                aprintln!("Restore preview. No radio or file changes.");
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
                    order: (*sort).into(),
                };
                let entries = load(image)?.channels().search(&query)?;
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
            "Page {}. First difference at {:#x}. Changed bytes: {}.",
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
