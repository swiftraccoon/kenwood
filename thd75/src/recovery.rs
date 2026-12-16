//! Restart recovery for channel programming and direct tuning.
//!
//! Each journal holds one radio's identity and one pending operation. Use a
//! private, trusted directory. The checksum detects corruption. It cannot
//! authenticate a file supplied by someone else.
//!
//! A successful change retains its journal until explicit restoration or
//! acceptance. No startup code replays commands. After interruption, first
//! follow any CAT or MCP link recovery instructions. Inspect the journal and
//! keep all other controls idle during restoration.
//!
//! # Examples
//!
//! ```rust,no_run
//! # use kenwood_thd75::{Radio, types::{Band, Frequency}};
//! # use kenwood_transport::Transport;
//! use kenwood_thd75::recovery::{RecoveryJournal, RecoveryKind};
//!
//! # async fn example<T: Transport>(radio: &mut Radio<T>) -> Result<(), Box<dyn std::error::Error>> {
//! let journal = RecoveryJournal::for_user(RecoveryKind::DirectTune)?;
//! if let Some(summary) = journal.summary()? {
//!     println!("Review the pending change on {}", summary.identity.serial_number());
//! } else {
//!     let target = Frequency::from_mhz_str("145.245")?;
//!     let _receipt = radio.direct_tune_journaled(Band::B, target, &journal).await?;
//!     // This explicit restore also works in a later process.
//!     let _outcome = journal.recover(radio).await?;
//! }
//! # Ok(())
//! # }
//! ```

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use kenwood_transport::Transport;

use crate::memory::channel_plan::ChannelProgramError;
use crate::protocol::programming::PAGE_SIZE;
use crate::radio::programming::McpPageExchange;
use crate::radio::tuning::DirectTuneError;
use crate::types::{Band, Frequency, SerialInformation};
use crate::{Radio, WritableMcpPage};

mod codec;

pub(crate) use codec::{COMPARED, ComparisonMarker, checksum};

#[cfg(test)]
pub(crate) fn test_journal() -> Result<RecoveryJournal, std::time::SystemTimeError> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    Ok(RecoveryJournal::new(std::env::temp_dir().join(format!(
        "thd75-{}-{time}.journal",
        std::process::id()
    ))))
}

/// Operation stored in a recovery file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecoveryKind {
    /// Regular channels or group names, including all compared pages.
    Channels,
    /// Selected VFO, including page 7 for Band B DV at 223 MHz.
    DirectTune,
}

/// Information for reviewing a pending change before connecting.
/// Equality includes all original and replacement bytes. Keep this value
/// for [`RecoveryJournal::recover_if`] or [`RecoveryJournal::discard_if`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoverySummary {
    /// Serial and model reported by `AE` during preflight.
    pub identity: SerialInformation,
    /// Operation requiring review.
    pub kind: RecoveryKind,
    /// Distinct guarded MCP pages, including comparison-only pages.
    pub pages: Vec<WritableMcpPage>,
    /// Selected band, original frequency and target for a direct tune.
    pub tune: Option<(Band, Frequency, Frequency)>,
    /// Whether preflight completed and writes could have begun.
    /// An absent or partially written channel comparison marker permits
    /// only inspection and explicit discard.
    pub ready: bool,
    reviewed: Reviewed,
}

#[derive(Clone, PartialEq, Eq)]
struct Reviewed(Vec<u8>);

struct Loaded {
    _lock: File,
    record: Record,
    ready: bool,
    reviewed: Reviewed,
}

impl std::fmt::Debug for Reviewed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} journal bytes", self.0.len())
    }
}

/// Result of explicit restoration after verifying the live state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecoveryOutcome {
    /// One or more changes were reversed and verified.
    Restored,
    /// The original settings already matched. No settings were written.
    Unchanged,
}

