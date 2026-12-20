//! `mcp text`: texts of a backup, and the command `set`, which changes one text
//! and checks it in a second session ([`super::text_set`]).

use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand};
use cli_console::aprintln;
use kenwood_schema::StringEncoding;
use kenwood_tmd750::memory::{Configuration, TextError, TextMetadata, TextPreview, TextSetting};
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::{Identity, Profile};
use serde::Serialize;

use super::snapshot::Snapshot;
use super::{IdentityEvidence, profile};
use crate::capture::save_report;
use crate::{AppResult, CommandError};

/// Show texts, and set one with a second check in a new session.
///
/// Normally take `mcp settings` for a text, and `mcp channel-names` for the
/// name of a channel. Use `set` here to know that the new text is still there
/// after the radio has left programming mode and entered it again, or to write
/// it over native Bluetooth.
#[derive(Debug, Parser)]
pub(crate) struct TextRequest {
    #[command(subcommand)]
    command: TextCommand,
}

#[derive(Debug, Subcommand)]
enum TextCommand {
    /// List the texts with their greatest length.
    List,
    /// Print a text of a backup.
    Show(Selection),
    /// Show how a new text would change the backup, without a radio.
    Preview(PreviewRequest),
    /// Write a text and check it again in a second session.
    ///
    /// Sets the name of PM1, the first callsign of the DV Gateway in PM Off
    /// (Menu 651), or the name of a memory channel.
    #[command(after_help = super::text_set::HELP)]
    Set(super::text_set::SetRequest),
}

impl TextRequest {
    pub(super) fn validate_endpoint_selection(&self, explicit_port: bool) -> AppResult<()> {
        if let TextCommand::Set(request) = &self.command {
            request.validate_options()?;
            if !explicit_port {
                return Err(Box::new(CommandError(
                    "mcp text set requires an explicit --port before mcp".to_owned(),
                )));
            }
        }
        Ok(())
    }

    /// Work out `set` from a backup that was made over native Bluetooth.
    pub(super) fn prepare_native(
        &self,
    ) -> AppResult<(
        &super::text_set::SetRequest,
        super::text_set::NativePrepared,
    )> {
        match &self.command {
            TextCommand::Set(request) => {
                request.validate_options()?;
                Ok((request, request.prepare_native()?))
            }
            _ => Err(Box::new(CommandError(
                "only mcp text set writes text over native Bluetooth".to_owned(),
            ))),
        }
    }
}

/// Run a command that needs no radio; `None` for `set`.
pub(super) fn run_offline(request: &TextRequest) -> Option<AppResult<()>> {
    match request.command {
        TextCommand::Set(_) => None,
        _ => Some(run(request)),
    }
}

/// Run a command; only `set` uses the port.
pub(super) async fn run_selected(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    request: &TextRequest,
) -> AppResult<()> {
    match &request.command {
        TextCommand::Set(request) => super::text_set::run(endpoint, baud, request).await,
        _ => run(request),
    }
}

#[derive(Debug, Args)]
#[command(next_line_help = true)]
struct Selection {
    /// The `report.json` of a backup.
    #[arg(long, value_name = "REPORT")]
    backup: PathBuf,

    /// Profile, pm-off or pm1 to pm5; needed for a text that each profile holds.
    #[arg(long, value_name = "PROFILE")]
    profile: Option<Profile>,

    /// Name of the text, from `mcp text list`.
    setting: TextSetting,
}

#[derive(Debug, Args)]
struct PreviewRequest {
    #[command(flatten)]
    selection: Selection,

    /// The new text; "" for none.
    text: String,

    /// New JSON file with the bytes that would change.
    #[arg(long, value_name = "NEW_PATCH.json")]
    output: Option<PathBuf>,
}

impl Selection {
    /// Check that a profile is given when each profile has a text of its own,
    /// and only then.
    fn check_profile(&self, metadata: TextMetadata) -> AppResult<()> {
        profile::check(self.setting.key(), metadata.per_profile, self.profile)
    }

    /// What `read` makes of this setting in the memory of `snapshot`.
    fn with<T>(
        &self,
        snapshot: &Snapshot,
        read: impl FnOnce(TextSetting, &Configuration, Option<Profile>) -> Result<T, TextError>,
    ) -> AppResult<T> {
        let metadata = self.setting.metadata()?;
        self.check_profile(metadata)?;
        read(self.setting, snapshot.configuration(), self.profile)
            .map_err(|error| setting_error(self.setting, metadata, Box::new(error)).into())
    }
}

