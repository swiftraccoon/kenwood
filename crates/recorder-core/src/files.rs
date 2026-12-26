use std::io;
use std::path::{Path, PathBuf};

use durable_file::Access;
use serde::Serialize;

use crate::Error;

/// The extension of the archive, which is saved first.
const ARCHIVE: &str = "ambe";
/// The extension of the decoded audio.
const AUDIO: &str = "wav";
/// The extension of the metadata, which is saved last.
const METADATA: &str = "json";

/// The files of one recording. They have the same stem, which no other
/// recording in the directory has.
///
/// | File | Content | Saved by |
/// | --- | --- | --- |
/// | `<stem>.ambe` | the frames as received | [`create`](Self::create) |
/// | `<stem>.wav` | the decoded audio | [`add_audio`](Self::add_audio) |
/// | `<stem>.json` | the metadata | [`finish`](Self::finish) |
///
/// Each file appears whole or not at all, and none replaces another. The
/// metadata comes last: a recording is complete when it has its `.json` file.
/// The other files alone are left over from a failure.
#[derive(Debug)]
#[must_use = "a recording is complete when `finish` has saved its metadata"]
pub struct RecordingFiles {
    directory: PathBuf,
    stem: String,
}

impl RecordingFiles {
    /// Save the archive of a new recording, and with it take the stem.
    ///
    /// The directory is created if it does not exist. If another recording has
    /// the stem, the next free one of [`numbered_names`] is taken; that holds
    /// for recorders that save at the same moment too.
    ///
    /// `stem` becomes part of a file name as it is. Make its parts with
    /// [`file_name_part`](crate::file_name_part) from text that was received or
    /// configured.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NamesTaken`] when no stem is free, and [`Error::Save`]
    /// when the directory or the archive could not be saved.
    pub fn create(directory: &Path, stem: &str, archive: &[u8]) -> Result<Self, Error> {
        durable_file::create_directories(directory, Access::Standard)?;
        for stem in numbered_names(stem) {
            let files = Self {
                directory: directory.to_owned(),
                stem,
            };
            match files.take_stem(archive) {
                Ok(()) => return Ok(files),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(Error::NamesTaken(directory.join(stem)))
    }

    /// The file name of the archive, without its directory.
    #[must_use]
    pub fn archive_name(&self) -> String {
        self.name(ARCHIVE)
    }

    /// Save the decoded audio.
    ///
    /// The archive has all that is needed to decode it again, so the recording
    /// is worth finishing without it. Tell in the metadata when it is missing.
    ///
    /// # Errors
    ///
    /// Returns a [`durable_file::Error`] when the file could not be saved.
    pub fn add_audio(&self, wav: &[u8]) -> Result<(), durable_file::Error> {
        durable_file::create_new(self.path(AUDIO), wav, Access::Standard)
    }

    /// Save the metadata, as indented JSON, and return its path. The recording
    /// is complete then.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Metadata`] when it cannot be written as JSON,
    /// [`Error::Save`] when the file could not be saved, and
    /// [`Error::MetadataVisible`] when the file is there and a step after that
    /// failed.
    pub fn finish(self, metadata: &impl Serialize) -> Result<PathBuf, Error> {
        let path = self.path(METADATA);
        let document = serde_json::to_vec_pretty(metadata)?;
        match durable_file::create_new(&path, document, Access::Standard) {
            Ok(()) => Ok(path),
            Err(error) if error.took_effect() => Err(Error::MetadataVisible(error)),
            Err(error) => Err(Error::Save(error)),
        }
    }

    /// Save the archive, unless another recording has a file with this stem.
    fn take_stem(&self, archive: &[u8]) -> Result<(), durable_file::Error> {
        // Every recorder creates the archive first, and only one of them can.
        // The other two are there without it when somebody removed the archive.
        durable_file::check_new(self.path(AUDIO))?;
        durable_file::check_new(self.path(METADATA))?;
        durable_file::create_new(self.path(ARCHIVE), archive, Access::Standard)
    }

    fn path(&self, extension: &str) -> PathBuf {
        self.directory.join(self.name(extension))
    }

    fn name(&self, extension: &str) -> String {
        format!("{}.{extension}", self.stem)
    }
}

/// The names to try one after the other when a file may have the first one:
/// `name`, then `name-1` to `name-999`.
pub fn numbered_names(name: &str) -> impl Iterator<Item = String> {
    let numbered = (1..1000_u16).map(move |number| format!("{name}-{number}"));
    std::iter::once(name.to_owned()).chain(numbered)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::sync::Barrier;

    use serde_json::json;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The names in a directory, in order.
    fn names(directory: &Path) -> io::Result<Vec<String>> {
        let mut names = fs::read_dir(directory)?
            .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
            .collect::<io::Result<Vec<String>>>()?;
        names.sort();
        Ok(names)
    }

    #[test]
    fn a_recording_grows_from_its_archive_to_its_metadata() -> TestResult {
        let root = tempfile::tempdir()?;
        let directory = root.path().join("REF030-C").join("2026-01-02");

        let files = RecordingFiles::create(&directory, "stem", b"frames")?;
        assert_eq!(names(&directory)?, ["stem.ambe"], "the archive is first");
        assert_eq!(files.archive_name(), "stem.ambe", "the name it got");

        files.add_audio(b"samples")?;
        assert_eq!(
            names(&directory)?,
            ["stem.ambe", "stem.wav"],
            "the audio is second"
        );

        let path = files.finish(&json!({ "station": "W1AW" }))?;
        assert_eq!(path, directory.join("stem.json"), "the metadata is last");
        assert_eq!(
            names(&directory)?,
            ["stem.ambe", "stem.json", "stem.wav"],
            "nothing else stays in the directory"
        );
        assert_eq!(fs::read(directory.join("stem.ambe"))?, b"frames", "archive");
        assert_eq!(fs::read(directory.join("stem.wav"))?, b"samples", "audio");
        assert_eq!(
            fs::read_to_string(path)?,
            "{\n  \"station\": \"W1AW\"\n}",
            "metadata"
        );
        Ok(())
    }

    #[test]
    fn a_stem_is_taken_when_any_of_its_files_is_there() -> TestResult {
        for extension in [ARCHIVE, AUDIO, METADATA] {
            let directory = tempfile::tempdir()?;
            let other = directory.path().join(format!("stem.{extension}"));
            fs::write(&other, b"another recording")?;
            for expected in ["stem-1.ambe", "stem-2.ambe"] {
                let files = RecordingFiles::create(directory.path(), "stem", b"frames")?;
                assert_eq!(files.archive_name(), expected, "beside a .{extension}");
            }
            assert_eq!(
                fs::read(&other)?,
                b"another recording",
                "the .{extension} file stays as it is"
            );
        }
        Ok(())
    }

    #[test]
    fn recorders_that_save_at_the_same_moment_get_different_stems() -> TestResult {
        let directory = tempfile::tempdir()?;
        let recorders = 8_u8;
        let start = Barrier::new(usize::from(recorders));
        let results: Vec<_> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..recorders)
                .map(|recorder| {
                    let (start, directory) = (&start, directory.path());
                    scope.spawn(move || {
                        let _waited = start.wait();
                        let files = RecordingFiles::create(directory, "stem", &[recorder; 9])?;
                        files.add_audio(&[recorder; 5])?;
                        files.finish(&recorder).map(|path| (recorder, path))
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(std::thread::ScopedJoinHandle::join)
                .collect()
        });
        let mut paths = BTreeSet::new();
        for result in results {
            let (recorder, path) = result.map_err(|_| "a recorder panicked")??;
            assert_eq!(
                (
                    fs::read(path.with_extension(ARCHIVE))?,
                    fs::read(path.with_extension(AUDIO))?,
                    fs::read_to_string(&path)?,
                ),
                (vec![recorder; 9], vec![recorder; 5], recorder.to_string()),
                "the three files at {} are of one recorder",
                path.display()
            );
            assert!(paths.insert(path), "each recording has its own stem");
        }
        assert_eq!(
            names(directory.path())?.len(),
            3 * usize::from(recorders),
            "three files each, and nothing else"
        );
        Ok(())
    }

    #[test]
    fn a_file_that_appears_meanwhile_is_not_replaced() -> TestResult {
        let directory = tempfile::tempdir()?;
        let files = RecordingFiles::create(directory.path(), "stem", b"frames")?;
        for extension in [AUDIO, METADATA] {
            fs::write(files.path(extension), b"somebody else's")?;
        }
        let audio = files.add_audio(b"samples");
        assert!(
            matches!(&audio, Err(error) if error.kind() == io::ErrorKind::AlreadyExists),
            "the audio has no place: {audio:?}"
        );
        let metadata = files.finish(&json!({}));
        assert!(
            matches!(&metadata, Err(Error::Save(error)) if error.kind() == io::ErrorKind::AlreadyExists),
            "the recording is not complete: {metadata:?}"
        );
        for name in ["stem.wav", "stem.json"] {
            assert_eq!(
                fs::read(directory.path().join(name))?,
                b"somebody else's",
                "{name} stays as it is"
            );
        }
        Ok(())
    }

    #[test]
    fn a_thousand_recordings_with_one_stem_are_enough() -> TestResult {
        let directory = tempfile::tempdir()?;
        for name in numbered_names("stem") {
            fs::write(directory.path().join(format!("{name}.json")), b"")?;
        }
        assert_eq!(names(directory.path())?.len(), 1000, "names that are tried");
        let result = RecordingFiles::create(directory.path(), "stem", b"frames");
        assert!(
            matches!(&result, Err(Error::NamesTaken(path)) if *path == directory.path().join("stem")),
            "the search ends: {result:?}"
        );
        assert_eq!(names(directory.path())?.len(), 1000, "nothing is added");
        Ok(())
    }

    #[test]
    fn metadata_that_is_no_json_leaves_the_recording_incomplete() -> TestResult {
        let directory = tempfile::tempdir()?;
        let files = RecordingFiles::create(directory.path(), "stem", b"frames")?;
        // The keys of a JSON object are strings.
        let result = files.finish(&std::collections::BTreeMap::from([(b"key", 1)]));
        assert!(
            matches!(result, Err(Error::Metadata(_))),
            "an array is no key: {result:?}"
        );
        assert_eq!(names(directory.path())?, ["stem.ambe"], "no metadata file");
        Ok(())
    }

    #[test]
    fn a_directory_that_cannot_be_made_is_an_error() -> TestResult {
        let root = tempfile::tempdir()?;
        let file = root.path().join("REF030-C");
        fs::write(&file, b"")?;
        let result = RecordingFiles::create(&file.join("2026-01-02"), "stem", b"frames");
        assert!(
            matches!(&result, Err(Error::Save(error)) if error.path() == file),
            "a file has the name of a directory: {result:?}"
        );
        Ok(())
    }

    #[cfg(unix)]
    mod unix {
        use std::fs::{Permissions, set_permissions};
        use std::os::unix::fs::PermissionsExt as _;

        use super::*;

        #[test]
        fn an_archive_that_is_not_saved_takes_no_stem() -> TestResult {
            let directory = tempfile::tempdir()?;
            set_permissions(directory.path(), Permissions::from_mode(0o500))?;
            // The mode does not hold for a user who may do everything.
            let restricted = fs::write(directory.path().join("probe"), b"").is_err();
            let result = RecordingFiles::create(directory.path(), "stem", b"frames");
            set_permissions(directory.path(), Permissions::from_mode(0o700))?;
            if restricted {
                assert!(
                    matches!(&result, Err(Error::Save(error)) if !error.took_effect()),
                    "the archive has no place: {result:?}"
                );
                assert!(names(directory.path())?.is_empty(), "nothing is left");
            }
            Ok(())
        }

        #[test]
        fn metadata_that_a_loss_of_power_can_undo_is_reported_as_visible() -> TestResult {
            let directory = tempfile::tempdir()?;
            let files = RecordingFiles::create(directory.path(), "stem", b"frames")?;
            // Files can be made in this directory, but it cannot be opened,
            // which putting a name on the disk needs.
            set_permissions(directory.path(), Permissions::from_mode(0o300))?;
            let restricted = fs::File::open(directory.path()).is_err();
            let result = files.finish(&json!({}));
            set_permissions(directory.path(), Permissions::from_mode(0o700))?;
            if restricted {
                let path = directory.path().join("stem.json");
                assert!(
                    matches!(&result, Err(Error::MetadataVisible(error)) if error.path() == path),
                    "the metadata is there, but not for certain: {result:?}"
                );
                assert_eq!(fs::read(path)?, b"{}", "the metadata is complete");
            }
            Ok(())
        }
    }
}
