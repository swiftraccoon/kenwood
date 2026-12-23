//! Files that one program at a time uses.

use std::fs::File;
use std::io;
use std::ops::{Deref, DerefMut};

/// An open file with a lock: no other program that locks it can use it until
/// this value is dropped.
///
/// A locked [`File`] that is only closed can stay locked a moment longer. A
/// program that is being started has a copy of every open file until it runs,
/// and the lock lasts as long as one of the copies. This type unlocks the file
/// for all of them.
///
/// ```
/// use std::fs::File;
/// use std::io::ErrorKind;
///
/// use durable_file::LockedFile;
///
/// # let directory = tempfile::tempdir()?;
/// # let path = directory.path().join("journal");
/// let file = LockedFile::new(File::create(&path)?)?;
/// let error = LockedFile::new(File::open(&path)?);
/// assert!(error.is_err_and(|error| error.kind() == ErrorKind::WouldBlock));
/// drop(file);
/// let file = LockedFile::new(File::open(&path)?)?;
/// # drop(file);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct LockedFile(File);

impl LockedFile {
    /// Lock an open file, without waiting.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::WouldBlock`] if the file is locked already, also
    /// by this program, and the error of the system if it cannot be locked.
    pub fn new(file: File) -> io::Result<Self> {
        file.try_lock()?;
        Ok(Self(file))
    }
}

impl Deref for LockedFile {
    type Target = File;

    fn deref(&self) -> &File {
        &self.0
    }
}

impl DerefMut for LockedFile {
    fn deref_mut(&mut self) -> &mut File {
        &mut self.0
    }
}

impl Drop for LockedFile {
    fn drop(&mut self) {
        // Closing the file comes next, and ends the lock too unless there is a copy.
        let _unlocked = self.0.unlock();
    }
}
