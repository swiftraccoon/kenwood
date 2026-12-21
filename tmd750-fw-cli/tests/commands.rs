//! Manifests, the tables of the flash memory, and how the program ends.

mod common;

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap as _;
use cli_console::Exit;
use cli_console::testing::{closed_pipe, final_error};
use common::{failure, printed, program};
use durable_file as _;
use tempfile::TempDir;
use tmd750_fw::artifact::{ArtifactDigest, FirmwareSet};
use tmd750_fw::release::FirmwareVersion;
use tmd750_fw::testing::{Release, boot_info, boot_metadata};

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn compare_distinguishes_missing_input_from_bad_syntax() -> TestResult {
    let dir = TempDir::new()?;
    let absent = dir.path().join("absent.img");
    let compare = |files: &[&Path]| program().arg("compare-rootfs").args(files).output();
    let syntax = final_error(&compare(&[&absent])?, Exit::Usage)?;
    assert!(syntax.contains("Usage:"), "missing candidate: {syntax}");
    let _missing = final_error(&compare(&[&absent, &absent])?, Exit::Failure)?;
    Ok(())
}

#[test]
fn a_closed_pipe_is_a_failure_and_no_panic() -> TestResult {
    for argument in ["layout", "--help"] {
        let error = failure(program().arg(argument).stdout(closed_pipe()?))?;
        assert!(
            error.starts_with("stdout output failed: "),
            "{argument}: {error}"
        );
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires mke2fs and debugfs on PATH"]
fn compare_disposable_ext4_images() -> TestResult {
    let dir = TempDir::new()?;
    let tree = dir.path().join("tree");
    fs::create_dir(&tree)?;
    let make_image = |image: &Path| -> TestResult {
        fs::File::create_new(image)?.set_len(16 * 1024 * 1024)?;
        let result = Command::new("mke2fs")
            .args(["-q", "-t", "ext4", "-d"])
            .arg(&tree)
            .arg(image)
            .output()?;
        assert!(result.status.success(), "mke2fs failed: {result:?}");
        Ok(())
    };
    let original = dir.path().join("original.img");
    let candidate = dir.path().join("candidate.img");
    fs::write(tree.join("version"), b"first")?;
    make_image(&original)?;
    let compare = |path: &Path| {
        program()
            .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
            .arg("compare-rootfs")
            .args([&original, path])
            .output()
    };
    let equal = compare(&original)?;
    assert_eq!(equal.status.code(), Some(0), "match: {equal:?}");
    let report = String::from_utf8(equal.stdout)?;
    for category in ["added", "missing", "content", "metadata"] {
        let expected = format!("{category}=0");
        assert!(
            report.lines().any(|line| line == expected),
            "expected {expected} in {report}"
        );
    }
    fs::write(tree.join("version"), b"other")?;
    fs::write(tree.join("added"), b"new")?;
    make_image(&candidate)?;
    let changed = compare(&candidate)?;
    assert_eq!(changed.status.code(), Some(3), "difference: {changed:?}");
    assert!(
        changed.stderr.is_empty(),
        "differences are reported on stdout"
    );
    let report = String::from_utf8(changed.stdout)?;
    for expected in [
        "added=1",
        "added \"/added\"",
        "content=1",
        "content \"/version\"",
    ] {
        assert!(
            report.lines().any(|line| line == expected),
            "expected {expected} in {report}"
        );
    }
    Ok(())
}

/// A directory with files, and beside it the manifest `files.json`.
struct Project(TempDir);

impl Project {
    fn new() -> Result<Self, Box<dyn Error>> {
        let project = Self(TempDir::new()?);
        fs::create_dir(project.root())?;
        project.write("p6.img", b"partition")?;
        Ok(project)
    }

    fn root(&self) -> PathBuf {
        self.0.path().join("images")
    }

    fn output(&self) -> PathBuf {
        self.0.path().join("files.json")
    }

    fn write(&self, name: &str, content: &[u8]) -> TestResult {
        Ok(fs::write(self.root().join(name), content)?)
    }

    /// The command `manifest` with these inputs.
    fn manifest(&self, inputs: &[&str]) -> Command {
        let mut command = program();
        let _command = command.arg("manifest").args(inputs);
        let _command = command.arg("--root").arg(self.root());
        let _command = command.arg("--output").arg(self.output());
        command
    }

    fn verify(&self) -> Command {
        let mut command = program();
        let _command = command.arg("verify").arg(self.output());
        let _command = command.arg("--root").arg(self.root());
        command
    }
}

/// The options for the image of a partition alone.
const PARTITION: [&str; 4] = ["--version", "v102", "--partition", "6=p6.img"];

#[test]
fn manifest_and_verify_round_trip() -> TestResult {
    let project = Project::new()?;
    let digest = ArtifactDigest::of_bytes(b"partition");
    assert_eq!(
        printed(&mut project.manifest(&PARTITION))?,
        format!("partition 6 {digest}\n"),
        "the partition by its number"
    );
    assert_eq!(
        printed(&mut project.verify())?,
        format!("partition 6 p6.img {digest}\nv102 manifest verified: 1 artifacts\n"),
        "each file and the count"
    );
    Ok(())
}

#[test]
fn manifest_has_the_version_of_the_release_that_it_names() -> TestResult {
    let old = Release::new(FirmwareVersion::V102);
    let new = Release::new(FirmwareVersion::V103);
    let archive = new.archive("0123456789abcdef".parse()?, "42".repeat(32).parse()?);
    for (content, kind, version) in [
        (old.file(), "1.02 release", "v102"),
        (archive, "1.03 archive", "v103"),
    ] {
        let project = Project::new()?;
        project.write("any name", &content)?;
        let text = printed(&mut project.manifest(&["any name", "--partition", "6=p6.img"]))?;
        let digest = ArtifactDigest::of_bytes(&content);
        assert!(
            text.starts_with(&format!("{kind} {digest}\npartition 6 ")),
            "the release and the partition: {text}"
        );
        let text = printed(&mut project.verify())?;
        assert!(
            text.ends_with(&format!("{version} manifest verified: 2 artifacts\n")),
            "the version: {text}"
        );
    }

    let project = Project::new()?;
    for (content, kind) in [
        (old.deck_image(), "a deck image of firmware 1.02"),
        (new.file(), "a release of firmware 1.03"),
    ] {
        project.write("image", &content)?;
        let error = failure(&mut project.manifest(&["image"]))?;
        assert!(
            error.ends_with(&format!(
                "image: expected a 1.02 release or an update archive, but it is {kind}"
            )),
            "another kind of file: {error}"
        );
    }
    for inputs in [
        &["image", "--version", "v102"][..],
        &["--partition", "6=p6.img"],
    ] {
        let output = project.manifest(inputs).output()?;
        let error = final_error(&output, Exit::Usage)?;
        assert!(error.contains("--version"), "{inputs:?}: {error}");
    }
    assert!(!project.output().exists(), "no manifest after an error");
    Ok(())
}

#[test]
fn verify_changed_and_missing_files_fail() -> TestResult {
    let project = Project::new()?;
    let _text = printed(&mut project.manifest(&PARTITION))?;
    project.write("p6.img", b"changed")?;
    let error = failure(&mut project.verify())?;
    assert!(error.contains("digest mismatch"), "changed file: {error}");
    fs::remove_file(project.root().join("p6.img"))?;
    let error = failure(&mut project.verify())?;
    assert!(error.contains("missing file"), "missing file: {error}");
    Ok(())
}

#[test]
fn manifest_rejects_empty_and_duplicate_inputs() -> TestResult {
    let project = Project::new()?;
    let error = failure(&mut project.manifest(&["--version", "v102"]))?;
    assert_eq!(
        error, "supply at least one release or partition",
        "no input"
    );
    let twice = [&PARTITION[..], &["--partition", "6=p6.img"]].concat();
    // The first partition is printed before the second one is refused.
    let output = project.manifest(&twice).output()?;
    assert_eq!(output.status.code(), Some(1), "duplicate: {output:?}");
    let error = String::from_utf8(output.stderr)?;
    assert!(
        error.contains("duplicate artifact identity"),
        "duplicate: {error}"
    );
    assert!(!project.output().exists(), "no manifest after an error");
    Ok(())
}

#[test]
fn manifest_keeps_an_existing_output() -> TestResult {
    let project = Project::new()?;
    fs::write(project.output(), b"existing")?;
    let output = project.manifest(&PARTITION).output()?;
    assert_eq!(output.status.code(), Some(1), "existing: {output:?}");
    let error = String::from_utf8(output.stderr)?;
    assert!(
        error.contains("there is a file with this name already"),
        "existing output: {error}"
    );
    assert_eq!(fs::read(project.output())?, b"existing", "its content");
    Ok(())
}

#[test]
fn verify_refuses_an_empty_manifest_and_another_format() -> TestResult {
    let project = Project::new()?;
    FirmwareSet::new(FirmwareVersion::V102).store(&project.output())?;
    let error = failure(&mut project.verify())?;
    assert!(
        error.contains("manifest declares no artifacts"),
        "empty manifest: {error}"
    );
    fs::write(
        project.output(),
        r#"{"manifest_version":2,"firmware_version":"v102","artifacts":[],"new_field":true}"#,
    )?;
    let error = failure(&mut project.verify())?;
    assert!(
        error.contains("unsupported manifest version 2, expected 1"),
        "newer format: {error}"
    );
    Ok(())
}

#[test]
fn layout_lists_partitions() -> TestResult {
    let text = printed(program().arg("layout"))?;
    assert_eq!(text.lines().count(), 20, "partition count");
    assert!(
        text.starts_with("p1 metadata1 start=1024 sectors=1024 bytes=524288 "),
        "first partition: {text}"
    );
    Ok(())
}

#[test]
fn metadata_shows_the_active_bank() -> TestResult {
    let dir = TempDir::new()?;
    let image = dir.path().join("p1.img");
    // A partition is longer than the block at its start.
    fs::write(&image, [boot_metadata(0, 1), vec![0xA5; 512]].concat())?;
    let text = printed(program().arg("metadata").arg(&image))?;
    assert_eq!(
        text,
        "version=2 size=120 descriptor=32 crc=d14b08b4\n\
         active=0 previous=1 banks=2 states=[fc, fc, ff, ff] images=1\n",
        "metadata"
    );
    Ok(())
}

#[test]
fn boot_info_shows_the_side_and_the_versions_of_both() -> TestResult {
    let dir = TempDir::new()?;
    let image = dir.path().join("p10.img");
    let old = ["V1.01.000", "V1.00.000", "V1.00.000", "", "", ""];
    let new = ["V1.02.000", "V1.00.000", "V1.00.000", "", "", "A\u{1b}"];
    fs::write(&image, [boot_info(1, [old, new]), vec![0xA5; 512]].concat())?;
    let text = printed(program().arg("boot-info").arg(&image))?;
    assert_eq!(
        text,
        "boot_side=1\n\
         side 0 [\"V1.01.000\", \"V1.00.000\", \"V1.00.000\", \"\", \"\", \"\"]\n\
         side 1 [\"V1.02.000\", \"V1.00.000\", \"V1.00.000\", \"\", \"\", \"A\\u{1b}\"]\n",
        "boot information"
    );
    Ok(())
}

#[test]
fn an_image_without_boot_data_is_named() -> TestResult {
    let dir = TempDir::new()?;
    let image = dir.path().join("p1.img");
    for command in ["metadata", "boot-info"] {
        for (content, problem) in [(vec![0xFF; 4096], ""), (vec![0; 100], "I/O error at ")] {
            fs::write(&image, &content)?;
            let error = failure(program().arg(command).arg(&image))?;
            let start = format!("{problem}{}: ", image.display());
            assert!(
                error.starts_with(&start),
                "{command}, {} bytes: {error}",
                content.len()
            );
        }
    }
    Ok(())
}
