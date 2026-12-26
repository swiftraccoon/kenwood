//! The files of the profiles.
//!
//! `<name>.profile` holds a profile in up to 45 bytes:
//!
//! | Bytes | Content |
//! |---|---|
//! | 8 | `D75PROF` and the version 1 |
//! | 1 | number of the name: 1 `home`, 2 `mobile`, 3 `travel`, 4 `emergency` |
//! | 2 for each setting | number of the [`ProfileField`], ascending, and its stored number |
//! | 4 | CRC-32 of all bytes before, little-endian |
//!
//! `pending.journal` holds a change in up to 332 bytes:
//!
//! | Bytes | Content |
//! |---|---|
//! | 8 | `D75UNDO` and the version 1 |
//! | 8 | serial number of the radio |
//! | 3 | model code |
//! | 256 | the page before the change |
//! | up to 45 | the profile, as in its own file |
//! | 4 | CRC-32 of all bytes before, little-endian |
//! | 0 to 8 | the mark that the page was compared with the radio, added right before the first write |

use std::path::PathBuf;

use durable_file::{Access, LockedFile};

use super::{
    OperatingProfile, PAGE_SIZE, Prepared, ProfileChange, ProfileError, ProfileField, ProfileSlot,
    ProfileValue, RecoveryError, SerialInformation, WritableMcpPage,
};
use crate::recovery::{ComparisonMarker, RecoveryJournal, checksum};
use crate::types::{ModelCode, SerialNumber};

/// Begins the file of a profile.
const PROFILE_MAGIC: &[u8; 8] = b"D75PROF\x01";
/// Begins the file of a change.
const JOURNAL_MAGIC: &[u8; 8] = b"D75UNDO\x01";
/// Size of the largest profile.
const PROFILE_LIMIT: u64 = 45;
/// Size of the largest change.
const JOURNAL_LIMIT: u64 = 332;

/// What stands between the first 8 bytes and the CRC, if both are right.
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

/// A change that waits for [`ProfileStore::rollback`] or
/// [`ProfileStore::accept`], as [`ProfileStore::pending`] returns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileRollback {
    pub(super) identity: SerialInformation,
    pub(super) prepared: Prepared,
    marker: ComparisonMarker,
}

impl ProfileRollback {
    /// The name of the applied profile.
    #[must_use]
    pub const fn slot(&self) -> ProfileSlot {
        self.prepared.profile.slot()
    }

    /// Serial number and model code of the radio.
    #[must_use]
    pub const fn identity(&self) -> &SerialInformation {
        &self.identity
    }

    /// The changed settings, with the old value in `before`.
    #[must_use]
    pub fn changes(&self) -> &[ProfileChange] {
        &self.prepared.changes
    }

    /// The page that the change wrote.
    #[must_use]
    pub const fn pages(&self) -> &[WritableMcpPage] {
        &self.prepared.pages
    }

    /// Whether the change can be taken back. `false` means that the program ended
    /// before the page was compared with the radio; look at the settings of the
    /// radio, then call [`ProfileStore::accept`].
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
        // The new page is made from the old one and the profile, so a damaged
        // file cannot put other bytes on it.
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

/// A directory with up to four profiles and the file of a change.
///
/// The file of a change holds the serial number of the radio and a page of its
/// settings, so keep the directory private. On Unix, only the user can open the
/// files (mode 0600).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileStore {
    directory: PathBuf,
}

impl ProfileStore {
    /// Uses this directory. Saving makes it if it is missing.
    #[must_use]
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    /// Uses the directory `profiles` beside the files of
    /// [`RecoveryJournal::for_user`].
    ///
    /// # Errors
    ///
    /// [`ProfileError::Storage`] if the user has no such directory.
    pub fn for_user() -> Result<Self, ProfileError> {
        Ok(Self::new(
            RecoveryJournal::user_directory()?.join("profiles"),
        ))
    }

    /// The file of a profile, whether it exists or not.
    #[must_use]
    pub fn path(&self, slot: ProfileSlot) -> PathBuf {
        self.directory.join(format!("{slot}.profile"))
    }

    /// The file of the change.
    pub(super) fn journal(&self) -> RecoveryJournal {
        RecoveryJournal::new(self.directory.join("pending.journal"))
    }

