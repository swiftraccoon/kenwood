use std::fs::{DirBuilder, OpenOptions};

/// Who may use a new file or directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Access {
    /// Whom the system lets by default: on Unix the mode that the umask leaves,
    /// on Windows the permissions of the directory that holds it.
    Standard,
    /// Only the user who runs the program: on Unix mode 0600, and 0700 for a
    /// directory. Windows has no modes; there it is the same as
    /// [`Self::Standard`].
    Private,
}

/// Options that create a file, and fail when the name is taken.
pub(crate) fn new_file(access: Access) -> OpenOptions {
    let mut options = OpenOptions::new();
    let _options = options.read(true).write(true).create_new(true);
    match access {
        #[cfg(unix)]
        Access::Private => {
            use std::os::unix::fs::OpenOptionsExt as _;

            let _options = options.mode(0o600);
        }
        _ => {}
    }
    options
}

/// Options that create one directory.
pub(crate) fn new_directory(access: Access) -> DirBuilder {
    let builder = DirBuilder::new();
    match access {
        #[cfg(unix)]
        Access::Private => {
            use std::os::unix::fs::DirBuilderExt as _;

            let mut builder = builder;
            let _builder = builder.mode(0o700);
            builder
        }
        _ => builder,
    }
}
