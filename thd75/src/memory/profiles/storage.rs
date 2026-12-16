//! Bounded, versioned preference slots and restart records.

use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{
    OperatingProfile, PAGE_SIZE, Prepared, ProfileChange, ProfileError, ProfileField, ProfileSlot,
    ProfileValue, RecoveryError, SerialInformation, WritableMcpPage,
};
use crate::recovery::{ComparisonMarker, RecoveryJournal, checksum};
use crate::types::{ModelCode, SerialNumber};

const PROFILE_MAGIC: &[u8; 8] = b"D75PROF\x01";
const JOURNAL_MAGIC: &[u8; 8] = b"D75UNDO\x01";
const PROFILE_LIMIT: u64 = 45;
const JOURNAL_LIMIT: u64 = 332;

fn payload(bytes: &[u8], magic: [u8; 8]) -> Result<&[u8], ProfileError> {
    let (raw, crc) = bytes
        .split_last_chunk::<4>()
        .ok_or(ProfileError::InvalidFile)?;
    if checksum(raw) != u32::from_le_bytes(*crc) {
        return Err(ProfileError::InvalidFile);
    }
    raw.strip_prefix(&magic).ok_or(ProfileError::InvalidFile)
}

impl OperatingProfile {
    fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::from(*PROFILE_MAGIC);
        bytes.push(self.slot as u8);
        for (field, value) in self.values() {
            bytes.extend([field as u8, value.as_raw()]);
        }
        bytes.extend(checksum(&bytes).to_le_bytes());
        bytes
    }

    fn decode(bytes: &[u8]) -> Result<Self, ProfileError> {
        let (&id, records) = payload(bytes, *PROFILE_MAGIC)?
            .split_first()
            .ok_or(ProfileError::InvalidFile)?;
        let slot = ProfileSlot::ALL
            .into_iter()
            .find(|&slot| slot as u8 == id)
            .ok_or(ProfileError::InvalidFile)?;
        let (records, remainder) = records.as_chunks::<2>();
        if records.is_empty() || records.len() > ProfileField::ALL.len() || !remainder.is_empty() {
            return Err(ProfileError::InvalidFile);
        }
        let mut values = Vec::with_capacity(records.len());
        for &[key, raw] in records {
            let field = ProfileField::ALL
                .into_iter()
                .find(|&field| field as u8 == key)
                .ok_or(ProfileError::InvalidFile)?;
            if values
                .last()
                .is_some_and(|previous: &ProfileValue| previous.field() >= field)
            {
                return Err(ProfileError::InvalidFile);
            }
            values.push(ProfileValue::new(field, raw)?);
        }
        Ok(Self { slot, values })
    }
}

/// A pending profile application. Equality covers the full original page,
/// selected preferences, radio identity and comparison status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileRollback {
    pub(super) identity: SerialInformation,
    pub(super) prepared: Prepared,
    marker: ComparisonMarker,
}

impl ProfileRollback {
    /// Applied profile name.
    #[must_use]
    pub const fn slot(&self) -> ProfileSlot {
        self.prepared.profile.slot()
    }

    /// Radio serial and model bound to this change.
    #[must_use]
    pub const fn identity(&self) -> &SerialInformation {
        &self.identity
    }

    /// Planned changes, in the original direction.
    #[must_use]
    pub fn changes(&self) -> &[ProfileChange] {
        &self.prepared.changes
    }

    /// Complete pages guarded for restoration.
    #[must_use]
    pub const fn pages(&self) -> &[WritableMcpPage] {
        &self.prepared.pages
    }

    /// Whether all original page comparisons were confirmed. An absent or
    /// partial marker blocks restoration. Review the backup before accepting
    /// current settings.
    #[must_use]
    pub const fn ready(&self) -> bool {
        self.marker.complete()
    }

