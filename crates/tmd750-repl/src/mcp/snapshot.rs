//! Reads the report of a backup.
//!
//! Only a complete backup is accepted: every page is there and in order, the
//! transcripts are complete, and the same radio answered after the session. How
//! it came back, and in how many attempts, is in the report for a person to
//! read and does not count here. A byte that was not read is never returned.

use std::fs::{File, Metadata};
use std::io::Read;
use std::path::Path;

use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::types::{Address, FirmwareIdentity, Page, RadioModel, RadioType, Region};
use kenwood_tmd750::{Configuration, Identity, Profile};
use kenwood_transport::bluetooth::{BluetoothAddress, RfcommChannel};
use serde::Deserialize;

use super::backup::{REPORT_FORMAT, WIFI_FORMAT, WIFI_OPERATION};
use super::{IdentityEvidence, SegmentEvidence};
use crate::capture::Failure;
use crate::{AppResult, CommandError};

mod native;

const MAX_REPORT_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
enum LoadError {
    #[error("backup report {} could not be read: {source}", path.display())]
    Read {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Invalid configuration backup: {stage}: {source}")]
    Decode {
        stage: DecodeStage,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug)]
enum DecodeStage {
    Header,
    Native,
    Usb,
}

impl std::fmt::Display for DecodeStage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Header => "malformed JSON or transport header",
            Self::Native => "native backup is incomplete or malformed",
            Self::Usb => "USB backup is incomplete or malformed",
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum BackupOutcome {
    AwaitingCatVerification,
}

#[derive(Debug, Deserialize)]
struct Transcript {
    complete: bool,
    // The unit type accepts null only and refuses a report without the field.
    #[serde(rename = "error")]
    _error: (),
}

/// The check that the radio answers after programming mode.
#[derive(Debug, Deserialize)]
struct Verification {
    attempts: Vec<Attempt>,
    transcript: Transcript,
    outcome: VerificationOutcome,
}

#[derive(Debug, Deserialize)]
struct Attempt {
    connection: Option<Connection>,
}

#[derive(Debug, Deserialize)]
struct Connection {
    identity: Option<IdentityEvidence>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum VerificationOutcome {
    Matched,
    Failed {
        error: Failure,
    },
    #[serde(other)]
    NotMade,
}

impl Verification {
    /// Fail unless the last answer came from the radio `identity`.
    fn confirm(&self, identity: &IdentityEvidence) -> AppResult<()> {
        if let VerificationOutcome::Failed { error } = &self.outcome {
            return no_answer(error);
        }
        let last = self.attempts.last();
        let answer = last
            .and_then(|attempt| attempt.connection.as_ref())
            .and_then(|connection| connection.identity.as_ref());
        if matches!(self.outcome, VerificationOutcome::Matched)
            && self.transcript.complete
            && answer == Some(identity)
        {
            Ok(())
        } else {
            invalid(NOT_CONFIRMED)
        }
    }
}

/// Why a report is refused whose session was not followed by an answer.
const NOT_CONFIRMED: &str =
    "the report does not show that the same radio answered after the session";

/// Refuse a report in which the check after the session failed with `error`.
fn no_answer<T>(error: &Failure) -> AppResult<T> {
    invalid(&format!("the check after the session failed: {error}"))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Exit {
    Acknowledged,
}

#[derive(Debug, Deserialize)]
struct Backup {
    identity: IdentityEvidence,
    entry_reply: Vec<u8>,
    segments: Vec<SegmentEvidence>,
    #[serde(default)]
    position_memory: Option<Vec<SegmentEvidence>>,
    #[serde(default)]
    access_points: Option<Vec<SegmentEvidence>>,
    #[serde(default)]
    startup_pictures: Option<Vec<SegmentEvidence>>,
    exit: Exit,
    outcome: BackupOutcome,
    complete_configuration: bool,
}

impl Backup {
    /// Fail unless the session read everything and ended, and all of it is in its
    /// `transcript`.
    fn confirm_session(&self, transcript: &Transcript) -> AppResult<()> {
        if self.complete_configuration
            && self.entry_reply == b"0M"
            && matches!(self.exit, Exit::Acknowledged)
            && matches!(self.outcome, BackupOutcome::AwaitingCatVerification)
            && transcript.complete
        {
            Ok(())
        } else {
            invalid("its session or the transcript of it is not complete")
        }
    }

    fn validate_pages(&self) -> AppResult<()> {
        if self.access_points.is_some() {
            return invalid("only mcp wifi reads access point pages");
        }
        if !exact_pages(&regions::menu_regions(), &self.segments) {
            return invalid(
                "configuration pages are missing, duplicated, reordered, or incorrectly sized",
            );
        }
        if let Some(position) = &self.position_memory
            && !exact_pages(&regions::POSITION_MEMORY, position)
        {
            return invalid(
                "position memory pages are missing, duplicated, reordered, or incorrectly sized",
            );
        }
        if let Some(pictures) = &self.startup_pictures
            && !exact_pages(&Profile::ALL.map(regions::startup_picture), pictures)
        {
            return invalid(
                "start-up picture pages are missing, duplicated, reordered, or incorrectly sized",
            );
        }
        Ok(())
    }
}

/// Whether `segments` are the pages of `regions`, in order and complete.
fn exact_pages(regions: &[Region], segments: &[SegmentEvidence]) -> bool {
    let pages: Vec<_> = regions.iter().copied().flat_map(Region::pages).collect();
    pages.len() == segments.len()
        && pages.iter().zip(segments).all(|(page, segment)| {
            page.address().as_u32() == segment.address
                && page.len() == segment.length
                && segment.data.len() == segment.length
        })
}

/// The report of a backup over USB.
#[derive(Debug, Deserialize)]
struct Document {
    transcript: Transcript,
    backup: Backup,
    #[serde(rename = "open_error")]
    _open_error: (),
    #[serde(rename = "close_error")]
    _close_error: (),
    #[serde(rename = "signal_error")]
    _signal_error: (),
    post_exit_verification: Verification,
}

impl Document {
    fn validate(&self) -> AppResult<()> {
        self.backup.confirm_session(&self.transcript)?;
        self.post_exit_verification.confirm(&self.backup.identity)?;
        self.backup.validate_pages()
    }
}

/// A report of one of the two forms.
#[derive(Debug)]
enum SourceDocument {
    Native(Box<native::Document>),
    Usb(Box<Document>),
}

/// The fields that say what a report is, read before the rest.
#[derive(Deserialize)]
struct SourceHeader {
    format_version: u8,
    operation: Option<ReportedOperation>,
    /// A report over USB has no such field.
    transport: Option<ReportedTransport>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReportedTransport {
    NativeBluetooth,
}

/// The name of the operation: a string over USB, in an object over native
/// Bluetooth.
#[derive(Deserialize)]
#[serde(untagged)]
enum ReportedOperation {
    Usb(String),
    Native { kind: String },
}

impl SourceHeader {
    fn validate(&self) -> AppResult<()> {
        let Some(ReportedOperation::Usb(operation) | ReportedOperation::Native { kind: operation }) =
            &self.operation
        else {
            return invalid("the report names no operation");
        };
        if operation != "configuration_backup" {
            return invalid(&format!("the report is one of {operation:?}"));
        }
        if self.format_version != REPORT_FORMAT {
            return invalid(&format!(
                "the report has format {}; only format {REPORT_FORMAT} can be read",
                self.format_version
            ));
        }
        Ok(())
    }
}

impl SourceDocument {
    fn decode(bytes: &[u8]) -> AppResult<Self> {
        let failed = |stage| move |source| LoadError::Decode { stage, source };
        let header: SourceHeader =
            serde_json::from_slice(bytes).map_err(failed(DecodeStage::Header))?;
        header.validate()?;
        Ok(match header.transport {
            Some(ReportedTransport::NativeBluetooth) => {
                Self::Native(serde_json::from_slice(bytes).map_err(failed(DecodeStage::Native))?)
            }
            None => Self::Usb(serde_json::from_slice(bytes).map_err(failed(DecodeStage::Usb))?),
        })
    }

    fn into_snapshot(self) -> AppResult<Snapshot> {
        match self {
            Self::Native(document) => (*document).into_snapshot(),
            Self::Usb(document) => Snapshot::from_document(*document),
        }
    }
}

fn invalid<T>(message: &str) -> AppResult<T> {
    Err(Box::new(CommandError(format!(
        "Invalid configuration backup: {message}"
    ))))
}

fn validate_metadata(metadata: &Metadata) -> AppResult<()> {
    if !metadata.is_file() {
        return invalid("report input must be a regular file");
    }
    if metadata.len() > MAX_REPORT_BYTES {
        return invalid("report exceeds 32 MiB");
    }
    Ok(())
}

fn read_document(reader: impl Read) -> AppResult<SourceDocument> {
    SourceDocument::decode(&read_bytes(reader)?)
}

fn read_bytes(reader: impl Read) -> AppResult<Vec<u8>> {
    let mut bytes = Vec::new();
    let _read = reader.take(MAX_REPORT_BYTES + 1).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len())? > MAX_REPORT_BYTES {
        return invalid("report exceeds 32 MiB");
    }
    Ok(bytes)
}

/// The backup of a report.
#[derive(Debug)]
pub(crate) struct Snapshot {
    configuration: Configuration,
    provenance: Provenance,
}

/// How a backup was made. A write takes a backup that was made the same way.
#[derive(Debug)]
enum Provenance {
    /// Over USB.
    Usb,
    /// Over native Bluetooth.
    NativeBluetooth {
        address: BluetoothAddress,
        channel: RfcommChannel,
    },
}

impl Snapshot {
    /// The radio of the backup.
    pub(crate) const fn identity(&self) -> &Identity {
        self.configuration.identity()
    }

    /// What was read.
    pub(crate) const fn configuration(&self) -> &Configuration {
        &self.configuration
    }

    /// The page writes after which the radio holds what `change` makes of the
    /// backup.
    pub(super) fn replacements<E: std::error::Error + Send + Sync + 'static>(
        &self,
        change: impl FnOnce(&mut Configuration) -> Result<(), E>,
    ) -> AppResult<Vec<PageReplacement>> {
        let mut changed = self.configuration.clone();
        change(&mut changed)?;
        Ok(self.configuration.replacements(&changed)?)
    }

    /// Load the report in `path`, a file of at most 32 MiB.
    pub(crate) fn load(path: &Path) -> AppResult<Self> {
        read_document(Self::open(path)?)?.into_snapshot()
    }

    fn open(path: &Path) -> AppResult<File> {
        let unreadable = |source: std::io::Error| LoadError::Read {
            path: path.to_owned(),
            source,
        };
        validate_metadata(&path.metadata().map_err(unreadable)?)?;
        let file = File::open(path).map_err(unreadable)?;
        validate_metadata(&file.metadata().map_err(unreadable)?)?;
        Ok(file)
    }

    /// Load the USB report that carries plaintext passwords. Check the
    /// four extra pages separately before validating the standard backup.
    pub(super) fn load_wifi(path: &Path) -> AppResult<Self> {
        let bytes = read_bytes(Self::open(path)?)?;
        let invalid_report = |_| CommandError("invalid Wi-Fi backup report".to_owned());
        let header: SourceHeader = serde_json::from_slice(&bytes).map_err(invalid_report)?;
        if header.transport.is_some()
            || header.format_version != WIFI_FORMAT
            || !matches!(header.operation, Some(ReportedOperation::Usb(name)) if name == WIFI_OPERATION)
        {
            return invalid("mcp wifi requires a USB report from mcp backup --access-points");
        }
        let mut document: Document = serde_json::from_slice(&bytes).map_err(invalid_report)?;
        let networks = document.backup.access_points.take().unwrap_or_default();
        if !exact_pages(&[regions::ACCESS_POINT_LIST], &networks)
            || document.backup.position_memory.is_some()
            || document.backup.startup_pictures.is_some()
        {
            return invalid(
                "Wi-Fi backup requires exactly the standard pages and all four access point pages in order",
            );
        }
        document.validate()?;
        document.backup.segments.extend(networks);
        Self::from_backup(document.backup, Provenance::Usb)
    }

    /// Load the backup of a write over USB. Fails if it was made over native
    /// Bluetooth.
    pub(crate) fn load_for_usb_write(path: &Path) -> AppResult<Self> {
        let snapshot = Self::load(path)?;
        match &snapshot.provenance {
            Provenance::Usb => Ok(snapshot),
            Provenance::NativeBluetooth { address, channel } => invalid(&format!(
                "native Bluetooth backup from {address}, RFCOMM channel {} sources offline inspection and native Bluetooth writes; this USB write workflow requires a USB backup",
                channel.get()
            )),
        }
    }

    /// Load the backup of a write over native Bluetooth, with the address of its
    /// radio.
    ///
    /// Fails if it was made over USB, because then it has no address.
    pub(crate) fn load_for_native_write(path: &Path) -> AppResult<(Self, BluetoothAddress)> {
        let snapshot = Self::load(path)?;
        match &snapshot.provenance {
            Provenance::NativeBluetooth { address, .. } => {
                let address = address.clone();
                Ok((snapshot, address))
            }
            Provenance::Usb => invalid(
                "a native Bluetooth write requires a native Bluetooth backup of the same radio; a USB backup does not name its Bluetooth address",
            ),
        }
    }

    fn from_document(document: Document) -> AppResult<Self> {
        document.validate()?;
        Self::from_backup(document.backup, Provenance::Usb)
    }

    fn from_backup(backup: Backup, provenance: Provenance) -> AppResult<Self> {
        let identity = Identity {
            model: RadioModel::try_from(backup.identity.model.as_str())?,
            firmware: FirmwareIdentity::new(&backup.identity.firmware)?,
            radio_type: RadioType::new(&backup.identity.radio_type)?,
        };
        let pages = backup
            .segments
            .into_iter()
            .chain(backup.position_memory.unwrap_or_default())
            .chain(backup.startup_pictures.unwrap_or_default())
            .map(|segment| {
                Ok((
                    Page::new(Address::new(segment.address)?, segment.length)?,
                    segment.data,
                ))
            })
            .collect::<AppResult<Vec<_>>>()?;
        Ok(Self {
            configuration: Configuration::from_pages(identity, pages)?,
            provenance,
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::io::Write as _;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    /// The report of a complete backup over USB, with what the loader reads of
    /// it. `workflow_tests.rs` loads whole reports.
    pub(crate) fn fixture() -> serde_json::Value {
        let identity =
            serde_json::json!({"model":"TM-D750","firmware":"1.02","radio_type":"K,2,1"});
        let locks = Profile::ALL.map(|profile| regions::profile_menu(profile)[0].start());
        let segments: Vec<_> = regions::menu_regions()
            .into_iter()
            .flat_map(Region::pages)
            .map(|page| {
                let address = page.address().as_u32();
                let mut data = vec![0x42; page.len()];
                // A profile begins with the key lock, which is 0 or 1.
                if let Some(lock) = data.first_mut().filter(|_| locks.contains(&address)) {
                    *lock = 1;
                }
                serde_json::json!({"address":address,"length":page.len(),"data":data})
            })
            .collect();
        serde_json::json!({
            "format_version":REPORT_FORMAT,"operation":"configuration_backup",
            "transcript":{"complete":true,"error":null},
            "open_error":null,"close_error":null,"signal_error":null,
            "backup":{"identity":identity,"entry_reply":[48,77],"segments":segments,
                "exit":"acknowledged","outcome":{"status":"awaiting_cat_verification"},"complete_configuration":true},
            "post_exit_verification":{
                "attempts":[{"connection":{"identity":identity}}],
                "transcript":{"complete":true,"error":null},"outcome":{"status":"matched"}
            }
        })
    }

    /// Write `document` to the new file `path`, in one piece.
    pub(crate) fn write_new(path: &Path, document: &serde_json::Value) -> TestResult {
        File::create_new(path)?.write_all(&serde_json::to_vec(document)?)?;
        Ok(())
    }

    /// [`fixture`] with each image address of `patches` holding its byte.
    pub(crate) fn patched_fixture(
        patches: &std::collections::BTreeMap<u32, u8>,
    ) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
        let mut document = fixture();
        let segments = document
            .pointer_mut("/backup/segments")
            .and_then(serde_json::Value::as_array_mut)
            .ok_or("fixture segments")?;
        for segment in segments {
            let address = segment
                .get("address")
                .and_then(serde_json::Value::as_u64)
                .ok_or("segment address")?;
            let data = segment
                .get_mut("data")
                .and_then(serde_json::Value::as_array_mut)
                .ok_or("segment data")?;
            for (offset, byte) in (u32::try_from(address)?..).zip(data.iter_mut()) {
                if let Some(patch) = patches.get(&offset) {
                    *byte = serde_json::Value::from(*patch);
                }
            }
        }
        Ok(document)
    }

    /// `document` with what `change` does to the memory in it.
    pub(crate) fn changed(
        mut document: serde_json::Value,
        change: impl FnOnce(&mut Configuration) -> TestResult,
    ) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
        let mut memory = from_json(&document)?.configuration;
        change(&mut memory)?;
        for part in ["segments", "position_memory", "startup_pictures"] {
            let Some(segments) = document.pointer_mut(&format!("/backup/{part}")) else {
                continue;
            };
            for segment in segments.as_array_mut().ok_or("an array")? {
                let stored: SegmentEvidence = serde_json::from_value(segment.clone())?;
                let page = Page::new(Address::new(stored.address)?, stored.length)?;
                replace(segment, "/data", memory.bytes(page.region())?.into())?;
            }
        }
        Ok(document)
    }

    /// Write `document` as `report.json` in `directory`, with what `change` does
    /// to the memory in it.
    pub(crate) fn changed_backup(
        directory: &Path,
        document: serde_json::Value,
        change: impl FnOnce(&mut Configuration) -> TestResult,
    ) -> Result<std::path::PathBuf, Box<dyn std::error::Error + Send + Sync>> {
        let path = directory.join("report.json");
        write_new(&path, &changed(document, change)?)?;
        Ok(path)
    }

    /// [`fixture`] with the pages of `regions` as its `part`, all bytes 0xFF.
    pub(crate) fn fixture_with(
        part: &str,
        regions: &[Region],
    ) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
        let pages = regions.iter().flat_map(|region| region.pages());
        let segments = pages.map(|page| {
            serde_json::json!({
                "address": page.address().as_u32(), "length": page.len(),
                "data": vec![0xFF; page.len()]
            })
        });
        let mut document = fixture();
        let _none = document
            .pointer_mut("/backup")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("fixture backup")?
            .insert(part.to_owned(), segments.collect());
        Ok(document)
    }

    /// Write [`patched_fixture`] as `report.json` in `directory`.
    pub(crate) fn patched_backup(
        directory: &Path,
        patches: &std::collections::BTreeMap<u32, u8>,
    ) -> Result<std::path::PathBuf, Box<dyn std::error::Error + Send + Sync>> {
        let path = directory.join("report.json");
        write_new(&path, &patched_fixture(patches)?)?;
        Ok(path)
    }

    /// The same as a backup that was made over native Bluetooth, of the radio
    /// with the address 01-23-45-67-89-AB.
    pub(crate) fn patched_native_backup(
        directory: &Path,
        patches: &std::collections::BTreeMap<u32, u8>,
    ) -> Result<std::path::PathBuf, Box<dyn std::error::Error + Send + Sync>> {
        let path = directory.join("report.json");
        let document = native::tests::over_bluetooth(patched_fixture(patches)?)?;
        write_new(&path, &document)?;
        Ok(path)
    }

    pub(in crate::mcp) fn replace(
        document: &mut serde_json::Value,
        pointer: &str,
        value: serde_json::Value,
    ) -> TestResult {
        *document
            .pointer_mut(pointer)
            .ok_or("fixture pointer missing")? = value;
        Ok(())
    }

    fn from_json(document: &serde_json::Value) -> AppResult<Snapshot> {
        read_document(document.to_string().as_bytes())?.into_snapshot()
    }

    #[test]
    fn regular_report_load_preserves_source_bytes() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("report.json");
        let bytes = serde_json::to_vec(&fixture())?;
        std::fs::write(&path, &bytes)?;
        let snapshot = Snapshot::load(&path)?;
        assert_eq!(snapshot.identity().firmware.as_str(), "1.02");
        assert_eq!(
            std::fs::read(&path)?,
            bytes,
            "loading must not modify the source report"
        );
        Ok(())
    }

