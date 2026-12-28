//! `mcp vfo`: what the VFO of a profile holds.
//!
//! Band A has four VFO bands and band B six, each with a frequency and its
//! limits of its own. One of them is selected.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::Profile;
use kenwood_tmd750::memory::vfo::{StepSegment, VfoBand, VfoMemory};
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::types::{Band, Frequency, OperatingMode, StoredChannel, TuningMode};
use serde_json::{Map, Value, json};

use super::page_apply::{self, PagePlan, PlanKind};
use super::profile;
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError};

#[cfg(test)]
pub(super) mod tests;

/// List and change the VFO frequencies and band limits.
///
/// Each profile has a VFO of its own. Band A has four VFO bands and band B six,
/// and each holds a frequency and the limits within which the control tunes. To
/// change the frequency of the profile in use, `freq` at the prompt is quicker.
#[derive(Debug, Parser)]
pub(crate) struct VfoRequest {
    #[command(subcommand)]
    command: VfoCommand,
}

#[derive(Debug, Subcommand)]
enum VfoCommand {
    /// Print what a backup holds: what each band uses, and the frequencies, limits
    /// and steps of the VFO.
    List(ListRequest),
    /// Show the VFO before and after the change, without a radio.
    Preview(EditRequest),
    /// Change the VFO of the radio.
    #[command(after_help = super::WRITE_HELP)]
    Set(SetRequest),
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
    /// The `report.json` of a backup; `set` needs a new one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Profile to change, pm-off or pm1 to pm5 [default: the one in use].
    #[arg(long, value_name = "PROFILE")]
    profile: Option<Profile>,
    /// Tune the VFO of band a or b, as if the frequency were entered at the radio:
    /// selects the VFO band, rounds to its step, takes the step and the mode of the
    /// frequency range on band b, and, when Auto Repeater Offset is on, sets the
    /// shift of the TM-D750A.
    #[arg(long, num_args = 2, value_names = ["BAND", "MHZ"], conflicts_with = "limits")]
    tune: Option<Vec<String>>,
    /// Also put the band in VFO mode. Without this, a band on a memory channel, a
    /// CALL channel or a repeater stays there.
    #[arg(long, requires = "tune")]
    vfo_mode: bool,
    /// Set the limits of a VFO band in whole MHz; they must include the frequency
    /// that it holds. The VFO bands are a118, a144, a220, a430, b118, b144, b-vhf,
    /// b200-300, b430 and b-uhf.
    #[arg(long, num_args = 3, value_names = ["VFO_BAND", "LOWER", "UPPER"])]
    limits: Option<Vec<String>>,
}

/// Arguments of `mcp vfo set`.
#[derive(Debug, Args)]
pub(super) struct SetRequest {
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

/// A VFO band as it is spelled on the command line and in the journal.
const fn label(band: VfoBand) -> &'static str {
    match band {
        VfoBand::A118 => "a118",
        VfoBand::A144 => "a144",
        VfoBand::A220 => "a220",
        VfoBand::A430 => "a430",
        VfoBand::B118 => "b118",
        VfoBand::B144 => "b144",
        VfoBand::BVhf => "b-vhf",
        VfoBand::B200And300 => "b200-300",
        VfoBand::B430 => "b430",
        VfoBand::BUhf => "b-uhf",
    }
}

const fn band_label(band: Band) -> &'static str {
    match band {
        Band::A => "a",
        Band::B => "b",
    }
}

/// A tuning mode in the journal.
const fn tuning_label(mode: TuningMode) -> &'static str {
    match mode {
        TuningMode::Vfo => "vfo",
        TuningMode::Memory => "memory",
        TuningMode::Call => "call",
        TuningMode::DStarRepeater => "dr",
    }
}

fn parse_band(text: &str) -> AppResult<Band> {
    match text {
        "a" | "A" => Ok(Band::A),
        "b" | "B" => Ok(Band::B),
        other => Err(CommandError(format!("band must be a or b, not {other:?}")).into()),
    }
}

fn parse_vfo_band(text: &str) -> AppResult<VfoBand> {
    VfoBand::ALL
        .into_iter()
        .find(|band| label(*band) == text)
        .ok_or_else(|| {
            CommandError(format!(
                "VFO band must be one of {}, not {text:?}",
                VfoBand::ALL.map(label).join(", ")
            ))
            .into()
        })
}

