//! Session-local channel previews and journaled MCP operations.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;

use kenwood_thd75::memory::ChannelEntry;
use kenwood_thd75::memory::channel_plan::{ChannelPlan, ChannelProgramError, ChannelWriteFailure};
use kenwood_thd75::recovery::{RecoveryError, RecoveryKind};
use kenwood_thd75::types::{
    CrossToneType, DigitalSquelchType, FineStep, MemoryChannelBand, ShiftDirection,
};
use kenwood_thd75::{MemoryImage, Radio, RegularChannel};
use kenwood_transport::Transport;
use thd75_repl::{aprintln, output};

use crate::journal::Journal;
use crate::{AppResult, ProcessSignalRouter, backup, finish_output};

mod fields;
mod management;
mod repeater;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Editor {
    image: Option<MemoryImage>,
    pending: Option<ChannelPlan>,
    undo: Option<Undo>,
    journal: Journal,
}

struct Undo {
    original: MemoryImage,
    interrupted: Option<Box<ChannelWriteFailure>>,
}

impl Editor {
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn simulated() -> Self {
        Self {
            journal: Journal::simulated(),
            ..Self::default()
        }
    }

    pub(super) async fn run(
        &mut self,
        radio: &mut Radio<impl Transport>,
        args: &[&str],
        signals: &ProcessSignalRouter,
    ) -> AppResult<()> {
        // Never start a binary operation if the preceding preview failed to print.
        finish_output(Ok(()))?;
        let guard = signals.begin_critical()?;
        let result = match args {
            ["apply"] => self.apply(radio).await,
            ["rollback"] => {
                self.pending = None;
                self.rollback(radio).await
            }
            ["snapshot", path] => {
                self.pending = None;
                self.snapshot(radio, Path::new(path)).await
            }
            ["archive", directory] => {
                self.pending = None;
                self.archive(radio, Path::new(directory)).await
            }
            _ => self.offline(args),
        };
        guard.finish_programming(radio, result)
    }

    fn offline(&mut self, args: &[&str]) -> AppResult<()> {
        if args == ["preview"] {
            display(self.pending.as_ref().ok_or("No pending channel changes.")?);
            return Ok(());
        }
        // Even an invalid replacement invalidates the previous write intent.
        self.pending = None;
        match args {
            ["journal"] => {
                let previous = self.journal.reviewed.take();
                self.journal.review(RecoveryKind::Channels)?;
                if previous != self.journal.reviewed {
                    self.undo = None;
                }
            }
            ["accept"] => {
                self.journal.accept(RecoveryKind::Channels)?;
                self.undo = None;
            }
            ["load", path] => {
                self.image = None;
                self.image = Some(backup::load(Path::new(path))?);
                aprintln!("Channel image loaded. Verify it belongs to this radio before applying.");
            }
            ["recover", path] => self.recover(backup::load(Path::new(path))?)?,
            ["discard"] => aprintln!("Channel preview cleared."),
            ["history", directory] => backup::history(Path::new(directory), None)?,
            ["history", directory, slot] => {
                backup::history(Path::new(directory), Some(number(slot)?))?;
            }
            ["rows", path] => repeater::rows(&repeater::load(Path::new(path))?),
            _ => {
                self.pending = preview(self.current()?, args)?;
                if self.pending.is_some() {
                    aprintln!("Use channel apply to write or channel discard to cancel.");
                }
            }
        }
        Ok(())
    }

    fn current(&self) -> AppResult<&MemoryImage> {
        self.image
            .as_ref()
            .ok_or_else(|| "Use channel load <image> or channel snapshot <new.bin> first.".into())
    }

    async fn archive(
        &mut self,
        radio: &mut Radio<impl Transport>,
        directory: &Path,
    ) -> AppResult<()> {
        let path = backup::archive_path(directory)?;
        self.snapshot(radio, &path).await?;
        aprintln!("Backup file {}", path.display());
        Ok(())
    }

