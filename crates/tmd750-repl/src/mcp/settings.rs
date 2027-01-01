//! `mcp settings`: what the settings of the radio do and accept, what a backup
//! or a `.d750` file holds, and changes to them.
//!
//! Names, values and limits come from the library's settings table. The plan of
//! a change names every page that it was decided on, the unchanged ones too, so
//! that nothing is written when one of them differs on the radio.

use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_tmd750::Profile;
use kenwood_tmd750::settings::{
    Accepts, Change, Difference, Effect, Menu, MenuAccess, Plan, PlanError, Setting, Settings,
    UnknownSetting, Value as SettingValue,
};
use kenwood_tmd750::transport::{Interface, SerialCandidate};
use kenwood_transport::bluetooth::BluetoothAddress;
use serde_json::{Map, Value, json};

use super::page_apply::{self, Afterwards, PagePlan, PlanKind};
use super::profile::place;
use super::restore::read_d750;
use super::snapshot::Snapshot;
use crate::{AppResult, CommandError, native};

#[cfg(test)]
mod tests;

/// Show, explain, compare and change settings by menu number.
///
/// A setting has the number and the name of its menu, such as 921 or Beep
/// Volume, and its values are the words that the radio shows. `show`,
/// `compare` and `preview` read a backup or a `.d750` file and need no radio.
#[derive(Debug, Parser)]
pub(crate) struct SettingsRequest {
    #[command(subcommand)]
    command: SettingsCommand,
}