    pub(super) fn encode(identity: &SerialInformation, prepared: &Prepared) -> Vec<u8> {
        let mut bytes = Vec::from(*JOURNAL_MAGIC);
        bytes.extend(identity.serial_number().as_str().as_bytes());
        bytes.extend(identity.model_code().as_str().as_bytes());
        bytes.extend(prepared.exchange.expected());
        bytes.extend(prepared.profile.encode());
        bytes.extend(checksum(&bytes).to_le_bytes());
        bytes
    }

    fn decode(bytes: &[u8]) -> Result<Self, ProfileError> {
        let (raw, marker) = ComparisonMarker::split(bytes).ok_or(ProfileError::InvalidFile)?;
        let data = raw
            .strip_prefix(JOURNAL_MAGIC)
            .ok_or(ProfileError::InvalidFile)?;
        let (serial, data) = data
            .split_first_chunk::<{ SerialNumber::WIRE_LEN }>()
            .ok_or(ProfileError::InvalidFile)?;
        let (model, data) = data
            .split_first_chunk::<{ ModelCode::WIRE_LEN }>()
            .ok_or(ProfileError::InvalidFile)?;
        let serial =
            SerialNumber::new(std::str::from_utf8(serial).map_err(|_| ProfileError::InvalidFile)?)
                .map_err(|_| ProfileError::InvalidFile)?;
        let model =
            ModelCode::new(std::str::from_utf8(model).map_err(|_| ProfileError::InvalidFile)?)
                .map_err(|_| ProfileError::InvalidFile)?;
        let (page, profile) = data
            .split_first_chunk::<PAGE_SIZE>()
            .ok_or(ProfileError::InvalidFile)?;
        // Only a validated profile may produce replacement bytes. The file
        // carries no addresses, commands or arbitrary replacement page.
        let prepared = OperatingProfile::decode(profile)?.prepare(page)?;
        if prepared.changes.is_empty() {
            return Err(ProfileError::InvalidFile);
        }
        Ok(Self {
            identity: SerialInformation::new(serial, model),
            prepared,
            marker,
        })
    }
}

/// Four preference files and one pending journal in a trusted private
/// directory.
///
/// No profile names come from paths. Synchronous reads are
/// limited to 45 bytes per slot and 332 bytes per journal. Checksums
/// detect file corruption. Keep the directory protected from other writers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileStore {
    directory: PathBuf,
}

impl ProfileStore {
    /// Use the given directory. The first save creates missing directories.
    #[must_use]
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    /// Use the `profiles` subdirectory below the user state directory
    /// selected by [`RecoveryJournal::for_user`].
    ///
    /// # Errors
    ///
    /// Returns [`ProfileError::Storage`] if no user directory is available.
    pub fn for_user() -> Result<Self, ProfileError> {
        Ok(Self::new(
            RecoveryJournal::user_directory()?.join("profiles"),
        ))
    }

    /// File path for this named slot.
    #[must_use]
    pub fn path(&self, slot: ProfileSlot) -> PathBuf {
        self.directory.join(format!("{slot}.profile"))
    }

    pub(super) fn journal(&self) -> RecoveryJournal {
        RecoveryJournal::new(self.directory.join("pending.journal"))
    }

    /// Create and sync a new slot without replacing an existing file.
    /// Unix files request mode 0600. An interrupted creation can leave
    /// an incomplete file that subsequent loads reject.
    ///
    /// # Errors
    ///
    /// Returns [`ProfileError::Occupied`] for an existing slot or
    /// [`ProfileError::Storage`] on creation, locking or sync failure.
    pub fn save(&self, profile: &OperatingProfile) -> Result<(), ProfileError> {
        let path = RecoveryJournal::new(self.path(profile.slot));
        match path.create_bytes(&profile.encode()) {
            Ok(_) => Ok(()),
            Err(RecoveryError::Pending) => Err(ProfileError::Occupied(profile.slot)),
            Err(error) => Err(error.into()),
        }
    }

    /// Read a named profile and validate its version, checksum, field
    /// order, slot and every stored value.
    ///
    /// # Errors
    ///
    /// Returns [`ProfileError::Missing`] for a vacant slot or a storage,
    /// file format or catalog error for an unreadable or invalid profile.
    pub fn load(&self, slot: ProfileSlot) -> Result<OperatingProfile, ProfileError> {
        let (_lock, profile) = self.open(slot)?;
        Ok(profile)
    }

