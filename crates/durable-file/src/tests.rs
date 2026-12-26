use std::fs;
use std::io::{self, Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

use crate::directory::{create_directories_with, create_directory_with, directory_of};
use crate::error::Change;
use crate::file::{create_empty_with, remove_file_with, save_with};
use crate::writer::{NAME_ATTEMPTS, Target, Temporary};
use crate::{
    Access, Error, LockedFile, Step, Writer, check_new, create_directories, create_directory,
    create_empty, create_new, remove_file, replace,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A hook that fails `step`, and with it every later removal if `keep` is set.
fn failing(step: Step, keep: bool) -> impl FnMut(Step, &Path) -> io::Result<()> {
    let mut failed = false;
    move |current, _| {
        if current == step || (keep && failed && current == Step::Remove) {
            failed = true;
            Err(io::Error::other(format!("{current:?} was refused")))
        } else {
            Ok(())
        }
    }
}

/// A hook that fails the first `count` times that a file is to get its name, as
/// a file system without hard links does once.
fn without_names(count: usize) -> impl FnMut(Step, &Path) -> io::Result<()> {
    let mut left = count;
    move |step, _| {
        if step == Step::Publish && left > 0 {
            left -= 1;
            Err(io::ErrorKind::Unsupported.into())
        } else {
            Ok(())
        }
    }
}

/// The names in `directory`, sorted.
fn names(directory: &Path) -> io::Result<Vec<String>> {
    let mut names = fs::read_dir(directory)?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect::<io::Result<Vec<_>>>()?;
    names.sort();
    Ok(names)
}

fn error_of<T>(result: Result<T, Error>) -> Result<Error, &'static str> {
    result.err().ok_or("the call succeeded")
}

#[test]
fn a_new_file_has_its_whole_content_and_leaves_nothing_else() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("W1AW.json");
    create_new(&path, "{}", Access::Standard)?;
    assert_eq!(fs::read(&path)?, b"{}", "content");
    assert_eq!(names(directory.path())?, ["W1AW.json"], "files");
    Ok(())
}

#[test]
fn a_clone_of_the_open_file_keeps_its_lock() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("journal.jsonl");
    let mut writer = Writer::create_new(&path, Access::Standard)?;
    writer.write_all(b"one\n")?;
    let mut file = LockedFile::new(writer.file().try_clone()?)?;
    writer.finish()?;
    let taken = LockedFile::new(fs::File::open(&path)?);
    assert!(
        matches!(&taken, Err(error) if error.kind() == io::ErrorKind::WouldBlock),
        "{taken:?}"
    );
    file.write_all(b"two\n")?;
    drop(file);
    assert_eq!(fs::read(&path)?, b"one\ntwo\n", "content");
    Ok(())
}

#[test]
fn a_dropped_lock_is_gone_although_a_copy_of_the_file_is_open() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("journal.jsonl");
    let file = LockedFile::new(create_empty(&path, Access::Standard)?)?;
    let copy = file.try_clone()?;
    let taken = LockedFile::new(fs::File::open(&path)?);
    assert!(
        matches!(&taken, Err(error) if error.kind() == io::ErrorKind::WouldBlock),
        "{taken:?}"
    );
    drop(file);
    let _free = LockedFile::new(fs::File::open(&path)?)?;
    drop(copy);
    Ok(())
}

/// Check that no call gives the name `path` to something new.
fn check_taken(path: &Path) -> TestResult {
    let directory = path.parent().ok_or("no directory")?;
    let before = names(directory)?;
    for error in [
        error_of(create_new(path, b"lost", Access::Standard))?,
        error_of(create_empty(path, Access::Standard).map(drop))?,
        error_of(Writer::create_new(path, Access::Standard).map(drop))?,
        error_of(create_directory(path, Access::Standard))?,
        error_of(check_new(path))?,
    ] {
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(error.path(), path, "{error}");
        assert!(!error.took_effect(), "{error}");
        assert_eq!(error.left_behind(), None, "{error}");
    }
    assert_eq!(names(directory)?, before, "files");
    Ok(())
}

