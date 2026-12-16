//! Modal keyboard entry, review and explicit confirmation for radio operations.

use crossterm::event::KeyCode;
use kenwood_thd75::memory::channel_plan::ChannelPlan;
use kenwood_thd75::types::{Band, Frequency};

use crate::app::{App, AprsMode, McpState};
use crate::event::RadioCommand;
use crate::position::Beacon;

mod channels;
mod fields;

#[cfg(test)]
mod tests;

type Failure = Box<dyn std::error::Error + Send + Sync>;

fn pair(item: &str) -> Result<(&str, &str), Failure> {
    item.split_once('=')
        .ok_or_else(|| "Supply a pair separated by =.".into())
}

fn text(value: &str) -> String {
    value.replace("%20", " ").replace("%25", "%")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tune {
    Direct(Band, Frequency),
    DvMcp(Frequency),
    Steps(Band, Frequency),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Channels,
    Tune,
}

#[derive(Debug, Clone)]
pub(crate) enum Action {
    Channels(Box<ChannelPlan>),
    Tune(Tune),
    Journal(crate::journal::Reviewed),
    Beacon(Beacon),
}

impl Action {
    pub(crate) const fn changes_memory(&self) -> bool {
        match self {
            Self::Channels(_) => true,
            Self::Journal(review) => review.restores_channels(),
            Self::Tune(_) | Self::Beacon(_) => false,
        }
    }

    fn ready(&self, app: &App) -> Result<(), Failure> {
        if !app.connected || app.offline {
            return Err("A connected radio is required.".into());
        }
        if matches!(app.mcp, McpState::Reading { .. } | McpState::Writing { .. }) {
            return Err("Wait for the current memory operation.".into());
        }
        if let Self::Beacon(beacon) = self {
            return beacon.check(app);
        }
        if app.aprs_mode != AprsMode::Inactive {
            return Err("Stop APRS before changing radio settings.".into());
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
            return Err("Refresh memory with m then r before writing.".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Prompt {
    Channels,
    Frequency(Band),
}

#[derive(Debug)]
pub(crate) enum Sheet {
    Input {
        prompt: Prompt,
        buffer: String,
        error: Option<String>,
    },
    Review {
        action: Option<Action>,
        lines: Vec<String>,
        offset: usize,
    },
    Pending,
}

impl Sheet {
    pub(crate) const fn input(prompt: Prompt, buffer: String) -> Self {
        Self::Input {
            prompt,
            buffer,
            error: None,
        }
    }

    pub(crate) const fn report(lines: Vec<String>) -> Self {
        Self::Review {
            action: None,
            lines,
            offset: 0,
        }
    }

    pub(crate) const fn confirm(action: Action, lines: Vec<String>) -> Self {
        Self::Review {
            action: Some(action),
            lines,
            offset: 0,
        }
    }

    pub(crate) fn explain(error: impl std::fmt::Display) -> Self {
        Self::report(vec![error.to_string()])
    }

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
                KeyCode::Char(c) if !c.is_control() && buffer.len() + c.len_utf8() <= 4096 => {
                    buffer.push(c);
                    *error = None;
                }
                _ => {}
            },
            Self::Review {
                action,
                lines,
                offset,
            } => {
                match key {
                    KeyCode::Esc | KeyCode::Char('q') => return None,
                    KeyCode::Enter if action.is_none() => return None,
                    KeyCode::Up | KeyCode::Char('k') => *offset = offset.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') => *offset = offset.saturating_add(1),
                    KeyCode::PageDown => *offset = offset.saturating_add(8),
                    KeyCode::PageUp => *offset = offset.saturating_sub(8),
                    KeyCode::Home => *offset = 0,
                    KeyCode::End => *offset = lines.len().saturating_sub(1),
                    KeyCode::Char('Y') if action.is_some() => {
                        let job = action.take()?;
                        return Some(submit(app, job).unwrap_or_else(Self::explain));
                    }
                    _ => {}
                }
                *offset = (*offset).min(lines.len().saturating_sub(1));
            }
        }
        Some(self)
    }
}

fn submit(app: &App, job: Action) -> Result<Sheet, Failure> {
    job.ready(app)?;
    let sender = app.cmd_tx.as_ref().ok_or("Radio worker unavailable.")?;
    sender.send(RadioCommand::Reviewed(Box::new(job)))?;
    Ok(Sheet::Pending)
}

fn tune(band: Band, args: &[&str]) -> Result<Sheet, Failure> {
    let (input, method) = match args {
        [frequency] => (*frequency, "direct"),
        [frequency, method] => (*frequency, *method),
        _ => return Err("Enter MHz and optionally direct, steps or dv-mcp.".into()),
    };
    let target = Frequency::from_mhz_str(input)?;
    let (request, note) = match method {
        "steps" => (
            Tune::Steps(band, target),
            "Verified UP/DW steps. No recovery record.",
        ),
        "direct" => (
            Tune::Direct(band, target),
            "Direct VFO change. Use R to restore.",
        ),
        "dv-mcp" if band == Band::B => (
            Tune::DvMcp(target),
            "Saved DV mode via MCP. Use R to restore.",
        ),
        _ => return Err("Use direct, steps or dv-mcp on band B.".into()),
    };
    Ok(Sheet::confirm(
        Action::Tune(request),
        vec![
            format!("Tune band {band} to {:.6} MHz", target.as_mhz()),
            note.into(),
            "The driver checks the live radio before changing frequency.".into(),
        ],
    ))
}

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
                .ok_or("Read memory with m then r first.")?;
            channels::preview(image, args)
        }
    }
}
