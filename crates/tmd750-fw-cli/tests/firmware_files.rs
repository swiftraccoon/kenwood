//! What the commands tell about releases, update archives and images, and what
//! they take out of them. All files are made up.

mod common;

use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use clap as _;
use common::{failure, printed, program};
use durable_file as _;
use tempfile::TempDir;
use tmd750_fw::firmware::PrefixMask;
use tmd750_fw::release::{FirmwareKey, FirmwareVersion};
use tmd750_fw::testing::{Release, device_tree};

type TestResult = Result<(), Box<dyn Error>>;

const MASK_VARIABLE: &str = "TMD750_V103_PREFIX_MASK";
const KEY_VARIABLE: &str = "TMD750_V103_KEY";
const MASK: &str = "0123456789abcdef";
const KEY: &str = "00112233445566778899aabbccddeeff102132435465768798a9bacbdcedfe0f";

/// A directory with files for the commands.
struct Files(TempDir);

impl Files {
    fn new() -> Result<Self, Box<dyn Error>> {
        Ok(Self(TempDir::new()?))
    }

    /// A directory with the update archive `update.zip` of a release.
    fn with_archive(release: &Release) -> Result<Self, Box<dyn Error>> {
        let files = Self::new()?;
        let _path = files.add("update.zip", &release.archive(MASK.parse()?, KEY.parse()?))?;
        Ok(files)
    }

    fn add(&self, name: &str, content: &[u8]) -> Result<PathBuf, Box<dyn Error>> {
        let path = self.0.path().join(name);
        fs::write(&path, content)?;
        Ok(path)
    }

    fn read(&self, name: &str) -> Result<Vec<u8>, Box<dyn Error>> {
        Ok(fs::read(self.0.path().join(name))?)
    }