#[derive(Debug, Subcommand)]
enum SettingsCommand {
    /// List the settings with the values that each accepts.
    List {
        /// A menu number or words of a name, to list only what matches; words
        /// that no name holds are looked up in the explanations.
        words: Vec<String>,
    },
    /// Explain a setting: what it does, what it accepts, its factory value.
    Describe {
        /// A menu number, a name, or words of a name, such as 921 or beep vol.
        #[arg(required = true)]
        words: Vec<String>,
    },
    /// Print the values in a backup or a `.d750` file.
    Show(ShowRequest),
    /// List the settings that differ between two backups or `.d750` files, or
    /// between one and a new radio.
    ///
    /// Memory channels and lists are not compared.
    Compare(CompareRequest),
    /// Show what changes would do, without a radio.
    Preview(ChangeSelection),
    /// Change settings of the radio.
    ///
    /// On macOS also over Bluetooth, with `--bluetooth` in front of `mcp` instead
    /// of `--port` and a backup that was made over Bluetooth.
    #[command(after_help = super::WRITE_HELP)]
    Apply(ApplyRequest),
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct ShowRequest {
    /// The `report.json` of a backup, or a `.d750` file.
    #[arg(long, value_name = "FILE")]
    backup: PathBuf,
    /// Profile to read, pm-off or pm1 to pm5 [default: the one in use].
    #[arg(long, value_name = "PROFILE")]
    profile: Option<Profile>,
    /// Menu numbers or names to print; put a name with spaces in quotes. Without
    /// one, every setting is printed.
    settings: Vec<String>,
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct CompareRequest {
    /// The `report.json` of a backup or a `.d750` file, with the earlier values
    /// [default: those of a new radio].
    #[arg(long, value_name = "FILE")]
    before: Option<PathBuf>,
    /// The same, with the later values.
    #[arg(long, value_name = "FILE")]
    after: PathBuf,
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct ChangeSelection {
    /// The `report.json` of a new backup; `preview` also reads older ones and
    /// `.d750` files.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Profile to change, pm-off or pm1 to pm5 [default: the one in use].
    #[arg(long, value_name = "PROFILE")]
    profile: Option<Profile>,
    /// Accept values with which the radio can transmit without PTT or call for
    /// help.
    #[arg(long)]
    allow_transmit: bool,
    /// Accept values with which the port in use can stop taking commands, such as
    /// Terminal Mode or Mass Storage.
    #[arg(long)]
    allow_disconnect: bool,
    /// Accept an address of a host list of which the operation panel can run a
    /// part as a command.
    #[arg(long)]
    allow_shell_commands: bool,
    /// A setting with its new value, such as 921=3 or "Beep Volume=Level 3";
    /// several are written together.
    #[arg(required = true, value_name = "SETTING=VALUE")]
    changes: Vec<String>,
}

/// Arguments of `mcp settings apply`.
#[derive(Debug, Args)]
pub(super) struct ApplyRequest {
    #[command(flatten)]
    selection: ChangeSelection,
    /// Confirm that the radio is to be written; required.
    #[arg(long, required = true)]
    apply: bool,
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIR")]
    output: Option<PathBuf>,
}

impl SettingsRequest {
    /// Check for `apply` that `--port` is there and that the changes name settings
    /// and values that exist.
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if let SettingsCommand::Apply(request) = &self.command {
            let _changes = request.selection.changes()?;
            if !explicit_port {
                return Err(CommandError(
                    "mcp settings apply requires an explicit --port before mcp".to_owned(),
                )
                .into());
            }
        }
        Ok(())
    }

    /// `apply` over native Bluetooth, worked out from its backup; `None` for the
    /// commands that need no radio.
    pub(super) fn native_write(&self) -> Option<AppResult<NativeWrite<'_>>> {
        let SettingsCommand::Apply(request) = &self.command else {
            return None;
        };
        Some(native::require_macos().and_then(|()| NativeWrite::prepare(request)))
    }

    /// What a command prints that needs no radio; `None` for `apply`.
    fn lines(&self) -> Option<AppResult<Vec<String>>> {
        Some(match &self.command {
            SettingsCommand::List { words } => list(&words.join(" ")),
            SettingsCommand::Describe { words } => describe(&words.join(" ")),
            SettingsCommand::Show(request) => request.lines(),
            SettingsCommand::Compare(request) => request.lines(),
            SettingsCommand::Preview(selection) => selection.preview(),
            SettingsCommand::Apply(_) => return None,
        })
    }
}

pub(super) fn run_offline(request: &SettingsRequest) -> Option<AppResult<()>> {
    request.lines().map(|lines| {
        print(&lines?);
        Ok(())
    })
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &SettingsRequest,
) -> AppResult<()> {
    match &request.command {
        SettingsCommand::Apply(request) => run_apply(endpoint, baud, request).await,
        _ => run_offline(request).unwrap_or(Ok(())),
    }
}

async fn run_apply(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &ApplyRequest,
) -> AppResult<()> {
    page_apply::admit_usb(endpoint, baud, PlanKind::Settings)?;
    let selection = &request.selection;
    let changes = selection.changes()?;
    let snapshot = Snapshot::load_for_usb_write(&selection.backup)?;
    let write = Write::new(
        snapshot,
        &changes,
        endpoint.interface(),
        selection.allow_disconnect,
    )?;
    page_apply::run_usb(
        endpoint,
        baud,
        &write.pages(),
        request.output.as_deref(),
        &selection.backup,
    )
    .await
}

/// Changes that are worked out from their backup and ready to be written.
#[derive(Debug)]
struct Write {
    snapshot: Snapshot,
    settings: Settings,
    plan: Plan,
    afterwards: Afterwards,
}

impl Write {
    /// Work out `changes` for a computer at the port `interface`, and print them.
    ///
    /// Fails when one is refused, and when the backup holds all of them already.
    fn new(
        snapshot: Snapshot,
        changes: &[Change],
        interface: Option<Interface>,
        allow_disconnect: bool,
    ) -> AppResult<Self> {
        let settings = Settings::new(snapshot.configuration().clone())?;
        let plan = plan(&settings, changes)?;
        let afterwards = afterwards(&settings, &plan, interface, allow_disconnect)?;
        print(&planned_changes(&settings, changes, &plan));
        if plan.replacements().is_empty() {
            return Err(CommandError(
                "the backup already holds these values; nothing was opened".to_owned(),
            )
            .into());
        }
        Ok(Self {
            snapshot,
            settings,
            plan,
            afterwards,
        })
    }

    /// The pages to write, and unchanged the others that the plan was decided on.
    fn pages(&self) -> PagePlan<'_> {
        PagePlan::pages(
            PlanKind::Settings,
            self.snapshot.identity(),
            self.plan.guarded_replacements(),
            description(&self.settings, &self.plan),
        )
        .with_afterwards(self.afterwards)
    }
}