    fn open(&self, slot: ProfileSlot) -> Result<(File, OperatingProfile), ProfileError> {
        let path = RecoveryJournal::new(self.path(slot));
        let (lock, bytes) = match path.read_bytes(PROFILE_LIMIT) {
            Err(RecoveryError::Missing) => return Err(ProfileError::Missing(slot)),
            Err(RecoveryError::Invalid) => return Err(ProfileError::InvalidFile),
            result => result?,
        };
        let profile = OperatingProfile::decode(&bytes)?;
        if profile.slot != slot {
            return Err(ProfileError::InvalidFile);
        }
        Ok((lock, profile))
    }

    pub(super) fn checked(&self, expected: &OperatingProfile) -> Result<File, ProfileError> {
        let (lock, actual) = self.open(expected.slot)?;
        if &actual != expected {
            return Err(ProfileError::SlotChanged);
        }
        Ok(lock)
    }

    /// Replace only a previously reviewed slot. Syncs an exclusive
    /// temporary file before renaming it over the locked original.
    ///
    /// # Errors
    ///
    /// Returns [`ProfileError::SlotChanged`] if the names differ or the
    /// saved profile changed. Also propagates load, staging and rename
    /// failures. A directory sync error can follow a successful rename.
    pub fn replace_if(
        &self,
        reviewed: &OperatingProfile,
        replacement: &OperatingProfile,
    ) -> Result<(), ProfileError> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        if reviewed.slot != replacement.slot {
            return Err(ProfileError::SlotChanged);
        }
        let _lock = self.checked(reviewed)?;
        let staging = RecoveryJournal::new(self.directory.join(format!(
            ".{}-{}-{}.new",
            reviewed.slot,
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        )));
        let _new = staging.create_bytes(&replacement.encode())?;
        if let Err(error) = fs::rename(staging.path(), self.path(reviewed.slot)) {
            let _cleanup = staging.remove();
            return Err(RecoveryError::Io(error).into());
        }
        #[cfg(unix)]
        staging.sync_parent().map_err(RecoveryError::Io)?;
        Ok(())
    }

    /// Read the pending identity and changes without accessing a radio.
    /// Returns `None` for an absent journal.
    ///
    /// # Errors
    ///
    /// Returns storage, format or menu validation errors for an unreadable
    /// or malformed journal.
    pub fn pending(&self) -> Result<Option<ProfileRollback>, ProfileError> {
        let (_lock, bytes) = match self.journal().read_bytes(JOURNAL_LIMIT) {
            Err(RecoveryError::Missing) => return Ok(None),
            Err(RecoveryError::Invalid) => return Err(ProfileError::InvalidFile),
            result => result?,
        };
        Ok(Some(ProfileRollback::decode(&bytes)?))
    }

    pub(super) fn check_journal(&self, reviewed: &ProfileRollback) -> Result<File, ProfileError> {
        let (lock, bytes) = match self.journal().read_bytes(JOURNAL_LIMIT) {
            Err(RecoveryError::Missing) => return Err(ProfileError::JournalChanged),
            Err(RecoveryError::Invalid) => return Err(ProfileError::InvalidFile),
            result => result?,
        };
        if ProfileRollback::decode(&bytes)? != *reviewed {
            return Err(ProfileError::JournalChanged);
        }
        Ok(lock)
    }

    /// Keep current settings and permanently remove the reviewed journal.
    /// Performs no radio I/O.
    ///
    /// # Errors
    ///
    /// Returns [`ProfileError::JournalChanged`] on replacement or removal,
    /// plus validation or storage errors as in [`Self::pending`].
    pub fn accept(&self, reviewed: &ProfileRollback) -> Result<(), ProfileError> {
        let _lock = self.check_journal(reviewed)?;
        Ok(self.journal().remove()?)
    }
}
