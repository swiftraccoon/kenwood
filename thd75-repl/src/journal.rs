//! Keep the reviewed journal bytes across commands, including the first
//! review after a restart. A replaced file always requires a fresh review.

use crate::AppResult;
use kenwood_thd75::Radio;
use kenwood_thd75::recovery::{
    RecoveryError, RecoveryJournal, RecoveryKind, RecoveryOutcome, RecoverySummary,
};
use kenwood_transport::Transport;
use thd75_repl::{aprintln, output};

#[derive(Default)]
pub(super) struct Journal {
    pub(super) reviewed: Option<RecoverySummary>,
    isolated: Option<RecoveryJournal>,
}

impl Journal {
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn simulated() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "thd75-repl-mock-{}-{}.journal",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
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
            aprintln!("No pending recovery journal.");
            return Ok(());
        };
        if summary.kind != kind {
            return Err(RecoveryError::WrongKind.into());
        }
        aprintln!("Recovery file {}", file.path().display());
        aprintln!(
            "Radio {} model {}.",
            summary.identity.serial_number(),
            summary.identity.model_code()
        );
        if let Some((band, original, target)) = summary.tune {
            aprintln!(
                "Band {band} from {} to {}.",
                output::freq_mhz(original),
                output::freq_mhz(target)
            );
        }
        if !summary.pages.is_empty() {
            aprintln!(
                "Guarded pages {}",
                summary
                    .pages
                    .iter()
                    .map(|page| format!("{:04X}", page.as_raw()))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        match kind {
            RecoveryKind::Channels if !summary.ready => {
                aprintln!("Comparison incomplete. Check the backup before channel accept.");
            }
            RecoveryKind::Channels => aprintln!(
                "Use channel rollback to restore or channel accept to keep current settings."
            ),
            RecoveryKind::DirectTune => {
                aprintln!("Use tune restore to undo or tune accept to keep current settings.");
            }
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
        }
        .into())
    }

    pub(super) fn accept(&mut self, kind: RecoveryKind) -> AppResult<()> {
        let (file, summary) = self.selected(kind)?;
        file.discard_if(summary)?;
        self.reviewed = None;
        aprintln!("Recovery journal removed. Current settings kept.");
        Ok(())
    }

    pub(super) async fn restore(
        &mut self,
        kind: RecoveryKind,
        radio: &mut Radio<impl Transport>,
    ) -> AppResult<()> {
        let (file, summary) = self.selected(kind)?;
        match file.recover_if(radio, summary).await? {
            RecoveryOutcome::Restored => {
                aprintln!("Rollback verified. Original settings restored.");
            }
            RecoveryOutcome::Unchanged => {
                aprintln!("Original settings verified. No changes needed.");
            }
        }
        self.reviewed = None;
        Ok(())
    }
}
