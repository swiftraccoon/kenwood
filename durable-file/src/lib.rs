#![doc = include_str!("../README.md")]

use std::io;
use std::path::Path;

pub use access::Access;
pub use directory::{create_directories, create_directory};
pub use error::{Error, Step};
pub use file::{check_new, create_empty, create_new, remove_file, replace};
pub use lock::LockedFile;
pub use writer::Writer;

mod access;
mod directory;
mod error;
mod file;
mod lock;
mod writer;

#[cfg(test)]
mod tests;

/// Called before each step with the path that the step is about. An error it
/// returns is taken for the failure of that step: the tests make every step
/// fail this way, and the public functions pass a hook that does nothing.
type Hook<'a> = dyn FnMut(Step, &Path) -> io::Result<()> + 'a;