/// Run a command that needs no radio; `set` fails.
fn run(request: &TextRequest) -> AppResult<()> {
    match &request.command {
        TextCommand::List => list(),
        TextCommand::Show(selection) => {
            let snapshot = Snapshot::load(&selection.backup)?;
            let value = selection.with(&snapshot, TextSetting::read)?;
            print_provenance(snapshot.identity());
            aprintln!(
                "{}{}: {}",
                selection.setting,
                profile::place(selection.profile),
                serde_json::to_string(&value)?
            );
            Ok(())
        }
        TextCommand::Preview(request) => preview(request),
        TextCommand::Set(_) => Err(Box::new(CommandError(
            "mcp text set requires its dedicated live workflow".to_owned(),
        ))),
    }
}

fn list() -> AppResult<()> {
    aprintln!(
        "Offline text settings. A text of each profile needs --profile. Limits are encoded bytes, not character counts."
    );
    for setting in TextSetting::all() {
        let metadata = setting.metadata()?;
        let scope = profile::scope(metadata.per_profile);
        let encoding = match metadata.encoding {
            StringEncoding::Utf8 => "UTF-8",
            StringEncoding::MemoryMap => "printable ASCII",
        };
        aprintln!(
            "{setting}: {scope}; maximum {} bytes; {encoding}.",
            metadata.max_bytes
        );
    }
    aprintln!(
        "PM1 name, PM Off MY1 and channel-name setters: mcp text set --help. Menu discovery, preview and updates: mcp menu --help."
    );
    Ok(())
}

fn preview(request: &PreviewRequest) -> AppResult<()> {
    let selection = &request.selection;
    let snapshot = Snapshot::load(&selection.backup)?;
    let preview = selection.with(&snapshot, |setting, memory, profile| {
        setting.preview(memory, profile, &request.text)
    })?;
    let artifact = PreviewArtifact::new(&selection.backup, snapshot.configuration(), &preview)?;
    if let Some(path) = &request.output {
        save_report(path, &artifact)?;
        aprintln!("Offline patch saved: {}.", path.display());
    }
    print_provenance(snapshot.identity());
    aprintln!(
        "{}{}; before: {}; after: {}.",
        preview.setting(),
        profile::place(selection.profile),
        serde_json::to_string(preview.before())?,
        serde_json::to_string(preview.after())?
    );
    aprintln!(
        "Offline preview only: {} page patches. Backup unchanged; nothing applied to a radio.",
        artifact.pages.len()
    );
    Ok(())
}

fn setting_error(
    setting: TextSetting,
    metadata: TextMetadata,
    source: Box<dyn std::error::Error + Send + Sync>,
) -> SettingError {
    SettingError {
        setting,
        field_name: metadata.field_name,
        source,
    }
}

#[derive(Debug)]
struct SettingError {
    setting: TextSetting,
    field_name: &'static str,
    source: Box<dyn std::error::Error + Send + Sync>,
}

impl std::fmt::Display for SettingError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(
            &self
                .source
                .to_string()
                .replace(self.field_name, self.setting.key()),
        )
    }
}

impl std::error::Error for SettingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

fn print_provenance(identity: &Identity) {
    aprintln!(
        "Backup identity: {}; firmware {}; type {}.",
        identity.model,
        identity.firmware,
        identity.radio_type
    );
}

#[derive(Debug, Serialize)]
struct PreviewArtifact {
    format_version: u8,
    operation: &'static str,
    offline_only: bool,
    radio_applied: bool,
    source_backup: PathBuf,
    identity: IdentityEvidence,
    setting: &'static str,
    slot: Option<u8>,
    before: String,
    after: String,
    pages: Vec<PageEvidence>,
}

#[derive(Debug, Serialize)]
struct PageEvidence {
    address: u32,
    length: usize,
    bytes: Vec<ByteEvidence>,
}

#[derive(Debug, Serialize)]
struct ByteEvidence {
    offset: u8,
    mask: u8,
    value: u8,
    before: u8,
    after: u8,
}

