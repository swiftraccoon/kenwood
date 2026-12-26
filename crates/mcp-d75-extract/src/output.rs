//! Saves generated files, or compares them with what they should have.

use std::io::Write as _;
use std::path::Path;

use durable_file::{Access, Writer};

use crate::error::{ExtractError, Result};

/// Save several files, each given as its path and its content.
///
/// All contents are on the disk before the first file is replaced. Then each
/// file is replaced in one step, in the given order. Missing directories are
/// created first.
///
/// # Errors
///
/// Returns [`ExtractError::InvalidInput`] if a path is there and is not a
/// regular file, or if two paths are the same file. No file is replaced then,
/// nor if a content cannot be written. If a file cannot be replaced,
/// [`ExtractError::Publication`] names those that are new already; the same
/// call completes the others later.
pub fn write_outputs(outputs: &[(&Path, &str)]) -> Result<()> {
    let mut written: Vec<Writer> = Vec::with_capacity(outputs.len());
    for &(path, content) in outputs {
        let output = write(path, content)?;
        if written.iter().any(|other| other.path() == output.path()) {
            return Err(ExtractError::InvalidInput {
                message: format!("duplicate output destination: {}", output.path().display()),
            });
        }
        written.push(output);
    }
    replace(written)
}

/// Check that every file has its content already. Nothing is written.
///
/// # Errors
///
/// Returns [`ExtractError::GenerationMismatch`] for the first file with another
/// content and [`ExtractError::Io`] for one that cannot be read.
pub fn check_outputs(outputs: &[(&Path, &str)]) -> Result<()> {
    for &(path, content) in outputs {
        let existing = std::fs::read_to_string(path)
            .map_err(|error| ExtractError::io("read checked output", path, error))?;
        if existing != content {
            return Err(ExtractError::GenerationMismatch {
                path: path.to_owned(),
            });
        }
    }
    Ok(())
}

/// Write the content next to its destination.
fn write(path: &Path, content: &str) -> Result<Writer> {
    let name = path.file_name().ok_or_else(|| ExtractError::InvalidInput {
        message: format!("output path needs a file name: {}", path.display()),
    })?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    durable_file::create_directories(parent, Access::Standard)?;
    // The same file always has the same path here.
    let destination = parent
        .canonicalize()
        .map_err(|error| ExtractError::io("resolve output directory", parent, error))?
        .join(name);
    match std::fs::symlink_metadata(&destination) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(ExtractError::InvalidInput {
                message: format!("output must be a regular file: {}", destination.display()),
            });
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(ExtractError::io("inspect output", &destination, error)),
    }
    let mut output = Writer::replace(&destination, Access::Standard)?;
    output
        .write_all(content.as_bytes())
        .map_err(|error| ExtractError::io("write output", &destination, error))?;
    Ok(output)
}

fn replace(written: Vec<Writer>) -> Result<()> {
    let mut published = Vec::with_capacity(written.len());
    for output in written {
        let destination = output.path().to_owned();
        if let Err(source) = output.finish() {
            return Err(ExtractError::Publication { published, source });
        }
        published.push(destination);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn preparation_failure_preserves_both_existing_outputs() -> TestResult {
        let directory = tempfile::tempdir()?;
        let first = directory.path().join("manifest.json");
        let second = directory.path().join("registry.rs");
        std::fs::write(&first, "old manifest")?;
        std::fs::write(&second, "old registry")?;
        let same = directory.path().join(".").join("manifest.json");
        for other in [directory.path(), &same] {
            let result = write_outputs(&[(&first, "new manifest"), (other, "new registry")]);
            assert!(
                matches!(result, Err(ExtractError::InvalidInput { .. })),
                "{}: {result:?}",
                other.display()
            );
        }
        assert_eq!(std::fs::read(&first)?, b"old manifest", "first output");
        assert_eq!(std::fs::read(&second)?, b"old registry", "second output");
        assert_eq!(
            std::fs::read_dir(directory.path())?.count(),
            2,
            "nothing else is left"
        );
        Ok(())
    }

    #[test]
    fn replacement_failure_retains_source_and_exact_publication_progress() -> TestResult {
        let directory = tempfile::tempdir()?;
        let first = directory.path().join("manifest.json");
        let second = directory.path().join("registry.rs");
        std::fs::write(&first, "old manifest")?;
        let written = vec![
            write(&first, "new manifest")?,
            write(&second, "new registry")?,
        ];
        // A directory takes the name before the file gets it.
        std::fs::create_dir(&second)?;
        let error = replace(written)
            .err()
            .ok_or("publication unexpectedly succeeded")?;
        assert!(
            std::error::Error::source(&error).is_some(),
            "I/O source lost"
        );
        let ExtractError::Publication { published, source } = &error else {
            return Err(format!("wrong publication error: {error:?}").into());
        };
        assert_eq!(published, &[first.canonicalize()?], "what is done");
        assert_eq!(source.path(), second.canonicalize()?, "what is not");
        assert!(!source.took_effect(), "{source:?}");
        let message = error.to_string();
        assert!(
            message.contains("registry.rs was not saved")
                && message.contains("replaced before that: ")
                && message.contains("manifest.json"),
            "what is done and what is not: {message}"
        );
        assert_eq!(std::fs::read(&first)?, b"new manifest", "first output");
        assert!(second.is_dir(), "the directory is still there");
        Ok(())
    }
}