    /// The program with these arguments in the directory.
    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = program();
        let _command = command.current_dir(self.0.path()).args(arguments);
        command
    }

    /// The program with the mask and the key of the archive too.
    fn unlocked(&self, arguments: &[&str]) -> Command {
        let mut command = self.command(arguments);
        let _command = command.env(MASK_VARIABLE, MASK).env(KEY_VARIABLE, KEY);
        command
    }

    /// Names in the directory, sorted.
    fn names(&self) -> Result<Vec<String>, Box<dyn Error>> {
        let mut names = Vec::new();
        for entry in fs::read_dir(self.0.path())? {
            names.push(entry?.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        Ok(names)
    }
}

/// What `inspect` prints after the first lines about both images of a release.
/// In an archive the deck image follows the encrypted panel image.
fn overview(release: &Release, deck_offset: usize) -> String {
    let [boot_a, boot_b] = release.boot.each_ref().map(Vec::len);
    let (panel, deck) = (release.panel_image().len(), release.deck_image().len());
    let rootfs = 0x2C4 + boot_a + boot_b;
    let version = &release.version;
    let content = panel - 0x27C - release.signature;
    format!(
        "\
panel offset 0x0, length {panel:#x}
boot-a offset 0x2c4, length {boot_a:#x}
boot-b offset {:#x}, length {boot_b:#x}
rootfs offset {rootfs:#x}, length 0x2000
dtb offset 0x633c2, length {:#x}
deck offset {deck_offset:#x}, length {deck:#x}
panel record 0: {version} ({content} bytes)
panel record 1: V1.00.000 (0 bytes)
panel record 2: V1.00.000 (0 bytes)
uuid side 0: 00000000-0000-4000-8000-000000000001
uuid side 1: 00000000-0000-4000-8000-000000000002
deck marker: EX-5240 Firmware
deck vector table as expected: true
deck section 0: offset 0x270, length 0x120, version {version}
deck section 1: offset 0x390, length 0x20, version TM1.00.00R00
deck section 2: offset 0x3b0, length 0x28, version V1.00.000
",
        0x2C4 + boot_a,
        device_tree(&["test,board"]).len(),
    )
}

/// Length of an image after its encryption, which adds 1 to 16 bytes.
const fn encrypted(length: usize) -> usize {
    (length / 16 + 1) * 16
}

#[test]
fn inspect_shows_the_parts_of_a_release() -> TestResult {
    let files = Files::new()?;
    let release = Release::new(FirmwareVersion::V102);
    let _path = files.add("any name", &release.file())?;
    assert_eq!(
        printed(&mut files.command(&["inspect", "any name"]))?,
        format!(
            "release of firmware 1.02\n{}",
            overview(&release, release.panel_image().len())
        ),
        "the kind, the parts and the versions"
    );
    Ok(())
}

#[test]
fn inspect_shows_an_archive_as_far_as_the_variables_go() -> TestResult {
    let release = Release::new(FirmwareVersion::V103);
    let files = Files::with_archive(&release)?;
    let inspect = ["inspect", "update.zip"];
    let note = |variable| format!("note: the archive is encrypted; set {variable} to see more\n");
    let panel = encrypted(release.panel_image().len());
    let deck = encrypted(release.deck_image().len());
    let prefix = format!(
        "\
prefix record 0: V1.03.000 ({} bytes)
prefix record 1: V1.03.000 ({panel} bytes)
prefix record 2: V1.03.000 ({deck} bytes)
",
        panel + deck
    );

    let locked = format!("update archive\n{}", note(MASK_VARIABLE));
    assert_eq!(
        printed(&mut files.command(&inspect))?,
        locked,
        "no variable"
    );
    assert_eq!(
        printed(files.command(&inspect).env(KEY_VARIABLE, KEY))?,
        locked,
        "only the key"
    );
    assert_eq!(
        printed(files.command(&inspect).env(MASK_VARIABLE, MASK))?,
        format!("update archive\n{prefix}{}", note(KEY_VARIABLE)),
        "only the mask"
    );
    assert_eq!(
        printed(&mut files.unlocked(&inspect))?,
        format!(
            "update archive of firmware 1.03\n{prefix}{}",
            overview(&release, panel)
        ),
        "both"
    );
    Ok(())
}

#[test]
fn inspect_shows_an_image_alone() -> TestResult {
    let files = Files::new()?;
    let release = Release::new(FirmwareVersion::V102);
    let [boot, _] = &release.boot;
    let tree = device_tree(&["test,board"]);
    let length = tree.len();
    for (image, expected) in [
        (
            &release.rootfs,
            "root filesystem image\nrootfs offset 0x0, length 0x2000\n".to_owned(),
        ),
        (
            boot,
            format!("boot image\ndtb offset 0x630fe, length {length:#x}\n"),
        ),
        (
            &tree,
            format!("device tree\ndtb offset 0x0, length {length:#x}\n"),
        ),
    ] {
        let _path = files.add("image", image)?;
        let text = printed(&mut files.command(&["inspect", "image"]))?;
        assert_eq!(text, expected, "nothing but the image");
    }
    for (image, first, last) in [
        (
            release.panel_image(),
            "panel image of firmware 1.02",
            "uuid side 1: 00000000-0000-4000-8000-000000000002",
        ),
        (
            release.deck_image(),
            "deck image of firmware 1.02",
            "deck section 2: offset 0x3b0, length 0x28, version V1.00.000",
        ),
    ] {
        let _path = files.add("image", &image)?;
        let text = printed(&mut files.command(&["inspect", "image"]))?;
        assert_eq!(text.lines().next(), Some(first), "first line");
        assert_eq!(text.lines().next_back(), Some(last), "last line");
    }
    Ok(())
}

#[test]
fn another_file_is_refused_by_every_command() -> TestResult {
    let files = Files::new()?;
    let _path = files.add("notes.txt", b"no firmware")?;
    for arguments in [
        &["inspect", "notes.txt"][..],
        &["extract", "notes.txt", "deck", "--output", "new"],
        &["inventory", "notes.txt"],
        &["compare-rootfs", "notes.txt", "notes.txt"],
        &["dtb", "notes.txt"],
        &["deck", "notes.txt"],
        &["manifest", "notes.txt", "--root", ".", "--output", "new"],
    ] {
        let error = failure(&mut files.command(arguments))?;
        assert!(
            error.contains("notes.txt: it is no firmware file of the TM-D750"),
            "{arguments:?}: {error}"
        );
    }
    assert_eq!(files.names()?, ["notes.txt"], "nothing is written");
    Ok(())
}

#[test]
fn a_missing_or_wrong_mask_or_key_is_named_but_not_shown() -> TestResult {
    let files = Files::with_archive(&Release::new(FirmwareVersion::V103))?;
    let wrong_key = KEY.replace("00", "01");
    let half_key = "00112233445566778899aabbccddeeff";
    let extract = ["extract", "update.zip", "deck", "--output", "new"];
    for (mask, key, expected) in [
        (None, Some(KEY), "set TMD750_V103_PREFIX_MASK "),
        (Some(MASK), None, "set TMD750_V103_KEY "),
    ] {
        let variables = [(MASK_VARIABLE, mask), (KEY_VARIABLE, key)];
        for arguments in [&["deck", "update.zip"][..], &extract] {
            let mut command = files.command(arguments);
            let set = variables
                .iter()
                .filter_map(|(name, value)| Some((name, (*value)?)));
            let error = failure(command.envs(set))?;
            assert!(error.contains(expected), "{arguments:?}: {error}");
        }
    }
    for (mask, key, expected) in [
        ("0123456789abcdee", KEY, "TMD750_V103_PREFIX_MASK: the mask"),
        ("0123456789abcd", KEY, "TMD750_V103_PREFIX_MASK: "),
        ("0123456789abcdxy", KEY, "TMD750_V103_PREFIX_MASK: "),
        (MASK, wrong_key.as_str(), "TMD750_V103_KEY: the key"),
        (MASK, half_key, "TMD750_V103_KEY: "),
    ] {
        for arguments in [&["inspect", "update.zip"][..], &extract] {
            let mut command = files.command(arguments);
            let error = failure(command.env(MASK_VARIABLE, mask).env(KEY_VARIABLE, key))?;
            assert!(error.starts_with(expected), "{arguments:?}: {error}");
            assert!(
                ["0123", "abcd", "2233", "eeff"]
                    .iter()
                    .all(|part| !error.contains(part)),
                "no part of the mask or the key: {error}"
            );
        }
    }
    assert_eq!(files.names()?, ["update.zip"], "nothing is written");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_mask_that_is_no_text_is_not_shown() -> TestResult {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let files = Files::with_archive(&Release::new(FirmwareVersion::V103))?;
    let mask = OsStr::from_bytes(b"0123456789abcde\xff");
    let error = failure(
        files
            .command(&["inspect", "update.zip"])
            .env(MASK_VARIABLE, mask),
    )?;
    assert_eq!(
        error, "TMD750_V103_PREFIX_MASK: it is not valid Unicode in the environment",
        "the variable without its value"
    );
    Ok(())
}

#[test]
fn extract_writes_each_part_as_it_is() -> TestResult {
    for version in [FirmwareVersion::V102, FirmwareVersion::V103] {
        let release = Release::new(version);
        let files = Files::with_archive(&release)?;
        let _path = files.add("release.bin", &release.file())?;
        let [boot_a, boot_b] = release.boot.clone();
        for (part, content) in [
            ("panel", release.panel_image()),
            ("boot-a", boot_a),
            ("boot-b", boot_b),
            ("rootfs", release.rootfs.clone()),
            ("dtb", device_tree(&["test,board"])),
            ("deck", release.deck_image()),
        ] {
            for file in ["release.bin", "update.zip"] {
                let name = format!("{part} of {file}");
                let arguments = ["extract", file, part, "--output", &name];
                assert_eq!(
                    printed(&mut files.unlocked(&arguments))?,
                    format!("wrote {} bytes to {name}\n", content.len()),
                    "{version}: {name}"
                );
                assert_eq!(files.read(&name)?, content, "{version}: {name}");
            }
        }
    }
    Ok(())
}

#[test]
fn extract_keeps_a_file_and_leaves_none_after_an_error() -> TestResult {
    let files = Files::new()?;
    let _path = files.add("rootfs.img", &Release::new(FirmwareVersion::V102).rootfs)?;
    let _path = files.add("existing", b"kept")?;
    let error =
        failure(&mut files.command(&["extract", "rootfs.img", "rootfs", "--output", "existing"]))?;
    assert_eq!(
        error, "existing was not saved: there is a file with this name already",
        "an existing file"
    );
    assert_eq!(files.read("existing")?, b"kept", "its content");

    let error = failure(&mut files.command(&["extract", "rootfs.img", "deck", "--output", "new"]))?;
    assert_eq!(
        error, "rootfs.img: there is no deck image in this root filesystem image",
        "a part that the file does not have"
    );
    assert_eq!(files.names()?, ["existing", "rootfs.img"], "no new file");
    Ok(())
}

#[test]
fn dtb_prints_the_device_tree_of_a_release_and_of_an_image() -> TestResult {
    let release = Release::new(FirmwareVersion::V102);
    let [boot, _] = &release.boot;
    let files = Files::new()?;
    for (name, content) in [
        ("release", &release.file()),
        ("boot image", boot),
        ("device tree", &device_tree(&["test,board"])),
    ] {
        let _path = files.add(name, content)?;
        assert_eq!(
            printed(&mut files.command(&["dtb", name]))?,
            "\
model: Test Board
compatible: test,board
bootargs: root=/dev/vda rw
stdout-path: serial0:115200n8
memory: base 0x80000000, size 0x10000000
cells: address 2, size 2
",
            "{name}"
        );
    }
    let _path = files.add("deck.bin", &release.deck_image())?;
    assert_eq!(
        failure(&mut files.command(&["dtb", "deck.bin"]))?,
        "deck.bin: there is no device tree in this deck image",
        "another image"
    );
    Ok(())
}

#[test]
fn deck_prints_where_the_program_starts_and_its_sections() -> TestResult {
    let mut release = Release::new(FirmwareVersion::V103);
    release.entry = 0xC000_0201;
    let files = Files::with_archive(&release)?;
    let _path = files.add("deck.bin", &release.deck_image())?;
    release.entry = 0;
    let _path = files.add("no entry.bin", &release.deck_image())?;
    let sections = "\
region section-0: file offset 0x270, length 0x120, load address 0xc0000000
region section-1: file offset 0x390, length 0x20, load address none
region section-2: file offset 0x3b0, length 0x28, load address none
";
    for (file, entry) in [
        ("update.zip", "0xc0000201"),
        ("deck.bin", "0xc0000201"),
        ("no entry.bin", "none in the reset vector"),
    ] {
        assert_eq!(
            printed(&mut files.unlocked(&["deck", file]))?,
            format!("entry point: {entry}\n{sections}"),
            "{file}"
        );
    }
    Ok(())
}

#[test]
fn the_mask_and_the_key_can_come_from_a_file() -> TestResult {
    let files = Files::with_archive(&Release::new(FirmwareVersion::V103))?;
    let variables = format!("{MASK_VARIABLE}={MASK}\n{KEY_VARIABLE}={KEY}\n");
    let _path = files.add("other.env", variables.as_bytes())?;
    let from_option = files
        .command(&["--env", "other.env", "deck", "update.zip"])
        .output()?;
    assert!(from_option.status.success(), "--env: {from_option:?}");
    let _path = files.add(".env", variables.as_bytes())?;
    let from_directory = files.command(&["deck", "update.zip"]).output()?;
    assert_eq!(from_directory, from_option, ".env in the working directory");
    Ok(())
}

#[test]
fn only_an_archive_needs_the_variables() -> TestResult {
    let files = Files::new()?;
    let _path = files.add("release.bin", &Release::new(FirmwareVersion::V102).file())?;
    let _path = files.add(".env", b"not a line of a file with variables")?;
    let _text = printed(&mut files.command(&["deck", "release.bin"]))?;
    let _text = printed(&mut files.command(&["--env", "missing", "inspect", "release.bin"]))?;
    Ok(())
}

/// The example has every variable that the program reads, with a value of the
/// right length.
#[test]
fn the_example_file_names_both_variables() -> TestResult {
    let files = Files::new()?;
    let mask = PrefixMask::from_bytes([0; 8]);
    let key = FirmwareKey::from_bytes([0; 32]);
    let archive = Release::new(FirmwareVersion::V103).archive(mask, key);
    let _path = files.add("update.zip", &archive)?;
    let _path = files.add(".env", include_bytes!("../.env.example"))?;
    let _text = printed(&mut files.command(&["deck", "update.zip"]))?;
    Ok(())
}
