//! Per-radio journal review and explicit recovery across app launches.

use std::path::Path;
use std::sync::Arc;

use kenwood_thd75::Radio;
use kenwood_thd75::recovery::{RecoveryJournal, RecoveryKind, RecoveryOutcome, RecoverySummary};
use kenwood_thd75::types::SerialNumber;
use kenwood_transport::Transport;

use crate::{AutomationError, VfoBand};

#[cfg(test)]
pub(crate) fn test_journal() -> RecoveryJournal {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let index = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    RecoveryJournal::new(
        std::env::temp_dir().join(format!("azimuth-{}-{index}.journal", std::process::id())),
    )
}

/// The write protected by a pending journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChangeKind {
    /// Regular channels or memory-group labels.
    Memories,
    /// A direct VFO change, possibly including a saved mode.
    Tuning,
}

/// Information to display before accepting or reversing a pending change.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChangeDetails {
    /// Radio serial number verified before programming.
    pub serial: String,
    /// Operation type.
    pub kind: ChangeKind,
    /// All guarded page numbers, including comparisons.
    pub pages: Vec<u16>,
    /// Whether preflight reached the point where recovery can check a write.
    /// A record from an interrupted comparison permits only explicit removal.
    pub ready: bool,
    /// Selected band for a tune.
    pub band: Option<VfoBand>,
    /// Original receive frequency in hertz for a tune.
    pub original_hz: Option<u32>,
    /// Intended receive frequency in hertz for a tune.
    pub target_hz: Option<u32>,
}

/// Explicit action after reviewing one pending change.
#[derive(Debug, Copy, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ChangeDecision {
    /// Retain the current state and remove the file without touching the radio.
    Keep,
    /// Verify the live radio and restore a recognized journal state.
    Restore,
}

/// Terminal result for a reviewed journal.
#[derive(Debug, Copy, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ChangeResult {
    /// Removed the journal without changing settings.
    Kept,
    /// Verified that the original settings were already present.
    Unchanged,
    /// Reversed the radio changes with readback.
    Restored,
}

/// A specific inspected journal. The client cannot supply pages or a path.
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
    /// Return the exact summary associated with this review.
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
            .map_err(failure)?
        {
            RecoveryOutcome::Unchanged => Ok(ChangeResult::Unchanged),
            RecoveryOutcome::Restored => Ok(ChangeResult::Restored),
        }
    }
}

#[derive(Debug)]
pub(crate) struct ChangeFiles {
    pub(crate) channels: RecoveryJournal,
    pub(crate) tuning: RecoveryJournal,
}

impl ChangeFiles {
    pub(crate) fn new(directory: &Path, serial: &SerialNumber) -> Self {
        // Valid AE serials may contain separators. Use fixed-width hex for
        // the directory component so it cannot name a different directory.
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
            tuning: RecoveryJournal::new(root.join("tune.journal")),
        }
    }

    pub(crate) const fn file(&self, kind: ChangeKind) -> &RecoveryJournal {
        match kind {
            ChangeKind::Memories => &self.channels,
            ChangeKind::Tuning => &self.tuning,
        }
    }

    pub(crate) fn pending(&self) -> Result<Vec<Arc<PendingChange>>, AutomationError> {
        [ChangeKind::Memories, ChangeKind::Tuning]
            .into_iter()
            .filter_map(|kind| PendingChange::inspect(self.file(kind)).transpose())
            .collect()
    }
}
