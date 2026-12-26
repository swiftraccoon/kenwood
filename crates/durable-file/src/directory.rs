use std::fs::{self, File};
use std::io;
use std::path::Path;

use crate::access::new_directory;
use crate::error::Change;
use crate::{Access, Error, Hook, Step};

/// Create a directory that does not exist yet, in one that does.
///
/// On Unix the name is on the disk when this returns.
///
/// # Errors
///
/// Returns an [`Error`] of the kind [`AlreadyExists`] when there is a file or
/// directory with this name, of the kind [`NotFound`] when the directory that
/// is to hold it does not exist, and of another kind when the system refuses a
/// step. No directory is made then; [`Error::left_behind`] names one that could
/// not be removed again.
///
/// [`AlreadyExists`]: io::ErrorKind::AlreadyExists
/// [`NotFound`]: io::ErrorKind::NotFound
pub fn create_directory(path: impl AsRef<Path>, access: Access) -> Result<(), Error> {
    create_directory_with(path.as_ref(), access, &mut |_, _| Ok(()))
}

/// Create a directory and those above it, as far as they do not exist yet.
///
/// `access` applies to each new directory; one that exists stays as it is. On
/// Unix the names of the new directories are on the disk when this returns.
///
/// # Errors
///
/// Returns an [`Error`] of the kind [`AlreadyExists`] when a file has the name
/// of one of the directories, and of another kind when the system refuses a
/// step. The directories that were made before the failure stay.
///
/// [`AlreadyExists`]: io::ErrorKind::AlreadyExists
pub fn create_directories(path: impl AsRef<Path>, access: Access) -> Result<(), Error> {
    create_directories_with(path.as_ref(), access, &mut |_, _| Ok(()))
}

pub(crate) fn create_directory_with(
    path: &Path,
    access: Access,
    before: &mut Hook<'_>,
) -> Result<(), Error> {
    before(Step::CreateDirectory, path)
        .and_then(|()| new_directory(access).create(path))
        .map_err(|source| Error::new(Change::Create, path, Step::CreateDirectory, source))?;
    sync_directory_of(path, before).map_err(|source| {
        // A directory that stays would pass for one whose name is on the disk
        // when the call is repeated.
        let error = Error::new(Change::Create, path, Step::SyncDirectory, source);
        match before(Step::Remove, path).and_then(|()| fs::remove_dir(path)) {
            Ok(()) => error,
            Err(_) => error.leaving(path.to_owned()),
        }
    })
}

pub(crate) fn create_directories_with(
    path: &Path,
    access: Access,
    before: &mut Hook<'_>,
) -> Result<(), Error> {
    let mut missing = Vec::new();
    let mut directory = path;
    while !directory.as_os_str().is_empty() && !directory.is_dir() {
        missing.push(directory);
        directory = directory.parent().unwrap_or_else(|| Path::new(""));
    }
    for directory in missing.into_iter().rev() {
        match create_directory_with(directory, access, before) {
            // Another process made it in the meantime.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && directory.is_dir() => {}
            result => result?,
        }
    }
    Ok(())
}

/// Put the names in the directory that holds `path` on the disk.
///
/// Only Unix has a call for that; elsewhere this does nothing.
pub(crate) fn sync_directory_of(path: &Path, before: &mut Hook<'_>) -> io::Result<()> {
    let directory = directory_of(path);
    before(Step::SyncDirectory, directory)?;
    if cfg!(unix) {
        File::open(directory)?.sync_all()?;
    }
    Ok(())
}

/// The directory that holds `path`.
pub(crate) fn directory_of(path: &Path) -> &Path {
    path.parent()
        .filter(|directory| !directory.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}
