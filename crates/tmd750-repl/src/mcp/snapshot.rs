//! Reads the report of a backup.
//!
//! Only a complete backup is accepted: every page is there and in order, the
//! transcripts are complete, and the radio answered after the session. A byte
//! that was not read is never returned.

use std::fs::{File, Metadata};
use std::io::Read;
use std::path::Path;

use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::radio::programming::PageReplacement;
use kenwood_tmd750::transport::SerialCandidate;
use kenwood_tmd750::transport::reenumeration::{Reenumeration, select_pinned};
use kenwood_tmd750::types::{Address, FirmwareIdentity, Page, RadioModel, RadioType, Region};
use kenwood_tmd750::{Configuration, Identity, Profile};
use kenwood_transport::bluetooth::{BluetoothAddress, RfcommChannel};
use serde::Deserialize;

use super::backup::{REPORT_FORMAT, WIFI_FORMAT, WIFI_OPERATION};
use super::reconnect::MAXIMUM_OPEN_ATTEMPTS;
use super::{IdentityEvidence, SegmentEvidence};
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
enum Operation {
    Succeeded,
    Failed { error: FailureEvidence },
}

impl Operation {
    const fn succeeded(&self) -> bool {
        matches!(self, Self::Succeeded)
    }

    fn failed(&self) -> bool {
        matches!(self, Self::Failed { error } if error.present())
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum MatchedOutcome {
    Matched,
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

impl Transcript {
    const fn succeeded(&self) -> bool {
        self.complete
    }
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Endpoint {
    path: String,
    usb_vendor_id: Option<u16>,
    usb_product_id: Option<u16>,
}

impl Endpoint {
    fn candidate(&self) -> SerialCandidate {
        SerialCandidate {
            path: self.path.clone(),
            vid: self.usb_vendor_id,
            pid: self.usb_product_id,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    endpoint: Endpoint,
    open: Operation,
    #[serde(deserialize_with = "required_nullable")]
    identity: Option<IdentityEvidence>,
    #[serde(deserialize_with = "required_nullable")]
    close: Option<Operation>,
}

/// A field that can be null but must be there.
fn required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}

impl Attempt {
    /// Whether the port was opened and closed.
    fn completed(&self) -> bool {
        self.open.succeeded() && self.close.as_ref().is_some_and(Operation::succeeded)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Enumeration {
    elapsed_milliseconds: u64,
    candidates: Vec<Endpoint>,
}

/// The port `original` in the last of the recorded lists, where its path can be
/// another one than before.
///
/// `None` unless the lists fit: the port is missing in each but the last, and
/// the times do not decrease.
fn found_port(
    enumerations: &[Enumeration],
    original: &Endpoint,
    previous_elapsed: &mut u64,
) -> Option<SerialCandidate> {
    let last = enumerations.len().checked_sub(1)?;
    let original = original.candidate();
    let mut found = None;
    for (index, enumeration) in enumerations.iter().enumerate() {
        if enumeration.elapsed_milliseconds < *previous_elapsed {
            return None;
        }
        *previous_elapsed = enumeration.elapsed_milliseconds;
        let candidates: Vec<_> = enumeration
            .candidates
            .iter()
            .map(Endpoint::candidate)
            .collect();
        match (index == last, select_pinned(&original, &candidates)) {
            (true, Reenumeration::Ready(port)) => found = Some(port),
            (false, Reenumeration::Absent | Reenumeration::Ambiguous { .. }) => {}
            _ => return None,
        }
    }
    found
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum IdentityAssurance {
    EndpointAndCatTupleOnly,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RetryAdmission {
    /// `ID` had no answer. Older reports have this word, because nothing else was
    /// tried again then.
    SilentIdentityTimeout,
    NotReady,
    Terminal,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RetryFailureStage {
    Open,
    Identity,
    Close,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FailureEvidence {
    message: String,
    causes: Vec<String>,
}

impl FailureEvidence {
    fn present(&self) -> bool {
        !self.message.is_empty() && self.causes.iter().all(|cause| !cause.is_empty())
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum AttemptOutcome {
    Matched,
    Failed {
        stage: RetryFailureStage,
        error: FailureEvidence,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VerificationAttempt {
    enumerations: Vec<Enumeration>,
    connection: Attempt,
    outcome: AttemptOutcome,
    retry_admission: RetryAdmission,
}

impl VerificationAttempt {
    /// Whether it failed because the radio was not ready, and its record fits.
    fn was_not_ready(&self) -> bool {
        let AttemptOutcome::Failed { stage, error } = &self.outcome else {
            return false;
        };
        let connection = &self.connection;
        let no_identity = connection.identity.is_none();
        let fits = match (&self.retry_admission, stage) {
            (RetryAdmission::SilentIdentityTimeout, RetryFailureStage::Identity) => {
                connection.completed() && no_identity
            }
            (RetryAdmission::NotReady, RetryFailureStage::Open) => {
                connection.open.failed() && connection.close.is_none() && no_identity
            }
            (RetryAdmission::NotReady, RetryFailureStage::Identity) => {
                connection.open.succeeded() && connection.close.is_some() && no_identity
            }
            (RetryAdmission::NotReady, RetryFailureStage::Close) => {
                connection.open.succeeded()
                    && connection.close.as_ref().is_some_and(Operation::failed)
            }
            _ => false,
        };
        fits && error.present()
    }

    fn matched(&self, identity: &IdentityEvidence) -> bool {
        matches!(self.outcome, AttemptOutcome::Matched)
            && matches!(self.retry_admission, RetryAdmission::Terminal)
            && self.connection.completed()
            && self.connection.identity.as_ref() == Some(identity)
    }
}

/// The check after programming mode.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Verification {
    identity_assurance: IdentityAssurance,
    settle_milliseconds: u64,
    readiness_budget_milliseconds: u64,
    retry_interval_milliseconds: u64,
    exchange_timeout_milliseconds: u64,
    attempt_allowance_milliseconds: u64,
    maximum_open_attempts: u64,
    elapsed_milliseconds: u64,
    attempts: Vec<VerificationAttempt>,
    transcript: Transcript,
    outcome: MatchedOutcome,
}

impl Verification {
    fn validates(&self, endpoint: &Endpoint, identity: &IdentityEvidence) -> bool {
        let Some((last, preceding)) = self.attempts.split_last() else {
            return false;
        };
        if !matches!(
            self.identity_assurance,
            IdentityAssurance::EndpointAndCatTupleOnly
        ) || self.settle_milliseconds == 0
            || self.readiness_budget_milliseconds == 0
            || self.retry_interval_milliseconds == 0
            || self.exchange_timeout_milliseconds == 0
            || u128::from(self.attempt_allowance_milliseconds)
                < u128::from(self.exchange_timeout_milliseconds) * 6
                    + super::CLOSE_TIMEOUT.as_millis()
            || self.attempt_allowance_milliseconds > self.readiness_budget_milliseconds
            || self.maximum_open_attempts == 0
            || self.maximum_open_attempts > MAXIMUM_OPEN_ATTEMPTS
            || u64::try_from(self.attempts.len())
                .is_ok_and(|attempts| attempts > self.maximum_open_attempts)
            || !self.transcript.succeeded()
            || !matches!(self.outcome, MatchedOutcome::Matched)
            || !preceding.iter().all(VerificationAttempt::was_not_ready)
            || !last.matched(identity)
        {
            return false;
        }
        let mut elapsed: u64 = 0;
        self.attempts.iter().enumerate().all(|(index, attempt)| {
            let interval_observed = index == 0
                || elapsed
                    .checked_add(self.retry_interval_milliseconds)
                    .is_some_and(|earliest| {
                        attempt
                            .enumerations
                            .first()
                            .is_some_and(|first| first.elapsed_milliseconds >= earliest)
                    });
            interval_observed
                && found_port(&attempt.enumerations, endpoint, &mut elapsed)
                    .is_some_and(|port| port == attempt.connection.endpoint.candidate())
                && elapsed
                    .checked_add(self.attempt_allowance_milliseconds)
                    .is_some_and(|reserved| reserved <= self.readiness_budget_milliseconds)
                && elapsed <= self.elapsed_milliseconds
        })
    }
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
    fn completed(&self) -> bool {
        self.complete_configuration
            && self.entry_reply == b"0M"
            && matches!(self.exit, Exit::Acknowledged)
            && matches!(self.outcome, BackupOutcome::AwaitingCatVerification)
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

#[derive(Debug, Deserialize)]
struct Document {
    // Only reports over native Bluetooth have this field.
    #[serde(
        default,
        rename = "transport",
        deserialize_with = "reject_transport_tag"
    )]
    _transport: (),
    endpoint: Endpoint,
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

fn reject_transport_tag<'de, D: serde::Deserializer<'de>>(
    _deserializer: D,
) -> Result<(), D::Error> {
    Err(serde::de::Error::custom("a USB report has no `transport`"))
}

impl Document {
    fn validate(&self) -> AppResult<()> {
        if !self.transcript.succeeded()
            || !self.backup.completed()
            || !self
                .post_exit_verification
                .validates(&self.endpoint, &self.backup.identity)
        {
            return invalid(
                "requires a successful configuration backup with matching CAT records and complete captures",
            );
        }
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
    #[serde(default)]
    operation: Option<ReportedOperation>,
    #[serde(
        default,
        rename = "transport",
        deserialize_with = "transport_tag_present"
    )]
    native: bool,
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

fn transport_tag_present<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<bool, D::Error> {
    let _tag = serde::de::IgnoredAny::deserialize(deserializer)?;
    Ok(true)
}

impl SourceDocument {
    fn decode(bytes: &[u8]) -> AppResult<Self> {
        let header: SourceHeader =
            serde_json::from_slice(bytes).map_err(|source| LoadError::Decode {
                stage: DecodeStage::Header,
                source,
            })?;
        header.validate()?;
        if header.native {
            let document = serde_json::from_slice(bytes).map_err(|source| LoadError::Decode {
                stage: DecodeStage::Native,
                source,
            })?;
            Ok(Self::Native(document))
        } else {
            let document = serde_json::from_slice(bytes).map_err(|source| LoadError::Decode {
                stage: DecodeStage::Usb,
                source,
            })?;
            Ok(Self::Usb(document))
        }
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
        if header.native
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

    pub(crate) fn fixture() -> serde_json::Value {
        let identity =
            serde_json::json!({"model":"TM-D750","firmware":"1.02","radio_type":"K,2,1"});
        let endpoint = serde_json::json!({
            "path":"/dev/cu.selected-radio","usb_vendor_id":0x2166,"usb_product_id":0x9030
        });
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
            "format_version":REPORT_FORMAT,"operation":"configuration_backup","endpoint":endpoint,
            "transcript":{"complete":true,"error":null},
            "open_error":null,"close_error":null,"signal_error":null,
            "backup":{"identity":identity,"entry_reply":[48,77],"segments":segments,
                "exit":"acknowledged","outcome":{"status":"awaiting_cat_verification"},"complete_configuration":true},
            "post_exit_verification":{
                "identity_assurance":"endpoint_and_cat_tuple_only",
                "settle_milliseconds":2000,"readiness_budget_milliseconds":60000,
                "retry_interval_milliseconds":2000,"exchange_timeout_milliseconds":1500,
                "attempt_allowance_milliseconds":11000,"maximum_open_attempts":4,
                "elapsed_milliseconds":1000,
                "transcript":{"complete":true,"error":null},"outcome":{"status":"matched"},
                "attempts":[{
                    "enumerations":[{"elapsed_milliseconds":0,"candidates":[endpoint]}],
                    "connection":{"endpoint":endpoint,"open":{"status":"succeeded"},
                        "close":{"status":"succeeded"},"identity":identity},
                    "outcome":{"status":"matched"},"retry_admission":"terminal"
                }]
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

    fn retry_fixture() -> AppResult<serde_json::Value> {
        let mut document = fixture();
        let attempts = document
            .pointer_mut("/post_exit_verification/attempts")
            .and_then(serde_json::Value::as_array_mut)
            .ok_or("fixture attempts missing")?;
        let mut silent = attempts.first().ok_or("first attempt missing")?.clone();
        replace(&mut silent, "/connection/identity", serde_json::Value::Null)?;
        replace(
            &mut silent,
            "/outcome",
            serde_json::json!({
                "status":"failed","stage":"identity",
                "error":{"message":"identity reply timed out","causes":[]}
            }),
        )?;
        replace(
            &mut silent,
            "/retry_admission",
            serde_json::json!("silent_identity_timeout"),
        )?;
        attempts.insert(0, silent);
        replace(
            &mut document,
            "/post_exit_verification/attempts/1/enumerations/0/elapsed_milliseconds",
            serde_json::json!(3500),
        )?;
        replace(
            &mut document,
            "/post_exit_verification/elapsed_milliseconds",
            serde_json::json!(4500),
        )?;
        Ok(document)
    }

    fn from_json(document: &serde_json::Value) -> AppResult<Snapshot> {
        read_document(document.to_string().as_bytes())?.into_snapshot()
    }

    #[test]
    fn regular_report_load_preserves_source_bytes() -> TestResult {
        let directory = tempfile::tempdir()?;
        for (name, document) in [("direct", fixture()), ("retried", retry_fixture()?)] {
            let path = directory.path().join(format!("{name}.json"));
            let bytes = serde_json::to_vec(&document)?;
            std::fs::write(&path, &bytes)?;
            let snapshot = Snapshot::load(&path)?;
            assert_eq!(snapshot.identity().firmware.as_str(), "1.02");
            assert_eq!(
                std::fs::read(&path)?,
                bytes,
                "loading must not modify the {name} source report"
            );
        }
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
    fn failed_capture_cleanup_signal_or_identity_cannot_be_promoted_to_a_snapshot() -> TestResult {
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
                "/post_exit_verification/outcome/status",
                serde_json::json!("failed"),
            ),
            (
                "/post_exit_verification/attempts/0/connection/open/status",
                serde_json::json!("failed"),
            ),
            (
                "/post_exit_verification/attempts/0/connection/close/status",
                serde_json::json!("failed"),
            ),
            (
                "/post_exit_verification/attempts/0/connection/identity/firmware",
                serde_json::json!("1.03"),
            ),
        ] {
            let mut json = fixture();
            *json.pointer_mut(pointer).ok_or("fixture path missing")? = value;
            assert!(
                from_json(&json).is_err(),
                "failed evidence at {pointer} must not be promoted"
            );
        }
        Ok(())
    }

    #[test]
    fn missing_error_evidence_is_not_assumed_successful() -> TestResult {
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
    fn an_unknown_field_of_the_verification_is_refused() -> TestResult {
        let mut document = fixture();
        let _added = document
            .get_mut("post_exit_verification")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("verification missing")?
            .insert("attempt".to_owned(), serde_json::Value::Null);
        assert!(
            from_json(&document).is_err(),
            "a field without a meaning must not be ignored"
        );
        Ok(())
    }

    #[test]
    fn every_retry_must_be_an_admitted_silent_identity_failure() -> TestResult {
        for (pointer, value) in [
            ("/connection", serde_json::Value::Null),
            ("/connection/open", serde_json::Value::Null),
            ("/connection/open/status", serde_json::json!("failed")),
            ("/connection/close", serde_json::Value::Null),
            ("/connection/close/status", serde_json::json!("failed")),
            (
                "/connection/identity",
                serde_json::json!({"model":"TM-D750","firmware":"1.02","radio_type":"K,2,1"}),
            ),
            ("/outcome", serde_json::json!({"status":"matched"})),
            ("/outcome/status", serde_json::json!("cancelled")),
            ("/outcome/stage", serde_json::json!("identity_mismatch")),
            ("/outcome/stage", serde_json::json!("open")),
            ("/outcome/stage", serde_json::json!("close")),
            ("/outcome/stage", serde_json::json!("capture")),
            ("/outcome/stage", serde_json::json!("readiness")),
            ("/outcome/error", serde_json::Value::Null),
            ("/outcome/error/message", serde_json::json!("")),
            ("/retry_admission", serde_json::json!("terminal")),
            ("/retry_admission", serde_json::json!("timeout")),
        ] {
            let mut document = retry_fixture()?;
            *document
                .pointer_mut(&format!("/post_exit_verification/attempts/0{pointer}"))
                .ok_or("retry mutation path missing")? = value;
            assert!(
                from_json(&document).is_err(),
                "a later match must not erase invalid predecessor evidence at {pointer}"
            );
        }
        Ok(())
    }

    /// [`retry_fixture`] with `changes` to its first attempt, which has the word
    /// `not_ready`.
    fn not_ready_fixture(changes: &[(&str, serde_json::Value)]) -> AppResult<serde_json::Value> {
        let mut document = retry_fixture()?;
        let word = ("/retry_admission", serde_json::json!("not_ready"));
        for (pointer, value) in std::iter::once(&word).chain(changes) {
            let pointer = format!("/post_exit_verification/attempts/0{pointer}");
            replace(&mut document, &pointer, value.clone())?;
        }
        Ok(document)
    }

    #[test]
    fn a_radio_that_was_not_ready_is_asked_again() -> TestResult {
        let failed = serde_json::json!({
            "status":"failed","error":{"message":"the port is busy","causes":[]}
        });
        let not_opened = [
            ("/connection/open", failed.clone()),
            ("/connection/close", serde_json::Value::Null),
            ("/outcome/stage", serde_json::json!("open")),
        ];
        let not_closed = [
            ("/connection/close", failed.clone()),
            ("/outcome/stage", serde_json::json!("close")),
        ];
        let neither = [("/connection/close", failed.clone())];
        for changes in [&not_opened[..], &not_closed, &neither, &[]] {
            let _snapshot = from_json(&not_ready_fixture(changes)?)?;
        }

        let empty = serde_json::json!({"status":"failed","error":{"message":"","causes":[]}});
        for changes in [
            // The open failed, or the close, and the outcome says something else.
            &not_opened[..2],
            &[("/connection/open", failed)],
            &[("/outcome/stage", serde_json::json!("open"))],
            &[("/outcome/stage", serde_json::json!("close"))],
            // Nothing says why the port was not closed.
            &[
                ("/connection/close", empty),
                ("/outcome/stage", serde_json::json!("close")),
            ],
            // Another radio answered.
            &[("/outcome/stage", serde_json::json!("identity_mismatch"))],
        ] {
            let document = not_ready_fixture(changes)?;
            assert!(from_json(&document).is_err(), "{changes:?}");
        }
        Ok(())
    }

    #[test]
    fn a_port_can_come_back_under_another_path() -> TestResult {
        let mut document = fixture();
        let endpoint = document.get("endpoint").ok_or("endpoint missing")?.clone();
        // The other port of the radio comes back first and takes the old path.
        let mut other = endpoint.clone();
        replace(&mut other, "/usb_product_id", serde_json::json!(0x9032))?;
        let mut moved = endpoint;
        replace(&mut moved, "/path", serde_json::json!("/dev/cu.moved"))?;
        replace(
            &mut document,
            "/post_exit_verification/attempts/0/enumerations",
            serde_json::json!([
                {"elapsed_milliseconds":0,"candidates":[other]},
                {"elapsed_milliseconds":250,"candidates":[other,moved]}
            ]),
        )?;
        assert!(
            from_json(&document).is_err(),
            "the port with the old path is another one now"
        );
        replace(
            &mut document,
            "/post_exit_verification/attempts/0/connection/endpoint",
            moved,
        )?;
        let _snapshot = from_json(&document)?;
        Ok(())
    }

    #[test]
    fn final_attempt_must_match_identity_and_forbid_further_retry() -> TestResult {
        for (pointer, value) in [
            ("/connection", serde_json::Value::Null),
            ("/connection/identity", serde_json::Value::Null),
            ("/connection/identity/firmware", serde_json::json!("1.03")),
            (
                "/outcome",
                serde_json::json!({"status":"failed","stage":"identity",
                    "error":{"message":"timeout","causes":[]}}),
            ),
            (
                "/retry_admission",
                serde_json::json!("silent_identity_timeout"),
            ),
        ] {
            let mut document = retry_fixture()?;
            *document
                .pointer_mut(&format!("/post_exit_verification/attempts/1{pointer}"))
                .ok_or("final mutation path missing")? = value;
            assert!(
                from_json(&document).is_err(),
                "aggregate matched cannot replace final successful evidence at {pointer}"
            );
        }
        Ok(())
    }

    #[test]
    fn all_attempts_require_complete_endpoint_continuity_evidence() -> TestResult {
        for index in [0, 1] {
            for (pointer, value) in [
                (
                    "/connection/endpoint/path",
                    serde_json::json!("/dev/cu.other"),
                ),
                (
                    "/connection/endpoint/usb_product_id",
                    serde_json::json!(0x9032),
                ),
                (
                    "/connection/endpoint/usb_vendor_id",
                    serde_json::json!(0x1234),
                ),
                ("/enumerations", serde_json::json!([])),
                ("/enumerations/0/candidates", serde_json::json!([])),
                (
                    "/enumerations/0/candidates/0/path",
                    serde_json::json!("/dev/cu.other"),
                ),
                (
                    "/enumerations/0/candidates/0/usb_product_id",
                    serde_json::json!(0x9032),
                ),
                (
                    "/enumerations/0/elapsed_milliseconds",
                    serde_json::json!(60_000),
                ),
            ] {
                let mut document = retry_fixture()?;
                *document
                    .pointer_mut(&format!(
                        "/post_exit_verification/attempts/{index}{pointer}"
                    ))
                    .ok_or("endpoint mutation path missing")? = value;
                assert!(
                    from_json(&document).is_err(),
                    "attempt {index} must retain original endpoint evidence at {pointer}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn recorded_enumerations_cannot_ignore_the_port_or_move_backwards() -> TestResult {
        for corruption in 0..3 {
            let mut document = retry_fixture()?;
            let enumerations = document
                .pointer_mut("/post_exit_verification/attempts/0/enumerations")
                .and_then(serde_json::Value::as_array_mut)
                .ok_or("enumerations missing")?;
            match corruption {
                0 => {
                    // The port is back in a list that is not the last.
                    enumerations.insert(
                        0,
                        enumerations.first().ok_or("enumeration missing")?.clone(),
                    );
                }
                1 => {
                    enumerations.insert(
                        0,
                        serde_json::json!({
                            "elapsed_milliseconds":1,"candidates":[]
                        }),
                    );
                }
                _ => {
                    // The time goes back.
                    replace(
                        enumerations.first_mut().ok_or("enumeration missing")?,
                        "/elapsed_milliseconds",
                        serde_json::json!(4000),
                    )?;
                }
            }
            assert!(
                from_json(&document).is_err(),
                "corrupt enumeration sequence {corruption} must fail"
            );
        }
        Ok(())
    }

    #[test]
    fn absent_endpoints_then_exact_alias_pair_remain_valid_evidence() -> TestResult {
        let mut document = fixture();
        let endpoint = document.get("endpoint").ok_or("endpoint missing")?.clone();
        let mut alias = endpoint.clone();
        replace(
            &mut alias,
            "/path",
            serde_json::json!("/dev/tty.selected-radio"),
        )?;
        replace(
            &mut document,
            "/post_exit_verification/attempts/0/enumerations",
            serde_json::json!([
                {"elapsed_milliseconds":0,"candidates":[]},
                {"elapsed_milliseconds":250,"candidates":[endpoint,alias]}
            ]),
        )?;
        assert!(
            from_json(&document).is_ok(),
            "older reports list both macOS names of a port"
        );
        Ok(())
    }

    /// Prepend `count` copies of the fixture's silent attempt, space every
    /// attempt 3,500 ms apart and set the total elapsed time to match.
    fn prepend_silent_attempts(document: &mut serde_json::Value, count: usize) -> TestResult {
        let attempts = document
            .pointer_mut("/post_exit_verification/attempts")
            .and_then(serde_json::Value::as_array_mut)
            .ok_or("attempts missing")?;
        let silent = attempts.first().ok_or("silent attempt missing")?.clone();
        for _ in 0..count {
            attempts.insert(0, silent.clone());
        }
        let last = attempts.len().saturating_sub(1);
        for (index, attempt) in attempts.iter_mut().enumerate() {
            replace(
                attempt,
                "/enumerations/0/elapsed_milliseconds",
                serde_json::json!(index * 3500),
            )?;
        }
        replace(
            document,
            "/post_exit_verification/elapsed_milliseconds",
            serde_json::json!(last * 3500),
        )
    }

    #[test]
    fn attempt_count_is_bounded_by_the_reported_cap_within_the_policy() -> TestResult {
        let mut document = retry_fixture()?;
        prepend_silent_attempts(&mut document, 2)?;
        assert!(
            from_json(&document).is_ok(),
            "four attempts are admitted under a cap of four"
        );
        prepend_silent_attempts(&mut document, 1)?;
        assert!(
            from_json(&document).is_err(),
            "a fifth attempt is not admitted under a cap of four"
        );
        replace(
            &mut document,
            "/post_exit_verification/maximum_open_attempts",
            serde_json::json!(MAXIMUM_OPEN_ATTEMPTS),
        )?;
        assert!(
            from_json(&document).is_ok(),
            "a fifth attempt is admitted under the current cap"
        );
        Ok(())
    }

    #[test]
    fn required_policy_fields_are_not_inferred_from_a_match() -> TestResult {
        for (pointer, value) in [
            ("/attempts", serde_json::json!([])),
            ("/attempts", serde_json::Value::Null),
            ("/attempts/0", serde_json::Value::Null),
            (
                "/maximum_open_attempts",
                serde_json::json!(MAXIMUM_OPEN_ATTEMPTS + 1),
            ),
            ("/maximum_open_attempts", serde_json::json!(0)),
            ("/attempt_allowance_milliseconds", serde_json::json!(10_000)),
            ("/attempt_allowance_milliseconds", serde_json::json!(60_001)),
            (
                "/exchange_timeout_milliseconds",
                serde_json::json!(u64::MAX),
            ),
            ("/elapsed_milliseconds", serde_json::json!(-1)),
            ("/identity_assurance", serde_json::json!("physical_unit")),
        ] {
            let mut document = fixture();
            *document
                .pointer_mut(&format!("/post_exit_verification{pointer}"))
                .ok_or("policy mutation path missing")? = value;
            assert!(
                from_json(&document).is_err(),
                "invalid policy evidence at {pointer}"
            );
        }
        for (parent, field) in [
            ("/post_exit_verification", "attempts"),
            ("/post_exit_verification/attempts/0", "connection"),
            ("/post_exit_verification/attempts/0/connection", "identity"),
            ("/post_exit_verification/attempts/0/connection", "close"),
            ("/post_exit_verification/attempts/0", "retry_admission"),
        ] {
            let mut document = fixture();
            let _removed = document
                .pointer_mut(parent)
                .and_then(serde_json::Value::as_object_mut)
                .ok_or("required evidence parent missing")?
                .remove(field);
            assert!(from_json(&document).is_err(), "missing {parent}/{field}");
        }
        Ok(())
    }

    #[test]
    fn dispatch_requires_full_allowance_but_cleanup_elapsed_can_overrun() -> TestResult {
        let mut document = fixture();
        replace(
            &mut document,
            "/post_exit_verification/elapsed_milliseconds",
            serde_json::json!(70_000),
        )?;
        replace(
            &mut document,
            "/post_exit_verification/attempts/0/enumerations/0/elapsed_milliseconds",
            serde_json::json!(49_000),
        )?;
        assert!(
            from_json(&document).is_ok(),
            "the dispatch bound does not promise an OS or durable-sync scheduling bound"
        );
        replace(
            &mut document,
            "/post_exit_verification/attempts/0/enumerations/0/elapsed_milliseconds",
            serde_json::json!(49_001),
        )?;
        assert!(
            from_json(&document).is_err(),
            "dispatch must reserve the entire identity and close allowance"
        );
        replace(
            &mut document,
            "/post_exit_verification/readiness_budget_milliseconds",
            serde_json::json!(u64::MAX),
        )?;
        replace(
            &mut document,
            "/post_exit_verification/attempt_allowance_milliseconds",
            serde_json::json!(u64::MAX),
        )?;
        assert!(
            from_json(&document).is_err(),
            "overflow cannot create an apparent allowance reservation"
        );
        Ok(())
    }

    #[test]
    fn a_retry_cannot_precede_its_recorded_wait_interval() -> TestResult {
        let mut document = retry_fixture()?;
        replace(
            &mut document,
            "/post_exit_verification/attempts/1/enumerations/0/elapsed_milliseconds",
            serde_json::json!(1999),
        )?;
        assert!(
            from_json(&document).is_err(),
            "new enumeration cannot occur before the declared retry wait"
        );
        Ok(())
    }
}
