//! `mcp menu`: values as the memory of the radio holds them, by the key of
//! their field in the library's registry.

use std::io::Write;
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_schema::{CodecSpec, DecodedFieldValue, Endian, FieldCodec, StringEncoding};
use kenwood_tmd750::memory::{
    MCP_D750_MENU_FIELDS, MenuField, MenuWritePolicy, PatchPlanner, menu_field,
};
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::{
    MenuAssignment, MenuUpdatePlan, Profile, RadioModel, Region, ScopedMenuField,
};
use kenwood_transport::bluetooth::BluetoothAddress;
use serde::Serialize;

use super::snapshot::Snapshot;
use super::{IdentityEvidence, profile};
use crate::capture::save_report;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// Read and write stored values by the key of their memory field.
///
/// Normally take `mcp settings`: it knows the words that the radio shows and
/// checks what a value does. This command takes the numbers in memory. Use it
/// for JSON, and to write over native Bluetooth.
#[derive(Debug, Parser)]
pub(crate) struct MenuRequest {
    #[command(subcommand)]
    command: MenuCommand,
}

#[derive(Debug, Subcommand)]
enum MenuCommand {
    /// List the fields, how each is stored and whether `apply` writes it.
    ///
    /// `apply` writes the fields with the policy ordinary.
    List {
        /// Only the fields of this group: radio, gps, aprs, dv, ipnet or pm.
        #[arg(long)]
        group: Option<String>,
    },
    /// Print a field as JSON, with the meaning of its numbers.
    Describe {
        /// Key of the field, from `mcp menu list`.
        field: String,
    },
    /// Print the stored value of a field in a backup.
    Show(Selection),
    /// Show which bytes a change would write, without a radio.
    Preview(PreviewRequest),
    /// Change fields of the radio.
    ///
    /// Also works over native Bluetooth, with `--bluetooth` in front of `mcp`
    /// instead of `--port` and a backup that was made over Bluetooth.
    #[command(after_help = super::WRITE_HELP)]
    Apply(ApplyRequest),
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct Selection {
    /// The `report.json` of a backup; `apply` needs a new one.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,
    /// Profile, pm-off or pm1 to pm5; needed for a field that each profile holds.
    #[arg(long, value_name = "PROFILE")]
    profile: Option<Profile>,
    /// Key of the field, from `mcp menu list`.
    field: String,
}

#[derive(Debug, Args)]
struct PreviewRequest {
    #[command(flatten)]
    selection: Selection,
    /// The new value: the stored number, such as 3 or 0x1F, a label from
    /// `describe`, on or off, or a text.
    #[arg(allow_hyphen_values = true)]
    value: String,
    /// New JSON file with the bytes that would change.
    #[arg(long, value_name = "NEW_JSON")]
    output: Option<PathBuf>,
}

/// Arguments of `mcp menu apply`.
#[derive(Debug, Args)]
pub(super) struct ApplyRequest {
    #[command(flatten)]
    selection: Selection,
    /// Confirm that the radio is to be written; required.
    #[arg(long, required = true)]
    apply: bool,
    /// The new value: the stored number, such as 3 or 0x1F, a label from
    /// `describe`, on or off, or a text.
    #[arg(allow_hyphen_values = true)]
    value: String,
    /// Another field with its value, written in the same session; repeatable.
    /// `--profile` is for all fields that each profile holds.
    #[arg(
        long,
        num_args = 2,
        value_names = ["FIELD", "VALUE"],
        action = clap::ArgAction::Append,
        allow_hyphen_values = true
    )]
    and: Vec<String>,
    /// New directory for the report and the transcripts [default: a new one below
    /// ./captures].
    #[arg(long, value_name = "NEW_DIR")]
    output: Option<PathBuf>,
}

impl MenuRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if let MenuCommand::Apply(request) = &self.command {
            request.validate_options()?;
            if !explicit_port {
                return Err(CommandError(
                    "mcp menu apply requires an explicit --port before mcp".to_owned(),
                )
                .into());
            }
        }
        Ok(())
    }

    /// Work out `apply` from a backup that was made over native Bluetooth, and
    /// return the address of its radio.
    pub(super) fn prepare_native(
        &self,
    ) -> AppResult<(&ApplyRequest, MenuUpdatePlan, BluetoothAddress)> {
        match &self.command {
            MenuCommand::Apply(request) => {
                request.validate_options()?;
                let (plan, address) = request.prepare_native()?;
                Ok((request, plan, address))
            }
            _ => Err(CommandError(
                "only mcp menu apply writes settings over native Bluetooth".to_owned(),
            )
            .into()),
        }
    }
}

