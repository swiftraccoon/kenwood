//! Record files and shell quoting.

use std::io::Read;
use std::path::Path;

use durable_file::Access;
use serde::Serialize;

use crate::error::{EmuError, Result};

/// Maximum size in bytes of one JSON, JSON Lines or checkpoint record file.
pub(crate) const MAX_RECORD_BYTES: u64 = 16 << 20;

/// Read one UTF-8 record file of at most [`MAX_RECORD_BYTES`] bytes.
///
/// # Errors
/// Returns [`EmuError::Io`] when the file cannot be opened,
/// [`EmuError::Stream`] when reading fails or the bytes are not UTF-8, and
/// [`EmuError::InvalidCapture`] when the file exceeds 16 MiB.
pub(crate) fn read_record(path: &Path) -> Result<String> {
    let file = std::fs::File::open(path).map_err(|error| EmuError::io(path, error))?;
    let mut text = String::new();
    let count = file.take(MAX_RECORD_BYTES + 1).read_to_string(&mut text)?;
    let count = u64::try_from(count).map_err(|_| EmuError::InvalidCapture {
        reason: "record exceeds 16 MiB".to_owned(),
    })?;
    if count > MAX_RECORD_BYTES {
        return Err(EmuError::InvalidCapture {
            reason: "record exceeds 16 MiB".to_owned(),
        });
    }
    Ok(text)
}

/// Write one new UTF-8 record file of at most [`MAX_RECORD_BYTES`] bytes.
///
/// # Errors
/// Returns [`EmuError::InvalidCapture`] when `text` exceeds 16 MiB, and
/// [`EmuError::Save`] when the destination exists or cannot be written.
pub(crate) fn save_record(path: &Path, text: &str) -> Result<()> {
    let length = u64::try_from(text.len()).map_err(|_| EmuError::InvalidCapture {
        reason: "record exceeds 16 MiB".to_owned(),
    })?;
    if length > MAX_RECORD_BYTES {
        return Err(EmuError::InvalidCapture {
            reason: "record exceeds 16 MiB".to_owned(),
        });
    }
    durable_file::create_new(path, text, Access::Standard)?;
    Ok(())
}

/// Write `value` as JSON in a new record file.
///
/// # Errors
/// Returns [`EmuError::Json`] when validation or serialization fails, and the
/// errors of [`save_record`].
pub(crate) fn save_json_record<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    save_record(path, &serde_json::to_string(value)?)
}

/// Quote one argument for a POSIX shell command line.
pub(crate) fn shell_quote(text: &str) -> String {
    if text.is_empty() {
        return "''".to_owned();
    }
    let safe = text.chars().all(|character| {
        character.is_ascii_alphanumeric()
            || matches!(
                character,
                '_' | '@' | '%' | '+' | '=' | ':' | ',' | '.' | '/' | '-'
            )
    });
    if safe {
        return text.to_owned();
    }
    let mut quoted = String::with_capacity(text.len().saturating_add(2));
    quoted.push('\'');
    for character in text.chars() {
        if character == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(character);
        }
    }
    quoted.push('\'');
    quoted
}