#[test]
fn whatever_has_the_name_of_something_new_stays() -> TestResult {
    let directory = tempfile::tempdir()?;
    let file = directory.path().join("file");
    fs::write(&file, b"kept")?;
    let folder = directory.path().join("folder");
    fs::create_dir(&folder)?;
    check_taken(&file)?;
    check_taken(&folder)?;
    assert_eq!(fs::read(&file)?, b"kept", "content");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_link_to_nothing_has_its_name_too() -> TestResult {
    let directory = tempfile::tempdir()?;
    let nothing = directory.path().join("nothing");
    let link = directory.path().join("link");
    std::os::unix::fs::symlink(&nothing, &link)?;
    check_taken(&link)?;
    assert!(!nothing.exists(), "the link was followed");
    Ok(())
}

#[test]
fn a_name_that_is_taken_in_the_meantime_is_not_given_away() -> TestResult {
    for links in [true, false] {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("W1AW.json");
        let mut taken = false;
        let mut hook = |step: Step, path: &Path| {
            if step != Step::Publish {
                return Ok(());
            }
            if !taken {
                taken = true;
                fs::write(path, b"other")?;
            }
            if links {
                Ok(())
            } else {
                Err(io::ErrorKind::Unsupported.into())
            }
        };
        let result = save_with(&path, b"new", Target::New, Access::Standard, &mut hook);
        let error = error_of(result)?;
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(error.step(), Step::Publish, "{error}");
        assert!(!error.took_effect(), "{error}");
        assert_eq!(fs::read(&path)?, b"other", "content, hard links: {links}");
        assert_eq!(names(directory.path())?, ["W1AW.json"], "files");
    }
    Ok(())
}

#[test]
fn a_file_system_without_hard_links_gets_whole_files_too() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("RPT.tsv");
    let hook = &mut without_names(1);
    save_with(&path, b"first", Target::New, Access::Standard, hook)?;
    assert_eq!(fs::read(&path)?, b"first", "content");
    assert_eq!(names(directory.path())?, ["RPT.tsv"], "files");

    // The renaming fails as well: the empty file that held the name goes.
    let other = directory.path().join("HOTSPOT.tsv");
    let hook = &mut without_names(2);
    let result = save_with(&other, b"second", Target::New, Access::Standard, hook);
    let error = error_of(result)?;
    assert_eq!(error.step(), Step::Publish, "{error}");
    assert!(!error.took_effect(), "{error}");
    assert_eq!(error.left_behind(), None, "{error}");
    assert_eq!(names(directory.path())?, ["RPT.tsv"], "files");
    Ok(())
}

#[test]
fn an_empty_file_that_cannot_be_removed_is_named() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("RPT.tsv");
    let mut names_left = 2;
    let mut hook = |step: Step, current: &Path| match step {
        Step::Publish if names_left > 0 => {
            names_left -= 1;
            Err(io::ErrorKind::Unsupported.into())
        }
        Step::Remove if current == path => Err(io::ErrorKind::PermissionDenied.into()),
        _ => Ok(()),
    };
    let result = save_with(&path, b"new", Target::New, Access::Standard, &mut hook);
    let error = error_of(result)?;
    assert!(!error.took_effect(), "{error}");
    assert_eq!(error.left_behind(), Some(path.as_path()), "{error}");
    assert_eq!(names(directory.path())?, ["RPT.tsv"], "files");
    assert_eq!(fs::read(&path)?, b"", "content");
    Ok(())
}

#[test]
fn a_replaced_file_has_the_new_content_alone() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.json");
    for content in ["a long first content", "short", ""] {
        replace(&path, content, Access::Standard)?;
        assert_eq!(fs::read_to_string(&path)?, content, "content");
    }
    assert_eq!(names(directory.path())?, ["settings.json"], "files");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_symbolic_link_is_replaced_and_its_target_kept() -> TestResult {
    let directory = tempfile::tempdir()?;
    let target = directory.path().join("target");
    let link = directory.path().join("link");
    fs::write(&target, b"kept")?;
    std::os::unix::fs::symlink(&target, &link)?;
    replace(&link, b"new", Access::Standard)?;
    assert!(!fs::symlink_metadata(&link)?.is_symlink(), "still a link");
    assert_eq!(fs::read(&link)?, b"new", "content");
    assert_eq!(fs::read(&target)?, b"kept", "content of the target");
    Ok(())
}

