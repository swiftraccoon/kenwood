//! Changes of memories, settings and the frequency that still have a recovery
//! file.
//!
//! Each radio has a directory of its own, named after its serial number in
//! hexadecimal, with `channels.journal` for memories, `settings.journal` for
//! settings and `tune.journal` for the frequency.

use std::path::Path;
use std::sync::Arc;

use kenwood_thd75::Radio;
use kenwood_thd75::recovery::{RecoveryJournal, RecoveryKind, RecoveryOutcome, RecoverySummary};
use kenwood_thd75::types::SerialNumber;
use kenwood_transport::Transport;

use crate::early_end::TransferError;
use crate::{AutomationError, VfoBand};

#[cfg(test)]
pub(crate) fn test_journal() -> RecoveryJournal {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let index = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    RecoveryJournal::new(
        std::env::temp_dir().join(format!("azimuth-{}-{index}.journal", std::process::id())),
    )
}

/// What a change wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChangeKind {
    /// Memories or names of memory groups.
    Memories,
    /// Settings of the menus.
    Settings,
    /// The frequency of a band.
    Tuning,
}

/// What a recovery file says about its change.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChangeDetails {
    /// Serial number of the radio.
    pub serial: String,
    /// What was written.
    pub kind: ChangeKind,
    /// Numbers of the memory pages that were compared or written.
    pub pages: Vec<u16>,
    /// Whether the comparison before the first write had ended.
    ///
    /// If not, nothing was written, and only [`ChangeDecision::Keep`] is possible.
    pub ready: bool,
    /// Band that was tuned.
    pub band: Option<VfoBand>,
    /// Receive frequency before the change, in hertz.
    pub original_hz: Option<u32>,
    /// Receive frequency after the change, in hertz.
    pub target_hz: Option<u32>,
}

/// What to do with a change.
#[derive(Debug, Copy, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ChangeDecision {
    /// Leave the radio as it is and delete the recovery file.
    Keep,
    /// Write the state from before the change, then delete the recovery file.
    Restore,
}

/// What
/// [`AutomationController::resolve_change`](crate::AutomationController::resolve_change)
/// did.
#[derive(Debug, Copy, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ChangeResult {
    /// Deleted the recovery file only.
    Kept,
    /// Found the radio in the state from before the change, and wrote nothing.
    Unchanged,
    /// Wrote the state from before the change and read it back.
    Restored,
}

/// A change that has a recovery file, from
/// [`AutomationController::pending_changes`](crate::AutomationController::pending_changes).
#[derive(uniffi::Object)]
pub struct PendingChange {
    file: RecoveryJournal,
    summary: RecoverySummary,
    details: ChangeDetails,
}

impl std::fmt::Debug for PendingChange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PendingChange")
            .field("kind", &self.details.kind)
            .finish_non_exhaustive()
    }
}

#[uniffi::export]
impl PendingChange {
    /// Return what the recovery file says.
    #[must_use]
    pub fn details(&self) -> ChangeDetails {
        self.details.clone()
    }
}

pub(crate) fn failure(error: impl std::fmt::Display) -> AutomationError {
    AutomationError::Journal {
        detail: error.to_string(),
    }
}

impl PendingChange {
    pub(crate) fn inspect(file: &RecoveryJournal) -> Result<Option<Arc<Self>>, AutomationError> {
        let Some(summary) = file.summary().map_err(failure)? else {
            return Ok(None);
        };
        let details = ChangeDetails {
            serial: summary.identity.serial_number().to_string(),
            kind: match summary.kind {
                RecoveryKind::Channels => ChangeKind::Memories,
                RecoveryKind::Pages => ChangeKind::Settings,
                RecoveryKind::DirectTune => ChangeKind::Tuning,
            },
            pages: summary.pages.iter().map(|page| page.as_raw()).collect(),
            ready: summary.ready,
            band: summary.tune.map(|value| value.0.into()),
            original_hz: summary.tune.map(|value| value.1.as_hz()),
            target_hz: summary.tune.map(|value| value.2.as_hz()),
        };
        Ok(Some(Arc::new(Self {
            file: file.clone(),
            summary,
            details,
        })))
    }

    pub(crate) const fn kind(&self) -> ChangeKind {
        self.details.kind
    }

    pub(crate) fn verify(&self, file: &RecoveryJournal) -> Result<(), AutomationError> {
        if &self.file != file || file.summary().map_err(failure)?.as_ref() != Some(&self.summary) {
            return Err(failure("The recovery file changed. Review it again."));
        }
        Ok(())
    }

    pub(crate) fn discard(&self) -> Result<ChangeResult, AutomationError> {
        self.file.discard_if(&self.summary).map_err(failure)?;
        Ok(ChangeResult::Kept)
    }

    pub(crate) async fn restore<T: Transport>(
        &self,
        radio: &mut Radio<T>,
    ) -> Result<ChangeResult, AutomationError> {
        match self
            .file
            .recover_if(radio, &self.summary)
            .await
            .map_err(|error| error.ended_early().unwrap_or_else(|| failure(error)))?
        {
            RecoveryOutcome::Unchanged => Ok(ChangeResult::Unchanged),
            RecoveryOutcome::Restored => Ok(ChangeResult::Restored),
        }
    }
}

#[derive(Debug)]
pub(crate) struct ChangeFiles {
    pub(crate) channels: RecoveryJournal,
    settings: RecoveryJournal,
    pub(crate) tuning: RecoveryJournal,
}

impl ChangeFiles {
    pub(crate) fn new(directory: &Path, serial: &SerialNumber) -> Self {
        // A serial number can contain a path separator, its hex digits cannot.
        let key = serial
            .as_str()
            .as_bytes()
            .iter()
            .fold(String::new(), |mut key, byte| {
                use std::fmt::Write as _;
                let _written = write!(key, "{byte:02x}");
                key
            });
        let root = directory.join(key);
        Self {
            channels: RecoveryJournal::new(root.join("channels.journal")),
            settings: RecoveryJournal::new(root.join("settings.journal")),
            tuning: RecoveryJournal::new(root.join("tune.journal")),
        }
    }

    /// Files that no other test uses.
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self {
            channels: test_journal(),
            settings: test_journal(),
            tuning: test_journal(),
        }
    }

    pub(crate) const fn file(&self, kind: ChangeKind) -> &RecoveryJournal {
        match kind {
            ChangeKind::Memories => &self.channels,
            ChangeKind::Settings => &self.settings,
            ChangeKind::Tuning => &self.tuning,
        }
    }

    pub(crate) fn pending(&self) -> Result<Vec<Arc<PendingChange>>, AutomationError> {
        [
            ChangeKind::Memories,
            ChangeKind::Settings,
            ChangeKind::Tuning,
        ]
        .into_iter()
        .filter_map(|kind| PendingChange::inspect(self.file(kind)).transpose())
        .collect()
    }
}
