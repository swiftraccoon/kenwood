//! The command `channel`: a loaded backup, one change that is shown before it
//! is written, and the way back.

use std::io::Write as _;
use std::path::Path;

use cli_console::aprintln;
use durable_file::{Access, Writer};
use kenwood_thd75::memory::ChannelEntry;
use kenwood_thd75::memory::channel_plan::{
    ChannelOperation, ChannelPlan, ChannelProgramError, ChannelWriteFailure, unescape_word,
};
use kenwood_thd75::memory::repeaterbook::{AccessTone, RepeaterBook};
use kenwood_thd75::radio::programming::McpStop;
use kenwood_thd75::recovery::{RecoveryError, RecoveryKind};
use kenwood_thd75::types::{
    CrossToneType, DigitalSquelchType, MemoryChannelBand, RegularChannel, ShiftDirection,
};
use kenwood_thd75::{Error, MemoryImage, Radio};
use kenwood_transport::Transport;

use crate::command::CommandResult;
use crate::journal::Journal;
use crate::signals::{CriticalSignalGuard, SignalRouter};
use crate::{AppResult, backup, output};

mod operation;
mod repeater;

pub(super) use operation::{parse, preview};

#[cfg(test)]
mod tests;

const NO_CHANGE: &str = "There is no channel change to write.";

#[derive(Default)]
pub(super) struct Editor {
    /// The loaded backup.
    image: Option<MemoryImage>,
    /// The change that was shown last and not written.
    pending: Option<ChannelPlan>,
    undo: Option<Undo>,
    journal: Journal,
}

/// Whether the words after `channel` make sense as the only command of a
/// connection. The others need the backup or the change of an earlier one.
///
/// # Errors
///
/// A word is wrong.
pub(super) fn works_alone(words: &[&str]) -> AppResult<bool> {
    Ok(match words {
        ["snapshot", path] => {
            check_backup_name(unescape_word(path).as_ref())?;
            true
        }
        ["archive" | "history", _] | ["journal"] => true,
        ["history", _, channel] => {
            let _channel: RegularChannel = channel.parse()?;
            true
        }
        ["apply" | "rollback" | "preview" | "discard" | "accept"] | ["load" | "recover", _] => {
            false
        }
        _ => matches!(parse(words)?, ChannelOperation::Rows(_)),
    })
}

fn check_backup_name(path: &Path) -> Result<(), &'static str> {
    match path.extension() {
        Some(extension) if extension.eq_ignore_ascii_case("bin") => Ok(()),
        _ => Err("The name of a backup must end with .bin."),
    }
}

/// The last change that was written.
struct Undo {
    /// The backup before it.
    original: MemoryImage,
    /// The error that stopped it halfway.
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

    /// Run `channel` with these words after it. A signal waits for the end of a
    /// change, and ends the reading of a backup early.
    pub(super) async fn run(
        &mut self,
        radio: &mut Radio<impl Transport>,
        args: &[&str],
        signals: &SignalRouter,
    ) -> CommandResult {
        // Write nothing whose preview could not be printed.
        cli_console::check()?;
        let mut guard = signals.begin_critical()?;
        let result = match args {
            ["apply"] => self.apply(radio).await,
            ["rollback"] => {
                self.pending = None;
                self.rollback(radio).await
            }
            ["snapshot", path] => {
                self.pending = None;
                self.snapshot(radio, unescape_word(path).as_ref(), &mut guard)
                    .await
            }
            ["archive", directory] => {
                self.pending = None;
                self.archive(radio, unescape_word(directory).as_ref(), &mut guard)
                    .await
            }
            _ => self.offline(args),
        };
        guard.finish_programming(radio, result.map_err(Into::into))
    }