/// `mcp settings apply` over native Bluetooth, for the radio of its backup.
#[derive(Debug)]
pub(crate) struct NativeWrite<'a> {
    request: &'a ApplyRequest,
    write: Write,
    address: BluetoothAddress,
}

impl<'a> NativeWrite<'a> {
    /// Work out the changes of `request` from its backup. One that was made over
    /// USB is refused, because it does not name the address of its radio.
    fn prepare(request: &'a ApplyRequest) -> AppResult<Self> {
        let selection = &request.selection;
        let changes = selection.changes()?;
        let (snapshot, address) = Snapshot::load_for_native_write(&selection.backup)?;
        let write = Write::new(
            snapshot,
            &changes,
            Some(Interface::Bluetooth),
            selection.allow_disconnect,
        )?;
        Ok(Self {
            request,
            write,
            address,
        })
    }

    /// Write the changes, unless `endpoint` is another radio than that of the
    /// backup.
    pub(crate) async fn run(&self, endpoint: &native::Endpoint) -> AppResult<()> {
        page_apply::run_native(
            endpoint,
            &self.address,
            &self.write.pages(),
            self.request.output.as_deref(),
            &self.request.selection.backup,
        )
        .await
    }
}

fn print(lines: &[String]) {
    for line in lines {
        aprintln!("{line}");
    }
}

/// One line for each setting of the menu with the number `text`, or else for
/// each that [`Setting::matching`] finds, and for every setting when `text` is
/// empty.
fn list(text: &str) -> AppResult<Vec<String>> {
    let mut settings: Vec<Setting> = if text.trim().is_empty() {
        Setting::ALL.to_vec()
    } else if Menu::new(text).is_ok() {
        Vec::new()
    } else {
        Setting::matching(text).collect()
    };
    if settings.is_empty() {
        settings = named(text)?;
    }
    Ok(settings
        .into_iter()
        .map(|setting| {
            format!(
                "{}: {setting}; accepts {}.",
                setting.name(),
                setting.accepts()
            )
        })
        .collect())
}

/// A few sentences about each setting that `text` names.
fn describe(text: &str) -> AppResult<Vec<String>> {
    Ok(named(text)?.into_iter().flat_map(about).collect())
}

fn about(setting: Setting) -> Vec<String> {
    let mut lines = vec![format!("{setting}.")];
    if let Some(menu) = setting.menu() {
        lines.push(format!(
            "At the radio under {}, {}.",
            menu.section(),
            menu.group()
        ));
    }
    lines.push(setting.description().to_owned());
    lines.push(format!("Accepts {}.", setting.accepts()));
    for effect in [Effect::Transmits, Effect::Disconnects] {
        let words = words_with(setting, effect);
        if !words.is_empty() {
            lines.push(format!("With {} {}.", words.join(" or "), refused(effect)));
        }
    }
    if effect_of(setting, ";") == Some(Effect::RunsShellCommands) {
        lines.push(format!(
            "With other signs than letters, digits and -._~:/?=%+@, {}.",
            refused(Effect::RunsShellCommands)
        ));
    }
    lines.extend(in_a_new_radio(setting));
    lines.push(if setting.is_per_profile() {
        "Each profile holds a value of its own.".to_owned()
    } else {
        "One value for the whole radio, whichever profile is in use.".to_owned()
    });
    lines.push(format!("Name for commands: {}.", setting.name()));
    lines
}

/// What a new radio holds, for each profile where they differ. `None` for a
/// setting whose description names the value of each market.
fn in_a_new_radio(setting: Setting) -> Option<String> {
    let default = setting.factory_default()?;
    let mut others = Vec::new();
    for profile in Profile::ALL {
        let value = setting.factory_default_in(profile)?;
        if value != default {
            others.push(format!("{value} in {profile}"));
        }
    }
    Some(if !others.is_empty() {
        format!("A new radio holds {default}, {}.", others.join(", "))
    } else if default.is_empty() {
        "Empty in a new radio.".to_owned()
    } else {
        format!("A new radio holds {default}.")
    })
}

