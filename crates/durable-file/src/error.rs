use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// One step of creating, replacing or removing a file or directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Step {
    /// Look whether the name is free and its directory exists.
    CheckName,
    /// Create the directory.
    CreateDirectory,
    /// Create the file, under a temporary name unless it is to grow in place.
    CreateFile,
    /// Write the content.
    Write,
    /// Put the content on the disk.
    SyncFile,
    /// Give the finished file its name.
    Publish,
    /// Remove a file, or a temporary name that is no longer needed.
    Remove,
    /// Put the changed directory on the disk.
    SyncDirectory,
}

/// What a call was to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    Save,
    Create,
    Remove,
}

/// Why a step failed.
#[derive(Debug)]
enum Cause {
    /// Something has the name already.
    NameTaken,
    /// The directory that is to hold the file does not exist.
    NoDirectory,
    /// The system refused the step.
    System(io::Error),
}

/// Why a file or directory is not on the disk as asked.
///
/// The text names the path, the outcome, the step and the cause, for example
/// `W1AW.json was not saved: there is a file with this name already`.
///
/// Its conversion into an [`io::Error`] keeps the text and the [`kind`].
///
/// [`kind`]: Self::kind
#[derive(Debug)]
pub struct Error {
    change: Change,
    path: PathBuf,
    step: Step,
    cause: Cause,
    took_effect: bool,
    left_behind: Option<PathBuf>,
}

impl Error {
    pub(crate) fn new(change: Change, path: &Path, step: Step, source: io::Error) -> Self {
        let cause = match (source.kind(), step) {
            (
                io::ErrorKind::AlreadyExists,
                Step::CheckName | Step::CreateDirectory | Step::CreateFile | Step::Publish,
            ) => Cause::NameTaken,
            (
                io::ErrorKind::NotFound,
                Step::CheckName | Step::CreateDirectory | Step::CreateFile,
            ) => Cause::NoDirectory,
            _ => Cause::System(source),
        };
        Self {
            change,
            path: path.to_owned(),
            step,
            cause,
            took_effect: false,
            left_behind: None,
        }
    }

    /// The same failure, after the change itself was made.
    pub(crate) const fn after_the_change(mut self) -> Self {
        self.took_effect = true;
        self
    }

    /// The same failure, with something that could not be removed after it. The
    /// first one that is named stays.
    pub(crate) fn leaving(mut self, path: PathBuf) -> Self {
        let _path = self.left_behind.get_or_insert(path);
        self
    }

    /// The file or directory that the call was about.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The step that failed.
    #[must_use]
    pub const fn step(&self) -> Step {
        self.step
    }

    /// The kind of the cause.
    ///
    /// [`io::ErrorKind::AlreadyExists`] always means that the name of a new
    /// file or directory is taken, and [`io::ErrorKind::NotFound`] from a call
    /// that creates something that the directory for it does not exist.
    #[must_use]
    pub fn kind(&self) -> io::ErrorKind {
        match &self.cause {
            Cause::NameTaken => io::ErrorKind::AlreadyExists,
            Cause::NoDirectory => io::ErrorKind::NotFound,
            Cause::System(source) => source.kind(),
        }
    }

    /// Whether the change was made before the failure: the complete file has
    /// its name, or the file to remove is gone. What is missing then is that
    /// the change survives a loss of power, or that the temporary name is
    /// removed.
    ///
    /// When this is `false`, whatever had the name before still has it.
    #[must_use]
    pub const fn took_effect(&self) -> bool {
        self.took_effect
    }

    /// A file or directory that was made on the way and could not be removed:
    /// the temporary file, or an empty file or directory with the name itself.
    #[must_use]
    pub fn left_behind(&self) -> Option<&Path> {
        self.left_behind.as_deref()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = self.path.display();
        let done = match self.change {
            Change::Save => "saved",
            Change::Create => "created",
            Change::Remove => "removed",
        };
        if self.took_effect {
            write!(formatter, "{path} was {done}, but ")?;
            match self.step {
                Step::SyncDirectory => formatter.write_str("a loss of power can undo that")?,
                _ => formatter.write_str("its temporary file could not be removed")?,
            }
        } else {
            write!(formatter, "{path} was not {done}")?;
        }
        match &self.cause {
            Cause::NameTaken if self.step == Step::CreateDirectory => {
                formatter.write_str(": there is a file or folder with this name already")?;
            }
            Cause::NameTaken => {
                formatter.write_str(": there is a file with this name already")?;
            }
            Cause::NoDirectory => formatter.write_str(": its folder does not exist")?,
            Cause::System(source) => {
                if !self.took_effect
                    && let Some(step) = self.step.failure()
                {
                    write!(formatter, ": {step}")?;
                }
                write!(formatter, ": {source}")?;
            }
        }
        self.left_behind.as_ref().map_or(Ok(()), |left| {
            write!(formatter, "; {} is left there", left.display())
        })
    }
}

impl std::error::Error for Error {
    /// The error of the system. A taken name and a missing directory have none:
    /// the text says all there is.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.cause {
            Cause::NameTaken | Cause::NoDirectory => None,
            Cause::System(source) => Some(source),
        }
    }
}

impl From<Error> for io::Error {
    fn from(error: Error) -> Self {
        Self::new(error.kind(), error)
    }
}

impl Step {
    /// What could not be done, unless the outcome says it already.
    const fn failure(self) -> Option<&'static str> {
        match self {
            Self::CreateDirectory | Self::Remove => None,
            Self::CheckName => Some("its name could not be looked up"),
            Self::CreateFile => Some("no file could be created in its folder"),
            Self::Write => Some("its content could not be written"),
            Self::SyncFile => Some("its content could not be put on the disk"),
            Self::Publish => Some("the finished file could not get its name"),
            Self::SyncDirectory => Some("its folder could not be put on the disk"),
        }
    }
}