    #[test]
    fn directory_input_is_rejected_as_non_regular_before_reading() -> TestResult {
        let directory = tempfile::tempdir()?;
        let error = Snapshot::load(directory.path())
            .err()
            .ok_or("directory input was accepted")?;
        assert!(
            error.to_string().contains("regular file"),
            "a directory must fail the file-kind check, not a later read: {error}"
        );
        Ok(())
    }

    #[test]
    fn oversized_sparse_report_is_rejected_from_metadata() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("oversized.json");
        File::create_new(&path)?.set_len(MAX_REPORT_BYTES + 1)?;
        let error = Snapshot::load(&path)
            .err()
            .ok_or("oversized input was accepted")?;
        assert!(
            error.to_string().contains("32 MiB"),
            "oversized metadata must fail before parsing sparse contents: {error}"
        );
        Ok(())
    }

    #[test]
    fn actual_read_rejects_excess_bytes_and_stops_after_one_limit_sentinel() -> TestResult {
        let mut reader = std::io::repeat(b' ').take(MAX_REPORT_BYTES + 2);
        let error = read_document(&mut reader)
            .err()
            .ok_or("oversized read was accepted")?;
        assert!(
            error.to_string().contains("32 MiB"),
            "the actual byte bound must be checked before JSON decoding: {error}"
        );
        assert_eq!(
            reader.limit(),
            1,
            "the bounded read must consume at most the limit plus one byte"
        );
        Ok(())
    }