    /// Saves a new profile. It never replaces one; [`replace_if`](Self::replace_if)
    /// does.
    ///
    /// # Errors
    ///
    /// [`ProfileError::Occupied`] if there is a profile under this name,
    /// [`ProfileError::Storage`] if the file cannot be made or synced. If only the
    /// directory cannot be synced, the file is there nevertheless.
    pub fn save(&self, profile: &OperatingProfile) -> Result<(), ProfileError> {
        let path = RecoveryJournal::new(self.path(profile.slot));
        match path.create_bytes(&profile.encode()) {
            Ok(_) => Ok(()),
            Err(RecoveryError::Pending) => Err(ProfileError::Occupied(profile.slot)),
            Err(error) => Err(error.into()),
        }
    }

    /// Reads a profile.
    ///
    /// # Errors
    ///
    /// [`ProfileError::Missing`] if there is none under this name,
    /// [`ProfileError::InvalidFile`] if the file is damaged or belongs to another
    /// name, [`ProfileError::Schema`] if a number is no value of its menu and
    /// [`ProfileError::Storage`] if the file cannot be read.
    pub fn load(&self, slot: ProfileSlot) -> Result<OperatingProfile, ProfileError> {
        let (_lock, profile) = self.open(slot)?;
        Ok(profile)
    }

    /// Reads and locks the file of a profile.
    fn open(&self, slot: ProfileSlot) -> Result<(LockedFile, OperatingProfile), ProfileError> {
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

    /// Locks the file of a profile that must still be `expected`.
    pub(super) fn checked(&self, expected: &OperatingProfile) -> Result<LockedFile, ProfileError> {
        let (lock, actual) = self.open(expected.slot)?;
        if &actual != expected {
            return Err(ProfileError::SlotChanged);
        }
        Ok(lock)
    }

    /// Replaces the profile `reviewed`, as [`load`](Self::load) returned it, with
    /// another one of the same name. The file changes in one step.
    ///
    /// # Errors
    ///
    /// [`ProfileError::SlotChanged`] if the names differ or if the saved profile is
    /// no longer `reviewed`, and the errors of [`load`](Self::load).
    /// [`ProfileError::Storage`] if the new file cannot be written; if only the
    /// directory cannot be synced, the file is replaced nevertheless.
    pub fn replace_if(
        &self,
        reviewed: &OperatingProfile,
        replacement: &OperatingProfile,
    ) -> Result<(), ProfileError> {
        if reviewed.slot != replacement.slot {
            return Err(ProfileError::SlotChanged);
        }
        let _lock = self.checked(reviewed)?;
        durable_file::replace(
            self.path(reviewed.slot),
            replacement.encode(),
            Access::Private,
        )
        .map_err(|error| RecoveryError::from(error).into())
    }

    /// Reads the change that waits, or returns `None`. It sends nothing to a radio.
    ///
    /// # Errors
    ///
    /// [`ProfileError::InvalidFile`] if the file is damaged,
    /// [`ProfileError::Schema`] if a number is no value of its menu and
    /// [`ProfileError::Storage`] if the file cannot be read.
    pub fn pending(&self) -> Result<Option<ProfileRollback>, ProfileError> {
        let (_lock, bytes) = match self.journal().read_bytes(JOURNAL_LIMIT) {
            Err(RecoveryError::Missing) => return Ok(None),
            Err(RecoveryError::Invalid) => return Err(ProfileError::InvalidFile),
            result => result?,
        };
        Ok(Some(ProfileRollback::decode(&bytes)?))
    }

    /// Locks the file of the change, which must still be `reviewed`.
    pub(super) fn check_journal(
        &self,
        reviewed: &ProfileRollback,
    ) -> Result<LockedFile, ProfileError> {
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

    /// Keeps the new settings and removes the file of the change. It sends nothing
    /// to a radio.
    ///
    /// # Errors
    ///
    /// [`ProfileError::JournalChanged`] if the change is no longer `reviewed`, and
    /// the errors of [`pending`](Self::pending).
    pub fn accept(&self, reviewed: &ProfileRollback) -> Result<(), ProfileError> {
        let _lock = self.check_journal(reviewed)?;
        Ok(self.journal().remove()?)
    }
}