#[test]
fn a_failure_before_the_name_changes_nothing() -> TestResult {
    for target in [Target::New, Target::Replaced] {
        for step in [Step::CreateFile, Step::Write, Step::SyncFile, Step::Publish] {
            let directory = tempfile::tempdir()?;
            let path = directory.path().join("W1AW.json");
            if target == Target::Replaced {
                fs::write(&path, b"old")?;
            }
            let before = names(directory.path())?;
            let hook = &mut failing(step, false);
            let error = error_of(save_with(&path, b"new", target, Access::Standard, hook))?;
            assert_eq!(error.step(), step, "{error}");
            assert!(!error.took_effect(), "{error}");
            assert_eq!(error.left_behind(), None, "{error}");
            assert_eq!(names(directory.path())?, before, "files after {error}");
            if target == Target::Replaced {
                assert_eq!(fs::read(&path)?, b"old", "content after {error}");
            }
        }
    }
    Ok(())
}

#[test]
fn a_failure_after_the_name_says_that_the_file_is_there() -> TestResult {
    for (target, step) in [
        (Target::New, Step::Remove),
        (Target::New, Step::SyncDirectory),
        (Target::Replaced, Step::SyncDirectory),
    ] {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("W1AW.json");
        let hook = &mut failing(step, false);
        let error = error_of(save_with(&path, b"new", target, Access::Standard, hook))?;
        assert_eq!(error.step(), step, "{error}");
        assert!(error.took_effect(), "{error}");
        assert_eq!(fs::read(&path)?, b"new", "content after {error}");
        assert_eq!(
            error.left_behind().is_some(),
            step == Step::Remove,
            "{error}"
        );
        if step == Step::SyncDirectory {
            assert_eq!(names(directory.path())?, ["W1AW.json"], "files");
        }
    }
    Ok(())
}

#[test]
fn a_temporary_file_that_cannot_be_removed_is_named() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("W1AW.json");
    let hook = &mut failing(Step::Write, true);
    let result = save_with(&path, b"new", Target::New, Access::Standard, hook);
    let error = error_of(result)?;
    assert_eq!(error.step(), Step::Write, "{error}");
    let left = error.left_behind().ok_or("nothing is named")?;
    assert!(left.is_file(), "{error}");
    assert_eq!(left.parent(), Some(directory.path()), "{error}");
    assert!(!path.exists(), "{error}");
    Ok(())
}

#[test]
fn a_dropped_writer_changes_nothing() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("W1AW.json");
    fs::write(&path, b"old")?;
    let mut writer = Writer::replace(&path, Access::Standard)?;
    writer.write_all(b"half of the new cont")?;
    assert_eq!(writer.path(), path, "final name");
    assert_eq!(
        names(directory.path())?.len(),
        2,
        "files while it is written"
    );
    drop(writer);
    assert_eq!(names(directory.path())?, ["W1AW.json"], "files");
    assert_eq!(fs::read(&path)?, b"old", "content");
    Ok(())
}

#[test]
fn a_file_can_be_read_back_and_cut_before_it_gets_its_name() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("image.bin");
    let mut writer = Writer::create_new(&path, Access::Standard)?;
    writer.write_all(b"0123456789")?;
    writer.file().set_len(4)?;
    writer.file().rewind()?;
    let mut content = Vec::new();
    let _length = writer.file().read_to_end(&mut content)?;
    assert_eq!(content, b"0123", "content before the end");
    writer.finish()?;
    assert_eq!(fs::read(&path)?, b"0123", "content");
    Ok(())
}

