//! `mcp dtmf`: the DTMF and the `EchoLink` memory, ten channels each with a
//! name and a code.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use cli_console::aprintln;
use kenwood_tmd750::memory::dtmf::{
    DtmfChannel, DtmfMemories, DtmfMemoryEntry, DtmfMemoryError, DtmfMemoryKind,
    EchoLinkMemoryEntry,
};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use serde_json::{Map, Value, json};

use super::page_apply::{self, PagePlan, PlanKind};
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// List and change the `dtmf` and `echolink` memories.
///
/// Each memory has ten channels, 0 to 9, with a name and a code.
#[derive(Debug, Parser)]
pub(crate) struct DtmfRequest {
    #[command(subcommand)]
    command: DtmfCommand,
}

#[derive(Debug, Subcommand)]
enum DtmfCommand {
    /// Print both memories of a backup.
    List(ListRequest),
    /// Show the channel before and after the change, without a radio.
    Preview(EditRequest),
    /// Change a channel of the radio.
    #[command(after_help = super::WRITE_HELP)]
    Apply(ApplyRequest),
}

#[derive(Debug, Args)]
struct ListRequest {
    /// The `report.json` of a backup.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct EditRequest {
    /// The `report.json` of a backup; `apply` needs a new one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// The memory to change.
    #[arg(long, value_enum)]
    memory: Memory,
    /// The channel, 0 to 9.
    #[arg(long, value_name = "CHANNEL")]
    channel: u8,
    /// The name: at most 16 characters, 8 with `--memory echolink`. Without this
    /// option, the channel gets no name.
    #[arg(long, conflicts_with = "clear", allow_hyphen_values = true)]
    name: Option<String>,
    /// The code: at most 16 of 0 to 9, A to D, *, # and space, which is a pause;
    /// 8 with `--memory echolink`. Without this option, the channel gets no code.
    #[arg(long, conflicts_with = "clear")]
    code: Option<String>,
    /// Remove the name and the code.
    #[arg(long)]
    clear: bool,
}

/// Arguments of `mcp dtmf apply`.
#[derive(Debug, Args)]
pub(super) struct ApplyRequest {
    #[command(flatten)]
    edit: EditRequest,
    /// Confirm that the radio is to be written; required.
    #[arg(long, required = true)]
    apply: bool,
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIR")]
    output: Option<PathBuf>,
}

/// A memory as the command line names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Memory {
    /// Codes that the radio sends as DTMF tones.
    Dtmf,
    /// Callsigns and node numbers.
    #[value(name = "echolink")]
    EchoLink,
}

impl Memory {
    const fn library(self) -> DtmfMemoryKind {
        match self {
            Self::Dtmf => DtmfMemoryKind::Dtmf,
            Self::EchoLink => DtmfMemoryKind::EchoLink,
        }
    }
}

/// The memory in the journal, spelled as on the command line.
const fn label(kind: DtmfMemoryKind) -> &'static str {
    match kind {
        DtmfMemoryKind::Dtmf => "dtmf",
        DtmfMemoryKind::EchoLink => "echolink",
    }
}

/// What a channel holds.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stored {
    name: String,
    code: String,
}

/// A change of one channel, worked out from a backup.
struct Prepared {
    kind: DtmfMemoryKind,
    channel: DtmfChannel,
    before: DtmfMemories,
    after: DtmfMemories,
    replacements: Vec<PageReplacement>,
}

/// What the channel holds; `None` if it is empty or cannot be read.
fn stored(memories: &DtmfMemories, kind: DtmfMemoryKind, channel: DtmfChannel) -> Option<Stored> {
    let (name, code) = match kind {
        DtmfMemoryKind::Dtmf => {
            let entry = memories.dtmf(channel)?;
            (entry.name().to_string(), entry.code())
        }
        DtmfMemoryKind::EchoLink => {
            let entry = memories.echolink(channel)?;
            (entry.name().to_string(), entry.code())
        }
    };
    let code = code.to_owned();
    Some(Stored { name, code })
}

/// The channel in words.
fn show(memories: &DtmfMemories, kind: DtmfMemoryKind, channel: DtmfChannel) -> String {
    if let Some(stored) = stored(memories, kind, channel) {
        return format!("code {:?}, name {:?}", stored.code, stored.name);
    }
    let reason = memories.unreadable().find_map(|error| match error {
        DtmfMemoryError::Entry {
            kind: of,
            channel: at,
            source,
        } if (of, at) == (kind, channel) => Some(source),
        _ => None,
    });
    reason.map_or_else(
        || "unused".to_owned(),
        |reason| format!("cannot be read: {reason}"),
    )
}

