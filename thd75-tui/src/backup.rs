//! Read-only, bounded MCP and SD card inputs and a snapshot comparison.

use std::io::{self, Read as _};
use std::path::Path;

use kenwood_thd75::MemoryImage;
use kenwood_thd75::memory::ChannelEntry;
use kenwood_thd75::protocol::programming::TOTAL_SIZE;
use kenwood_thd75::sdcard::config::HEADER_SIZE;

/// Read one image plus a growth-detection byte. A file named `.d75` must
/// have a complete SD header even when truncation leaves exactly one MCP image.
pub(crate) fn load(path: &Path) -> io::Result<MemoryImage> {
    let mut bytes = Vec::new();
    let limit = u64::try_from(HEADER_SIZE + TOTAL_SIZE + 1).map_err(io::Error::other)?;
    let _size = std::fs::File::open(path)?
        .take(limit)
        .read_to_end(&mut bytes)?;
    MemoryImage::from_backup_bytes(path, bytes).map_err(io::Error::other)
}

/// Rows are regenerated only when the confirmed snapshot changes.
#[derive(Debug)]
pub(crate) struct Comparison {
    backup: MemoryImage,
    pub(crate) rows: Vec<String>,
    pub(crate) selected: usize,
}

impl Comparison {
    pub(crate) fn new(backup: MemoryImage, current: Option<&MemoryImage>) -> Self {
        let mut comparison = Self {
            backup,
            rows: Vec::new(),
            selected: 0,
        };
        comparison.refresh(current);
        comparison
    }

    /// A decoding failure stays visible alongside successfully compared sections.
    pub(crate) fn refresh(&mut self, current: Option<&MemoryImage>) {
        self.rows.clear();
        self.selected = 0;
        let Some(current) = current else {
            self.rows.push("Read memory to compare the snapshot".into());
            return;
        };
        match current.channel_changes(&self.backup) {
            Ok(changes) => self.rows.extend(changes.iter().map(|change| {
                let before = channel_label(change.before());
                let after = channel_label(change.after());
                let number = change.before().number();
                if before == after {
                    format!("Ch {number}  {before} (other fields changed)")
                } else {
                    format!("Ch {number}  {before} → {after}")
                }
            })),
            Err(error) => self.rows.push(format!("Channels unavailable: {error}")),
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
            Err(error) => self.rows.push(format!("Groups unavailable: {error}")),
        }
        match current.menu_changes(&self.backup) {
            Ok(changes) => self.rows.extend(changes.iter().map(|change| {
                let field = change.field().descriptor;
                if field.codec.encoded_len() > 8 {
                    format!("{} changed", field.name)
                } else {
                    format!(
                        "{}  {:?} → {:?}",
                        field.name,
                        change.before(),
                        change.after()
                    )
                }
            })),
            Err(error) => self.rows.push(format!("Menu unavailable: {error}")),
        }
        if self.rows.is_empty() {
            self.rows.push("No channel, group or menu changes".into());
        }
    }
}

fn channel_label(entry: &ChannelEntry) -> String {
    entry.programmed().map_or_else(
        || "empty".to_owned(),
        |record| {
            format!(
                "{} {:.6} {}",
                entry.name(),
                record.receive_frequency.as_mhz(),
                record.mode
            )
        },
    )
}