#[test]
fn a_missing_directory_is_reported() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("missing").join("W1AW.json");
    for error in [
        error_of(create_new(&path, b"", Access::Standard))?,
        error_of(replace(&path, b"", Access::Standard))?,
        error_of(create_empty(&path, Access::Standard).map(drop))?,
        error_of(check_new(&path))?,
        error_of(create_directory(&path, Access::Standard))?,
    ] {
        assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error}");
        assert!(
            error.to_string().ends_with(": its folder does not exist"),
            "{error}"
        );
    }
    assert!(names(directory.path())?.is_empty(), "files");
    Ok(())
}

#[test]
fn a_path_without_a_file_name_is_refused() -> TestResult {
    for path in ["", "..", "/"] {
        for error in [
            error_of(create_new(path, b"", Access::Standard))?,
            error_of(replace(path, b"", Access::Standard))?,
            error_of(create_empty(path, Access::Standard).map(drop))?,
            error_of(check_new(path))?,
        ] {
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{error}");
        }
    }
    Ok(())
}

#[test]
fn the_content_is_on_the_disk_before_the_name() -> TestResult {
    let steps_of = |target, refused_names| -> Result<Vec<Step>, Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("W1AW.json");
        let mut refuse = without_names(refused_names);
        let mut steps = Vec::new();
        let mut hook = |step: Step, path: &Path| {
            steps.push(step);
            refuse(step, path)
        };
        save_with(&path, b"new", target, Access::Standard, &mut hook)?;
        Ok(steps)
    };
    let content = [Step::CreateFile, Step::Write, Step::SyncFile];
    let new = [&[Step::CheckName], content.as_slice()].concat();
    assert_eq!(
        steps_of(Target::New, 0)?,
        [
            new.as_slice(),
            &[Step::Publish, Step::Remove, Step::SyncDirectory]
        ]
        .concat(),
        "a new file"
    );
    assert_eq!(
        steps_of(Target::New, 1)?,
        [
            new.as_slice(),
            &[Step::Publish, Step::Publish, Step::SyncDirectory]
        ]
        .concat(),
        "a new file without hard links"
    );
    assert_eq!(
        steps_of(Target::Replaced, 0)?,
        [content.as_slice(), &[Step::Publish, Step::SyncDirectory]].concat(),
        "a file in place of another"
    );
    Ok(())
}

#[test]
fn the_longest_file_name_can_be_used() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("x".repeat(255));
    create_new(&path, b"new", Access::Standard)?;
    replace(&path, b"newer", Access::Standard)?;
    assert_eq!(fs::read(&path)?, b"newer", "content");
    Ok(())
}

#[test]
fn temporary_files_of_a_killed_program_are_passed_over() -> TestResult {
    let directory = tempfile::tempdir()?;
    let create =
        |numbers: &AtomicU64| Temporary::create(directory.path(), Access::Standard, numbers);
    let numbers = AtomicU64::new(0);
    // The names alone: a process may have fewer files open than that.
    let left = (0..NAME_ATTEMPTS)
        .map(|_| create(&numbers).map(|(_file, temporary)| temporary))
        .collect::<io::Result<Vec<_>>>()?;
    assert_eq!(names(directory.path())?.len(), left.len(), "files");

    let error = create(&AtomicU64::new(0))
        .err()
        .ok_or("a name was given twice")?;
    // The kind that stands for a taken name would send a caller to the next
    // name for its own file.
    assert_ne!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    let (_file, temporary) = create(&AtomicU64::new(1))?;
    assert!(temporary.path.exists(), "the file is missing");
    Ok(())
}

#[test]
fn one_of_many_writers_gets_a_new_name() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("W1AW.json");
    let (sender, results) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        for number in 0..8_u8 {
            let (path, sender) = (&path, sender.clone());
            let _writer = scope.spawn(move || {
                sender.send((number, create_new(path, [number; 4096], Access::Standard)))
            });
        }
    });
    drop(sender);
    let mut winner = None;
    for (number, result) in results {
        match result {
            Ok(()) => assert_eq!(winner.replace(number), None, "two writers got the name"),
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}"),
        }
    }
    let winner = winner.ok_or("no writer got the name")?;
    assert_eq!(fs::read(&path)?, [winner; 4096], "content");
    assert_eq!(names(directory.path())?, ["W1AW.json"], "files");
    Ok(())
}