impl ApplyRequest {
    pub(super) fn source_backup(&self) -> &Path {
        &self.selection.backup
    }

    pub(super) fn output(&self) -> Option<&Path> {
        self.output.as_deref()
    }

    pub(super) fn validate_options(&self) -> AppResult<()> {
        self.assignments().map(|_assignments| ())
    }

    /// The first field and value, then those of each `--and`.
    ///
    /// `--profile` is for every field that each profile holds, and is refused when
    /// there is none.
    fn assignments(&self) -> AppResult<Vec<MenuAssignment>> {
        if !self.apply {
            return Err(CommandError("mcp menu apply requires explicit --apply".to_owned()).into());
        }
        let pairs = std::iter::once((self.selection.field.as_str(), self.value.as_str())).chain(
            self.and
                .as_chunks::<2>()
                .0
                .iter()
                .map(|[field, value]| (field.as_str(), value.as_str())),
        );
        let mut assignments = Vec::new();
        let mut per_profile = false;
        for (field, value) in pairs {
            let profile = match menu_field(field) {
                Some(registered) if registered.descriptor.is_per_profile() => {
                    per_profile = true;
                    profile::check(registered.descriptor.name, true, self.selection.profile)?;
                    self.selection.profile
                }
                _ => None,
            };
            assignments.push(MenuAssignment::new(field, profile, value)?);
        }
        if !per_profile {
            profile::check("every field of this run", false, self.selection.profile)?;
        }
        Ok(assignments)
    }

    /// Work out the new pages from a backup that was made over USB.
    ///
    /// Fails without `--apply`, for a field or value that does not exist, and for a
    /// field that is given twice.
    pub(super) fn prepare(&self) -> AppResult<MenuUpdatePlan> {
        let assignments = self.assignments()?;
        Self::plan(
            &Snapshot::load_for_usb_write(self.source_backup())?,
            assignments,
        )
    }

    /// Work out the new pages from a backup that was made over native Bluetooth,
    /// and return the address of its radio.
    pub(super) fn prepare_native(&self) -> AppResult<(MenuUpdatePlan, BluetoothAddress)> {
        let assignments = self.assignments()?;
        let (snapshot, address) = Snapshot::load_for_native_write(self.source_backup())?;
        Ok((Self::plan(&snapshot, assignments)?, address))
    }

    fn plan(snapshot: &Snapshot, assignments: Vec<MenuAssignment>) -> AppResult<MenuUpdatePlan> {
        Ok(MenuUpdatePlan::new(snapshot.configuration(), assignments)?)
    }
}

pub(super) fn run_offline(request: &MenuRequest) -> Option<AppResult<()>> {
    match request.command {
        MenuCommand::Apply(_) => None,
        _ => Some(run(request)),
    }
}

pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &MenuRequest,
) -> AppResult<()> {
    match &request.command {
        MenuCommand::Apply(request) => super::menu_apply::run(endpoint, baud, request).await,
        _ => run(request),
    }
}

fn run(request: &MenuRequest) -> AppResult<()> {
    match &request.command {
        MenuCommand::List { group } => list(group.as_deref()),
        MenuCommand::Describe { field } => describe(field, &mut std::io::stdout().lock()),
        MenuCommand::Show(selection) => {
            let (snapshot, selected) = selection.load()?;
            let field = selected.field();
            let value = snapshot
                .configuration()
                .field(&field.descriptor, selected.profile())?;
            print_source(&snapshot);
            aprintln!(
                "{}{}; policy {}; stored value {}.",
                field.descriptor.name,
                profile::place(selection.profile),
                policy_label(field.write_policy()),
                serde_json::to_string(&Value::from(&value))?
            );
            Ok(())
        }
        MenuCommand::Preview(request) => preview(request),
        MenuCommand::Apply(_) => Err(CommandError(
            "mcp menu apply requires its dedicated live workflow".to_owned(),
        )
        .into()),
    }
}

/// Write the JSON of a field to `writer`, without time stamps and line breaks,
/// because programs read it.
fn describe(field: &str, writer: &mut impl Write) -> AppResult<()> {
    serde_json::to_writer_pretty(&mut *writer, &Description::new(resolve(field)?))?;
    Ok(writeln!(writer)?)
}

fn resolve(name: &str) -> AppResult<&'static MenuField> {
    menu_field(name)
        .ok_or_else(|| CommandError("unknown menu field; use mcp menu list".to_owned()).into())
}

