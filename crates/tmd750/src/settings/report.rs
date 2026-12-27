//! What a call changed, and the way back.

use std::fmt;
use std::path::{Path, PathBuf};

use super::change::Change;
use super::view::{Difference, Settings};
use crate::memory::restore::RestorePlan;

/// What a call changed, and the way back.
///
/// Its `Display` writes a line for each setting that got another value, and
/// where the backup is:
///
/// ```text
/// Menu 921 Beep Volume: Level 5 -> Level 3
/// Menu 500 APRS My Callsign: "NOCALL" -> "N0CALL-9"
/// The settings from before are in before.d750.
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeReport {
    changed: Vec<Difference>,
    undo: Vec<Change>,
    backup: Option<PathBuf>,
}

impl ChangeReport {
    pub(crate) const fn new(
        changed: Vec<Difference>,
        undo: Vec<Change>,
        backup: Option<PathBuf>,
    ) -> Self {
        Self {
            changed,
            undo,
            backup,
        }
    }

    /// The same report. The changes of [`Self::undo`] need no permission any more.
    pub(crate) fn with_allowed_undo(mut self) -> Self {
        self.undo = self.undo.into_iter().map(Change::allow_all).collect();
        self
    }

    /// The settings that got another value. A setting that held the value
    /// already is left out.
    #[must_use]
    pub fn changed(&self) -> &[Difference] {
        &self.changed
    }

    /// The changes that put the old values back.
    ///
    /// An old value that needs [`Change::allow_transmit`] or
    /// [`Change::allow_disconnect`] needs it here too. An old value that is
    /// [not recognized](super::Value::is_recognized) is left out: only a backup
    /// holds it.
    #[must_use]
    pub fn undo(&self) -> Vec<Change> {
        self.undo.clone()
    }

    /// The file that holds the radio's settings and memory from before.
    ///
    /// `None` when nothing changed, and when normal commands made the changes;
    /// the radio is not read out for those.
    #[must_use]
    pub fn backup_file(&self) -> Option<&Path> {
        self.backup.as_deref()
    }
}

impl fmt::Display for ChangeReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.changed.is_empty() {
            return formatter.write_str("Nothing to change: the radio holds these values already.");
        }
        for (place, difference) in self.changed.iter().enumerate() {
            if place > 0 {
                formatter.write_str("\n")?;
            }
            difference.fmt(formatter)?;
        }
        write_backup(formatter, self.backup.as_deref())
    }
}

/// What a restored file changed, and what it did not.
///
/// Its `Display` writes a line for each setting that got another value, one for
/// each that kept its own, and where the backup is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    changed: Vec<Difference>,
    kept: Vec<Difference>,
    memory: bool,
    backup: Option<PathBuf>,
}

impl RestoreReport {
    /// What `plan` does to a radio that holds `before`.
    pub(crate) fn new(before: &Settings, plan: &RestorePlan) -> Self {
        let after = before.with_pages(plan.replacements());
        Self {
            changed: before.differences(&after),
            kept: plan.kept().to_vec(),
            memory: before.differs_beyond_settings(&after),
            backup: None,
        }
    }

    pub(crate) fn with_backup(mut self, backup: Option<PathBuf>) -> Self {
        self.backup = backup;
        self
    }

    /// The settings that got the value of the file.
    #[must_use]
    pub fn changed(&self) -> &[Difference] {
        &self.changed
    }

    /// The settings that kept their value although the file holds another one:
    /// [`Difference::before`] is the radio's and [`Difference::after`] the
    /// file's.
    ///
    /// These decide what the radio transmits by itself, how it connects to other
    /// devices, when it turns itself off and which profile is in use.
    /// [`Difference::to_change`] makes a change of each for
    /// [`TmD750::change_settings`](crate::TmD750::change_settings); a value that
    /// needs [`Change::allow_transmit`] or [`Change::allow_disconnect`] needs it
    /// there too.
    #[must_use]
    pub fn kept(&self) -> &[Difference] {
        &self.kept
    }

    /// Whether anything besides settings changed: memory channels, lists or the
    /// state of the bands.
    #[must_use]
    pub const fn memory_changed(&self) -> bool {
        self.memory
    }

    /// The file that holds the radio's settings and memory from before. `None`
    /// when nothing changed.
    #[must_use]
    pub fn backup_file(&self) -> Option<&Path> {
        self.backup.as_deref()
    }
}

impl fmt::Display for RestoreReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.changed.is_empty() && !self.memory {
            formatter.write_str("Nothing to restore: the radio holds this already.")?;
        }
        for (place, difference) in self.changed.iter().enumerate() {
            if place > 0 {
                formatter.write_str("\n")?;
            }
            difference.fmt(formatter)?;
        }
        if self.memory {
            if !self.changed.is_empty() {
                formatter.write_str("\n")?;
            }
            formatter.write_str("Memory channels, lists or band states were restored.")?;
        }
        for kept in &self.kept {
            write!(
                formatter,
                "\nKept {}{}: {} (the file has {})",
                kept.setting(),
                kept.place(),
                kept.before().quoted(),
                kept.after().quoted()
            )?;
        }
        write_backup(formatter, self.backup.as_deref())
    }
}

fn write_backup(formatter: &mut fmt::Formatter<'_>, backup: Option<&Path>) -> fmt::Result {
    backup.map_or(Ok(()), |backup| {
        write!(
            formatter,
            "\nThe settings from before are in {}.",
            backup.display()
        )
    })
}