    async fn snapshot(&mut self, radio: &mut Radio<impl Transport>, path: &Path) -> AppResult<()> {
        self.image = None;
        if path
            .extension()
            .is_none_or(|extension| !extension.eq_ignore_ascii_case("bin"))
            || path.try_exists()?
        {
            return Err("Choose a new .bin file for the raw backup.".into());
        }
        radio.verify_mcp_schema_target().await?;
        let _identity = radio.get_serial_information().await?;
        let image = radio.read_configuration().await?;
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            let _options = options.mode(0o600);
        }
        let mut file = options.write(true).create_new(true).open(path)?;
        file.write_all(image.as_raw())?;
        file.sync_all()?;
        self.image = Some(image);
        aprintln!("Raw backup saved and loaded.");
        Ok(())
    }

    async fn apply(&mut self, radio: &mut Radio<impl Transport>) -> AppResult<()> {
        let plan = self.pending.take().ok_or("No pending channel changes.")?;
        if self
            .undo
            .as_ref()
            .is_some_and(|undo| undo.interrupted.is_some())
        {
            return Err("Inspect the partial write with channel recover first.".into());
        }
        let original = self.current()?.clone();
        let mut next = original.clone();
        plan.apply_to_image(&mut next)?;
        let file = self.journal.file(RecoveryKind::Channels)?;
        let receipt = match plan.apply_journaled(radio, &file).await {
            Ok(receipt) => receipt,
            Err(RecoveryError::Channels(error)) => return Err(self.failure(error, original)),
            Err(error) => {
                aprintln!("Use channel journal to inspect pending changes.");
                return Err(error.into());
            }
        };
        aprintln!(
            "Verified {} channel page writes. Use channel rollback to undo.",
            receipt.written_pages().len()
        );
        self.undo = Some(Undo {
            original,
            interrupted: None,
        });
        self.image = Some(next);
        self.journal.review(RecoveryKind::Channels)
    }

    async fn rollback(&mut self, radio: &mut Radio<impl Transport>) -> AppResult<()> {
        if self
            .undo
            .as_ref()
            .is_some_and(|undo| undo.interrupted.is_some())
        {
            return Err("Inspect the partial write with channel recover first.".into());
        }
        if let Err(error) = self.journal.restore(RecoveryKind::Channels, radio).await {
            if self.journal.reviewed.is_some() {
                self.image = None;
            }
            return Err(error);
        }
        self.image = self.undo.take().map(|undo| undo.original);
        Ok(())
    }

    fn failure(
        &mut self,
        error: ChannelProgramError,
        original: MemoryImage,
    ) -> Box<dyn std::error::Error + Send + Sync> {
        match error {
            ChannelProgramError::Exchange(failure)
                if !failure.exchange().possibly_written_pages().is_empty() =>
            {
                let message = format!("{failure}. Inspect a fresh backup before rollback.");
                self.image = None;
                self.undo = Some(Undo {
                    original,
                    interrupted: Some(failure),
                });
                if let Err(error) = self.journal.review(RecoveryKind::Channels) {
                    aprintln!("{}", output::error(error));
                }
                message.into()
            }
            other => other.into(),
        }
    }

    fn recover(&mut self, fresh: MemoryImage) -> AppResult<()> {
        let Some(Undo {
            interrupted: Some(failure),
            ..
        }) = self.undo.as_ref()
        else {
            return Err("No partial write to inspect.".into());
        };
        let receipt = failure
            .recovery(&fresh)?
            .ok_or("No verified rollback available.")?
            .clone();
        let remaining = receipt.written_pages().len();
        if let Some(undo) = &mut self.undo {
            undo.interrupted = None;
            aprintln!("Use channel rollback to reverse {remaining} remaining page writes.");
        }
        self.image = Some(fresh);
        Ok(())
    }
}

pub(super) fn number(text: &str) -> AppResult<RegularChannel> {
    Ok(RegularChannel::new(text.parse()?)?)
}

