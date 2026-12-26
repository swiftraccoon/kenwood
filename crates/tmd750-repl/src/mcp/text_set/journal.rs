//! The journal of `mcp text set`, a file of JSON lines.
//!
//! It has the page as it was, with which the text can be restored by hand.
//! Every record is on the disk before the program goes on, and after a failure
//! no other record follows.

use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kenwood_tmd750::Identity;
use kenwood_tmd750::types::{PAGE_SIZE, Page, PhysicalChannel};
use serde::Serialize;

use super::super::IdentityEvidence;
use super::UpdateStatus;
use super::target::{Update, UpdateKind};
use crate::capture::Recorder;

#[cfg(test)]
#[path = "my1_journal_tests.rs"]
mod my1_tests;
#[cfg(test)]
#[path = "journal_tests.rs"]
mod tests;

const FILENAME: &str = "update-journal.jsonl";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Unprepared,
    Prepared,
    WriteIntent,
    Finished,
}

#[derive(Debug)]
struct BoundUpdate {
    kind: UpdateKind,
    identity: Identity,
    page: Page,
    original: [u8; PAGE_SIZE],
    desired: [u8; PAGE_SIZE],
    control: Option<(Page, [u8; PAGE_SIZE])>,
}

impl BoundUpdate {
    fn matches(&self, update: &impl Update) -> bool {
        self.kind == update.kind()
            && &self.identity == update.identity()
            && self.page == update.page()
            && &self.original == update.original_page()
            && &self.desired == update.desired_page()
            && self.control.as_ref().map(|(page, data)| (*page, data)) == update.control_page()
    }
}

#[derive(Debug)]
struct StickyError {
    kind: io::ErrorKind,
    message: String,
}

impl StickyError {
    fn error(&self) -> io::Error {
        io::Error::new(self.kind, self.message.clone())
    }
}

/// The open journal.
#[derive(Debug)]
pub(super) struct UpdateJournal {
    recorder: Recorder<File>,
    capture_failed: Arc<AtomicBool>,
    error: Option<StickyError>,
    stage: Stage,
    bound: Option<BoundUpdate>,
    #[cfg(all(test, unix))]
    fail_evidence: bool,
    #[cfg(all(test, unix))]
    fail_raw_sync: bool,
}