impl PreviewArtifact {
    fn new(source: &Path, memory: &Configuration, preview: &TextPreview) -> AppResult<Self> {
        let pages = preview
            .patches()
            .pages()
            .iter()
            .map(|patch| {
                let stored = memory.bytes(patch.page().region())?;
                let bytes = patch
                    .bytes()
                    .iter()
                    .map(|byte| {
                        let before = *stored.get(usize::from(byte.offset())).ok_or_else(|| {
                            CommandError("planned text byte exceeds its page".to_owned())
                        })?;
                        Ok(ByteEvidence {
                            offset: byte.offset(),
                            mask: byte.mask(),
                            value: byte.value(),
                            before,
                            after: (before & !byte.mask()) | byte.value(),
                        })
                    })
                    .collect::<AppResult<Vec<_>>>()?;
                Ok(PageEvidence {
                    address: patch.page().address().as_u32(),
                    length: patch.page().len(),
                    bytes,
                })
            })
            .collect::<AppResult<Vec<_>>>()?;
        Ok(Self {
            format_version: 2,
            operation: "offline_text_preview",
            offline_only: true,
            radio_applied: false,
            source_backup: source.to_owned(),
            identity: IdentityEvidence::from(memory.identity()),
            setting: preview.setting().key(),
            slot: preview.profile().map(Profile::index),
            before: preview.before().to_owned(),
            after: preview.after().to_owned(),
            pages,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::snapshot::tests::{fixture, write_new};
    use super::*;
    use kenwood_tmd750::memory::menu_field;
    use kenwood_tmd750::{Address, FirmwareIdentity, Page, RadioModel, RadioType};

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    fn identity() -> Result<Identity, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Identity {
            model: RadioModel::TmD750,
            firmware: FirmwareIdentity::new("1.02")?,
            radio_type: RadioType::new("K,2,1")?,
        })
    }

    #[test]
    fn parser_retains_text_and_paths_and_rejects_an_unknown_profile() -> TestResult {
        let request = TextRequest::try_parse_from([
            "text",
            "preview",
            "--backup",
            "Capture Case/report.json",
            "--profile",
            "pm5",
            "dstar-message-1",
            "Keep  Spaces",
            "--output",
            "Patch Case.json",
        ])?;
        let TextCommand::Preview(request) = request.command else {
            return Err("expected preview".into());
        };
        assert_eq!(request.text, "Keep  Spaces");
        assert_eq!(
            request.selection.backup,
            PathBuf::from("Capture Case/report.json")
        );
        assert_eq!(request.selection.profile, Some(Profile::Pm5));
        assert_eq!(request.output, Some(PathBuf::from("Patch Case.json")));
        assert!(
            TextRequest::try_parse_from([
                "text",
                "show",
                "--backup",
                "capture.json",
                "--profile",
                "pm6",
                "dstar-message-1",
            ])
            .is_err(),
            "there is no PM6"
        );
        Ok(())
    }

    #[test]
    fn a_text_of_each_profile_needs_a_profile_and_one_of_the_radio_refuses_it() -> TestResult {
        let refusal =
            |selection: &Selection| -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
                let checked = selection.check_profile(selection.setting.metadata()?);
                Ok(checked
                    .err()
                    .map_or_else(String::new, |error| error.to_string()))
            };
        let mut selection = Selection {
            backup: PathBuf::from("capture.json"),
            profile: None,
            setting: TextSetting::DstarMessage1,
        };
        assert_eq!(
            refusal(&selection)?,
            "dstar-message-1 belongs to each profile; add --profile"
        );
        selection.profile = Some(Profile::PmOff);
        assert_eq!(refusal(&selection)?, "");
        selection.setting = TextSetting::PmName1;
        assert_eq!(
            refusal(&selection)?,
            "pm-name-1 holds one value for the whole radio; leave out --profile"
        );
        Ok(())
    }

    #[test]
    fn preview_artifact_records_identity_and_exact_byte_comparison() -> TestResult {
        let page = Page::new(Address::new(323_584)?, 256)?;
        let memory = Configuration::from_pages(identity()?, [(page, vec![0; 256])])?;
        let preview = TextSetting::PmName1.preview(&memory, None, "Portable")?;
        let artifact = PreviewArtifact::new(Path::new("backup.json"), &memory, &preview)?;
        let json = serde_json::to_value(&artifact)?;
        assert_eq!(json.get("format_version"), Some(&serde_json::json!(2)));
        assert_eq!(
            json.get("source_backup"),
            Some(&serde_json::json!("backup.json"))
        );
        assert_eq!(
            json.pointer("/identity/firmware"),
            Some(&serde_json::json!("1.02"))
        );
        assert!(
            json.get("qualification").is_none(),
            "format 2 carries no layout qualification"
        );
        assert_eq!(json.get("offline_only"), Some(&serde_json::json!(true)));
        assert_eq!(json.get("radio_applied"), Some(&serde_json::json!(false)));
        assert_eq!(json.get("setting"), Some(&serde_json::json!("pm-name-1")));
        assert_eq!(artifact.before, "");
        assert_eq!(artifact.after, "Portable");
        let first = artifact.pages.first().ok_or("missing page")?;
        let byte = first.bytes.first().ok_or("missing byte")?;
        assert_eq!(first.address + u32::from(byte.offset), 323_594);
        assert_eq!(
            (byte.mask, byte.value, byte.before, byte.after),
            (255, b'P', 0, b'P')
        );
        assert_eq!(first.bytes.len(), 16);
        assert_eq!(memory.bytes(page.region())?, [0; 256], "nothing is stored");
        Ok(())
    }