/// The words that `setting` accepts and that have this effect.
fn words_with(setting: Setting, effect: Effect) -> Vec<&'static str> {
    let words = match setting.accepts() {
        Accepts::Switch => vec!["On", "Off"],
        Accepts::Choice(choices) => choices.iter().collect(),
        _ => Vec::new(),
    };
    words
        .into_iter()
        .filter(|word| effect_of(setting, word) == Some(effect))
        .collect()
}

/// What the radio does with the value `text` of `setting` that has to be
/// allowed.
fn effect_of(setting: Setting, text: &str) -> Option<Effect> {
    setting.to(text).ok()?.effect()
}

/// The setting that `text` names, or every one that it may stand for: those of
/// a menu number, or those that [`Setting::matching`] finds.
fn named(text: &str) -> AppResult<Vec<Setting>> {
    match text.parse() {
        Ok(setting) => Ok(vec![setting]),
        Err(unknown) if unknown.candidates().is_empty() => Err(unnamed(text, &unknown).into()),
        Err(unknown) => Ok(unknown.candidates().to_vec()),
    }
}

/// Why `text` names no single setting, and where else to go.
fn unnamed(text: &str, unknown: &UnknownSetting) -> CommandError {
    let Some(menu) = unknown
        .menu()
        .filter(|menu| menu.settings().next().is_none())
    else {
        return CommandError(format!("{text:?}: {unknown}"));
    };
    CommandError(match (command_of(menu), menu.access()) {
        (Some(command), _) => format!("{menu} is not a setting; use {command}"),
        (None, MenuAccess::RadioOnly) => format!("{menu} can only be used at the radio"),
        (None, _) => {
            format!("{menu} is not a setting, and this program has no command for it")
        }
    })
}

/// The command of this program for a menu that holds no settings.
fn command_of(menu: Menu) -> Option<&'static str> {
    Some(match menu.number() {
        "100" => "mcp vfo",
        "102" => "mode a nfm",
        "140" | "620" | "621" => "mcp channels preview",
        "163" | "164" => "mcp dtmf",
        "200" => "mcp channels",
        "201" => "mcp group-names",
        "204" => "mcp call-channel",
        "210" | "230" => "mcp repeater",
        "220" => "mcp callsign-list",
        "600" => "mcp dstar-history",
        "711" => "mcp wifi",
        "800" => "mcp card-backup",
        "802" => "mcp export repeater-list",
        "803" => "mcp export callsign-list",
        "804" => "mcp export hotspot-list",
        "810" => "mcp restore",
        "992" => "identity",
        _ => return None,
    })
}

/// The settings that a backup report or a `.d750` file holds.
fn load(path: &Path) -> AppResult<Settings> {
    let is_d750 = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("d750"));
    let configuration = if is_d750 {
        read_d750(path)?
    } else {
        Snapshot::load(path)?.configuration().clone()
    };
    Settings::new(configuration)
        .map_err(|error| CommandError(format!("{}: {error}", path.display())).into())
}

impl ShowRequest {
    fn lines(&self) -> AppResult<Vec<String>> {
        let settings = load(&self.backup)?;
        let mut wanted = Vec::new();
        for text in &self.settings {
            wanted.extend(named(text)?);
        }
        if self.settings.is_empty() {
            wanted.extend(Setting::ALL);
        }
        let profile = self.profile.unwrap_or_else(|| settings.active_profile());
        let mut lines = vec![source(&settings)];
        if profile != settings.active_profile() {
            lines.push(format!("Values of {profile}:"));
        }
        for setting in wanted {
            let value = settings.get_in(setting, profile);
            lines.push(format!("{setting}: {}.", shown(setting, &value)));
        }
        Ok(lines)
    }
}

impl CompareRequest {
    fn lines(&self) -> AppResult<Vec<String>> {
        let after = load(&self.after)?;
        let (differences, same) = if let Some(before) = &self.before {
            let differences = load(before)?.differences(&after);
            (differences, "Every setting holds the same value in both.")
        } else {
            let differences = after.differences_from_defaults();
            (differences, "Every setting holds the value of a new radio.")
        };
        let mut lines: Vec<String> = differences.iter().map(changed).collect();
        lines.push(match differences.len() {
            0 => same.to_owned(),
            1 => "1 value differs.".to_owned(),
            count => format!("{count} values differ."),
        });
        Ok(lines)
    }
}

