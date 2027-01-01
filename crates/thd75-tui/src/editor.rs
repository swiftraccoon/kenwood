//! Prompts and previews: what is typed, what it would do, and `Y` to do it.

use crossterm::event::KeyCode;
use kenwood_thd75::memory::channel_plan::ChannelPlan;
use kenwood_thd75::types::{Band, Frequency};

use crate::app::{App, AprsMode, McpState};
use crate::event::RadioCommand;
use crate::position::Beacon;

mod channels;

#[cfg(test)]
mod tests;

type Failure = Box<dyn std::error::Error + Send + Sync>;

/// Lines that Page Up and Page Down scroll.
const PAGE: usize = 8;
/// Most bytes that a prompt takes.
const PROMPT_CAPACITY: usize = 4096;

/// How a frequency is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tune {
    /// Write it once. The change can be undone.
    Direct(Band, Frequency),
    /// DV on band B at 223 MHz. The change can be undone.
    DvMcp(Frequency),
    /// Go there step by step.
    Steps(Band, Frequency),
}

/// A kind of change that can be undone. Each has its own file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Channels,
    Tune,
}

/// What `Y` does.
#[derive(Debug, Clone)]
pub(crate) enum Action {
    /// Write these channels.
    Channels(Box<ChannelPlan>),
    /// Set a frequency.
    Tune(Tune),
    /// Undo or accept a change.
    Journal(crate::journal::Reviewed),
    /// Transmit the position.
    Beacon(Beacon),
}

impl Action {
    /// Whether the copy of the memory is out of date afterwards.
    pub(crate) const fn changes_memory(&self) -> bool {
        match self {
            Self::Channels(_) => true,
            Self::Journal(review) => review.restores_channels(),
            Self::Tune(_) | Self::Beacon(_) => false,
        }
    }

    /// Whether the radio leaves its normal mode for this and shows PROG MCP.
    pub(crate) const fn uses_programming_mode(&self) -> bool {
        match self {
            Self::Channels(_) | Self::Tune(Tune::DvMcp(_)) => true,
            Self::Journal(review) => !review.is_local(),
            Self::Tune(Tune::Direct(..) | Tune::Steps(..)) | Self::Beacon(_) => false,
        }
    }

    fn ready(&self, app: &App) -> Result<(), Failure> {
        if !app.connected || app.offline {
            return Err("There is no connection to the radio.".into());
        }
        if matches!(app.mcp, McpState::Reading { .. } | McpState::Writing { .. }) {
            return Err("Wait until the radio has finished with its memory.".into());
        }
        if let Self::Beacon(beacon) = self {
            return beacon.check(app);
        }
        if app.aprs_mode != AprsMode::Inactive {
            return Err("End APRS first, with a on its page.".into());
        }
        if matches!(self, Self::Channels(_))
            && !matches!(
                app.mcp,
                McpState::Loaded {
                    requires_refresh: false,
                    ..
                }
            )
        {
            return Err("Read the memory again with m, then r.".into());
        }
        Ok(())
    }
}

/// What a prompt asks for.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Prompt {
    /// An operation, such as `edit 42 name=Home`.
    Channels,
    /// Megahertz and a method.
    Frequency(Band),
}

/// What stands over the page.
#[derive(Debug)]
pub(crate) enum Sheet {
    /// A prompt, with what is wrong with the last input.
    Input {
        prompt: Prompt,
        buffer: String,
        error: Option<String>,
    },
    /// A preview of `action`, or a result without one, from line `offset` on.
    Review {
        action: Option<Action>,
        lines: Vec<String>,
        offset: usize,
    },
    /// The radio does what was confirmed.
    Pending,
}

/// Move the first visible line of `length` lines with a key that scrolls. End
/// leaves some lines on the screen.
pub(crate) fn scroll(offset: usize, key: KeyCode, length: usize) -> usize {
    match key {
        KeyCode::Up | KeyCode::Char('k') => offset.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => offset.saturating_add(1),
        KeyCode::PageDown => offset.saturating_add(PAGE),
        KeyCode::PageUp => offset.saturating_sub(PAGE),
        KeyCode::Home => 0,
        KeyCode::End => length.saturating_sub(PAGE),
        _ => offset,
    }
    .min(length.saturating_sub(1))
}

impl Sheet {
    /// Ask for something, with `buffer` typed already.
    pub(crate) const fn input(prompt: Prompt, buffer: String) -> Self {
        Self::Input {
            prompt,
            buffer,
            error: None,
        }
    }

