//! `mcp gateway-destination`: what PTT calls in the DV Gateway modes.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::Profile;
use kenwood_tmd750::memory::gateway_destination::{GatewayDestination, GatewayDestinations};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use serde_json::{Map, Value, json};

use super::page_apply::{self, PagePlan, PlanKind};
use super::profile;
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// List and change what PTT calls in the DV Gateway modes.
///
/// Each profile has three destinations: one for each TERM Mode of Menu 670,
/// which counts in Terminal Mode, and one for Direct Mode. At the radio this is
/// the TO field, with the Reflector menu. `dstar start` uses the one of
/// Reflector TERM Mode.
#[derive(Debug, Parser)]
pub(crate) struct GatewayDestinationRequest {
    #[command(subcommand)]
    command: GatewayDestinationCommand,
}

#[derive(Debug, Subcommand)]
enum GatewayDestinationCommand {
    /// Print the destinations of a backup.
    List(ListRequest),
    /// Show the destinations before and after the change, without a radio.
    Preview(EditRequest),
    /// Change the destinations of the radio.
    #[command(after_help = super::WRITE_HELP)]
    Apply(ApplyRequest),
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct ListRequest {
    /// The `report.json` of a backup.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Profile to read, pm-off or pm1 to pm5 [default: the one in use].
    #[arg(long, value_name = "PROFILE")]
    profile: Option<Profile>,
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct EditRequest {
    /// The `report.json` of a backup; `apply` needs a new one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Profile to change, pm-off or pm1 to pm5 [default: the one in use].
    #[arg(long, value_name = "PROFILE")]
    profile: Option<Profile>,
    /// What PTT calls in Reflector TERM Mode: "use reflector", "unlink reflector",
    /// "echo test", "reflector info", a module to link to, such as REF030C, or a
    /// callsign.
    #[arg(long, value_name = "DESTINATION")]
    reflector_terminal: Option<GatewayDestination>,
    /// The same for Repeater TERM Mode.
    #[arg(long, value_name = "DESTINATION")]
    repeater_terminal: Option<GatewayDestination>,
    /// The same for Direct Mode.
    #[arg(long, value_name = "DESTINATION")]
    direct: Option<GatewayDestination>,
}

/// Arguments of `mcp gateway-destination apply`.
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

/// A mode with a destination of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    ReflectorTerminal,
    RepeaterTerminal,
    Direct,
}

impl Mode {
    const ALL: [Self; 3] = [
        Self::ReflectorTerminal,
        Self::RepeaterTerminal,
        Self::Direct,
    ];

    /// Its name in the menus of the radio.
    const fn label(self) -> &'static str {
        match self {
            Self::ReflectorTerminal => "Reflector TERM Mode",
            Self::RepeaterTerminal => "Repeater TERM Mode",
            Self::Direct => "Direct Mode",
        }
    }

    /// Its name in the journal.
    const fn field(self) -> &'static str {
        match self {
            Self::ReflectorTerminal => "reflector_terminal",
            Self::RepeaterTerminal => "repeater_terminal",
            Self::Direct => "direct",
        }
    }

    fn of(self, destinations: &GatewayDestinations) -> Option<GatewayDestination> {
        match self {
            Self::ReflectorTerminal => destinations.reflector_terminal(),
            Self::RepeaterTerminal => destinations.repeater_terminal(),
            Self::Direct => destinations.direct(),
        }
    }
}

/// A change, worked out from a backup.
struct Prepared {
    before: GatewayDestinations,
    after: GatewayDestinations,
    replacements: Vec<PageReplacement>,
}

impl EditRequest {
    /// Work out the change.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let given = [
            &self.reflector_terminal,
            &self.repeater_terminal,
            &self.direct,
        ];
        if given.into_iter().all(Option::is_none) {
            return Err(CommandError(
                "give --reflector-terminal, --repeater-terminal or --direct with a DESTINATION"
                    .to_owned(),
            )
            .into());
        }
        let profile = profile::or_in_use(self.profile, snapshot)?;
        let before = GatewayDestinations::read(snapshot.configuration(), profile)?;
        let mut after = before.clone();
        // The radio shows both destinations of Terminal Mode in the words for the
        // one that is set last.
        if let Some(destination) = &self.repeater_terminal {
            after.set_repeater_terminal(destination);
        }
        if let Some(destination) = &self.reflector_terminal {
            after.set_reflector_terminal(destination);
        }
        if let Some(destination) = &self.direct {
            after.set_direct(destination);
        }
        Ok(Prepared {
            replacements: snapshot.replacements(|memory| after.store(memory))?,
            before,
            after,
        })
    }
}

