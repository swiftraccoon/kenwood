//! The journals of `channel` and `tune`: show, undo or accept a change.
//!
//! Undo and accept hold only for the journal that was shown last. If the file
//! was replaced since, it must be shown again.

use cli_console::aprintln;
use kenwood_thd75::Radio;
use kenwood_thd75::recovery::{
    RecoveryError, RecoveryJournal, RecoveryKind, RecoveryOutcome, RecoverySummary,
};
use kenwood_transport::Transport;

use crate::{AppResult, output};

#[derive(Default)]
pub(super) struct Journal {
    /// The change that was shown last.
    pub(super) reviewed: Option<RecoverySummary>,
    /// The file of a scripted radio, in place of the files of the user.
    isolated: Option<RecoveryJournal>,
}

impl Journal {
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn simulated() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        Self::at(std::env::temp_dir().join(format!(
            "thd75-repl-mock-{}-{}.journal",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        )))
    }

    #[cfg(any(test, feature = "testing"))]
    pub(super) fn at(path: std::path::PathBuf) -> Self {
        Self {
            reviewed: None,
            isolated: Some(RecoveryJournal::new(path)),
        }
    }

    pub(super) fn file(&self, kind: RecoveryKind) -> Result<RecoveryJournal, RecoveryError> {
        if let Some(file) = &self.isolated {
            return Ok(file.clone());
        }
        RecoveryJournal::for_user(kind)
    }

    pub(super) fn review(&mut self, kind: RecoveryKind) -> AppResult<()> {
        let file = self.file(kind)?;
        self.reviewed = None;
        let Some(summary) = file.summary()? else {
            aprintln!("There is no change to undo or accept.");
            return Ok(());
        };
        if summary.kind != kind {
            return Err(RecoveryError::WrongKind.into());
        }
        aprintln!("Journal: {}", file.path().display());
        aprintln!("{}", output::radio_identity(&summary.identity));
        if let Some((band, original, target)) = summary.tune {
            aprintln!(
                "Band {band} from {} to {}.",
                output::freq_mhz(original),
                output::freq_mhz(target)
            );
        }
        if !summary.pages.is_empty() {
            aprintln!("{}", output::memory_pages(summary.pages.iter().copied()));
        }
        match kind {
            RecoveryKind::Channels if !summary.ready => {
                aprintln!("The change ended before its first write.");
                aprintln!("Check the radio, then enter channel accept.");
            }
            RecoveryKind::Channels => {
                aprintln!("channel rollback undoes the change, channel accept keeps it.");
            }
            RecoveryKind::DirectTune => {
                aprintln!("tune restore undoes the change, tune accept keeps it.");
            }
            // No command makes such a change.
            RecoveryKind::Pages => return Err(RecoveryError::WrongKind.into()),
        }
        self.reviewed = Some(summary);
        Ok(())
    }

    fn selected(&self, kind: RecoveryKind) -> AppResult<(RecoveryJournal, &RecoverySummary)> {
        let file = self.file(kind)?;
        if let Some(summary) = &self.reviewed {
            return Ok((file, summary));
        }
        let pending = file.inspect()?.is_some();
        Err(match (kind, pending) {
            (RecoveryKind::Channels, true) => {
                "Review the pending change with channel journal first."
            }
            (RecoveryKind::Channels, false) => "No channel rollback is available.",
            (RecoveryKind::DirectTune, true) => {
                "Review the pending change with tune journal first."
            }
            (RecoveryKind::DirectTune, false) => "No direct frequency change is saved.",
            (RecoveryKind::Pages, _) => return Err(RecoveryError::WrongKind.into()),
        }
        .into())
    }

    pub(super) fn accept(&mut self, kind: RecoveryKind) -> AppResult<()> {
        let (file, summary) = self.selected(kind)?;
        file.discard_if(summary)?;
        self.reviewed = None;
        aprintln!("{}", output::CHANGE_KEPT);
        Ok(())
    }

    pub(super) async fn restore(
        &mut self,
        kind: RecoveryKind,
        radio: &mut Radio<impl Transport>,
    ) -> AppResult<()> {
        let (file, summary) = self.selected(kind)?;
        match file.recover_if(radio, summary).await? {
            RecoveryOutcome::Restored => aprintln!("{}", output::CHANGE_UNDONE),
            RecoveryOutcome::Unchanged => aprintln!("{}", output::NOTHING_TO_UNDO),
        }
        self.reviewed = None;
        Ok(())
    }
}