/// Journal storage, validation or radio operation failure.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RecoveryError {
    /// The path already contains a journal.
    #[error("pending recovery journal, inspect it before making another change")]
    Pending,
    /// There is no file to restore or discard.
    #[error("no pending recovery journal")]
    Missing,
    /// The journal was truncated, corrupted or uses an unsupported format.
    #[error("invalid recovery journal, compare live settings with the original backup")]
    Invalid,
    /// The operation differs from the selected journal type.
    #[error("recovery journal contains a different operation")]
    WrongKind,
    /// The process stopped before confirming all channel page comparisons.
    #[error("channel comparison incomplete, inspect the backup before accepting current settings")]
    Unconfirmed,
    /// The live settings do not match any complete recorded state.
    #[error("radio settings differ from the journal, compare with the original backup")]
    Stale,
    /// Opening, locking, syncing or removing a journal failed.
    #[error("recovery journal I/O failed: {0}")]
    Io(#[from] io::Error),
    /// Identity, compare, write, readback or cleanup error during channel programming.
    #[error(transparent)]
    Channels(#[from] ChannelProgramError),
    /// A direct tune or its preflight or restoration failed.
    #[error(transparent)]
    DirectTune(#[from] DirectTuneError),
}

pub(crate) struct Record {
    pub(crate) identity: SerialInformation,
    pub(crate) action: Action,
}

pub(crate) enum Action {
    Channels(Vec<McpPageExchange>),
    DirectTune(Tune),
}

pub(crate) struct Tune {
    pub(crate) band: Band,
    pub(crate) original: Frequency,
    pub(crate) target: Frequency,
    pub(crate) guard: [u8; 32],
    pub(crate) mode_page: Option<Box<[u8; PAGE_SIZE]>>,
}

impl Action {
    const fn kind(&self) -> RecoveryKind {
        match self {
            Self::Channels(_) => RecoveryKind::Channels,
            Self::DirectTune(_) => RecoveryKind::DirectTune,
        }
    }
}

/// Path to a single pending change. Cloning copies the path only.
///
/// Disk operations are synchronous and bounded to one journal. Writing
/// uses exclusive creation, a file lock, a file sync and, on Unix, a
/// containing-directory sync. A failed creation may leave a partial file
/// for inspection. A failed removal can follow a successful restoration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryJournal {
    path: PathBuf,
    kind: Option<RecoveryKind>,
}

impl RecoveryJournal {
    /// Select a file in a private directory. The first change creates missing
    /// directories. Use separate paths for channels and tuning.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            kind: None,
        }
    }

    /// Select the shared REPL and TUI journal for this kind of change.
    /// Uses `thd75` below absolute `XDG_STATE_HOME` or `~/.local/state` on
    /// Unix and below `LOCALAPPDATA` on Windows.
    ///
    /// # Errors
    ///
    /// Returns [`RecoveryError::Io`] if the state directory is unavailable.
    pub fn for_user(kind: RecoveryKind) -> Result<Self, RecoveryError> {
        let name = match kind {
            RecoveryKind::Channels => "channels.journal",
            RecoveryKind::DirectTune => "tune.journal",
        };
        Ok(Self {
            path: Self::user_directory()?.join(name),
            kind: Some(kind),
        })
    }

    pub(crate) fn user_directory() -> Result<PathBuf, RecoveryError> {
        #[cfg(windows)]
        let root = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute());
        #[cfg(not(windows))]
        let root = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| std::env::home_dir().map(|path| path.join(".local/state")));
        let root =
            root.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no user state directory"))?;
        Ok(root.join("thd75"))
    }

    /// The selected file, whether or not it exists.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Check the complete journal without accessing a radio. A missing file
    /// returns `None`.
    ///
    /// # Errors
    ///
    /// Returns storage, format and kind errors as in [`Self::summary`].
    pub fn inspect(&self) -> Result<Option<RecoveryKind>, RecoveryError> {
        Ok(self.summary()?.map(|summary| summary.kind))
    }

    /// Read pending identity and changes without radio I/O.
    ///
    /// # Errors
    ///
    /// Returns [`RecoveryError::Io`] on lock or read failure,
    /// [`RecoveryError::Invalid`] on a malformed record and
    /// [`RecoveryError::WrongKind`] for a mismatched user journal.
    pub fn summary(&self) -> Result<Option<RecoverySummary>, RecoveryError> {
        let Loaded {
            _lock,
            record,
            ready,
            reviewed,
        } = match self.load(None) {
            Err(RecoveryError::Missing) => return Ok(None),
            result => result?,
        };
        let kind = record.action.kind();
        let (pages, tune) = match record.action {
            Action::Channels(steps) => {
                let mut pages: Vec<_> = steps.iter().map(McpPageExchange::page).collect();
                pages.sort_unstable();
                pages.dedup();
                (pages, None)
            }
            Action::DirectTune(tune) => {
                let pages = if tune.mode_page.is_some() {
                    vec![WritableMcpPage::new(7).map_err(|_| RecoveryError::Invalid)?]
                } else {
                    Vec::new()
                };
                (pages, Some((tune.band, tune.original, tune.target)))
            }
        };
        Ok(Some(RecoverySummary {
            identity: record.identity,
            kind,
            pages,
            tune,
            reviewed,
            ready,
        }))
    }

    /// Verify the original radio and restore a complete recorded state.
    ///
    /// Channel recovery first reads every affected page. Only an exact
    /// prefix of the planned writes permits reversal. A second comparison
    /// precedes writes. Tuning verifies the complete VFO, selected band
    /// and saved mode page where applicable. Removes the journal only
    /// after success. Errors or cancellation during radio I/O retain it.
    /// Resolve any CAT or MCP interruption before another attempt.
    ///
    /// # Errors
    ///
    /// Returns [`RecoveryError::Missing`] for an absent file, storage or format
    /// errors as in [`Self::summary`], [`RecoveryError::Stale`] for unrecognized
    /// state, [`RecoveryError::Unconfirmed`] for an interrupted channel
    /// comparison and the underlying channel or tuning error on a failed exchange.
    pub async fn recover<T: Transport>(
        &self,
        radio: &mut Radio<T>,
    ) -> Result<RecoveryOutcome, RecoveryError> {
        self.restore(radio, None).await
    }

    /// Restore only the exact journal previously returned by [`Self::summary`].
    /// The comparison and the radio operation hold the same file lock.
    ///
    /// # Errors
    ///
    /// Returns [`RecoveryError::Stale`] before radio I/O if any recorded
    /// byte changed. Other errors and cancellation follow [`Self::recover`].
    pub async fn recover_if<T: Transport>(
        &self,
        radio: &mut Radio<T>,
        reviewed: &RecoverySummary,
    ) -> Result<RecoveryOutcome, RecoveryError> {
        self.restore(radio, Some(reviewed)).await
    }

    async fn restore<T: Transport>(
        &self,
        radio: &mut Radio<T>,
        reviewed: Option<&RecoverySummary>,
    ) -> Result<RecoveryOutcome, RecoveryError> {
        let Loaded {
            _lock,
            record,
            ready,
            ..
        } = self.load(reviewed)?;
        if !ready {
            return Err(RecoveryError::Unconfirmed);
        }
        let outcome = match record.action {
            Action::Channels(steps) => radio.recover_channels(&record.identity, &steps).await?,
            Action::DirectTune(tune) => radio.recover_tune(&record.identity, &tune).await?,
        };
        self.remove()?;
        Ok(outcome)
    }

    /// Accept the current settings and permanently remove this valid
    /// journal without contacting the radio.
    ///
    /// # Errors
    ///
    /// Returns the file and validation errors of [`Self::recover`].
    pub fn discard(&self) -> Result<(), RecoveryError> {
        let _loaded = self.load(None)?;
        self.remove()
    }

    /// Accept and remove only the journal previously returned by [`Self::summary`].
    ///
    /// # Errors
    ///
    /// Returns [`RecoveryError::Stale`] for a changed record. Other errors
    /// follow [`Self::discard`].
    pub fn discard_if(&self, reviewed: &RecoverySummary) -> Result<(), RecoveryError> {
        let _loaded = self.load(Some(reviewed))?;
        self.remove()
    }

    pub(crate) fn remove(&self) -> Result<(), RecoveryError> {
        fs::remove_file(&self.path)?;
        #[cfg(unix)]
        self.sync_parent()?;
        Ok(())
    }

    fn parent(&self) -> &Path {
        self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
    }

    #[cfg(unix)]
    pub(crate) fn sync_parent(&self) -> io::Result<()> {
        File::open(self.parent())?.sync_all()
    }

    pub(crate) fn check_kind(&self, kind: RecoveryKind) -> Result<(), RecoveryError> {
        if self.kind.is_some_and(|expected| expected != kind) {
            return Err(RecoveryError::WrongKind);
        }
        Ok(())
    }

    pub(crate) fn ensure_available(&self, kind: RecoveryKind) -> Result<(), RecoveryError> {
        self.check_kind(kind)?;
        if self.path.try_exists()? {
            return Err(RecoveryError::Pending);
        }
        Ok(())
    }

    pub(crate) fn create(&self, record: &Record) -> Result<File, RecoveryError> {
        self.check_kind(record.action.kind())?;
        self.create_bytes(&codec::encode(record))
    }

    pub(crate) fn create_bytes(&self, bytes: &[u8]) -> Result<File, RecoveryError> {
        let mut directories = fs::DirBuilder::new();
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
            let _mode = directories.mode(0o700);
            let _private = options.mode(0o600);
        }
        directories.recursive(true).create(self.parent())?;
        let mut file = options
            .create_new(true)
            .write(true)
            .open(&self.path)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    RecoveryError::Pending
                } else {
                    RecoveryError::Io(error)
                }
            })?;
        file.try_lock().map_err(io::Error::from)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        #[cfg(unix)]
        self.sync_parent()?;
        Ok(file)
    }

    /// Append the marker at the current end of the locked file only after
    /// every live comparison passed. No page write may precede this sync.
    pub(crate) fn confirm_comparison(mut file: &File) -> io::Result<()> {
        file.write_all(COMPARED)?;
        file.sync_all()
    }

    pub(crate) fn read_bytes(&self, limit: u64) -> Result<(File, Vec<u8>), RecoveryError> {
        match self.path.symlink_metadata() {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(RecoveryError::Invalid),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(RecoveryError::Missing);
            }
            Err(error) => return Err(error.into()),
        }
        let mut file = match OpenOptions::new().read(true).write(true).open(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(RecoveryError::Missing);
            }
            result => result?,
        };
        file.try_lock().map_err(io::Error::from)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let opened = file.metadata()?;
            let named = self.path.symlink_metadata()?;
            if (opened.dev(), opened.ino()) != (named.dev(), named.ino()) {
                return Err(RecoveryError::Stale);
            }
        }
        let mut bytes = Vec::new();
        let count = (&mut file)
            .take(limit.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if u64::try_from(count).map_err(|_| RecoveryError::Invalid)? > limit {
            return Err(RecoveryError::Invalid);
        }
        Ok((file, bytes))
    }

    fn load(&self, reviewed: Option<&RecoverySummary>) -> Result<Loaded, RecoveryError> {
        let (file, bytes) = self.read_bytes(codec::LIMIT)?;
        let (record, ready) = codec::decode(&bytes)?;
        self.check_kind(record.action.kind())?;
        if reviewed.is_some_and(|snapshot| snapshot.reviewed.0 != bytes) {
            return Err(RecoveryError::Stale);
        }
        Ok(Loaded {
            _lock: file,
            record,
            ready,
            reviewed: Reviewed(bytes),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ModelCode, SerialNumber};

    #[tokio::test]
    async fn interrupted_channel_marker_keeps_exact_review_without_permitting_recovery()
    -> Result<(), Box<dyn std::error::Error>> {
        let journal = test_journal()?;
        let identity =
            SerialInformation::new(SerialNumber::new("SYN00001")?, ModelCode::new("K01")?);
        let step =
            McpPageExchange::new(WritableMcpPage::new(0x20)?, [0; PAGE_SIZE], [1; PAGE_SIZE]);
        let mut bytes = codec::encode(&Record {
            identity,
            action: Action::Channels(vec![step]),
        });
        let mut radio = Radio::new(kenwood_transport::MockTransport::new());
        for &byte in COMPARED {
            fs::write(journal.path(), &bytes)?;
            let review = journal.summary()?.ok_or("missing interrupted journal")?;
            assert!(!review.ready, "partial marker allowed recovery");
            let result = journal.recover_if(&mut radio, &review).await;
            assert!(
                matches!(result, Err(RecoveryError::Unconfirmed)),
                "{result:?}"
            );
            bytes.push(byte);
            fs::write(journal.path(), &bytes)?;
            assert!(
                matches!(journal.discard_if(&review), Err(RecoveryError::Stale)),
                "discarded a different marker"
            );
            let updated = journal.summary()?.ok_or("lost channel journal")?;
            journal.discard_if(&updated)?;
        }
        radio.transport.assert_complete();
        radio.transport.assert_reopen_script_complete();
        let _end = bytes.pop();
        bytes.push(b'X');
        fs::write(journal.path(), bytes)?;
        assert!(
            matches!(journal.summary(), Err(RecoveryError::Invalid)),
            "bad marker accepted"
        );
        fs::remove_file(journal.path())?;
        Ok(())
    }

    #[tokio::test]
    async fn reviewed_journal_rejects_a_replacement_with_the_same_pages()
    -> Result<(), Box<dyn std::error::Error>> {
        let journal = test_journal()?;
        let identity =
            SerialInformation::new(SerialNumber::new("SYN00001")?, ModelCode::new("K01")?);
        let page = WritableMcpPage::new(0x148)?;
        let make = |byte| Record {
            identity: identity.clone(),
            action: Action::Channels(vec![McpPageExchange::new(
                page,
                [0; PAGE_SIZE],
                [byte; PAGE_SIZE],
            )]),
        };
        drop(journal.create(&make(2))?);
        let original = journal.summary()?.ok_or("missing first journal")?;
        journal.discard_if(&original)?;
        drop(journal.create(&make(1))?);
        let replacement = journal.summary()?.ok_or("missing replacement journal")?;
        assert_ne!(original, replacement);
        assert!(
            matches!(journal.discard_if(&original), Err(RecoveryError::Stale)),
            "replaced journal discarded"
        );
        let mut radio = Radio::new(kenwood_transport::MockTransport::new());
        let result = journal.recover_if(&mut radio, &original).await;
        assert!(matches!(result, Err(RecoveryError::Stale)), "{result:?}");
        radio.transport.assert_complete();
        journal.discard_if(&replacement)?;
        Ok(())
    }

    #[test]
    fn journal_rejects_lock_conflicts_corruption_and_nonchannel_pages()
    -> Result<(), Box<dyn std::error::Error>> {
        let journal = test_journal()?;
        let identity =
            SerialInformation::new(SerialNumber::new("SYN00001")?, ModelCode::new("K01")?);
        let step =
            McpPageExchange::new(WritableMcpPage::new(0x20)?, [0; PAGE_SIZE], [1; PAGE_SIZE]);
        let mut record = Record {
            identity,
            action: Action::Channels(vec![step]),
        };
        let file = journal.create(&record)?;
        assert!(
            matches!(journal.discard(), Err(RecoveryError::Io(_))),
            "locked journal discarded"
        );
        drop(file);
        assert!(
            matches!(journal.create(&record), Err(RecoveryError::Pending)),
            "pending journal replaced"
        );
        let mut bytes = fs::read(journal.path())?;
        let first = bytes.first_mut().ok_or("empty journal")?;
        *first ^= 1;
        fs::write(journal.path(), &bytes)?;
        assert!(
            matches!(journal.inspect(), Err(RecoveryError::Invalid)),
            "checksum mismatch accepted"
        );
        fs::remove_file(journal.path())?;
        let step = McpPageExchange::new(WritableMcpPage::new(7)?, [0; PAGE_SIZE], [1; PAGE_SIZE]);
        record.action = Action::Channels(vec![step]);
        assert!(
            matches!(
                codec::decode(&codec::encode(&record)),
                Err(RecoveryError::Invalid)
            ),
            "page 7 accepted as a channel page"
        );
        Ok(())
    }
}
