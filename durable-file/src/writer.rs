use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::access::new_file;
use crate::directory::{directory_of, sync_directory_of};
use crate::error::Change;
use crate::file::{check_name, check_names_a_file};
use crate::{Access, Error, Hook, Step};

/// Temporary names that are tried in a directory before a file is given up.
pub(crate) const NAME_ATTEMPTS: usize = 1024;

/// A file whose content comes in parts.
///
/// It is written under a temporary name in the directory of its final name.
/// [`finish`] puts the content on the disk and gives the file its name. A
/// writer that is dropped before that removes the temporary file, and the
/// directory is as it was.
///
/// [`finish`]: Self::finish
///
/// ```
/// use std::io::Write as _;
///
/// use durable_file::{Access, Writer};
///
/// # let directory = tempfile::tempdir()?;
/// # let path = directory.path().join("heard.csv");
/// let mut writer = Writer::create_new(&path, Access::Standard)?;
/// for callsign in ["W1AW", "N0CALL"] {
///     writeln!(writer, "{callsign}")?;
/// }
/// assert!(!path.exists());
/// writer.finish()?;
/// assert_eq!(std::fs::read(&path)?, b"W1AW\nN0CALL\n");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
#[must_use = "a writer that is not finished leaves nothing"]
pub struct Writer {
    path: PathBuf,
    target: Target,
    access: Access,
    // Declared before the temporary name: a writer that is dropped closes the
    // file before it removes the name.
    file: File,
    temporary: Temporary,
}

/// Whose name the finished file gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// One that nothing else has.
    New,
    /// That of the file it replaces, if there is one.
    Replaced,
}

impl Writer {
    /// Begin a file that must not exist yet, in a directory that does.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] of the kind [`AlreadyExists`] when there is a file
    /// with this name, of the kind [`NotFound`] when its directory does not
    /// exist, and of another kind when no file can be created there.
    ///
    /// [`AlreadyExists`]: io::ErrorKind::AlreadyExists
    /// [`NotFound`]: io::ErrorKind::NotFound
    pub fn create_new(path: impl AsRef<Path>, access: Access) -> Result<Self, Error> {
        Self::begin(path.as_ref(), Target::New, access, &mut |_, _| Ok(()))
    }

    /// Begin a file that takes the place of the one with this name, if there is
    /// one.
    ///
    /// The new file has the permissions that `access` gives, whatever the old
    /// one has. A symbolic link with this name is replaced, not followed.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] of the kind [`NotFound`] when the directory of the
    /// file does not exist, and of another kind when no file can be created
    /// there.
    ///
    /// [`NotFound`]: io::ErrorKind::NotFound
    pub fn replace(path: impl AsRef<Path>, access: Access) -> Result<Self, Error> {
        Self::begin(path.as_ref(), Target::Replaced, access, &mut |_, _| Ok(()))
    }

    /// The name that the finished file gets.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The open file, for what [`Write`] does not offer: to set its length or
    /// its permissions, to lock it, or to read back what was written.
    ///
    /// It is open for reading and writing. A clone of it stays open after
    /// [`finish`](Self::finish), and keeps a lock.
    #[must_use]
    pub const fn file(&self) -> &File {
        &self.file
    }

    /// Put the content on the disk and give the file its name.
    ///
    /// On Unix the name is on the disk too when this returns.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] when a step fails, of the kind
    /// [`AlreadyExists`](io::ErrorKind::AlreadyExists) when something else got
    /// the name of a new file in the meantime. The temporary file is removed.
    /// [`Error::took_effect`] tells whether the complete file has its name
    /// nevertheless; if not, whatever had the name still has it.
    pub fn finish(self) -> Result<(), Error> {
        self.finish_with(&mut |_, _| Ok(()))
    }

    pub(crate) fn begin(
        path: &Path,
        target: Target,
        access: Access,
        before: &mut Hook<'_>,
    ) -> Result<Self, Error> {
        static NEXT_NUMBER: AtomicU64 = AtomicU64::new(0);

        match target {
            Target::New => check_name(Change::Save, path, before)?,
            Target::Replaced => check_names_a_file(Change::Save, path)?,
        }
        let (file, temporary) = before(Step::CreateFile, path)
            .and_then(|()| Temporary::create(directory_of(path), access, &NEXT_NUMBER))
            .map_err(|source| Error::new(Change::Save, path, Step::CreateFile, source))?;
        Ok(Self {
            path: path.to_owned(),
            target,
            access,
            file,
            temporary,
        })
    }

    /// Write `contents` as the whole content, and finish.
    pub(crate) fn finish_with_contents(
        mut self,
        contents: &[u8],
        before: &mut Hook<'_>,
    ) -> Result<(), Error> {
        match before(Step::Write, &self.path).and_then(|()| self.file.write_all(contents)) {
            Ok(()) => self.finish_with(before),
            Err(source) => {
                let error = Error::new(Change::Save, &self.path, Step::Write, source);
                Err(self.abandon(error, before))
            }
        }
    }