#[test]
fn an_empty_file_grows_in_place() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("journal.jsonl");
    let mut file = create_empty(&path, Access::Standard)?;
    assert_eq!(fs::read(&path)?, b"", "content of the new file");
    file.write_all(b"{}\n")?;
    assert_eq!(fs::read(&path)?, b"{}\n", "content");
    for step in [Step::CreateFile, Step::SyncFile, Step::SyncDirectory] {
        let path = directory.path().join("other.jsonl");
        let hook = &mut failing(step, false);
        let error = error_of(create_empty_with(&path, Access::Standard, hook))?;
        assert_eq!(error.step(), step, "{error}");
        assert!(!error.took_effect(), "{error}");
        assert_eq!(
            names(directory.path())?,
            ["journal.jsonl"],
            "files after {error}"
        );
    }
    let path = directory.path().join("other.jsonl");
    let hook = &mut failing(Step::SyncDirectory, true);
    let error = error_of(create_empty_with(&path, Access::Standard, hook))?;
    assert_eq!(error.left_behind(), Some(path.as_path()), "{error}");
    Ok(())
}

#[test]
fn a_file_is_removed_once() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("journal.jsonl");
    fs::write(&path, b"")?;
    let refused = error_of(remove_file_with(&path, &mut failing(Step::Remove, false)))?;
    assert!(!refused.took_effect(), "{refused}");
    assert!(path.exists(), "{refused}");
    remove_file(&path)?;
    assert!(!path.exists(), "the file is still there");
    let missing = error_of(remove_file(&path))?;
    assert_eq!(missing.kind(), io::ErrorKind::NotFound, "{missing}");
    fs::write(&path, b"")?;
    let late = error_of(remove_file_with(
        &path,
        &mut failing(Step::SyncDirectory, false),
    ))?;
    assert!(late.took_effect(), "{late}");
    assert!(!path.exists(), "{late}");
    Ok(())
}

#[test]
fn directories_are_made_from_the_top_and_each_is_synced() -> TestResult {
    let root = tempfile::tempdir()?;
    let first = root.path().join("W1AW");
    let last = first.join("2026-01-02");
    let mut steps = Vec::new();
    let mut hook = |step: Step, path: &Path| {
        steps.push((step, path.to_owned()));
        Ok(())
    };
    create_directories_with(&last, Access::Standard, &mut hook)?;
    assert!(last.is_dir(), "the directory is missing");
    // What exists is taken as it is.
    create_directories_with(&last, Access::Standard, &mut hook)?;
    assert_eq!(
        steps,
        [
            (Step::CreateDirectory, first.clone()),
            (Step::SyncDirectory, root.path().to_owned()),
            (Step::CreateDirectory, last),
            (Step::SyncDirectory, first),
        ],
        "steps"
    );
    Ok(())
}

#[test]
fn a_directory_whose_name_is_not_on_the_disk_is_made_again() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("captures");
    let hook = &mut failing(Step::SyncDirectory, false);
    let error = error_of(create_directories_with(&path, Access::Standard, hook))?;
    assert_eq!(error.step(), Step::SyncDirectory, "{error}");
    assert!(!path.exists(), "{error}");
    create_directories(&path, Access::Standard)?;
    assert!(path.is_dir(), "the directory is missing");

    let other = root.path().join("other");
    let hook = &mut failing(Step::SyncDirectory, true);
    let error = error_of(create_directory_with(&other, Access::Standard, hook))?;
    assert_eq!(error.left_behind(), Some(other.as_path()), "{error}");
    Ok(())
}