impl UpdateJournal {
    /// Create the file in `directory`.
    ///
    /// Fails when it exists, when `directory` is a symbolic link and, on Unix, when
    /// other users can enter it.
    pub(super) fn create(directory: &Path, capture_failed: Arc<AtomicBool>) -> io::Result<Self> {
        let metadata = std::fs::symlink_metadata(directory)?;
        #[cfg(unix)]
        let shared = {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode() & 0o077 != 0
        };
        // Other systems do not write to the radio.
        #[cfg(not(unix))]
        let shared = false;
        if !metadata.is_dir() || shared {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "text update journal requires a private, non-symlink directory",
            ));
        }
        Ok(Self {
            recorder: Recorder::create(directory, FILENAME, Arc::clone(&capture_failed))?,
            capture_failed,
            error: None,
            stage: Stage::Unprepared,
            bound: None,
            #[cfg(all(test, unix))]
            fail_evidence: false,
            #[cfg(all(test, unix))]
            fail_raw_sync: false,
        })
    }

    /// Record what will be written, the page as it was, and the path of the backup.
    ///
    /// This comes once, before the port is opened.
    pub(super) fn prepare(&mut self, update: &impl Update, backup: &Path) -> io::Result<()> {
        self.require(
            self.stage == Stage::Unprepared,
            "journal is already prepared",
        )?;
        self.require(
            update.status() == UpdateStatus::NotWritten,
            "update already has a possible write",
        )?;
        self.append(
            Kind::Prepared,
            &Prepared {
                scope: Scope::from(update),
                backup,
                operator_approved_apply: true,
                automatic_restore: false,
                qualification: update.kind().qualification(update.identity()),
            },
        )?;
        self.bound = Some(BoundUpdate {
            kind: update.kind(),
            identity: update.identity().clone(),
            page: update.page(),
            original: *update.original_page(),
            desired: *update.desired_page(),
            control: update.control_page().map(|(page, data)| (page, *data)),
        });
        self.stage = Stage::Prepared;
        Ok(())
    }

    /// Record that the write comes next.
    ///
    /// The library calls this once, after the radio and its page have matched the
    /// backup and before it sends the page.
    pub(super) fn intent(&mut self, update: &impl Update) -> io::Result<()> {
        self.intent_with_sync(update, Recorder::synchronize)
    }

    fn intent_with_sync(
        &mut self,
        update: &impl Update,
        synchronize: impl FnOnce(&mut Recorder<File>) -> io::Result<()>,
    ) -> io::Result<()> {
        self.check_bound(update)?;
        self.require(
            self.stage == Stage::Prepared,
            "journal write intent is out of order",
        )?;
        self.require(
            update.status() == UpdateStatus::NotWritten,
            "journal write intent follows a possible write",
        )?;
        self.append_with_sync(
            Kind::WriteIntent,
            &WriteIntent {
                scope: Scope::from(update),
                session_id: 1,
                intent_id: 1,
                memory_format: 0,
                validation_provenance: match update.kind() {
                    UpdateKind::Pm1Name => "accepted engine FreshSession; raw format fragment and whole page in session capture",
                    UpdateKind::PmOffMy1 => "accepted guarded engine FreshSession; raw Gateway, format, full control and target pages synchronized in session capture before this intent",
                    UpdateKind::ChannelName => "accepted engine FreshSession; raw format fragment and whole name-table page in session capture",
                },
                status: UpdateStatus::PossiblyChanged,
            },
            synchronize,
        )?;
        self.stage = Stage::WriteIntent;
        Ok(())
    }

    /// Record how a session went.
    pub(super) fn evidence(&mut self, evidence: &impl Serialize) -> io::Result<()> {
        self.require(
            matches!(self.stage, Stage::Prepared | Stage::WriteIntent),
            "journal does not accept a session record at this stage",
        )?;
        #[cfg(all(test, unix))]
        if self.fail_evidence {
            return self.remember(Err(io::Error::other(
                "injected session record synchronization failure",
            )));
        }
        self.append(Kind::SessionEvidence, evidence)
    }

    /// Make the next `evidence` call fail.
    #[cfg(all(test, unix))]
    pub(super) const fn fail_evidence_for_test(&mut self) {
        self.fail_evidence = true;
    }

    /// Make the next sync of the transcript fail.
    #[cfg(all(test, unix))]
    pub(super) const fn fail_raw_sync_for_test(&mut self) {
        self.fail_raw_sync = true;
    }

    #[cfg(all(test, unix))]
    pub(super) fn take_raw_sync_failure_for_test(&mut self) -> bool {
        std::mem::take(&mut self.fail_raw_sync)
    }

    /// Record the final status, which must agree with the records before it.
    pub(super) fn finish(&mut self, update: &impl Update) -> io::Result<()> {
        self.check_bound(update)?;
        let consistent = match update.status() {
            UpdateStatus::NotWritten => self.stage == Stage::Prepared,
            UpdateStatus::PossiblyChanged | UpdateStatus::VerifiedAcrossSessions => {
                self.stage == Stage::WriteIntent
            }
        };
        self.require(
            consistent,
            "final update status disagrees with durable journal intent",
        )?;
        self.append(
            Kind::Finished,
            &Finished {
                scope: Scope::from(update),
                status: update.status(),
                manual_recovery_may_be_required: update.status() == UpdateStatus::PossiblyChanged,
                automatic_restore: false,
            },
        )?;
        self.stage = Stage::Finished;
        Ok(())
    }

    fn check_bound(&mut self, update: &impl Update) -> io::Result<()> {
        self.require(
            self.bound
                .as_ref()
                .is_some_and(|bound| bound.matches(update)),
            "journal update differs from its prepared recovery record",
        )
    }

    /// Fails when a record is missing.
    pub(super) fn ensure_complete(&self) -> io::Result<()> {
        self.healthy()
    }

    fn require(&mut self, condition: bool, message: &'static str) -> io::Result<()> {
        self.healthy()?;
        self.remember(if condition {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidInput, message))
        })
    }

    fn healthy(&self) -> io::Result<()> {
        self.error.as_ref().map_or_else(
            || self.recorder.ensure_complete(),
            |error| Err(error.error()),
        )
    }

    fn remember(&mut self, result: io::Result<()>) -> io::Result<()> {
        if let Err(error) = result {
            if self.error.is_none() {
                self.error = Some(StickyError {
                    kind: error.kind(),
                    message: error.to_string(),
                });
            }
            self.capture_failed.store(true, Ordering::Relaxed);
        }
        self.healthy()
    }

    fn append(&mut self, kind: Kind, evidence: &impl Serialize) -> io::Result<()> {
        self.append_with_sync(kind, evidence, Recorder::synchronize)
    }

    fn append_with_sync(
        &mut self,
        kind: Kind,
        evidence: &impl Serialize,
        synchronize: impl FnOnce(&mut Recorder<File>) -> io::Result<()>,
    ) -> io::Result<()> {
        self.healthy()?;
        self.recorder.record(Record {
            format_version: 3,
            kind,
            evidence,
        });
        let result = synchronize(&mut self.recorder);
        self.remember(result)
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Prepared,
    WriteIntent,
    SessionEvidence,
    Finished,
}