    fn offline(&mut self, args: &[&str]) -> AppResult<()> {
        if args == ["preview"] {
            display(self.pending.as_ref().ok_or(NO_CHANGE)?);
            return Ok(());
        }
        // Every other command forgets the change, also one that fails.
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
                self.image = Some(MemoryImage::open(unescape_word(path))?);
                aprintln!("Backup loaded. The program cannot tell whether it is from this radio.");
            }
            ["recover", path] => self.recover(MemoryImage::open(unescape_word(path))?)?,
            ["discard"] => aprintln!("The change is forgotten."),
            ["history", directory] => backup::history(unescape_word(directory).as_ref(), None)?,
            ["history", directory, slot] => {
                backup::history(unescape_word(directory).as_ref(), Some(slot.parse()?))?;
            }
            _ => match parse(args)? {
                // This needs no backup.
                ChannelOperation::Rows(list) => repeater::rows(&RepeaterBook::open(list)?),
                operation => {
                    self.pending = preview(&operation, self.current()?)?;
                    if self.pending.is_some() {
                        aprintln!("channel apply writes this, channel discard forgets it.");
                    }
                }
            },
        }
        Ok(())
    }

    fn current(&self) -> AppResult<&MemoryImage> {
        self.image
            .as_ref()
            .ok_or_else(|| "Use channel snapshot new.bin or channel load old.bin first.".into())
    }

    async fn archive(
        &mut self,
        radio: &mut Radio<impl Transport>,
        directory: &Path,
        signals: &mut CriticalSignalGuard,
    ) -> AppResult<()> {
        let path = backup::archive_path(directory)?;
        self.snapshot(radio, &path, signals).await?;
        if self.image.is_some() {
            aprintln!("Backup: {}", path.display());
        }
        Ok(())
    }

    /// Save the memory of the radio to a new file and load it. After a signal
    /// there is neither.
    async fn snapshot(
        &mut self,
        radio: &mut Radio<impl Transport>,
        path: &Path,
        signals: &mut CriticalSignalGuard,
    ) -> AppResult<()> {
        self.image = None;
        check_backup_name(path)?;
        let mut file = Writer::create_new(path, Access::Private)?;
        radio.verify_mcp_schema_target().await?;
        let _identity = radio.get_serial_information().await?;
        aprintln!("Reading the memory of the radio, please wait.");
        let stop = McpStop::default();
        radio.set_mcp_stop(stop.clone());
        let image = match signals.stop_early(&stop, radio.read_memory_image()).await {
            Err(Error::McpEndedEarly) => {
                aprintln!("The backup was ended early. No file is left.");
                return Ok(());
            }
            result => result?,
        };
        file.write_all(image.as_raw())?;
        file.finish()?;
        self.image = Some(image);
        aprintln!("Backup saved and loaded.");
        Ok(())
    }

    async fn apply(&mut self, radio: &mut Radio<impl Transport>) -> AppResult<()> {
        let plan = self.pending.take().ok_or(NO_CHANGE)?;
        self.require_complete()?;
        let original = self.current()?.clone();
        let mut next = original.clone();
        plan.apply_to_image(&mut next)?;
        let file = self.journal.file(RecoveryKind::Channels)?;
        let receipt = match plan.apply_journaled(radio, &file).await {
            Ok(receipt) => receipt,
            Err(RecoveryError::Channels(error)) => return Err(self.failure(error, original)),
            Err(error) if file.path().exists() => {
                return Err(
                    format!("{error}. Use channel journal to review the pending change.").into(),
                );
            }
            Err(error) => return Err(error.into()),
        };
        aprintln!(
            "Memory pages written and read back: {}.",
            receipt.written_pages().len()
        );
        self.undo = Some(Undo {
            original,
            interrupted: None,
        });
        self.image = Some(next);
        self.journal.review(RecoveryKind::Channels)
    }

    /// Refuse to go on after a change that stopped halfway.
    fn require_complete(&self) -> AppResult<()> {
        let stopped = |undo: &Undo| undo.interrupted.is_some();
        if self.undo.as_ref().is_some_and(stopped) {
            aprintln!("The last change stopped halfway.");
            return Err("Use channel snapshot new.bin, then channel recover new.bin.".into());
        }
        Ok(())
    }

    async fn rollback(&mut self, radio: &mut Radio<impl Transport>) -> AppResult<()> {
        self.require_complete()?;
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
                let message = format!(
                    "{failure}. Use channel snapshot new.bin, then channel recover new.bin."
                );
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
            return Err("No change stopped halfway.".into());
        };
        let receipt = failure
            .recovery(&fresh)?
            .ok_or("Nothing was written, so there is nothing to undo.")?
            .clone();
        let remaining = receipt.written_pages().len();
        if let Some(undo) = &mut self.undo {
            undo.interrupted = None;
            aprintln!("Memory pages to put back: {remaining}. channel rollback does it.");
        }
        self.image = Some(fresh);
        Ok(())
    }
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
        "Nothing is written yet. Changed channels: {}.",
        plan.changes().len()
    );
    if !plan.is_empty() {
        aprintln!("{}", output::memory_pages(plan.writes()));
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
        output::on_off(record.reverse())
    );
    aprintln!(
        "Steps in hertz. RX {}, TX {}. Fine tuning {} ({}).",
        record.receive_step.as_hz(),
        record.transmit_step.as_hz(),
        output::on_off(record.fine_tuning),
        record.fine_step.as_hz()
    );
    let cross = match record.cross_tone.tone_type() {
        CrossToneType::DcsOff => "D/O",
        CrossToneType::ToneDcs => "T/D",
        CrossToneType::DcsCtcss => "D/C",
        CrossToneType::ToneCtcss => "T/C",
    };
    aprintln!(
        "Signaling {}. Tone {} hertz. CTCSS {} hertz. DCS {}. Cross {cross}.",
        record.tone_mode,
        AccessTone::Analog(record.tone_code),
        AccessTone::Analog(record.ctcss_code.into()),
        record.dcs_code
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
