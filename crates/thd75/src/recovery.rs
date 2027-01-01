//! Files with which a change can be undone after an interruption.
//!
//! A program can end, or lose the radio, in the middle of a change. These
//! methods write the serial number of the radio, the old settings and the new
//! ones into a [`RecoveryJournal`] before they change the radio:
//!
//! - [`ChannelPlan::apply_journaled`](crate::memory::channel_plan::ChannelPlan::apply_journaled)
//!   for channels and the names of memory groups;
//! - [`Radio::compare_exchange_memory_pages_journaled`] for other memory pages,
//!   such as those with settings;
//! - [`Radio::direct_tune_journaled`] and [`Radio::direct_tune_223_journaled`]
//!   for the frequency of a band.
//!
//! The file stays, also after a change that succeeded, until
//! [`RecoveryJournal::recover`] restores the old settings or
//! [`RecoveryJournal::discard`] keeps the present ones. Until then, no other
//! change can use this file. Nothing is restored by itself.
//!
//! After an interruption, make a new connection or call [`Radio::recover_cat`],
//! then look at the [summary](RecoveryJournal::summary) and choose one of the
//! two. Do not use the radio meanwhile.
//!
//! The file has a checksum that finds damage, but no protection against a
//! person who can write it. Keep it in a directory of your own.
//!
//! # Examples
//!
//! ```rust,no_run
//! use kenwood_thd75::Radio;
//! use kenwood_thd75::recovery::{RecoveryJournal, RecoveryKind};
//! use kenwood_thd75::transport::SerialTransport;
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let mut radio = Radio::new(SerialTransport::open("/dev/ttyACM0")?);
//! let journal = RecoveryJournal::for_user(RecoveryKind::Channels)?;
//! if let Some(pending) = journal.summary()? {
//!     println!("a change of {} is pending", pending.identity.serial_number());
//!     let outcome = journal.recover_if(&mut radio, &pending).await?;
//!     println!("{outcome:?}");
//! }
//! # Ok(())
//! # }
//! ```

use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use durable_file::{Access, LockedFile, Writer};
use kenwood_transport::Transport;

use crate::memory::channel_plan::ChannelProgramError;
use crate::protocol::programming::PAGE_SIZE;
use crate::radio::programming::{McpPageExchange, McpPageExchangeError};
use crate::radio::tuning::DirectTuneError;
use crate::types::{Band, Frequency, SerialInformation};
use crate::{Radio, WritableMcpPage};

mod codec;

pub(crate) use codec::{COMPARED, ComparisonMarker, checksum};

#[cfg(test)]
pub(crate) fn test_journal() -> Result<RecoveryJournal, std::time::SystemTimeError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    // Two tests can start within one tick of the clock.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    Ok(RecoveryJournal::new(std::env::temp_dir().join(format!(
        "thd75-{}-{time}-{number}.journal",
        std::process::id()
    ))))
}

/// What a journal can undo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecoveryKind {
    /// A change of regular channels or of the names of memory groups.
    Channels,
    /// A change of any memory pages, such as those with settings.
    Pages,
    /// A direct tune. With the one at 223 MHz, the saved mode of Band B too.
    DirectTune,
}

/// What a pending change is about.
///
/// Two summaries are equal if every byte of the file is the same. Show one to
/// the user and pass it to [`RecoveryJournal::recover_if`] or
/// [`RecoveryJournal::discard_if`]: they act only on the change that was shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoverySummary {
    /// The radio (`AE`).
    pub identity: SerialInformation,
    /// What was changed.
    pub kind: RecoveryKind,
    /// The memory pages that the change writes or only compares, in ascending
    /// order.
    pub pages: Vec<WritableMcpPage>,
    /// For a direct tune: the band, the old frequency and the new one.
    pub tune: Option<(Band, Frequency, Frequency)>,
    /// Whether the radio can have been changed.
    ///
    /// If not, the program stopped before the first write, and only
    /// [`RecoveryJournal::discard`] is possible. A direct tune always says `true`.
    pub ready: bool,
    reviewed: Reviewed,
}