impl EditRequest {
    /// Work out the change. Fails without one, for a channel above 9, and for a
    /// name or a code that cannot be stored.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let entry = match (self.name.as_deref(), self.code.as_deref(), self.clear) {
            (None, None, true) => None,
            (name @ Some(_), code, false) | (name, code @ Some(_), false) => {
                Some((name.unwrap_or_default(), code.unwrap_or_default()))
            }
            _ => {
                return Err(
                    CommandError("give --name, --code or both, or --clear".to_owned()).into(),
                );
            }
        };
        let channel = DtmfChannel::new(self.channel)?;
        let kind = self.memory.library();
        let before = DtmfMemories::read(snapshot.configuration())?;
        let mut after = before.clone();
        match (kind, entry) {
            (DtmfMemoryKind::Dtmf, Some((name, code))) => {
                after.set_dtmf(channel, DtmfMemoryEntry::new(name, code)?);
            }
            (DtmfMemoryKind::EchoLink, Some((name, code))) => {
                after.set_echolink(channel, EchoLinkMemoryEntry::new(name, code)?);
            }
            (_, None) => after.clear(kind, channel),
        }
        Ok(Prepared {
            kind,
            channel,
            replacements: snapshot.replacements(|memory| after.store(memory))?,
            before,
            after,
        })
    }
}

impl DtmfRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, DtmfCommand::Apply(_)) && !explicit_port {
            return Err(CommandError(
                "mcp dtmf apply requires an explicit --port before mcp".to_owned(),
            )
            .into());
        }
        Ok(())
    }
}

pub(super) fn run_offline(request: &DtmfRequest) -> Option<AppResult<()>> {
    match &request.command {
        DtmfCommand::List(list) => Some(print_list(list)),
        DtmfCommand::Preview(edit) => Some(preview(edit)),
        DtmfCommand::Apply(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &DtmfRequest,
) -> AppResult<()> {
    match &request.command {
        DtmfCommand::Apply(request) => run_apply(endpoint, baud, request).await,
        DtmfCommand::List(list) => print_list(list),
        DtmfCommand::Preview(edit) => preview(edit),
    }
}

async fn run_apply(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ApplyRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::Dtmf)?;
    let snapshot = Snapshot::load_for_usb_write(&request.edit.backup)?;
    let prepared = request.edit.prepare(&snapshot)?;
    print_edit(&prepared);
    if prepared.replacements.is_empty() {
        return Err(CommandError(
            "the backup already holds this channel; nothing was opened".to_owned(),
        )
        .into());
    }
    let plan = PagePlan::pages(
        PlanKind::Dtmf,
        snapshot.identity(),
        &prepared.replacements,
        description(&prepared),
    );
    page_apply::run_usb(
        endpoint,
        baud,
        &plan,
        request.output.as_deref(),
        &request.edit.backup,
    )
    .await
}

fn print_list(request: &ListRequest) -> AppResult<()> {
    let snapshot = Snapshot::load(&request.backup)?;
    let memories = DtmfMemories::read(snapshot.configuration())?;
    for kind in DtmfMemoryKind::ALL {
        aprintln!("{kind}:");
        for channel in DtmfChannel::ALL {
            aprintln!("  {channel} {}", show(&memories, kind, channel));
        }
    }
    Ok(())
}

fn preview(edit: &EditRequest) -> AppResult<()> {
    let prepared = edit.prepare(&Snapshot::load(&edit.backup)?)?;
    print_edit(&prepared);
    if prepared.replacements.is_empty() {
        aprintln!("The backup already holds this channel; apply would write nothing.");
    } else {
        let pages: Vec<String> = prepared
            .replacements
            .iter()
            .map(|replacement| format!("{:#07X}", replacement.page().address().as_u32()))
            .collect();
        aprintln!(
            "Preview only; mcp dtmf apply --apply writes pages {}.",
            pages.join(", ")
        );
    }
    Ok(())
}

fn print_edit(prepared: &Prepared) {
    let (kind, channel) = (prepared.kind, prepared.channel);
    let show = |memories| show(memories, kind, channel);
    aprintln!("{kind} {channel} before: {}", show(&prepared.before));
    aprintln!("{kind} {channel} after:  {}", show(&prepared.after));
}

/// The change in the journal: the memory and the channel before and after.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let entry = |memories| {
        stored(memories, prepared.kind, prepared.channel).map_or(
            Value::Null,
            |stored| json!({"name": stored.name, "code": stored.code}),
        )
    };
    let mut description = Map::new();
    let _previous = description.insert(
        "dtmf".to_owned(),
        json!({
            "memory": label(prepared.kind),
            "channel": prepared.channel.index(),
            "before": entry(&prepared.before),
            "after": entry(&prepared.after),
        }),
    );
    description
}