impl ChangeSelection {
    /// The changes as they were typed, before any file is read.
    ///
    /// `--profile` binds every setting that each profile holds, and is refused
    /// when there is none.
    fn changes(&self) -> AppResult<Vec<Change>> {
        let mut changes = Vec::new();
        for text in &self.changes {
            let (name, value) = text.split_once('=').ok_or_else(|| {
                CommandError(format!(
                    "{text:?} is not SETTING=VALUE; quote a name or value with spaces"
                ))
            })?;
            let setting: Setting = name.parse().map_err(|unknown| unnamed(name, &unknown))?;
            let mut change = setting.to(value)?;
            if self.allow_transmit {
                change = change.allow_transmit();
            }
            if self.allow_disconnect {
                change = change.allow_disconnect();
            }
            if self.allow_shell_commands {
                change = change.allow_shell_commands();
            }
            if let Some(profile) = self.profile.filter(|_| setting.is_per_profile()) {
                change = change.in_profile(profile);
            }
            changes.push(change);
        }
        if self.profile.is_some() && changes.iter().all(|change| change.profile().is_none()) {
            return Err(CommandError(
                "--profile applies to settings that each profile holds; these hold one value for the whole radio"
                    .to_owned(),
            )
            .into());
        }
        Ok(changes)
    }

    fn preview(&self) -> AppResult<Vec<String>> {
        let changes = self.changes()?;
        let settings = load(&self.backup)?;
        let plan = plan(&settings, &changes)?;
        let mut lines = planned_changes(&settings, &changes, &plan);
        let pages: Vec<String> = plan
            .replacements()
            .iter()
            .map(|replacement| format!("{:#07X}", replacement.page().address().as_u32()))
            .collect();
        lines.push(if pages.is_empty() {
            "The backup already holds these values; apply would write nothing.".to_owned()
        } else {
            format!(
                "Preview only; mcp settings apply --apply writes pages {}.",
                pages.join(", ")
            )
        });
        Ok(lines)
    }
}

fn plan(settings: &Settings, changes: &[Change]) -> AppResult<Plan> {
    settings
        .plan(changes.to_vec())
        .map_err(|error| CommandError(refusal(&error)).into())
}

/// How the radio is after `plan`, for a computer at the port `interface`.
///
/// Unless `allow_disconnect` is set, a plan that ends commands at this port is
/// refused. [`Settings::plan`] does not know the port, and lets DV Data Mode
/// and KISS mode pass.
fn afterwards(
    settings: &Settings,
    plan: &Plan,
    interface: Option<Interface>,
    allow_disconnect: bool,
) -> AppResult<Afterwards> {
    if let Some(setting) = interface.and_then(|port| taken_by(settings, plan, port)) {
        if allow_disconnect {
            return Ok(Afterwards::PortTaken(setting));
        }
        return Err(CommandError(refusal(&PlanError::NotAllowed {
            setting,
            value: plan.after().get(setting),
            effect: Effect::Disconnects,
        }))
        .into());
    }
    let mode = plan.after().dv_gateway_mode();
    Ok(if mode == settings.dv_gateway_mode() {
        Afterwards::SameMode
    } else {
        Afterwards::Mode(mode)
    })
}

/// The setting with which the radio takes no commands at `interface` after
/// `plan`, when it takes them there before.
fn taken_by(settings: &Settings, plan: &Plan, interface: Interface) -> Option<Setting> {
    plan.after()
        .port_taken_by(interface)
        .filter(|_| settings.port_taken_by(interface).is_none())
}

/// Why the changes are refused, naming what accepts them here.
fn refusal(error: &PlanError) -> String {
    match error {
        PlanError::NotAllowed {
            setting,
            value,
            effect,
        } => format!(
            "{setting}: with {} {}",
            shown(*setting, value),
            refused(*effect)
        ),
        PlanError::Recall {
            profile,
            setting,
            value,
            effect,
        } => format!(
            "{profile} sets {setting} to {}: then {}",
            shown(*setting, value),
            refused(*effect)
        ),
        other => other.to_string(),
    }
}