#[derive(Clone, PartialEq, Eq)]
struct Reviewed(Vec<u8>);

struct Loaded {
    _lock: LockedFile,
    record: Record,
    ready: bool,
    reviewed: Reviewed,
}

impl std::fmt::Debug for Reviewed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} journal bytes", self.0.len())
    }
}

/// How the old settings came back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecoveryOutcome {
    /// They were written, and read back.
    Restored,
    /// The radio had them already. Nothing was written.
    Unchanged,
}

/// Why a journal cannot be used, or a change with it failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RecoveryError {
    /// The file exists already, so an earlier change is pending.
    #[error("the journal of an earlier change is still there; finish that change first")]
    Pending,
    /// There is no such file.
    #[error("there is no journal of an earlier change")]
    Missing,
    /// The file is damaged, or it is no journal that this version can read.
    #[error("the journal cannot be read; compare the radio with a backup")]
    Invalid,
    /// The kind is not the one that was given to [`RecoveryJournal::for_user`].
    #[error("the journal is about another kind of change")]
    WrongKind,
    /// The program stopped before the first write, so there is nothing to restore;
    /// see [`RecoverySummary::ready`].
    #[error("the change stopped before anything was written, so there is nothing to set back")]
    Unconfirmed,
    /// The memory of the radio matches no step of the change, or the file is not
    /// the one that the summary describes.
    #[error(
        "the radio has neither the old nor the new settings of the journal, or the journal has \
         changed; compare the radio with a backup"
    )]
    Stale,
    /// The file cannot be created, read, saved or removed, another program is using
    /// it, or the user has no directory for it.
    #[error("the journal cannot be used: {0}")]
    Io(#[from] io::Error),
    /// The change of channels failed, or the way back from it or from a change of
    /// memory pages.
    #[error(transparent)]
    Channels(#[from] ChannelProgramError),
    /// The change of memory pages failed.
    #[error(transparent)]
    Pages(#[from] McpPageExchangeError),
    /// The direct tune, or the way back, failed.
    #[error(transparent)]
    DirectTune(#[from] DirectTuneError),
    /// The change failed before anything was written, and its file could not be
    /// removed. [`RecoveryJournal::discard`] removes it.
    #[error("{change}; nothing was written, but the journal cannot be removed: {cleanup}")]
    ChangeAndCleanup {
        /// Why nothing was written.
        #[source]
        change: Box<Self>,
        /// Why the file could not be removed.
        cleanup: io::Error,
    },
}

impl From<durable_file::Error> for RecoveryError {
    fn from(error: durable_file::Error) -> Self {
        Self::Io(error.into())
    }
}

pub(crate) struct Record {
    pub(crate) identity: SerialInformation,
    pub(crate) action: Action,
}

pub(crate) enum Action {
    Channels(Vec<McpPageExchange>),
    Pages(Vec<McpPageExchange>),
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
            Self::Pages(_) => RecoveryKind::Pages,
            Self::DirectTune(_) => RecoveryKind::DirectTune,
        }
    }
}

/// The file for one pending change.
///
/// Cloning copies only the path. A change and a recovery lock the file, so that
/// no other program uses it at the same time. The methods block the thread
/// while they read and write the disk.
///
/// A new file gets its name only when it is complete and on the disk, and it
/// never replaces another one. On Unix, the directory is synced after the file
/// was created or removed. If only this last step fails, the result is
/// [`RecoveryError::Io`] although the file is there, or gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryJournal {
    path: PathBuf,
    kind: Option<RecoveryKind>,
}