    /// Show a result.
    pub(crate) const fn report(lines: Vec<String>) -> Self {
        Self::Review {
            action: None,
            lines,
            offset: 0,
        }
    }

    /// Show what `action` would do. `Y` then does it.
    pub(crate) const fn confirm(action: Action, lines: Vec<String>) -> Self {
        Self::Review {
            action: Some(action),
            lines,
            offset: 0,
        }
    }

    /// Show why something was not done.
    pub(crate) fn explain(error: impl std::fmt::Display) -> Self {
        Self::report(vec![error.to_string()])
    }

    /// What a key makes of this, `None` to go back to the page.
    pub(crate) fn key(mut self, app: &App, key: KeyCode) -> Option<Self> {
        match &mut self {
            Self::Pending => {}
            Self::Input {
                prompt,
                buffer,
                error,
            } => match key {
                KeyCode::Esc => return None,
                KeyCode::Enter => match preview(app, *prompt, buffer) {
                    Ok(sheet) => return Some(sheet),
                    Err(problem) => *error = Some(problem.to_string()),
                },
                KeyCode::Backspace => {
                    let _last = buffer.pop();
                    *error = None;
                }
                KeyCode::Char(c)
                    if !c.is_control() && buffer.len() + c.len_utf8() <= PROMPT_CAPACITY =>
                {
                    buffer.push(c);
                    *error = None;
                }
                _ => {}
            },
            Self::Review {
                action,
                lines,
                offset,
            } => match key {
                KeyCode::Esc | KeyCode::Char('q') => return None,
                KeyCode::Enter if action.is_none() => return None,
                KeyCode::Char('Y') if action.is_some() => {
                    let job = action.take()?;
                    return Some(submit(app, job).unwrap_or_else(Self::explain));
                }
                key => *offset = scroll(*offset, key, lines.len()),
            },
        }
        Some(self)
    }
}

/// Hand a confirmed action to the radio task.
fn submit(app: &App, job: Action) -> Result<Sheet, Failure> {
    job.ready(app)?;
    let sender = app
        .cmd_tx
        .as_ref()
        .ok_or("There is no connection to the radio.")?;
    sender.send(RadioCommand::Reviewed(Box::new(job)))?;
    Ok(Sheet::Pending)
}

/// The preview for megahertz and a method.
fn tune(band: Band, args: &[&str]) -> Result<Sheet, Failure> {
    let (input, method) = match args {
        [frequency] => (*frequency, "direct"),
        [frequency, method] => (*frequency, *method),
        _ => return Err("Enter megahertz, then steps, dv-mcp or nothing.".into()),
    };
    let target = Frequency::from_mhz_str(input)?;
    let (request, how, undo) = match method {
        "steps" => (
            Tune::Steps(band, target),
            "The radio goes there step by step, and every step is checked.",
            "R cannot undo it. After an error the steps so far stay.",
        ),
        "direct" => (
            Tune::Direct(band, target),
            "The frequency is written at once, if the radio is ready for it.",
            "Afterwards R undoes it.",
        ),
        "dv-mcp" if band == Band::B => (
            Tune::DvMcp(target),
            "The radio is set to DV, which may write to its memory.",
            "Afterwards R undoes it. Save a backup first.",
        ),
        "dv-mcp" => return Err("dv-mcp works only on band B.".into()),
        _ => return Err("After the megahertz enter steps, dv-mcp or nothing.".into()),
    };
    Ok(Sheet::confirm(
        Action::Tune(request),
        vec![
            format!("Tune band {band} to {target}."),
            how.to_owned(),
            undo.to_owned(),
        ],
    ))
}

/// What the typed line shows or would do.
pub(crate) fn preview(app: &App, prompt: Prompt, input: &str) -> Result<Sheet, Failure> {
    let words = input.split_whitespace().collect::<Vec<_>>();
    if let Prompt::Frequency(band) = prompt {
        return tune(band, &words);
    }
    match words.as_slice() {
        ["rollback" | "recover"] => crate::journal::review(Target::Channels, false),
        ["accept", "channels"] => crate::journal::review(Target::Channels, true),
        ["accept", "tune"] => crate::journal::review(Target::Tune, true),
        ["restore-tune"] => crate::journal::review(Target::Tune, false),
        ["journals"] => crate::journal::summary(),
        args => {
            let image = app
                .confirmed_image()
                .ok_or("Read the memory first with m, then r.")?;
            channels::preview(image, args)
        }
    }
}