    #[test]
    fn malformed_and_unreadable_reports_retain_typed_sources() -> TestResult {
        let malformed = SourceDocument::decode(b"{")
            .err()
            .ok_or("malformed JSON accepted")?;
        let source = malformed.source().ok_or("JSON source discarded")?;
        assert!(source.downcast_ref::<serde_json::Error>().is_some());
        let root = tempfile::tempdir()?;
        let missing = Snapshot::load(&root.path().join("missing.json"))
            .err()
            .ok_or("missing report accepted")?;
        let source = missing.source().ok_or("filesystem source discarded")?;
        assert!(
            source
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        );
        Ok(())
    }

    #[test]
    fn valid_report_at_the_exact_read_limit_is_accepted() -> TestResult {
        let bytes = serde_json::to_vec(&fixture())?;
        let padding = MAX_REPORT_BYTES
            .checked_sub(u64::try_from(bytes.len())?)
            .ok_or("fixture unexpectedly exceeds the report limit")?;
        let reader = bytes.as_slice().chain(std::io::repeat(b' ').take(padding));
        let document = read_document(reader)?;
        let _snapshot = document.into_snapshot()?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_a_regular_report_is_accepted() -> TestResult {
        let directory = tempfile::tempdir()?;
        let target = directory.path().join("target.json");
        let link = directory.path().join("link.json");
        std::fs::write(&target, serde_json::to_vec(&fixture())?)?;
        std::os::unix::fs::symlink(&target, &link)?;
        let snapshot = Snapshot::load(&link)?;
        assert_eq!(
            snapshot.identity().radio_type.as_str(),
            "K,2,1",
            "regular-file symlinks must retain the same capture identity"
        );
        Ok(())
    }

    #[test]
    fn a_snapshot_holds_the_bytes_that_the_report_has_and_no_others() -> TestResult {
        let snapshot = Snapshot::from_document(serde_json::from_value(fixture())?)?;
        assert_eq!(snapshot.identity().firmware.as_str(), "1.02");
        let read = snapshot.configuration();
        assert!(read.is_standard(), "the report has every standard page");
        assert_eq!(read.bytes(Region::new(8, 48)?)?, &[0x42; 40]);
        let before = Region::new(0, 1)?;
        assert!(read.bytes(before).is_err(), "byte 0 is in no page");
        Ok(())
    }

    #[test]
    fn missing_duplicate_reordered_and_truncated_pages_are_rejected() -> TestResult {
        for mutation in 0..4 {
            let mut document: Document = serde_json::from_value(fixture())?;
            match mutation {
                0 => {
                    let _removed = document.backup.segments.pop();
                }
                1 => {
                    document
                        .backup
                        .segments
                        .get_mut(1)
                        .ok_or("second page missing")?
                        .address = 8;
                }
                2 => document.backup.segments.swap(0, 1),
                _ => {
                    let _removed = document
                        .backup
                        .segments
                        .first_mut()
                        .ok_or("first page missing")?
                        .data
                        .pop();
                }
            }
            assert!(
                Snapshot::from_document(document).is_err(),
                "invalid page mutation {mutation} must fail"
            );
        }
        Ok(())
    }

    #[test]
    fn a_run_in_which_something_failed_is_no_backup() -> TestResult {
        for (pointer, value) in [
            ("/transcript/complete", serde_json::json!(false)),
            ("/transcript/error", serde_json::json!("disk failure")),
            ("/open_error", serde_json::json!("failed")),
            ("/close_error", serde_json::json!("failed")),
            ("/signal_error", serde_json::json!("failed")),
            ("/backup/entry_reply", serde_json::json!([0])),
            ("/backup/exit", serde_json::json!("not_acknowledged")),
            ("/backup/complete_configuration", serde_json::json!(false)),
            ("/backup/outcome/status", serde_json::json!("cancelled")),
            (
                "/post_exit_verification/transcript/complete",
                serde_json::json!(false),
            ),
            (
                "/post_exit_verification/transcript/error",
                serde_json::json!("disk failure"),
            ),
        ] {
            let mut document = fixture();
            replace(&mut document, pointer, value)?;
            assert!(from_json(&document).is_err(), "accepted with {pointer}");
        }
        Ok(())
    }

    #[test]
    fn an_error_that_the_report_does_not_mention_is_not_taken_as_none() -> TestResult {
        for (parent, field) in [
            ("", "open_error"),
            ("", "close_error"),
            ("", "signal_error"),
            ("/transcript", "error"),
            ("/post_exit_verification/transcript", "error"),
        ] {
            let mut json = fixture();
            let _removed = json
                .pointer_mut(parent)
                .and_then(serde_json::Value::as_object_mut)
                .ok_or("fixture error parent missing")?
                .remove(field);
            assert!(
                serde_json::from_value::<Document>(json).is_err(),
                "missing {parent}/{field} evidence is not a null error"
            );
        }
        Ok(())
    }

    #[test]
    fn a_report_of_another_format_is_named_as_such() -> TestResult {
        for format in [REPORT_FORMAT - 1, REPORT_FORMAT + 1] {
            let mut document = fixture();
            replace(&mut document, "/format_version", serde_json::json!(format))?;
            let error = from_json(&document)
                .err()
                .ok_or("another format was read")?;
            assert!(
                error.to_string().contains(&format!(
                    "the report has format {format}; only format {REPORT_FORMAT} can be read"
                )),
                "{error}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_report_of_another_operation_is_named_as_such() -> TestResult {
        for (operation, expected) in [
            (
                serde_json::json!("settings_update"),
                "the report is one of \"settings_update\"",
            ),
            (
                serde_json::json!({"kind":"fixed_mcp"}),
                "the report is one of \"fixed_mcp\"",
            ),
            (serde_json::Value::Null, "the report names no operation"),
        ] {
            let mut document = fixture();
            replace(&mut document, "/operation", operation)?;
            let error = from_json(&document)
                .err()
                .ok_or("another report was read")?;
            assert!(error.to_string().contains(expected), "{error}");
        }
        Ok(())
    }

    #[test]
    fn the_last_attempt_has_to_name_the_radio_of_the_backup() -> TestResult {
        let place = "/post_exit_verification/attempts";
        let document = fixture();
        let answered = document
            .pointer(place)
            .and_then(|attempts| attempts.get(0))
            .ok_or("fixture attempt missing")?;
        let mut other_radio = answered.clone();
        replace(
            &mut other_radio,
            "/connection/identity/firmware",
            serde_json::json!("1.03"),
        )?;
        let silent = serde_json::json!({"connection":{"identity":null}});
        let not_opened = serde_json::json!({"connection":null});
        for (attempts, accepted) in [
            (vec![answered, &silent], false),
            (vec![&silent, &not_opened, answered], true),
            (vec![answered, &other_radio], false),
            (vec![&not_opened], false),
            (vec![], false),
        ] {
            let mut document = fixture();
            let attempts = serde_json::json!(attempts);
            replace(&mut document, place, attempts.clone())?;
            assert_eq!(from_json(&document).is_ok(), accepted, "{attempts}");
        }
        Ok(())
    }

    #[test]
    fn a_failed_check_after_the_session_is_named_as_the_reason() -> TestResult {
        for (outcome, expected) in [
            (
                serde_json::json!({"status":"failed","stage":"identity",
                    "error":{"message":"ID timed out after 1.5s","causes":[]}}),
                "the check after the session failed: ID timed out after 1.5s",
            ),
            (
                serde_json::json!({"status":"skipped","reason":"cancelled"}),
                NOT_CONFIRMED,
            ),
            (serde_json::json!({"status":"cancelled"}), NOT_CONFIRMED),
        ] {
            let mut document = fixture();
            replace(&mut document, "/post_exit_verification/outcome", outcome)?;
            let error = from_json(&document).err().ok_or("it was accepted")?;
            assert!(error.to_string().contains(expected), "{error}");
        }
        Ok(())
    }
}