#[derive(Debug, Serialize)]
struct Record<'a, T> {
    format_version: u8,
    kind: Kind,
    evidence: &'a T,
}

#[derive(Debug, Serialize)]
struct Scope<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    target_kind: Option<UpdateKind>,
    identity: IdentityEvidence,
    field: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    channel: Option<u16>,
    page_address: u32,
    page_length: usize,
    original_page: &'a [u8],
    desired_page: &'a [u8],
    current_name: &'a str,
    desired_name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    control_page: Option<ControlPage<'a>>,
}

#[derive(Debug, Serialize)]
struct ControlPage<'a> {
    address: u32,
    length: usize,
    data: &'a [u8],
}

impl<'a, U: Update> From<&'a U> for Scope<'a> {
    fn from(update: &'a U) -> Self {
        Self {
            target_kind: (update.kind() != UpdateKind::Pm1Name).then_some(update.kind()),
            identity: IdentityEvidence::from(update.identity()),
            field: update.field(),
            channel: update.channel().map(PhysicalChannel::index),
            page_address: update.page().address().as_u32(),
            page_length: update.page().len(),
            original_page: update.original_page(),
            desired_page: update.desired_page(),
            current_name: update.current_text(),
            desired_name: update.desired_text(),
            control_page: update.control_page().map(|(page, data)| ControlPage {
                address: page.address().as_u32(),
                length: page.len(),
                data,
            }),
        }
    }
}

#[derive(Debug, Serialize)]
struct Prepared<'a> {
    scope: Scope<'a>,
    backup: &'a Path,
    operator_approved_apply: bool,
    automatic_restore: bool,
    qualification: String,
}

#[derive(Debug, Serialize)]
struct WriteIntent<'a> {
    scope: Scope<'a>,
    session_id: u8,
    intent_id: u8,
    memory_format: u8,
    validation_provenance: &'static str,
    status: UpdateStatus,
}

#[derive(Debug, Serialize)]
struct Finished<'a> {
    scope: Scope<'a>,
    status: UpdateStatus,
    manual_recovery_may_be_required: bool,
    automatic_restore: bool,
}