impl RecoveryJournal {
    /// Uses the file at `path`. This does not access the disk.
    ///
    /// The first change creates missing directories. On Unix only the user can open
    /// them (mode 0700) and the file (mode 0600). Use another path for each
    /// [`RecoveryKind`].
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            kind: None,
        }
    }

    /// Uses the user's file for this kind of change, as `thd75-repl` and
    /// `thd75-tui` do.
    ///
    /// Its name is `channels.journal`, `pages.journal` or `tune.journal`. Its
    /// directory is `thd75` in `$XDG_STATE_HOME`, or in `~/.local/state` if the
    /// variable is unset or not an absolute path. On Windows it is `thd75` in
    /// `%LOCALAPPDATA%`.
    ///
    /// # Errors
    ///
    /// Returns [`RecoveryError::Io`] if the user has no such directory.
    pub fn for_user(kind: RecoveryKind) -> Result<Self, RecoveryError> {
        let name = match kind {
            RecoveryKind::Channels => "channels.journal",
            RecoveryKind::Pages => "pages.journal",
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

    /// Returns the path of the file, whether or not it exists.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the kind of the pending change, or `None` if the file does not
    /// exist.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`summary`](Self::summary).
    pub fn inspect(&self) -> Result<Option<RecoveryKind>, RecoveryError> {
        Ok(self.summary()?.map(|summary| summary.kind))
    }

    /// Returns what the pending change is about, or `None` if the file does not
    /// exist.
    ///
    /// This reads and checks the whole file. It needs no radio.
    ///
    /// # Errors
    ///
    /// Returns [`RecoveryError::Io`], [`RecoveryError::Invalid`] or
    /// [`RecoveryError::WrongKind`].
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
            Action::Channels(steps) | Action::Pages(steps) => {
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

    /// Restores the settings before the change and removes the file.
    ///
    /// It must be the same radio. For channels and other memory pages, this reads
    /// all pages of the change. They must be as before the change, after it, or
    /// after one of its writes; otherwise nothing is written. For a direct tune,
    /// the band must have the old or the new frequency and otherwise the settings
    /// that the file holds. What was written is read back.
    ///
    /// After an error, or if the future is dropped, the file stays. Get the
    /// connection back, for example with [`Radio::recover_cat`], and call this
    /// again.
    ///
    /// # Errors
    ///
    /// Returns [`RecoveryError::Missing`], [`RecoveryError::Unconfirmed`],
    /// [`RecoveryError::Stale`], the errors of [`summary`](Self::summary), and
    /// [`RecoveryError::Channels`] or [`RecoveryError::DirectTune`] if the radio is
    /// another one, the settings of the band differ or a step fails. With
    /// [`RecoveryError::Io`], the radio can be restored already and only the file
    /// be left.
    pub async fn recover<T: Transport>(
        &self,
        radio: &mut Radio<T>,
    ) -> Result<RecoveryOutcome, RecoveryError> {
        self.restore(radio, None).await
    }

    /// Does the same as [`recover`](Self::recover), but only if the file still is
    /// the one that `reviewed` describes.
    ///
    /// # Errors
    ///
    /// Returns [`RecoveryError::Stale`], before anything is sent, if the file has
    /// changed, and otherwise the errors of [`recover`](Self::recover).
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
            Action::Channels(steps) | Action::Pages(steps) => {
                radio.recover_pages(&record.identity, &steps).await?
            }
            Action::DirectTune(tune) => radio.recover_tune(&record.identity, &tune).await?,
        };
        self.remove()?;
        Ok(outcome)
    }

    /// Keeps the present settings of the radio and removes the file.
    ///
    /// This needs no radio. The change cannot be undone with this file afterwards.
    ///
    /// # Errors
    ///
    /// Returns [`RecoveryError::Missing`] and the errors of
    /// [`summary`](Self::summary). A file that cannot be read is not removed.
    pub fn discard(&self) -> Result<(), RecoveryError> {
        let _loaded = self.load(None)?;
        self.remove()
    }

    /// Does the same as [`discard`](Self::discard), but only if the file still is
    /// the one that `reviewed` describes.
    ///
    /// # Errors
    ///
    /// Returns [`RecoveryError::Stale`] if the file has changed, and otherwise the
    /// errors of [`discard`](Self::discard).
    pub fn discard_if(&self, reviewed: &RecoverySummary) -> Result<(), RecoveryError> {
        let _loaded = self.load(Some(reviewed))?;
        self.remove()
    }

    pub(crate) fn remove(&self) -> Result<(), RecoveryError> {
        Ok(durable_file::remove_file(&self.path)?)
    }

    /// Removes the file of a change that failed before anything was written.
    /// Returns the error of the change, together with that of the file if there is
    /// one.
    pub(crate) fn remove_after(&self, change: RecoveryError) -> RecoveryError {
        match durable_file::remove_file(&self.path) {
            Ok(()) => change,
            Err(cleanup) => RecoveryError::ChangeAndCleanup {
                change: Box::new(change),
                cleanup: cleanup.into(),
            },
        }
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

    pub(crate) fn create(&self, record: &Record) -> Result<LockedFile, RecoveryError> {
        self.check_kind(record.action.kind())?;
        self.create_bytes(&codec::encode(record))
    }

    /// Creates the file with these bytes and returns it locked, with the position
    /// at its end.
    pub(crate) fn create_bytes(&self, bytes: &[u8]) -> Result<LockedFile, RecoveryError> {
        let pending = |error: durable_file::Error| match error.kind() {
            io::ErrorKind::AlreadyExists => RecoveryError::Pending,
            _ => error.into(),
        };
        if let Some(parent) = self.path.parent() {
            durable_file::create_directories(parent, Access::Private)?;
        }
        let mut journal = Writer::create_new(&self.path, Access::Private).map_err(pending)?;
        let file = LockedFile::new(journal.file().try_clone()?)?;
        journal.write_all(bytes)?;
        journal.finish().map_err(pending)?;
        Ok(file)
    }

    /// Writes at the end of the file that every page of the radio was compared, and
    /// syncs it. This comes before the first write to the radio.
    pub(crate) fn confirm_comparison(journal: &LockedFile) -> io::Result<()> {
        let mut file = &**journal;
        file.write_all(COMPARED)?;
        file.sync_all()
    }

    pub(crate) fn read_bytes(&self, limit: u64) -> Result<(LockedFile, Vec<u8>), RecoveryError> {
        match self.path.symlink_metadata() {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(RecoveryError::Invalid),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(RecoveryError::Missing);
            }
            Err(error) => return Err(error.into()),
        }
        let file = match OpenOptions::new().read(true).write(true).open(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(RecoveryError::Missing);
            }
            result => result?,
        };
        let mut file = LockedFile::new(file)?;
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
        let count = (&mut *file)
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
    use std::fs;

    use kenwood_transport::MockTransport;

    use super::*;
    use crate::protocol::programming;
    use crate::types::{ModelCode, SerialNumber};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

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
        let mut radio = Radio::new(MockTransport::new());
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
        let mut radio = Radio::new(MockTransport::new());
        let result = journal.recover_if(&mut radio, &original).await;
        assert!(matches!(result, Err(RecoveryError::Stale)), "{result:?}");
        radio.transport.assert_complete();
        journal.discard_if(&replacement)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_new_journal_is_locked_private_and_alone_in_its_directory()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let root = test_journal()?.path;
        let directory = root.join("state");
        let journal = RecoveryJournal::new(directory.join("tune.journal"));
        let file = journal.create_bytes(b"complete")?;

        assert_eq!(fs::read(journal.path())?, b"complete", "content");
        let other = fs::File::open(journal.path())?;
        assert!(other.try_lock().is_err(), "the new journal is not locked");
        drop(file);
        other.try_lock()?;
        for (path, mode) in [(&directory, 0o700), (&journal.path, 0o600)] {
            let found = fs::metadata(path)?.permissions().mode() & 0o777;
            assert_eq!(found, mode, "mode of {}", path.display());
        }
        let names = fs::read_dir(&directory)?.count();
        assert_eq!(names, 1, "another file stayed next to the journal");
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_journal_that_a_loss_of_power_can_undo_is_an_error_and_stays()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let directory = test_journal()?.path;
        fs::create_dir(&directory)?;
        // Without the read permission, files can be created in the directory,
        // but the directory cannot be opened for its sync.
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o300))?;
        let unrestricted = fs::File::open(&directory).is_ok();
        let journal = RecoveryJournal::new(directory.join("tune.journal"));
        let created = journal.create_bytes(b"complete");
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
        if !unrestricted {
            assert!(matches!(created, Err(RecoveryError::Io(_))), "{created:?}");
        }
        drop(created);

        assert_eq!(fs::read(journal.path())?, b"complete", "content");
        let again = journal.create_bytes(b"another");
        assert!(matches!(again, Err(RecoveryError::Pending)), "{again:?}");
        journal.remove()?;
        let left = fs::read_dir(&directory)?.count();
        assert_eq!(left, 0, "a file stayed in the directory");
        fs::remove_dir(directory)?;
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

    /// A change of a page that is full of `old` to one that is full of `new`.
    const fn change(page: WritableMcpPage, old: u8, new: u8) -> McpPageExchange {
        McpPageExchange::new(page, [old; PAGE_SIZE], [new; PAGE_SIZE])
    }

    #[test]
    fn a_record_can_hold_a_change_of_every_page() -> TestResult {
        let record = |steps: &[McpPageExchange]| -> Result<_, crate::error::ValidationError> {
            Ok(codec::encode(&Record {
                identity: SerialInformation::new(
                    SerialNumber::new("SYN00001")?,
                    ModelCode::new("K01")?,
                ),
                action: Action::Pages(steps.to_vec()),
            }))
        };
        let every_page: Vec<_> = WritableMcpPage::all()
            .map(|page| change(page, 1, 2))
            .collect();
        let mut bytes = record(&every_page)?;
        for complete in [false, true] {
            let (read, ready) = codec::decode(&bytes)?;
            assert!(
                matches!(read.action, Action::Pages(steps) if steps == every_page),
                "another change was read"
            );
            assert_eq!(ready, complete, "whether every page was compared");
            bytes.extend(COMPARED);
        }

        let page = WritableMcpPage::new(7)?;
        for wrong in [
            vec![],
            vec![change(page, 1, 1)],
            vec![change(page, 1, 2), change(page, 2, 3)],
        ] {
            let read = codec::decode(&record(&wrong)?);
            assert!(
                matches!(read, Err(RecoveryError::Invalid)),
                "{} steps were read",
                wrong.len()
            );
        }
        Ok(())
    }

    /// Scripts the start of a session in which these pages are read. Each is full
    /// of its byte.
    fn begin(mock: &mut MockTransport, pages: &[(WritableMcpPage, u8)]) {
        mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
        for &(page, byte) in pages {
            read(mock, page, byte);
        }
    }

    fn read(mock: &mut MockTransport, page: WritableMcpPage, byte: u8) {
        mock.expect(
            &programming::build_read_command(page.page()),
            programming::build_write_command(page, &[byte; PAGE_SIZE]),
        );
        mock.expect(&[programming::ACK], &[programming::ACK]);
    }

    /// Scripts the write of `new`. The page is full of `found` afterwards.
    fn write(mock: &mut MockTransport, page: WritableMcpPage, new: u8, found: u8) {
        mock.expect(
            programming::build_write_command(page, &[new; PAGE_SIZE]),
            &[programming::ACK],
        );
        read(mock, page, found);
    }

    fn tell_the_firmware(mock: &mut MockTransport) {
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"FV\r", b"FV 1.03.AZM\r");
    }

    fn identify(mock: &mut MockTransport) {
        tell_the_firmware(mock);
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    }

    fn end(mock: &mut MockTransport) {
        mock.expect(&[programming::EXIT], &[programming::ACK]);
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_of_pages_that_stopped_halfway_is_undone() -> TestResult {
        let [first, same, second] = [
            WritableMcpPage::new(0x12)?,
            WritableMcpPage::new(0x11)?,
            WritableMcpPage::new(0x10)?,
        ];
        let changes = [
            change(first, 1, 2),
            change(same, 5, 5),
            change(second, 3, 4),
        ];
        let journal = test_journal()?;
        let mut mock = MockTransport::new();
        identify(&mut mock);
        begin(&mut mock, &[(first, 1), (same, 5), (second, 3)]);
        write(&mut mock, first, 2, 2);
        // The radio did not keep the second page.
        write(&mut mock, second, 4, 3);
        end(&mut mock);
        let mut radio = Radio::new(mock);
        let stopped = radio
            .compare_exchange_memory_pages_journaled(&changes, &journal)
            .await;
        assert!(
            matches!(&stopped, Err(RecoveryError::Pages(error))
                if error.possibly_written_pages() == [first, second]),
            "{stopped:?}"
        );
        radio.transport.assert_complete();

        // As another program does it later.
        let journal = RecoveryJournal::new(journal.path());
        let pending = journal.summary()?.ok_or("the journal is gone")?;
        assert_eq!((pending.kind, pending.ready), (RecoveryKind::Pages, true));
        assert_eq!(pending.pages, [second, same, first]);
        let mut mock = MockTransport::new();
        identify(&mut mock);
        begin(&mut mock, &[(second, 3), (same, 5), (first, 2)]);
        end(&mut mock);
        identify(&mut mock);
        begin(&mut mock, &[(first, 2), (second, 3), (same, 5)]);
        write(&mut mock, first, 1, 1);
        end(&mut mock);
        let mut radio = Radio::new(mock);
        let outcome = journal.recover_if(&mut radio, &pending).await?;
        assert_eq!(outcome, RecoveryOutcome::Restored);
        assert_eq!(journal.inspect()?, None, "the journal is still there");
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_change_of_pages_that_began_leaves_a_journal() -> TestResult {
        let page = WritableMcpPage::new(0x10)?;
        let changes = [change(page, 1, 2)];
        let journal = test_journal()?;
        let mut mock = MockTransport::new();
        // The page is not as expected.
        identify(&mut mock);
        begin(&mut mock, &[(page, 9)]);
        end(&mut mock);
        // A list that changes nothing is only compared.
        tell_the_firmware(&mut mock);
        begin(&mut mock, &[(page, 1)]);
        end(&mut mock);
        identify(&mut mock);
        begin(&mut mock, &[(page, 1)]);
        write(&mut mock, page, 2, 2);
        end(&mut mock);
        let mut radio = Radio::new(mock);

        let refused = radio
            .compare_exchange_memory_pages_journaled(&changes, &journal)
            .await;
        assert!(
            matches!(&refused, Err(RecoveryError::Pages(error))
                if error.possibly_written_pages().is_empty()),
            "{refused:?}"
        );
        assert_eq!(journal.inspect()?, None, "after a refusal");
        let nothing = radio
            .compare_exchange_memory_pages_journaled(&[change(page, 1, 1)], &journal)
            .await?;
        assert_eq!((nothing, journal.inspect()?), (Vec::new(), None));
        let written = radio
            .compare_exchange_memory_pages_journaled(&changes, &journal)
            .await?;
        assert_eq!(written, [page]);
        assert_eq!(journal.inspect()?, Some(RecoveryKind::Pages));
        let again = radio
            .compare_exchange_memory_pages_journaled(&changes, &journal)
            .await;
        assert!(matches!(again, Err(RecoveryError::Pending)), "{again:?}");
        journal.discard()?;
        radio.transport.assert_complete();
        Ok(())
    }
}