    #[test]
    fn schema_error_names_are_replaced_with_stable_setting_keys() -> TestResult {
        let setting = TextSetting::PmName1;
        let metadata = setting.metadata()?;
        let field = menu_field(metadata.field_name).ok_or("missing text field")?;
        let result = field
            .descriptor
            .encode(kenwood_schema::FieldValue::Text("12345678901234567"));
        let Err(error) = result else {
            return Err("oversized text must fail codec validation".into());
        };
        let error = setting_error(setting, metadata, Box::new(error));
        assert!(
            std::error::Error::source(&error).is_some(),
            "typed codec cause must remain inspectable"
        );
        let message = error.to_string();
        assert!(message.contains("pm-name-1"));
        assert!(!message.contains(metadata.field_name));
        assert!(message.contains("17"));
        Ok(())
    }

    fn preview_request(backup: &Path, output: &Path) -> PreviewRequest {
        PreviewRequest {
            selection: Selection {
                backup: backup.to_owned(),
                profile: None,
                setting: TextSetting::PmName1,
            },
            text: "Portable".to_owned(),
            output: Some(output.to_owned()),
        }
    }

    #[test]
    fn a_preview_writes_its_patch_once_and_preserves_the_source() -> TestResult {
        let directory = tempfile::tempdir()?;
        let backup = directory.path().join("source.json");
        let output = directory.path().join("patch.json");
        write_new(&backup, &fixture())?;
        let original = std::fs::read(&backup)?;
        let mut request = preview_request(&backup, &output);
        preview(&request)?;
        let patch_bytes = std::fs::read(&output)?;
        let patch: serde_json::Value = serde_json::from_slice(&patch_bytes)?;
        assert_eq!(patch.get("format_version"), Some(&serde_json::json!(2)));
        assert_eq!(
            patch.pointer("/identity/firmware"),
            Some(&serde_json::json!("1.02"))
        );
        assert_eq!(
            patch.get("before"),
            Some(&serde_json::json!("B".repeat(16)))
        );
        assert_eq!(patch.get("radio_applied"), Some(&serde_json::json!(false)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&output)?.permissions().mode() & 0o777,
                0o600,
                "a patch holds text of the backup and must stay private"
            );
        }

        request.text = "Different".to_owned();
        assert!(
            preview(&request).is_err(),
            "existing patch output must be preserved"
        );
        assert_eq!(std::fs::read(&output)?, patch_bytes);
        assert_eq!(std::fs::read(&backup)?, original);
        Ok(())
    }

    #[test]
    fn invalid_utf8_or_control_source_never_creates_a_preview_artifact() -> TestResult {
        let directory = tempfile::tempdir()?;
        for byte in [0xFF_u8, 0x1B] {
            let mut document = fixture();
            let segments = document
                .pointer_mut("/backup/segments")
                .and_then(serde_json::Value::as_array_mut)
                .ok_or("fixture segments")?;
            let page = segments
                .iter_mut()
                .find(|segment| {
                    segment.get("address").and_then(serde_json::Value::as_u64) == Some(323_584)
                })
                .ok_or("fixture PM-name page")?;
            *page
                .get_mut("data")
                .and_then(serde_json::Value::as_array_mut)
                .and_then(|data| data.get_mut(10))
                .ok_or("fixture PM-name first byte")? = serde_json::json!(byte);
            let backup = directory.path().join(format!("source-{byte}.json"));
            let output = directory.path().join(format!("patch-{byte}.json"));
            write_new(&backup, &document)?;
            let request = preview_request(&backup, &output);
            let result = preview(&request);
            assert!(
                result.is_err(),
                "invalid source byte {byte:#04x} must be rejected"
            );
            assert!(
                !output.exists(),
                "invalid source must not create a patch file"
            );
        }
        Ok(())
    }
}
