//! The backups of a directory, the oldest first, and what changed from each to
//! the next.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use cli_console::aprintln;
use kenwood_thd75::{MemoryImage, RegularChannel};
use time::OffsetDateTime;
use time::macros::format_description;

use super::{AppResult, channel_summary};

/// The name of a new backup in `directory`, made from the current time.
pub(crate) fn archive_path(directory: &Path) -> AppResult<PathBuf> {
    if !directory.is_dir() {
        return Err("The directory for the backup does not exist.".into());
    }
    let stamp = OffsetDateTime::now_utc().format(format_description!(
        "[year][month][day]-[hour][minute][second]-[subsecond digits:9]"
    ))?;
    Ok(directory.join(format!("TH-D75-{stamp}Z.bin")))
}

/// The files `*.bin` and `*.d75` of a directory and the file `memory.bin` of
/// each of its subdirectories, by the time of their last change.
fn snapshots(directory: &Path) -> AppResult<Vec<(SystemTime, PathBuf)>> {
    let mut files = Vec::new();
    for item in fs::read_dir(directory)? {
        let item = item?;
        let kind = item.file_type()?;
        let path = if kind.is_file()
            && item.path().extension().is_some_and(|extension| {
                extension.eq_ignore_ascii_case("bin") || extension.eq_ignore_ascii_case("d75")
            }) {
            item.path()
        } else if kind.is_dir() {
            item.path().join("memory.bin")
        } else {
            continue;
        };
        let metadata = match path.symlink_metadata() {
            Ok(value) => value,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        if metadata.is_file() {
            files.push((metadata.modified()?, path));
        }
    }
    files.sort_unstable();
    Ok(files)
}

fn inspect(path: &Path) -> AppResult<(MemoryImage, usize)> {
    let image = MemoryImage::open(path)?;
    let count = image.channels().all()?.len();
    let _labels = image.channels().group_names()?;
    Ok((image, count))
}

/// Print the backups of `directory`, with `channel` in each of them. One that
/// cannot be read is skipped.
pub(crate) fn history(directory: &Path, channel: Option<RegularChannel>) -> AppResult<()> {
    let mut previous: Option<MemoryImage> = None;
    let mut valid = 0;
    let mut skipped = 0;
    for (modified, path) in snapshots(directory)? {
        let timestamp = OffsetDateTime::from(modified).format(format_description!(
            "[year]-[month]-[day] [hour]:[minute]:[second] UTC"
        ))?;
        aprintln!("{timestamp} {}", path.display());
        let (image, count) = match inspect(&path) {
            Ok(result) => result,
            Err(error) => {
                aprintln!("Skipped unreadable backup. {error}");
                skipped += 1;
                continue;
            }
        };
        valid += 1;
        aprintln!("{count} programmed channels.");
        if let Some(before) = previous.as_ref() {
            let delta = before.backup_delta(&image)?;
            aprintln!(
                "Since previous backup, {} added, {} edited, {} removed.",
                delta.added,
                delta.edited,
                delta.removed
            );
            aprintln!(
                "{} group names changed. {} memory pages changed.",
                delta.group_names,
                delta.pages
            );
        }
        if let Some(slot) = channel {
            aprintln!(
                "Channel {slot} {}",
                channel_summary(&image.channels().get(slot)?)
            );
        }
        previous = Some(image);
    }
    aprintln!("Reviewed {valid} backups. Skipped {skipped}.");
    Ok(())
}
