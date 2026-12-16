//! Recoverable operations share the REPL's per-user, per-operation journals.

use kenwood_thd75::Radio;
use kenwood_thd75::recovery::{RecoveryJournal, RecoveryKind, RecoveryOutcome, RecoverySummary};
use kenwood_transport::Transport;

use crate::editor::{Action, Sheet, Target, Tune};

type Failure = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Clone)]
pub(crate) struct Reviewed {
    file: RecoveryJournal,
    summary: RecoverySummary,
    discard: bool,
}

impl Reviewed {
    pub(crate) const fn restores_channels(&self) -> bool {
        !self.discard && matches!(self.summary.kind, RecoveryKind::Channels)
    }

    pub(crate) const fn is_local(&self) -> bool {
        self.discard
    }

    async fn finish(&self, radio: &mut Radio<impl Transport>) -> Result<String, Failure> {
        if self.discard {
            self.file.discard_if(&self.summary)?;
            return Ok("Recovery journal removed. Radio unchanged.".to_owned());
        }
        Ok(match self.file.recover_if(radio, &self.summary).await? {
            RecoveryOutcome::Restored => "Original settings restored and verified.",
            RecoveryOutcome::Unchanged => "Original settings already matched.",
        }
        .to_owned())
    }
}

fn journal(target: Target) -> Result<RecoveryJournal, Failure> {
    Ok(RecoveryJournal::for_user(match target {
        Target::Channels => RecoveryKind::Channels,
        Target::Tune => RecoveryKind::DirectTune,
    })?)
}

fn describe(lines: &mut Vec<String>, info: &RecoverySummary) {
    lines.push(format!(
        "{:?}  {}  serial {}",
        info.kind,
        info.identity.model_code(),
        info.identity.serial_number()
    ));
    if !info.ready {
        lines
            .push("Page checks were interrupted before writing. Only discard is available.".into());
    }
    if let Some((band, original, target)) = info.tune {
        lines.push(format!(
            "Band {band}  {:.6} MHz originally  |  {:.6} MHz target",
            original.as_mhz(),
            target.as_mhz()
        ));
    }
    lines.extend(
        info.pages
            .iter()
            .map(|page| format!("Guarded page 0x{page:04X}")),
    );
}

pub(crate) fn summary() -> Result<Sheet, Failure> {
    let mut lines = Vec::new();
    for target in [Target::Channels, Target::Tune] {
        let file = journal(target)?;
        lines.push(file.path().display().to_string());
        match file.summary() {
            Ok(Some(summary)) => describe(&mut lines, &summary),
            Ok(None) => lines.push("No pending changes.".into()),
            Err(error) => lines.push(error.to_string()),
        }
    }
    Ok(Sheet::report(lines))
}

pub(crate) fn review(target: Target, discard: bool) -> Result<Sheet, Failure> {
    let file = journal(target)?;
    let summary = file.summary()?.ok_or("No matching recovery journal.")?;
    if !summary.ready && !discard {
        return Err("Preflight stopped before writing. Review :accept channels to discard.".into());
    }
    let mut lines = vec![
        if discard {
            "Keep the current settings and permanently delete this rollback?"
        } else {
            "Restore the recorded original settings after live verification?"
        }
        .to_owned(),
        file.path().display().to_string(),
    ];
    describe(&mut lines, &summary);
    Ok(Sheet::confirm(
        Action::Journal(Reviewed {
            file,
            summary,
            discard,
        }),
        lines,
    ))
}

pub(crate) async fn execute(
    radio: &mut Radio<impl Transport>,
    action: &Action,
) -> Result<String, Failure> {
    let receipt = match action {
        Action::Journal(review) => return review.finish(radio).await,
        Action::Channels(plan) => {
            let receipt = plan
                .apply_journaled(radio, &journal(Target::Channels)?)
                .await?;
            return Ok(format!(
                "Verified {} page writes. Use :rollback or :accept channels.",
                receipt.written_pages().len()
            ));
        }
        Action::Tune(Tune::Steps(band, target)) => {
            let reached = radio.step_tune(*band, *target).await?;
            return Ok(format!(
                "Band {band} verified at {:.6} MHz.",
                reached.as_mhz()
            ));
        }
        Action::Tune(Tune::Direct(band, target)) => {
            radio
                .direct_tune_journaled(*band, *target, &journal(Target::Tune)?)
                .await?
        }
        Action::Tune(Tune::DvMcp(target)) => {
            radio
                .direct_tune_223_journaled(*target, &journal(Target::Tune)?)
                .await?
        }
        Action::Beacon(_) => return Err("Position requires an active KISS session.".into()),
    };
    let band = receipt.band();
    let frequency = receipt.target().as_mhz();
    Ok(
        if receipt.target() == receipt.original().receive_frequency {
            format!("Band {band} already at {frequency:.6} MHz.")
        } else {
            format!("Band {band} verified at {frequency:.6} MHz. Use R to restore or :accept tune.")
        },
    )
}
