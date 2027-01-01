//! Do what was confirmed in a preview, and undo or accept it later.
//!
//! The old settings of a channel change and of a direct tuning are in one
//! journal each. `thd75-repl` uses the same files, so that either program can
//! undo what the other one changed.

use kenwood_thd75::memory::channel_plan::{ChannelPlan, ChannelProgramError};
use kenwood_thd75::recovery::{
    RecoveryError, RecoveryJournal, RecoveryKind, RecoveryOutcome, RecoverySummary,
};
use kenwood_thd75::{Radio, WritableMcpPage};
use kenwood_transport::Transport;

use crate::editor::{Action, Sheet, Target, Tune};

type Failure = Box<dyn std::error::Error + Send + Sync>;

/// There is no journal of this kind.
const NO_CHANGE: &str = "There is no change to undo or accept.";
/// The program ended between the comparison and the first write.
const NOT_BEGUN: &str = "The change ended before anything was written. \
                         :accept channels removes its journal.";

/// Why a confirmed action failed.
#[derive(Debug)]
pub(crate) struct ActionFailure {
    text: String,
    /// Whether the memory of the radio may differ from the copy now.
    pub(crate) outdates_copy: bool,
}

impl std::fmt::Display for ActionFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.text)
    }
}

impl std::error::Error for ActionFailure {}

impl ActionFailure {
    /// The action did nothing to the memory of the radio.
    pub(crate) fn memory_untouched(reason: impl std::fmt::Display) -> Self {
        Self {
            text: reason.to_string(),
            outdates_copy: false,
        }
    }
}

impl From<Failure> for ActionFailure {
    fn from(error: Failure) -> Self {
        let outdates_copy = match error.downcast_ref() {
            // Nothing was sent, or the radio was only asked who it is.
            Some(
                RecoveryError::Pending | RecoveryError::Channels(ChannelProgramError::Radio(_)),
            ) => false,
            Some(RecoveryError::Channels(ChannelProgramError::Exchange(failure))) => {
                crate::radio_task::outdates_copy(failure.exchange())
            }
            _ => true,
        };
        Self {
            text: error.to_string(),
            outdates_copy,
        }
    }
}

/// The journal that a preview showed. If the file is another one by the time
/// of `Y`, nothing is done.
#[derive(Debug, Clone)]
pub(crate) struct Reviewed {
    file: RecoveryJournal,
    summary: RecoverySummary,
    discard: bool,
}

impl Reviewed {
    /// Whether the memory of the radio is written, so that the copy is old.
    pub(crate) const fn restores_channels(&self) -> bool {
        !self.discard && matches!(self.summary.kind, RecoveryKind::Channels)
    }

    /// Whether only the file is removed, without the radio.
    pub(crate) const fn is_local(&self) -> bool {
        self.discard
    }

