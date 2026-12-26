//! The commands that read a root filesystem.

mod common;

use clap as _;
use durable_file as _;

#[cfg(unix)]
mod unix {
    use std::error::Error;
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    use cli_console::Exit;
    use tempfile::TempDir;
    use tmd750_fw::release::FirmwareVersion;
    use tmd750_fw::testing::Release;

    use crate::common::{failure, printed, program};

    /// Answers as `debugfs` does about a directory `/etc` with a file
    /// `hostname`, and a link `/bin`. The file has other text in an image that
    /// ends with `candidate`.
    const DEBUGFS: &str = r#"#!/bin/sh
PATH=/usr/bin:/bin
while IFS= read -r line; do
  echo "debugfs: $line"
  case "$line" in
    "ls -p <2>") printf '/2/040755/0/0/.//\n/2/040755/0/0/..//\n/11/040755/0/0/etc//\n/14/120777/0/0/bin/7/\n' ;;
    "ls -p <11>") printf '/11/040755/0/0/.//\n/2/040755/0/0/..//\n/12/100644/0/0/hostname/5/\n' ;;
    "stat <14>") printf 'Fast link dest: "usr/bin"\n' ;;
    "dump <12> 12") if tail -c 9 image | grep -q candidate; then printf 'other' > 12; else printf 'first' > 12; fi ;;
  esac
done
"#;

    /// SHA-256 digest of the text in a release.
    const FIRST: &str = "a7937b64b8caa58f03721bb6bacf5c78cb235febe0e70b1b84cd99541461a08e";

    // One test: a second one that starts a process while the script is written
    // can make Linux refuse to run it.
    #[test]
    fn files_are_written_listed_and_compared() -> Result<(), Box<dyn Error>> {
        let directory = TempDir::new()?;
        let write = |name: &str, content: &[u8]| fs::write(directory.path().join(name), content);
        let mut release = Release::new(FirmwareVersion::V102);
        write("release.bin", &release.file())?;
        write("deck.bin", &release.deck_image())?;
        release.rootfs.extend(b"candidate");
        write("p6.img", &release.rootfs)?;
        write("debugfs", DEBUGFS.as_bytes())?;
        let executable = Permissions::from_mode(0o755);
        fs::set_permissions(directory.path().join("debugfs"), executable)?;
        let command = |arguments: &[&str]| {
            let mut command = program();
            let _command = command.current_dir(directory.path()).args(arguments);
            let _command = command.args(["--debugfs", "./debugfs"]);
            command
        };

        let list = printed(&mut command(&["inventory", "release.bin"]))?;
        let mut lines = list.lines();
        let summary = lines.next().ok_or("no first line")?;
        assert!(summary.starts_with("input paths=4 files=1 "), "{summary}");
        assert_eq!(
            lines.collect::<Vec<_>>(),
            [
                "040755 0 0 \"/\" directory",
                "120777 0 0 \"/bin\" -> \"usr/bin\"",
                "040755 0 0 \"/etc\" directory",
                &format!("100644 0 0 \"/etc/hostname\" sha256={FIRST}"),
            ],
            "one line for each path"
        );

        let files = ["files", "release.bin", "--output", "work/rootfs"];
        assert_eq!(
            printed(&mut command(&files))?,
            "extracted sysroot to work/rootfs from 4 paths\n",
            "the new directory"
        );
        let root = directory.path().join("work/rootfs");
        let file = root.join("etc/hostname");
        assert_eq!(fs::read(&file)?, b"first", "a file");
        let target = fs::read_link(root.join("bin"))?;
        assert_eq!(target, Path::new("usr/bin"), "a link");
        fs::write(&file, b"changed")?;
        let _error = failure(&mut command(&files))?;
        assert_eq!(fs::read(&file)?, b"changed", "no file is replaced");

        let compare = |candidate| command(&["compare-rootfs", "release.bin", candidate]);
        let same = printed(&mut compare("release.bin"))?;
        let expected = "missing=0\nadded=0\ncontent=0\nmetadata=0\n";
        assert!(same.ends_with(expected), "no difference: {same}");
        let output = compare("p6.img").output()?;
        let code = Some(Exit::Different.code().into());
        assert_eq!(output.status.code(), code, "{output:?}");
        let text = String::from_utf8(output.stdout)?;
        let expected = "missing=0\nadded=0\ncontent=1\ncontent \"/etc/hostname\"\nmetadata=0\n";
        assert!(text.ends_with(expected), "one difference: {text}");

        for arguments in [
            &["inventory", "deck.bin"][..],
            &["files", "deck.bin", "--output", "new"],
            &["compare-rootfs", "release.bin", "deck.bin"],
        ] {
            assert_eq!(
                failure(&mut command(arguments))?,
                "deck.bin: there is no root filesystem in this deck image",
                "{arguments:?}"
            );
        }
        Ok(())
    }
}

#[cfg(not(unix))]
mod elsewhere {
    use std::error::Error;

    use tempfile as _;
    use tmd750_fw as _;

    use crate::common::{failure, printed, program};

    #[test]
    fn files_requires_unix() -> Result<(), Box<dyn Error>> {
        let help = printed(program().args(["files", "--help"]))?;
        assert!(help.contains("The command needs Unix."), "{help}");
        let error = failure(program().args(["files", "release.bin", "--output", "new"]))?;
        assert_eq!(error, "the command files requires Unix", "no file is read");
        Ok(())
    }
}