fn parse_mhz(text: &str) -> AppResult<u16> {
    text.parse()
        .map_err(|_| CommandError(format!("{text:?} is not a whole number of megahertz")).into())
}

/// What changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    /// The frequency of a band's VFO, which is then in this VFO band.
    Tune(Band, VfoBand),
    /// The limits of a VFO band.
    Limits(VfoBand),
}

/// A change, worked out from a backup.
struct Prepared {
    before: VfoMemory,
    after: VfoMemory,
    change: Change,
    replacements: Vec<PageReplacement>,
}

impl EditRequest {
    /// Work out the change.
    fn prepare(&self, snapshot: &Snapshot) -> AppResult<Prepared> {
        let profile = profile::or_in_use(self.profile, snapshot)?;
        let before = VfoMemory::read(snapshot.configuration(), profile)?;
        let mut after = before.clone();
        let change = match (self.tune.as_deref(), self.limits.as_deref()) {
            (Some([band, mhz]), None) => {
                let band = parse_band(band)?;
                let frequency = Frequency::from_mhz_str(mhz)?;
                let tuned = after.tune_frequency(band, frequency)?;
                if self.vfo_mode {
                    after.switch_to_vfo(band);
                }
                Change::Tune(band, tuned.vfo_band)
            }
            (None, Some([name, lower, upper])) => {
                let band = parse_vfo_band(name)?;
                after.set_limits(band, parse_mhz(lower)?, parse_mhz(upper)?)?;
                Change::Limits(band)
            }
            _ => {
                return Err(CommandError(
                    "give --tune BAND MHZ or --limits VFO_BAND LOWER UPPER".to_owned(),
                )
                .into());
            }
        };
        Ok(Prepared {
            replacements: snapshot.replacements(|memory| after.store(memory))?,
            before,
            after,
            change,
        })
    }
}

impl VfoRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if matches!(self.command, VfoCommand::Set(_)) && !explicit_port {
            return Err(CommandError(
                "mcp vfo set requires an explicit --port before mcp".to_owned(),
            )
            .into());
        }
        Ok(())
    }
}