    async fn finish(&self, radio: &mut Radio<impl Transport>) -> Result<String, Failure> {
        if self.discard {
            self.file.discard_if(&self.summary)?;
            return Ok("The change stays. Its journal is removed.".to_owned());
        }
        Ok(match self.file.recover_if(radio, &self.summary).await? {
            RecoveryOutcome::Restored => {
                "The old settings are back. They were read again to check."
            }
            RecoveryOutcome::Unchanged => "The radio has its old settings. Nothing was written.",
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

/// The numbers of memory pages, in lines that fit into a preview.
pub(crate) fn memory_pages(pages: impl IntoIterator<Item = WritableMcpPage>) -> Vec<String> {
    let numbers: Vec<_> = pages
        .into_iter()
        .map(|page| format!("{:04X}", page.as_raw()))
        .collect();
    numbers
        .chunks(12)
        .map(|numbers| format!("Memory pages: {}", numbers.join(" ")))
        .collect()
}

/// The radio and the change that a journal is about.
fn describe(lines: &mut Vec<String>, info: &RecoverySummary) {
    lines.push(format!(
        "Radio with serial number {}, type {}.",
        info.identity.serial_number(),
        info.identity.model_code()
    ));
    if let Some((band, original, target)) = info.tune {
        lines.push(format!("Band {band} from {original} to {target}."));
    }
    lines.extend(memory_pages(info.pages.iter().copied()));
}

/// Show both journals and what can be done with them.
pub(crate) fn summary() -> Result<Sheet, Failure> {
    let mut lines = Vec::new();
    for (target, title, choice) in [
        (
            Target::Channels,
            "Channels",
            ":rollback undoes the change, :accept channels keeps it.",
        ),
        (
            Target::Tune,
            "Frequency",
            ":restore-tune undoes the change, :accept tune keeps it.",
        ),
    ] {
        let file = journal(target)?;
        lines.push(title.to_owned());
        lines.push(format!("Journal: {}", file.path().display()));
        match file.summary() {
            Ok(Some(summary)) => {
                describe(&mut lines, &summary);
                lines.push(if summary.ready { choice } else { NOT_BEGUN }.to_owned());
            }
            Ok(None) => lines.push(NO_CHANGE.to_owned()),
            Err(error) => lines.push(error.to_string()),
        }
        lines.push(String::new());
    }
    Ok(Sheet::report(lines))
}

/// Ask whether to undo a change or, with `discard`, to accept it.
pub(crate) fn review(target: Target, discard: bool) -> Result<Sheet, Failure> {
    let file = journal(target)?;
    let summary = file.summary()?.ok_or(NO_CHANGE)?;
    if !summary.ready && !discard {
        return Err(NOT_BEGUN.into());
    }
    let mut lines = vec![
        if discard {
            "Keep the present settings? Afterwards nothing can undo the change."
        } else {
            "Put the old settings back? The radio must have those of the change."
        }
        .to_owned(),
        format!("Journal: {}", file.path().display()),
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

/// Do what was confirmed and say in a sentence what came of it.
pub(crate) async fn execute(
    radio: &mut Radio<impl Transport>,
    action: &Action,
) -> Result<String, ActionFailure> {
    match action {
        Action::Channels(plan) => {
            let journal = journal(Target::Channels).map_err(nothing_written)?;
            write_channels(radio, plan, &journal).await
        }
        Action::Journal(review) => Ok(review.finish(radio).await?),
        Action::Tune(tune) => Ok(change_frequency(radio, *tune).await?),
        Action::Beacon(_) => Err(ActionFailure::memory_untouched(
            "APRS is not active. Nothing was sent.",
        )),
    }
}

/// The memory of the radio is as it was, because of this error.
fn nothing_written(error: impl std::fmt::Display) -> ActionFailure {
    ActionFailure::memory_untouched(format_args!("{error}. Nothing was written."))
}

/// Write the channels of a plan, with this journal for the way back.
pub(crate) async fn write_channels(
    radio: &mut Radio<impl Transport>,
    plan: &ChannelPlan,
    journal: &RecoveryJournal,
) -> Result<String, ActionFailure> {
    let receipt = plan
        .apply_journaled(radio, journal)
        .await
        .map_err(|error| {
            // The library makes the file before the radio enters programming mode, and
            // leaves it there if the memory may have changed.
            if matches!(error, RecoveryError::Io(_)) && !journal.path().exists() {
                nothing_written(error)
            } else {
                Failure::from(error).into()
            }
        })?;
    Ok(format!(
        "Memory pages written and read back: {}. \
         :rollback undoes the change, :accept channels keeps it.",
        receipt.written_pages().len()
    ))
}

async fn change_frequency(
    radio: &mut Radio<impl Transport>,
    tune: Tune,
) -> Result<String, Failure> {
    let receipt = match tune {
        Tune::Steps(band, target) => {
            let reached = radio.step_tune(band, target).await?;
            return Ok(format!("Band {band} is on {reached}."));
        }
        Tune::Direct(band, target) => {
            radio
                .direct_tune_journaled(band, target, &journal(Target::Tune)?)
                .await?
        }
        Tune::DvMcp(target) => {
            radio
                .direct_tune_223_journaled(target, &journal(Target::Tune)?)
                .await?
        }
    };
    let band = receipt.band();
    let frequency = receipt.target();
    Ok(
        if receipt.target() == receipt.original().receive_frequency {
            format!("Band {band} was on {frequency} already.")
        } else {
            format!("Band {band} is on {frequency}. R undoes it, :accept tune keeps it.")
        },
    )
}