    fn finish_with(mut self, before: &mut Hook<'_>) -> Result<(), Error> {
        if let Err(error) = self.sync_file(before).and_then(|()| self.publish(before)) {
            return Err(self.abandon(error, before));
        }
        let Self {
            path,
            file,
            temporary,
            ..
        } = self;
        drop(file);
        let removed = temporary.remove(before);
        let synced = sync_directory_of(&path, before);
        let failed =
            |step, source| Error::new(Change::Save, &path, step, source).after_the_change();
        match (synced, removed) {
            (Ok(()), Ok(())) => Ok(()),
            (Ok(()), Err((left, source))) => Err(failed(Step::Remove, source).leaving(left)),
            (Err(source), Ok(())) => Err(failed(Step::SyncDirectory, source)),
            (Err(source), Err((left, _))) => Err(failed(Step::SyncDirectory, source).leaving(left)),
        }
    }

    fn sync_file(&self, before: &mut Hook<'_>) -> Result<(), Error> {
        before(Step::SyncFile, &self.path)
            .and_then(|()| self.file.sync_all())
            .map_err(|source| Error::new(Change::Save, &self.path, Step::SyncFile, source))
    }

    /// Give the file its name.
    fn publish(&mut self, before: &mut Hook<'_>) -> Result<(), Error> {
        let Self {
            path,
            target,
            access,
            temporary,
            ..
        } = self;
        let path = path.as_path();
        let failed = |source| Error::new(Change::Save, path, Step::Publish, source);
        if *target == Target::Replaced {
            return temporary.rename(path, before).map_err(failed);
        }
        let linked =
            before(Step::Publish, path).and_then(|()| fs::hard_link(&temporary.path, path));
        match linked {
            Err(source) if source.kind() != io::ErrorKind::AlreadyExists => {}
            linked => return linked.map_err(failed),
        }
        // No hard links here, as on a FAT or exFAT card. An empty file takes
        // the name first, which fails when something else has it. A renaming
        // alone would replace that.
        drop(new_file(*access).open(path).map_err(failed)?);
        temporary.rename(path, before).map_err(|source| {
            let error = failed(source);
            match before(Step::Remove, path).and_then(|()| fs::remove_file(path)) {
                Ok(()) => error,
                Err(_) => error.leaving(path.to_owned()),
            }
        })
    }

    /// Remove the temporary file after `error`.
    fn abandon(self, error: Error, before: &mut Hook<'_>) -> Error {
        let Self {
            file, temporary, ..
        } = self;
        drop(file);
        match temporary.remove(before) {
            Ok(()) => error,
            Err((left, _)) => error.leaving(left),
        }
    }
}

impl Write for Writer {
    fn write(&mut self, contents: &[u8]) -> io::Result<usize> {
        self.file.write(contents)
    }

    fn write_vectored(&mut self, contents: &[io::IoSlice<'_>]) -> io::Result<usize> {
        self.file.write_vectored(contents)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// The name of an unfinished file, removed when this is dropped.
#[derive(Debug)]
pub(crate) struct Temporary {
    pub(crate) path: PathBuf,
    /// Whether the file has lost the name already.
    gone: bool,
}

impl Temporary {
    /// Create an empty file in `directory`, under the next name that is free.
    ///
    /// The process and `numbers` make a name that no other writer uses. One
    /// that is taken all the same is the rest of a program that was killed.
    pub(crate) fn create(
        directory: &Path,
        access: Access,
        numbers: &AtomicU64,
    ) -> io::Result<(File, Self)> {
        for _ in 0..NAME_ATTEMPTS {
            let number = numbers.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!(".durable-file-{}-{number}.tmp", std::process::id()));
            match new_file(access).open(&path) {
                Ok(file) => return Ok((file, Self { path, gone: false })),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other(format!(
            "{NAME_ATTEMPTS} names for a temporary file are taken"
        )))
    }

    /// Give the file the name `path` instead. A file that had it is gone.
    fn rename(&mut self, path: &Path, before: &mut Hook<'_>) -> io::Result<()> {
        before(Step::Publish, path)?;
        fs::rename(&self.path, path)?;
        self.gone = true;
        Ok(())
    }

    /// Remove the name if the file still has it. A failure tells which file
    /// stays.
    fn remove(mut self, before: &mut Hook<'_>) -> Result<(), (PathBuf, io::Error)> {
        if self.gone {
            return Ok(());
        }
        self.gone = true;
        before(Step::Remove, &self.path)
            .and_then(|()| fs::remove_file(&self.path))
            .map_err(|source| (std::mem::take(&mut self.path), source))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if !self.gone {
            let _removed = fs::remove_file(&self.path);
        }
    }
}