#[test]
fn a_directory_that_exists_is_not_created_again() -> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("captures");
    create_directory(&path, Access::Standard)?;
    let error = error_of(create_directory(&path, Access::Standard))?;
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    create_directories(&path, Access::Standard)?;

    let file = root.path().join("file");
    fs::write(&file, b"kept")?;
    let error = error_of(create_directories(file.join("below"), Access::Standard))?;
    assert_eq!(error.path(), file, "{error}");
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    assert_eq!(fs::read(&file)?, b"kept", "content");
    Ok(())
}

#[cfg(unix)]
#[test]
fn private_files_and_directories_are_for_their_user_alone() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;

    let mode = |path: &Path| -> io::Result<u32> {
        Ok(fs::symlink_metadata(path)?.permissions().mode() & 0o777)
    };
    let root = tempfile::tempdir()?;
    let above = root.path().join("captures");
    let directory = above.join("one");
    create_directories(&directory, Access::Private)?;
    assert_eq!(mode(&above)?, 0o700, "directory above");
    assert_eq!(mode(&directory)?, 0o700, "directory");
    let path = |name: &str| directory.join(name);
    create_new(path("new"), b"", Access::Private)?;
    fs::write(path("replaced"), b"")?;
    replace(path("replaced"), b"", Access::Private)?;
    drop(create_empty(path("empty"), Access::Private)?);
    let writer = Writer::create_new(path("written"), Access::Private)?;
    let temporary = names(&directory)?
        .into_iter()
        .find(|name| name.starts_with(".durable-file-"))
        .ok_or("the temporary file is missing")?;
    assert_eq!(mode(&path(&temporary))?, 0o600, "temporary file");
    writer.finish()?;
    let hook = &mut without_names(1);
    save_with(&path("unlinked"), b"", Target::New, Access::Private, hook)?;
    for name in ["new", "replaced", "empty", "written", "unlinked"] {
        assert_eq!(mode(&path(name))?, 0o600, "{name}");
    }
    Ok(())
}

#[test]
fn the_text_names_the_file_the_step_and_the_cause() {
    let path = Path::new("cards/W1AW.json");
    let refused = || io::Error::other("refused");
    let taken = || io::Error::from(io::ErrorKind::AlreadyExists);
    let missing = || io::Error::from(io::ErrorKind::NotFound);
    let error = |change, step, source| Error::new(change, path, step, source);
    for (error, text) in [
        (
            error(Change::Save, Step::Publish, taken()),
            "cards/W1AW.json was not saved: there is a file with this name already",
        ),
        (
            error(Change::Save, Step::CreateFile, missing()),
            "cards/W1AW.json was not saved: its folder does not exist",
        ),
        (
            error(Change::Create, Step::CreateDirectory, taken()),
            "cards/W1AW.json was not created: there is a file or folder with this name already",
        ),
        (
            error(Change::Save, Step::Write, refused()).leaving(PathBuf::from("cards/.x.tmp")),
            "cards/W1AW.json was not saved: its content could not be written: refused; \
             cards/.x.tmp is left there",
        ),
        (
            error(Change::Remove, Step::Remove, refused()),
            "cards/W1AW.json was not removed: refused",
        ),
        (
            error(Change::Save, Step::SyncDirectory, refused()).after_the_change(),
            "cards/W1AW.json was saved, but a loss of power can undo that: refused",
        ),
        (
            error(Change::Save, Step::Remove, refused())
                .after_the_change()
                .leaving(PathBuf::from("cards/.x.tmp")),
            "cards/W1AW.json was saved, but its temporary file could not be removed: refused; \
             cards/.x.tmp is left there",
        ),
    ] {
        assert_eq!(error.to_string(), text, "{error:?}");
        let kind = error.kind();
        let system = io::Error::from(error);
        assert_eq!(system.kind(), kind, "kind after the conversion");
        assert_eq!(system.to_string(), text, "text after the conversion");
    }
}

#[test]
fn a_bare_name_is_in_the_current_directory() {
    assert_eq!(directory_of(Path::new("W1AW.json")), Path::new("."), "bare");
    assert_eq!(directory_of(Path::new("a/b")), Path::new("a"), "relative");
}
