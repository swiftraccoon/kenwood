//! The error of this crate.

use std::path::PathBuf;

/// Why something could not be extracted, read, compared or saved.
#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    /// A version, a language file, a manifest or the path of an output is not
    /// valid.
    #[error("invalid input: {message}")]
    InvalidInput {
        /// What is wrong.
        message: String,
    },
    /// The program has a form that this crate does not know, or two manifests are
    /// of different radios.
    #[error("{message}")]
    UnsupportedLayout {
        /// What was found and where, mostly with the class and the method.
        message: String,
    },
    /// A file or a directory could not be read or written, or the decompiler could
    /// not be started.
    #[error("cannot {operation} {}: {source}", path.display())]
    Io {
        /// What was tried, such as `read source`.
        operation: &'static str,
        /// The file or directory.
        path: PathBuf,
        /// Error of the system.
        #[source]
        source: std::io::Error,
    },
    /// A text is not the JSON of a manifest.
    #[error("cannot {operation} manifest: {source}")]
    Json {
        /// `parse` or `serialize`.
        operation: &'static str,
        /// The error with its line and column.
        #[source]
        source: serde_json::Error,
    },
    /// An error of another part, with the place where it happened.
    #[error("{context}: {source}")]
    Source {
        /// What was being done.
        context: String,
        /// The error.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// An output does not have the content that it should have.
    #[error("generated output differs: {}", path.display())]
    GenerationMismatch {
        /// The output.
        path: PathBuf,
    },
    /// An output could not be saved.
    #[error("{source}{}", replaced_before(published))]
    Publication {
        /// Outputs that already have their new content.
        published: Vec<PathBuf>,
        /// Why the next one could not be saved.
        #[source]
        source: durable_file::Error,
    },
}

impl From<durable_file::Error> for ExtractError {
    /// An error before any output was replaced.
    fn from(source: durable_file::Error) -> Self {
        Self::Publication {
            published: Vec::new(),
            source,
        }
    }
}

fn replaced_before(published: &[PathBuf]) -> String {
    if published.is_empty() {
        return String::new();
    }
    format!("; replaced before that: {published:?}")
}

impl ExtractError {
    /// Create an [`UnsupportedLayout`](Self::UnsupportedLayout) with this message.
    pub fn new(message: impl Into<String>) -> Self {
        Self::UnsupportedLayout {
            message: message.into(),
        }
    }

    pub(crate) fn io(
        operation: &'static str,
        path: &std::path::Path,
        source: std::io::Error,
    ) -> Self {
        Self::Io {
            operation,
            path: path.to_owned(),
            source,
        }
    }

    pub(crate) fn source(
        context: impl Into<String>,
        source: impl std::error::Error + Send + Sync + 'static,
    ) -> Self {
        Self::Source {
            context: context.into(),
            source: Box::new(source),
        }
    }
}

/// Result of this crate.
pub type Result<T> = std::result::Result<T, ExtractError>;

/// Create an [`ExtractError::UnsupportedLayout`] from a format string.
macro_rules! extract_error {
    ($($arg:tt)*) => {
        $crate::error::ExtractError::new(format!($($arg)*))
    };
}
pub(crate) use extract_error;