impl Selection {
    fn load(&self) -> AppResult<(Snapshot, ScopedMenuField<'static>)> {
        let field = resolve(&self.field)?;
        let descriptor = &field.descriptor;
        profile::check(descriptor.name, descriptor.is_per_profile(), self.profile)?;
        let selection = ScopedMenuField::new(field, self.profile)?;
        let snapshot = Snapshot::load(&self.backup)?;
        validate_layout(&snapshot)?;
        Ok((snapshot, selection))
    }
}

fn validate_layout(snapshot: &Snapshot) -> AppResult<()> {
    if snapshot.identity().model != RadioModel::TmD750 {
        return Err(
            CommandError("menu interpretation requires a TM-D750 backup".to_owned()).into(),
        );
    }
    if snapshot.configuration().bytes(Region::new(10, 11)?)? != [0] {
        return Err(CommandError(
            "menu interpretation requires captured memory-format byte zero".to_owned(),
        )
        .into());
    }
    Ok(())
}

fn list(group: Option<&str>) -> AppResult<()> {
    let fields: Vec<_> = MCP_D750_MENU_FIELDS
        .iter()
        .filter(|field| group.is_none_or(|group| field.menu.eq_ignore_ascii_case(group)))
        .collect();
    if fields.is_empty() {
        return Err(CommandError(
            "unknown menu group; use radio, gps, aprs, dv, ipnet, or pm".to_owned(),
        )
        .into());
    }
    for field in fields {
        let description = Description::new(field);
        aprintln!(
            "{}: {}; {}; policy {}.",
            description.field,
            profile::scope(field.descriptor.is_per_profile()),
            description.storage,
            description.write_policy
        );
    }
    aprintln!(
        "A field of each profile needs --profile. Values are stored representations, not display units. The policy shown is what apply accepts; apply also checks the identity and the whole-page guards."
    );
    Ok(())
}

#[derive(Debug, Serialize)]
struct Description {
    field: &'static str,
    group: &'static str,
    scope: &'static str,
    storage: String,
    choices: Vec<Choice>,
    allowed_values: &'static [u64],
    write_policy: &'static str,
    interpretation: &'static str,
}

#[derive(Debug, Serialize)]
struct Choice {
    raw: u64,
    label: Option<&'static str>,
}

impl Description {
    fn new(field: &MenuField) -> Self {
        Self {
            field: field.descriptor.name,
            group: field.menu,
            scope: profile::rule(field.descriptor.is_per_profile()),
            storage: storage_description(field.descriptor.codec),
            choices: field
                .options
                .iter()
                .map(|option| Choice {
                    raw: option.raw,
                    label: option.label,
                })
                .collect(),
            allowed_values: field.allowed_values,
            write_policy: policy_label(field.write_policy()),
            interpretation: "Raw stored values, not display units. Supplemental ordinary-value domains also apply.",
        }
    }
}

fn storage_description(codec: FieldCodec) -> String {
    match codec.spec() {
        CodecSpec::Byte { min, max } => format!("unsigned byte; stored range {min}..={max}"),
        CodecSpec::Bool => "boolean byte; true/false, on/off, yes/no, 1/0".to_owned(),
        CodecSpec::BitBool { mask } => {
            format!("boolean bit; mask 0x{mask:02X}; true/false, on/off, yes/no, 1/0")
        }
        CodecSpec::BitField {
            mask,
            shift,
            min,
            max,
        } => format!("unsigned bits; mask 0x{mask:02X}, shift {shift}; stored range {min}..={max}"),
        CodecSpec::FixedString {
            len,
            encoding,
            padding,
        } => {
            let encoding = match encoding {
                StringEncoding::Utf8 => "UTF-8",
                StringEncoding::MemoryMap => "printable ASCII",
            };
            format!("exact {encoding} text; maximum {len} encoded bytes; padding 0x{padding:02X}")
        }
        CodecSpec::Unsigned {
            width,
            endian,
            min,
            max,
        } => format!(
            "unsigned {width}-byte {}; stored range {min}..={max}",
            endian_label(endian)
        ),
        CodecSpec::Signed {
            width,
            endian,
            min,
            max,
        } => format!(
            "signed {width}-byte {}; stored range {min}..={max}",
            endian_label(endian)
        ),
        CodecSpec::Bytes { len } => format!("binary; {len} bytes; no scalar preview/apply"),
    }
}

const fn endian_label(endian: Endian) -> &'static str {
    match endian {
        Endian::Little => "little-endian",
        Endian::Big => "big-endian",
    }
}

