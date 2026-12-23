use std::collections::TryReserveError;
use std::path::PathBuf;

/// Why a recording was not saved, or not completely.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// There is no memory for the archive.
    #[error("no memory for the archive: {0}")]
    Allocation(#[from] TryReserveError),
    /// The stem and all its numbered variants belong to other recordings. The
    /// path is the directory with the stem.
    #[error("no free name for {0}: the numbered ones are taken too")]
    NamesTaken(PathBuf),
    /// A directory or a file could not be saved.
    ///
    /// Without its metadata a recording is not complete, but files that were
    /// saved before the failure stay.
    #[error(transparent)]
    Save(#[from] durable_file::Error),
    /// The metadata could not be written as JSON. The files that were saved
    /// before it stay.
    #[error("the metadata could not be written as JSON: {0}")]
    Metadata(#[from] serde_json::Error),
    /// The recording is complete, but a step after that failed. Its metadata
    /// has the path that [`durable_file::Error::path`] names.
    ///
    /// Look there before the recording is saved again: that makes a second one.
    #[error("the recording is complete: {0}")]
    MetadataVisible(#[source] durable_file::Error),
}
