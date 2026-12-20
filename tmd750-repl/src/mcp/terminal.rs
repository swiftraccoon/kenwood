//! `mcp terminal`: what a backup says about Reflector TERM Mode.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use cli_console::aprintln;
use kenwood_tmd750::Profile;
use kenwood_tmd750::memory::{ReflectorTerminalPreflight, TerminalUsbRoute};

use super::snapshot::Snapshot;
use crate::AppResult;

mod compare;
#[cfg(test)]
#[path = "terminal_tests.rs"]
mod tests;

/// Check the settings for Reflector TERM Mode in a backup.
///
/// Reads files only: it neither turns the mode on nor changes a setting.
#[derive(Debug, Parser)]
pub(crate) struct TerminalRequest {
    #[command(subcommand)]
    command: TerminalCommand,
}

#[derive(Debug, Subcommand)]
enum TerminalCommand {
    /// Print the settings of the mode, and what is missing.
    ///
    /// The exit code is 0 also when something is missing.
    Preflight(PreflightRequest),
    /// Compare every byte of two backups and name the settings of the mode.
    ///
    /// Shows what changed when you turned the mode on at the radio. For all other
    /// settings take `mcp settings compare`. Both backups must come from the same
    /// model, firmware and radio type.
    Compare(compare::CompareRequest),
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct PreflightRequest {
    /// The `report.json` of a backup.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,

    /// Profile to check, pm-off or pm1 to pm5.
    #[arg(long, value_name = "PROFILE")]
    profile: Profile,

    /// USB port that is to carry the D-STAR data; Menu 986 selects it.
    #[arg(long, value_enum)]
    interface: UsbInterface,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum UsbInterface {
    /// The port of the main unit.
    MainUsb,
    /// The port of the operation panel.
    PanelUsb,
}

impl From<UsbInterface> for TerminalUsbRoute {
    fn from(interface: UsbInterface) -> Self {
        match interface {
            UsbInterface::MainUsb => Self::MainUnit,
            UsbInterface::PanelUsb => Self::ControlPanel,
        }
    }
}

fn assess(
    request: &PreflightRequest,
    snapshot: &Snapshot,
) -> AppResult<ReflectorTerminalPreflight> {
    assess_snapshot(snapshot, request.profile, request.interface.into())
}

fn assess_snapshot(
    snapshot: &Snapshot,
    profile: Profile,
    route: TerminalUsbRoute,
) -> AppResult<ReflectorTerminalPreflight> {
    let memory = snapshot.configuration();
    Ok(ReflectorTerminalPreflight::read(memory, profile, route)?)
}

/// Run a command. None of them needs the radio.
pub(super) fn run(request: &TerminalRequest) -> AppResult<()> {
    match &request.command {
        TerminalCommand::Preflight(request) => {
            let snapshot = Snapshot::load(&request.backup)?;
            let assessment = assess(request, &snapshot)?;
            for line in describe(&snapshot, &assessment)? {
                aprintln!("{line}");
            }
            Ok(())
        }
        TerminalCommand::Compare(request) => compare::run(request),
    }
}

fn describe(
    snapshot: &Snapshot,
    assessment: &ReflectorTerminalPreflight,
) -> AppResult<Vec<String>> {
    let mut lines = vec![
        "Offline Reflector Terminal preflight. Historical backup only; current radio state is unknown."
            .to_owned(),
        format!(
            "Backup identity: {}; firmware {}; type {}.",
            snapshot.identity().model,
            snapshot.identity().firmware,
            snapshot.identity().radio_type
        ),
        format!(
            "Profile asked for: {}; profile in use in the backup: {}.",
            assessment.profile, assessment.active_profile
        ),
        format!(
            "Requested connection: {}; captured gateway route: {}.",
            assessment.desired_route, assessment.gateway_route
        ),
        format!(
            "Menu 980 USB function: {}; Menu 650 gateway mode: {}; Menu 670 Terminal subtype: {}.",
            assessment.usb_function, assessment.gateway_mode, assessment.terminal_mode
        ),
        format!(
            "Menu 651 selected MY entry: {}; callsign: {}.",
            assessment.selected_my_callsign.index() + 1,
            serde_json::to_string(&assessment.my_callsign)?
        ),
        format!(
            "Menu 671 RPT1: {}; Menu 672 RPT2: {}.",
            serde_json::to_string(&assessment.rpt1)?,
            serde_json::to_string(&assessment.rpt2)?
        ),
        format!(
            "Menu 660 Gateway callsign: {}; Menu 661 Gateway repeater server: {}.",
            serde_json::to_string(&assessment.gateway_callsign)?,
            serde_json::to_string(&assessment.gateway_repeater_server)?
        ),
    ];
    if assessment.findings.is_empty() {
        lines.push("No conflicts found by these offline checks.".to_owned());
    } else {
        for finding in &assessment.findings {
            lines.push(format!("Finding: {finding}"));
        }
    }
    lines.push(
        concat!(
            "Active DV Gateway rejects CAT on its assigned interface. ",
            "Main-unit ID/FV/TY/GW queries were observed on firmware 1.02 ",
            "with Terminal selected and the Gateway routed to panel USB."
        )
        .to_owned(),
    );
    lines.push(
        "No radio endpoints enumerated or opened. No PM recalled, text normalized, patch generated, or settings changed."
            .to_owned(),
    );
    Ok(lines)
}
