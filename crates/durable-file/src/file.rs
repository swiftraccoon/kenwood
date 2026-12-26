use std::fs::{self, File};
use std::io;
use std::path::Path;

use crate::access::new_file;
use crate::directory::{directory_of, sync_directory_of};
use crate::error::Change;
use crate::writer::{Target, Writer};
use crate::{Access, Error, Hook, Step};

/// Write a file that does not exist yet.
///
/// The content and, on Unix, the name are on the disk when this returns.
///
/// # Errors
///
/// Returns an [`Error`] of the kind [`AlreadyExists`] when there is a file with
/// this name, of the kind [`NotFound`] when its directory does not exist, and
/// of another kind when the system refuses a step. The file is not there then,
/// unless [`Error::took_effect`] says so.
///
/// [`AlreadyExists`]: io::ErrorKind::AlreadyExists
/// [`NotFound`]: io::ErrorKind::NotFound
pub fn create_new(
    path: impl AsRef<Path>,
    contents: impl AsRef<[u8]>,
    access: Access,
) -> Result<(), Error> {
    let (path, contents) = (path.as_ref(), contents.as_ref());
    save_with(path, contents, Target::New, access, &mut |_, _| Ok(()))
}

/// Write a file in place of the one with this name, if there is one.
///
/// Every reader sees either the old content or the new one. The content and, on
/// Unix, the name are on the disk when this returns.
///
/// The new file has the permissions that `access` gives, whatever the old one
/// has. A symbolic link with this name is replaced, not followed.
///
/// # Errors
///
/// Returns an [`Error`] of the kind [`NotFound`] when the directory of the file
/// does not exist, and of another kind when the system refuses a step. The old
/// file is as it was then, unless [`Error::took_effect`] says that the new one
/// has its name.
///
/// [`NotFound`]: io::ErrorKind::NotFound
pub fn replace(
    path: impl AsRef<Path>,
    contents: impl AsRef<[u8]>,
    access: Access,
) -> Result<(), Error> {
    let (path, contents) = (path.as_ref(), contents.as_ref());
    save_with(path, contents, Target::Replaced, access, &mut |_, _| Ok(()))
}

/// Create an empty file that does not exist yet, and return it open for reading
/// and writing.
///
/// This is for a file that grows in place, such as a journal or a recording:
/// the name is taken from the start, and on Unix it is on the disk when this
/// returns. The caller writes the content and calls [`File::sync_all`] where it
/// has to be on the disk.
///
/// # Errors
///
/// Returns an [`Error`] of the kind [`AlreadyExists`] when there is a file with
/// this name, of the kind [`NotFound`] when its directory does not exist, and
/// of another kind when the system refuses a step. The file is not there then;
/// [`Error::left_behind`] names one that could not be removed again.
///
/// [`AlreadyExists`]: io::ErrorKind::AlreadyExists
/// [`NotFound`]: io::ErrorKind::NotFound
pub fn create_empty(path: impl AsRef<Path>, access: Access) -> Result<File, Error> {
    create_empty_with(path.as_ref(), access, &mut |_, _| Ok(()))
}

/// Check that [`create_new`] can take this name: nothing has it, and its
/// directory exists.
///
/// This tells a user early that a long operation could not save its result.
/// [`create_new`] checks again.
///
/// # Errors
///
/// Returns an [`Error`] of the kind [`AlreadyExists`] when there is a file with
/// this name, of the kind [`NotFound`] when its directory does not exist, and
/// of another kind when the system does not tell.
///
/// [`AlreadyExists`]: io::ErrorKind::AlreadyExists
/// [`NotFound`]: io::ErrorKind::NotFound
pub fn check_new(path: impl AsRef<Path>) -> Result<(), Error> {
    check_name(Change::Save, path.as_ref(), &mut |_, _| Ok(()))
}

/// Remove a file.
///
/// On Unix it cannot come back after a loss of power when this returns.
///
/// # Errors
///
/// Returns an [`Error`] when the system refuses a step, of the kind
/// [`NotFound`](io::ErrorKind::NotFound) when there is no such file.
/// [`Error::took_effect`] tells whether the file is gone nevertheless.
pub fn remove_file(path: impl AsRef<Path>) -> Result<(), Error> {
    remove_file_with(path.as_ref(), &mut |_, _| Ok(()))
}

pub(crate) fn save_with(
    path: &Path,
    contents: &[u8],
    target: Target,
    access: Access,
    before: &mut Hook<'_>,
) -> Result<(), Error> {
    Writer::begin(path, target, access, before)?.finish_with_contents(contents, before)
}

pub(crate) fn create_empty_with(
    path: &Path,
    access: Access,
    before: &mut Hook<'_>,
) -> Result<File, Error> {
    let failed = |step, source| Error::new(Change::Create, path, step, source);
    check_name(Change::Create, path, before)?;
    let file = before(Step::CreateFile, path)
        .and_then(|()| new_file(access).open(path))
        .map_err(|source| failed(Step::CreateFile, source))?;
    let error = match before(Step::SyncFile, path).and_then(|()| file.sync_all()) {
        Err(source) => failed(Step::SyncFile, source),
        Ok(()) => match sync_directory_of(path, before) {
            Err(source) => failed(Step::SyncDirectory, source),
            Ok(()) => return Ok(file),
        },
    };
    drop(file);
    match before(Step::Remove, path).and_then(|()| fs::remove_file(path)) {
        Ok(()) => Err(error),
        Err(_) => Err(error.leaving(path.to_owned())),
    }
}

/// Check that `path` ends in the name of a file, unlike `..` or an empty path.
pub(crate) fn check_names_a_file(change: Change, path: &Path) -> Result<(), Error> {
    if path.file_name().is_some() {
        return Ok(());
    }
    let source = io::Error::new(io::ErrorKind::InvalidInput, "the path names no file");
    Err(Error::new(change, path, Step::CheckName, source))
}

/// Check that `path` names a file, that nothing has the name, and that its
/// directory exists.
pub(crate) fn check_name(change: Change, path: &Path, before: &mut Hook<'_>) -> Result<(), Error> {
    check_names_a_file(change, path)?;
    let failed = |source| Error::new(change, path, Step::CheckName, source);
    before(Step::CheckName, path).map_err(failed)?;
    match fs::symlink_metadata(path) {
        Ok(_) => Err(failed(io::ErrorKind::AlreadyExists.into())),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(failed(error)),
        Err(_) if directory_of(path).is_dir() => Ok(()),
        Err(error) => Err(failed(error)),
    }
}

pub(crate) fn remove_file_with(path: &Path, before: &mut Hook<'_>) -> Result<(), Error> {
    let failed = |step, source| Error::new(Change::Remove, path, step, source);
    before(Step::Remove, path)
        .and_then(|()| fs::remove_file(path))
        .map_err(|source| failed(Step::Remove, source))?;
    sync_directory_of(path, before)
        .map_err(|source| failed(Step::SyncDirectory, source).after_the_change())
}