impl GatewayDestinationRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, GatewayDestinationCommand::Apply(_)) && !explicit_port {
            return Err(CommandError(
                "mcp gateway-destination apply requires an explicit --port before mcp".to_owned(),
            )
            .into());
        }
        Ok(())
    }
}

pub(super) fn run_offline(request: &GatewayDestinationRequest) -> Option<AppResult<()>> {
    match &request.command {
        GatewayDestinationCommand::List(list) => Some(print_list(list)),
        GatewayDestinationCommand::Preview(edit) => Some(preview(edit)),
        GatewayDestinationCommand::Apply(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &GatewayDestinationRequest,
) -> AppResult<()> {
    match &request.command {
        GatewayDestinationCommand::Apply(request) => run_apply(endpoint, baud, request).await,
        GatewayDestinationCommand::List(list) => print_list(list),
        GatewayDestinationCommand::Preview(edit) => preview(edit),
    }
}

async fn run_apply(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ApplyRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::GatewayDestination)?;
    let snapshot = Snapshot::load_for_usb_write(&request.edit.backup)?;
    let prepared = request.edit.prepare(&snapshot)?;
    if prepared.replacements.is_empty() {
        return Err(CommandError(
            "the backup already holds these destinations; nothing was opened".to_owned(),
        )
        .into());
    }
    print_edit(&prepared);
    let plan = PagePlan::pages(
        PlanKind::GatewayDestination,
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
    let profile = profile::or_in_use(request.profile, &snapshot)?;
    let destinations = GatewayDestinations::read(snapshot.configuration(), profile)?;
    for line in list_lines(&destinations) {
        aprintln!("{line}");
    }
    Ok(())
}

fn preview(edit: &EditRequest) -> AppResult<()> {
    let prepared = edit.prepare(&Snapshot::load(&edit.backup)?)?;
    print_edit(&prepared);
    aprintln!(
        "Preview only; mcp gateway-destination apply --apply writes {} pages.",
        prepared.replacements.len()
    );
    Ok(())
}

fn list_lines(destinations: &GatewayDestinations) -> Vec<String> {
    let line = |mode: Mode| {
        format!(
            "{} {}: {}.",
            destinations.profile(),
            mode.label(),
            shown(mode.of(destinations).as_ref())
        )
    };
    Mode::ALL.map(line).to_vec()
}

fn print_edit(prepared: &Prepared) {
    for line in edit_lines(prepared) {
        aprintln!("{line}");
    }
    for replacement in &prepared.replacements {
        aprintln!(
            "Page {:#07X} changes.",
            replacement.page().address().as_u32()
        );
    }
}

/// A line for each destination that changes.
fn edit_lines(prepared: &Prepared) -> Vec<String> {
    let changes = Mode::ALL.map(|mode| {
        let [before, after] = [&prepared.before, &prepared.after].map(|read| mode.of(read));
        (before != after).then(|| {
            format!(
                "{} {}: {} -> {}.",
                prepared.after.profile(),
                mode.label(),
                shown(before.as_ref()),
                shown(after.as_ref())
            )
        })
    });
    changes.into_iter().flatten().collect()
}

/// A destination in the words of the radio's Reflector menu.
fn shown(destination: Option<&GatewayDestination>) -> String {
    destination.map_or_else(|| "unreadable".to_owned(), ToString::to_string)
}

/// The change in the journal: the profile, and its destinations before and
/// after.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let destinations = |read: &GatewayDestinations| -> Value {
        let entries = Mode::ALL.map(|mode| {
            let destination = mode.of(read).as_ref().map(reported);
            (mode.field().to_owned(), json!(destination))
        });
        Value::Object(entries.into_iter().collect())
    };
    let mut description = Map::new();
    let _previous = description.insert(
        "gateway_destination".to_owned(),
        json!({
            "slot": prepared.after.profile().index(),
            "before": destinations(&prepared.before),
            "after": destinations(&prepared.after),
        }),
    );
    description
}

/// A destination in the journal.
fn reported(destination: &GatewayDestination) -> Value {
    match destination {
        GatewayDestination::UseReflector => json!({"kind": "use_reflector"}),
        GatewayDestination::Link(module) => json!({"kind": "link", "module": module.as_str()}),
        GatewayDestination::Unlink => json!({"kind": "unlink"}),
        GatewayDestination::EchoTest => json!({"kind": "echo_test"}),
        GatewayDestination::ReflectorInfo => json!({"kind": "reflector_info"}),
        GatewayDestination::Callsign(callsign) => {
            json!({"kind": "callsign", "callsign": callsign.as_str()})
        }
    }
}