/// What happens with a value.
const fn consequence(effect: Effect) -> &'static str {
    match effect {
        Effect::Transmits => "the radio may transmit by itself or call for help",
        Effect::Disconnects => "the port in use can stop taking commands",
        Effect::RunsShellCommands => "the operation panel can run a part of the text as a command",
    }
}

/// What happens with a value, and how to set it all the same.
fn refused(effect: Effect) -> String {
    let option = match effect {
        Effect::Transmits => "--allow-transmit",
        Effect::Disconnects => "--allow-disconnect",
        Effect::RunsShellCommands => "--allow-shell-commands",
    };
    format!("{}; {option} accepts that", consequence(effect))
}

/// Values from the backup and the plan, printed before any radio I/O.
fn planned_changes(settings: &Settings, changes: &[Change], plan: &Plan) -> Vec<String> {
    let mut lines = vec![source(settings)];
    lines.extend(
        plan.changed()
            .iter()
            .map(|difference| format!("Planned change to {}", changed(difference))),
    );
    for change in changes {
        let setting = change.setting();
        let profile = change
            .profile()
            .unwrap_or_else(|| settings.active_profile());
        let value = settings.get_in(setting, profile);
        if value == plan.after().get_in(setting, profile) {
            let place = place(change.profile());
            lines.push(format!(
                "The backup already holds {setting}{place} at {}.",
                shown(setting, &value)
            ));
        } else if let Some(effect) = change.effect()
            && effect != Effect::Disconnects
        {
            lines.push(format!(
                "With {setting} at {} {}.",
                shown(setting, change.value()),
                consequence(effect)
            ));
        }
    }
    // Whether a port is lost depends on more than one change.
    for (interface, place) in [
        (Interface::MainUnitUsb, "at the USB port of the main unit"),
        (
            Interface::PanelUsb,
            "at the USB port of the operation panel",
        ),
        (Interface::Bluetooth, "over Bluetooth"),
    ] {
        if let Some(setting) = taken_by(settings, plan, interface) {
            lines.push(format!(
                "With {setting} at {} the radio takes no commands {place}.",
                plan.after().get(setting)
            ));
        }
    }
    lines
}

/// The radio and the profile that a backup or file was taken with.
pub(super) fn source(settings: &Settings) -> String {
    format!(
        "{}; profile in use: {}.",
        settings.identity(),
        settings.active_profile()
    )
}

/// The setting, its profile and its values before and after.
pub(super) fn changed(difference: &Difference) -> String {
    let setting = difference.setting();
    format!(
        "{setting}{}: from {} to {}.",
        place(difference.profile()),
        shown(setting, difference.before()),
        shown(setting, difference.after())
    )
}

/// The setting, its profile, the value that it keeps and the one that it does
/// not get.
pub(super) fn kept(difference: &Difference) -> String {
    let setting = difference.setting();
    format!(
        "{setting}{} at {}, not {}.",
        place(difference.profile()),
        shown(setting, difference.before()),
        shown(setting, difference.after())
    )
}

/// A value inside a sentence: free text stands in quotation marks, which also
/// shows an empty one.
fn shown(setting: Setting, value: &SettingValue) -> String {
    if matches!(setting.accepts(), Accepts::Text(_)) {
        format!("{:?}", value.as_str())
    } else {
        value.to_string()
    }
}

/// The changes in the journal.
fn description(settings: &Settings, plan: &Plan) -> Map<String, Value> {
    Map::from_iter([("settings".to_owned(), recorded(settings, plan.changed()))])
}

/// What differs from `settings`, in a journal: each setting with its text
/// before and after, and in `slot` the number of the profile, or `null` for a
/// value of the whole radio.
pub(super) fn recorded(settings: &Settings, differences: &[Difference]) -> Value {
    let recorded = differences.iter().map(|difference| {
        let setting = difference.setting();
        let slot = setting.is_per_profile().then(|| {
            let profile = difference
                .profile()
                .unwrap_or_else(|| settings.active_profile());
            profile.index()
        });
        json!({
            "setting": setting.name(),
            "slot": slot,
            "before": difference.before().as_str(),
            "after": difference.after().as_str(),
        })
    });
    recorded.collect()
}