pub(super) fn run_offline(request: &VfoRequest) -> Option<AppResult<()>> {
    match &request.command {
        VfoCommand::List(list) => Some(print_list(list)),
        VfoCommand::Preview(edit) => Some(preview(edit)),
        VfoCommand::Set(_) => None,
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &VfoRequest,
) -> AppResult<()> {
    match &request.command {
        VfoCommand::Set(request) => run_set(endpoint, baud, request).await,
        VfoCommand::List(list) => print_list(list),
        VfoCommand::Preview(edit) => preview(edit),
    }
}

async fn run_set(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &SetRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::Vfo)?;
    let snapshot = Snapshot::load_for_usb_write(&request.edit.backup)?;
    let prepared = request.edit.prepare(&snapshot)?;
    print_edit(&prepared);
    if prepared.replacements.is_empty() {
        return Err(CommandError(
            "the backup already holds this VFO memory; nothing was opened".to_owned(),
        )
        .into());
    }
    let plan = PagePlan::pages(
        PlanKind::Vfo,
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
    let memory = VfoMemory::read(snapshot.configuration(), profile)?;
    for line in list_lines(&memory) {
        aprintln!("{line}");
    }
    Ok(())
}

/// What a band uses: its VFO, or its channel or repeater and then its VFO.
fn band_line(memory: &VfoMemory, band: Band) -> String {
    let show = |record: &StoredChannel| format!("{} {}", record.receive_frequency, record.mode);
    let vfo = format!(
        "{}, VFO band {}.",
        show(memory.vfo(band)),
        memory.selected(band)
    );
    let start = format!("{} band {band}:", memory.profile());
    let used = show(memory.in_use(band));
    match (memory.tuning_mode(band), memory.memory_channel(band)) {
        (TuningMode::Vfo, _) => format!("{start} {vfo}"),
        (TuningMode::Memory, Some(channel)) => {
            format!("{start} Memory {channel}, {used}. VFO: {vfo}")
        }
        (mode, _) => format!("{start} {mode}, {used}. VFO: {vfo}"),
    }
}

/// What each band uses, every VFO band, Auto Repeater Offset, and the steps and
/// modes of band B, which depend on the frequency range.
fn list_lines(memory: &VfoMemory) -> Vec<String> {
    let mut lines = vec![band_line(memory, Band::A), band_line(memory, Band::B)];
    for stored in memory.bands() {
        let limits = stored.limits();
        lines.push(format!(
            "  {}: {} {}, limits {} to {} MHz.",
            stored.band(),
            stored.record().receive_frequency,
            stored.record().mode,
            limits.lower_mhz(),
            limits.upper_mhz()
        ));
    }
    lines.push(format!(
        "Auto Repeater Offset: {}.",
        if memory.auto_repeater_offset() {
            "on"
        } else {
            "off"
        }
    ));
    let mut listed = Vec::new();
    let mut steps = Vec::new();
    for segment in StepSegment::ALL {
        let (lower, end) = segment.range_mhz();
        if listed.contains(&(lower, end)) {
            continue;
        }
        listed.push((lower, end));
        let step = memory
            .segment_step(segment)
            .map_or_else(|| "no step".to_owned(), |step| step.to_string());
        let mode = memory.segment_mode(segment).map_or_else(
            || "no mode".to_owned(),
            |mode| OperatingMode::from(mode).to_string(),
        );
        steps.push(format!("{lower}-{end} MHz {step} {mode}"));
    }
    lines.push(format!("Band B steps and modes: {}.", steps.join(", ")));
    lines
}

fn preview(edit: &EditRequest) -> AppResult<()> {
    let prepared = edit.prepare(&Snapshot::load(&edit.backup)?)?;
    print_edit(&prepared);
    aprintln!(
        "Preview only; mcp vfo set --apply writes {} pages.",
        prepared.replacements.len()
    );
    Ok(())
}

fn print_edit(prepared: &Prepared) {
    let profile = prepared.after.profile();
    let show = |record: &StoredChannel| {
        record.cat_record().map_or_else(
            |_| record.receive_frequency.to_string(),
            |cat| cat.to_string(),
        )
    };
    match prepared.change {
        Change::Tune(band, vfo_band) => {
            aprintln!(
                "{profile} VFO of band {band}: {} -> {} in VFO band {vfo_band}.",
                show(prepared.before.vfo(band)),
                show(prepared.after.vfo(band))
            );
            if let Some(notice) = mode_notice(prepared, band) {
                aprintln!("{notice}");
            }
        }
        Change::Limits(band) => {
            let [before, after] = [&prepared.before, &prepared.after].map(|memory| {
                let limits = memory.band(band).limits();
                format!("{} to {} MHz", limits.lower_mhz(), limits.upper_mhz())
            });
            aprintln!("{profile} limits of VFO band {band}: {before} -> {after}.");
        }
    }
    for replacement in &prepared.replacements {
        aprintln!(
            "Page {:#07X} changes.",
            replacement.page().address().as_u32()
        );
    }
}

/// What to know about the mode of a band whose VFO was tuned, unless it was in
/// VFO mode before.
fn mode_notice(prepared: &Prepared, band: Band) -> Option<String> {
    let before = prepared.before.tuning_mode(band);
    if before == TuningMode::Vfo {
        return None;
    }
    Some(if prepared.after.tuning_mode(band) == TuningMode::Vfo {
        format!("Band {band} changes from {before} to VFO mode.")
    } else {
        format!(
            "Band {band} is in {before} mode and uses the new frequency in VFO mode only. \
             --vfo-mode puts it there."
        )
    })
}

/// The change in the journal: the profile and the values before and after.
fn description(prepared: &Prepared) -> Map<String, Value> {
    let change = match prepared.change {
        Change::Tune(band, vfo_band) => json!({
            "tune": {
                "band": band_label(band),
                "vfo_band": label(vfo_band),
                "before_hz": prepared.before.vfo(band).receive_frequency.as_hz(),
                "after_hz": prepared.after.vfo(band).receive_frequency.as_hz(),
                "before_tuning_mode": tuning_label(prepared.before.tuning_mode(band)),
                "after_tuning_mode": tuning_label(prepared.after.tuning_mode(band)),
            }
        }),
        Change::Limits(band) => {
            let pair = |memory: &VfoMemory| {
                let limits = memory.band(band).limits();
                json!([limits.lower_mhz(), limits.upper_mhz()])
            };
            json!({
                "limits": {
                    "vfo_band": label(band),
                    "before_mhz": pair(&prepared.before),
                    "after_mhz": pair(&prepared.after),
                }
            })
        }
    };
    let mut description = Map::new();
    let _previous = description.insert(
        "vfo".to_owned(),
        json!({"slot": prepared.after.profile().index(), "change": change}),
    );
    description
}