const fn policy_label(policy: MenuWritePolicy) -> &'static str {
    match policy {
        MenuWritePolicy::Ordinary => "ordinary",
        MenuWritePolicy::UnresolvedDomain => {
            "unresolved_domain; not applicable to ordinary updates"
        }
        MenuWritePolicy::OperatingMode => "lifecycle_required; not applicable to ordinary updates",
        MenuWritePolicy::Binary => "binary; not applicable to ordinary updates",
        _ => "unsupported_policy; not applicable to ordinary updates",
    }
}

fn print_source(snapshot: &Snapshot) {
    aprintln!(
        "Captured identity: {} firmware {}, type {}; decoded with the format-zero layout from this backup, not from the radio.",
        snapshot.identity().model,
        snapshot.identity().firmware,
        snapshot.identity().radio_type
    );
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub(super) enum Value {
    Unsigned(u64),
    Signed(i64),
    Bool(bool),
    Text(String),
    Bytes(Vec<u8>),
}

impl From<&DecodedFieldValue> for Value {
    fn from(value: &DecodedFieldValue) -> Self {
        match value {
            DecodedFieldValue::Unsigned(value) => Self::Unsigned(*value),
            DecodedFieldValue::Signed(value) => Self::Signed(*value),
            DecodedFieldValue::Bool(value) => Self::Bool(*value),
            DecodedFieldValue::Text(value) => Self::Text(value.clone()),
            DecodedFieldValue::Bytes(value) => Self::Bytes(value.clone()),
        }
    }
}

#[derive(Debug, Serialize)]
struct Preview {
    format_version: u8,
    operation: &'static str,
    offline_only: bool,
    radio_applied: bool,
    source_backup: PathBuf,
    identity: IdentityEvidence,
    field: &'static str,
    slot: Option<u8>,
    write_policy: &'static str,
    before: Value,
    after: Value,
    changed_bytes: usize,
    pages: Vec<PagePreview>,
}

#[derive(Debug, Serialize)]
struct PagePreview {
    address: u32,
    length: usize,
    bytes: Vec<BytePreview>,
}

#[derive(Debug, Serialize)]
struct BytePreview {
    offset: u8,
    mask: u8,
    before: u8,
    after: u8,
}

impl PreviewRequest {
    fn prepare(&self) -> AppResult<Preview> {
        let (snapshot, selection) = self.selection.load()?;
        let memory = snapshot.configuration();
        let field = selection.field();
        let before = memory.field(&field.descriptor, selection.profile())?;
        let desired = field.parse_value(&self.value)?;
        if field.write_policy() == MenuWritePolicy::Ordinary {
            field.validate_ordinary_value(desired.as_field_value())?;
        }
        let mut planner = PatchPlanner::new();
        let _planned = planner.set_menu(field, selection.profile(), desired.as_field_value())?;
        let patches = planner.finish()?;
        let mut changed_bytes = 0;
        let mut pages = Vec::new();
        for patch in patches.pages() {
            let captured = memory.bytes(patch.page().region())?;
            let mut bytes = Vec::new();
            for byte in patch.bytes() {
                let before = *captured
                    .get(usize::from(byte.offset()))
                    .ok_or("preview byte exceeds its canonical page")?;
                let after = (before & !byte.mask()) | byte.value();
                changed_bytes += usize::from(before != after);
                bytes.push(BytePreview {
                    offset: byte.offset(),
                    mask: byte.mask(),
                    before,
                    after,
                });
            }
            pages.push(PagePreview {
                address: patch.page().address().as_u32(),
                length: patch.page().len(),
                bytes,
            });
        }
        Ok(Preview {
            format_version: 1,
            operation: "offline_menu_preview",
            offline_only: true,
            radio_applied: false,
            source_backup: self.selection.backup.clone(),
            identity: IdentityEvidence::from(snapshot.identity()),
            field: field.descriptor.name,
            slot: selection.profile().map(Profile::index),
            write_policy: policy_label(field.write_policy()),
            before: Value::from(&before),
            after: Value::from(&desired),
            changed_bytes,
            pages,
        })
    }
}

fn preview(request: &PreviewRequest) -> AppResult<()> {
    let prepared = request.prepare()?;
    if let Some(path) = &request.output {
        save_report(path, &prepared)?;
        aprintln!("Offline menu preview saved: {}.", path.display());
    }
    aprintln!(
        "{}; policy {}; before {}; after {}; {} changed bytes.",
        prepared.field,
        prepared.write_policy,
        serde_json::to_string(&prepared.before)?,
        serde_json::to_string(&prepared.after)?,
        prepared.changed_bytes
    );
    aprintln!(
        "Offline preview only. Backup unchanged; nothing applied to a radio. Use mcp menu apply --apply to write this value."
    );
    Ok(())
}