pub(super) fn preview(image: &MemoryImage, args: &[&str]) -> AppResult<Option<ChannelPlan>> {
    let plan = match args {
        ["show", slot] => {
            show(&image.channels().get(number(slot)?)?, "current");
            return Ok(None);
        }
        ["copy", source, destination] => {
            ChannelPlan::copy(image, number(source)?, number(destination)?)?
        }
        ["create", slot, values @ ..] => fields::create(image, number(slot)?, values)?,
        ["edit", slot, values @ ..] => fields::edit(image, number(slot)?, values)?,
        ["rows", path] => {
            repeater::rows(&repeater::load(Path::new(path))?);
            return Ok(None);
        }
        ["compare", path] => {
            repeater::compare(image, &repeater::load(Path::new(path))?)?;
            return Ok(None);
        }
        ["import", path, pairs @ ..] if !pairs.is_empty() => {
            repeater::import(image, &repeater::load(Path::new(path))?, pairs)?
        }
        ["correct", path, pairs @ ..] if !pairs.is_empty() => {
            repeater::correct(image, &repeater::load(Path::new(path))?, pairs)?
        }
        ["restore", path, slots @ ..] if !slots.is_empty() => {
            let selected = slots
                .iter()
                .map(|s| number(s))
                .collect::<AppResult<Vec<_>>>()?;
            ChannelPlan::restore(image, &backup::load(Path::new(path))?, &selected)?
        }
        _ => {
            let Some(plan) = management::plan(image, args)? else {
                return Ok(None);
            };
            plan
        }
    };
    display(&plan);
    Ok((!plan.is_empty()).then_some(plan))
}

fn display(plan: &ChannelPlan) {
    for change in plan.changes() {
        show(change.before(), "before");
        show(change.after(), "after");
    }
    for change in plan.group_changes() {
        aprintln!(
            "Group {} name changes from {:?} to {:?}.",
            change.group,
            change.before.as_str(),
            change.after.as_str()
        );
    }
    if !plan.group_changes().is_empty() {
        aprintln!("{} group names changed.", plan.group_changes().len());
    }
    aprintln!(
        "Preview only. Changed channels: {}. Page writes: {}.",
        plan.changes().len(),
        plan.writes().count()
    );
    for page in plan.writes() {
        aprintln!("Write page 0x{page:04X}");
    }
}

fn show(entry: &ChannelEntry, label: &str) {
    aprintln!(
        "Channel {} {label}: {}",
        entry.number(),
        backup::channel_summary(entry)
    );
    let Some(record) = entry.programmed() else {
        return;
    };
    if let Some(band) = entry.flag().band() {
        let label = match band {
            MemoryChannelBand::Vhf => "VHF",
            MemoryChannelBand::Uhf => "UHF",
            MemoryChannelBand::Band220 => "220 megahertz",
            MemoryChannelBand::Band50MHz => "50 megahertz",
        };
        aprintln!("Stored band: {label}");
    }
    let transmit = if record.split { "Split TX" } else { "Offset" };
    let shift = match record.shift {
        ShiftDirection::Simplex => "Simplex",
        ShiftDirection::Minus => "Minus",
        ShiftDirection::Plus => "Plus",
        ShiftDirection::Minus7Point6MHz => "Minus 7.6 megahertz",
    };
    aprintln!(
        "RX {} hertz. {transmit} {} hertz. Shift {shift}. Reverse {}.",
        record.receive_frequency.as_hz(),
        record.transmit_offset_or_frequency.as_hz(),
        output::on_off(record.reverse)
    );
    let fine = match record.fine_step {
        FineStep::Hz20 => 20,
        FineStep::Hz100 => 100,
        FineStep::Hz500 => 500,
        FineStep::Hz1000 => 1000,
    };
    aprintln!(
        "Steps in hertz. RX {}, TX {}. Fine tuning {} ({fine}).",
        record.receive_step.as_hz(),
        record.transmit_step.as_hz(),
        output::on_off(record.fine_tuning)
    );
    let cross = match record.cross_tone.tone_type() {
        CrossToneType::DcsOff => "D/O",
        CrossToneType::ToneDcs => "T/D",
        CrossToneType::DcsCtcss => "D/C",
        CrossToneType::ToneCtcss => "T/C",
    };
    aprintln!(
        "Signaling {}. Tone {} hertz. CTCSS {} hertz. DCS D{:03}. Cross {cross}.",
        record.tone_mode,
        record.tone_code.as_hz(),
        record.ctcss_code.as_hz(),
        record.dcs_code.code_value()
    );
    let digital = match record.digital_squelch {
        DigitalSquelchType::Off => "off",
        DigitalSquelchType::CodeSquelch => "code",
        DigitalSquelchType::CallsignSquelch => "callsign",
    };
    aprintln!(
        "Digital squelch {digital}. Code {}.",
        record.digital_squelch_code.as_raw()
    );
    aprintln!(
        "UR {:?}. RPT1 {:?}. RPT2 {:?}.",
        record.ur_call.as_str(),
        record.rpt1.as_str(),
        record.rpt2.as_str()
    );
}
