#![doc = include_str!("../README.md")]
#![deny(clippy::print_stdout, clippy::print_stderr)]

mod commands;

use std::error::Error;
use std::path::PathBuf;

use clap::builder::{PossibleValue, PossibleValuesParser, TypedValueParser};
use clap::{Args, Parser, Subcommand, ValueEnum};
use cli_console::Exit;
use cli_console::variables::EnvFile;
#[cfg(test)]
use tempfile as _;
use tmd750_fw::firmware::PartitionNumber;
use tmd750_fw::release::{FirmwareVersion, Part};

/// The end of the program's help.
const END_OF_HELP: &str = "\
FILE is a release of firmware 1.02, an update archive of firmware 1.03, or the
image of one part, such as a root filesystem. Its content tells which it is, so
it can have any name. Every file except the archive can be gzip-compressed.

An update archive is encrypted. Two variables open it, in the environment or in
the file .env of the working directory:

  TMD750_V103_PREFIX_MASK  mask of its prefix, 16 hexadecimal digits
  TMD750_V103_KEY          key of the release in it, 64 hexadecimal digits

Exit codes: 0 success; 1 an error, such as a file that is not valid; 2 a wrong
command line; 3 compare-rootfs found differences.";

/// The end of the help of the commands that read a release.
const ARCHIVE_HELP: &str = "\
An update archive needs the variables TMD750_V103_PREFIX_MASK and
TMD750_V103_KEY, and 487 MB of memory. The end of the program's help says more.";

/// The end of the help of the commands that run `debugfs`.
const DEBUGFS_HELP: &str = "\
This command needs the program debugfs of e2fsprogs. It reads a copy of the
image, of up to 1 GiB, in the temporary directory. Nothing is mounted or
repaired. Changes that wait in the journal of the image are not shown;
needs_recovery tells whether there are any.";

/// Look into firmware files of the Kenwood TM-D750 and take them apart.
///
/// The commands print what a file holds, write its parts to new files, compare
/// root filesystems and verify files. They need no radio, run no firmware and
/// change no file.
#[derive(Debug, Parser)]
#[command(version, after_help = END_OF_HELP)]
struct Cli {
    #[command(flatten)]
    env: EnvFile,
    #[command(subcommand)]
    command: Action,
}

/// `tmd750-emu-cli` needs files that this program writes.
#[test]
fn readme_commands_parse() -> Result<(), String> {
    for readme in [
        include_str!("../README.md"),
        include_str!("../../tmd750-emu-cli/README.md"),
    ] {
        let _commands = cli_console::testing::parse_commands::<Cli>(readme)?;
    }
    Ok(())
}

#[derive(Debug, Subcommand)]
enum Action {
    /// Print what a file is, its versions and where its parts are.
    ///
    /// Offsets and lengths count bytes of the raw file, for an update archive those
    /// of the release in it. The offset of a deck section counts from the start of
    /// the deck image.
    ///
    /// The prefix of an update archive has three records: of the release, of the
    /// encrypted panel image and of the encrypted deck image. When a variable is
    /// missing, a note names it, and only what can be read without it is printed.
    #[command(after_help = ARCHIVE_HELP)]
    Inspect(Input),
    /// Write one part to a new file.
    ///
    /// The new file is raw and decrypted. FILE can also be the compressed image of
    /// the part.
    #[command(after_help = ARCHIVE_HELP)]
    Extract {
        #[command(flatten)]
        input: Input,
        /// The part.
        #[arg(value_parser = part_parser())]
        part: Part,
        /// The new file. Its directory must exist.
        #[arg(long, value_name = "NEW")]
        output: PathBuf,
    },
    /// Write the files of the root filesystem to a new directory.
    ///
    /// This is the root filesystem of the operation panel. Files keep their
    /// permissions, and directories and symbolic links are made too. Owners,
    /// set-ID bits, devices and extended attributes are left out. A link with an
    /// absolute target means a place in the radio, not on this computer.
    ///
    /// The command needs Unix. The file system of the new directory must keep
    /// names apart that differ only in upper and lower case. On macOS, make a
    /// case-sensitive volume for it.
    ///
    /// The command head-plan of tmd750-emu-cli runs a program from the new
    /// directory, if it is named DIRECTORY/rootfs for its --workdir DIRECTORY.
    #[command(after_help = rootfs_help())]
    Files {
        #[command(flatten)]
        input: Input,
        /// The new directory. Missing parent directories are created.
        #[arg(long, value_name = "DIRECTORY")]
        output: PathBuf,
        #[command(flatten)]
        tool: Tool,
    },
    /// List the files of the root filesystem.
    ///
    /// The first line counts them and shows what the superblock says. Each other
    /// line has the mode, the user, the group and the path, and then the SHA-256
    /// digest of a file or the target of a link.
    #[command(after_help = rootfs_help())]
    Inventory {
        #[command(flatten)]
        input: Input,
        #[command(flatten)]
        tool: Tool,
    },
    /// Compare two root filesystems.
    ///
    /// Prints the paths that CANDIDATE does not have (missing), that only it has
    /// (added), with another type, content or link target (content), and with
    /// another mode, user or group (metadata). Hard links, times, device
    /// numbers, ACLs and extended attributes are not compared. The exit code is
    /// 3 when something differs.
    #[command(after_help = rootfs_help())]
    CompareRootfs {
        /// 1.02 release, 1.03 update archive or image, raw or gzip-compressed.
        baseline: PathBuf,
        /// The other release, update archive or image.
        candidate: PathBuf,
        #[command(flatten)]
        tool: Tool,
    },
    /// Print the kernel's device tree: model, memory and kernel arguments.
    ///
    /// The kernel is that of the operation panel. The boot images of firmware 1.02
    /// have the device tree; that of side A is read.
    #[command(after_help = ARCHIVE_HELP)]
    Dtb(Input),
    /// Print where the main unit's program starts and where its sections are.
    ///
    /// The program is the deck image. The output has the address at which it
    /// starts, and for each section its offset in the image, its length and its
    /// address in the memory. Sections 1 and 2 have no address, because the program
    /// reads them from the flash.
    #[command(after_help = ARCHIVE_HELP)]
    Deck(Input),
    /// Save the lengths and SHA-256 digests of files.
    ///
    /// Writes a manifest, a JSON file that the command verify reads. Name a
    /// release or an update archive, images of partitions, or both. No path can
    /// lead through a symbolic link below DIRECTORY. A file is read as it is, so a
    /// compressed image has another digest than the raw one.
    Manifest(Manifest),
    /// Check files against a manifest.
    ///
    /// Lists the files when all of them are as the manifest says. Otherwise the
    /// error names the first one that is missing or differs.
    Verify {
        /// The file that the command manifest wrote.
        manifest: PathBuf,
        /// Directory with the files.
        #[arg(long, value_name = "DIRECTORY")]
        root: PathBuf,
    },
    /// List the partitions of the flash memory in the operation panel.
    ///
    /// The numbers are those of Linux, so p6 is /dev/mmcblk1p6. A sector has 512
    /// bytes. "measured" is the length that Linux gives where it is not that of
    /// the partition table; an image of the partition has this length.
    Layout,
    /// Print which bank of boot images is active.
    ///
    /// active=0 is bank A and active=1 is bank B. The checksum is verified.
    Metadata {
        /// Image of the partition metadata1 or metadata2.
        image: PathBuf,
    },
    /// Print the active boot side and the versions of the software on both sides.
    BootInfo {
        /// Image of the partition data1.
        image: PathBuf,
    },
}

/// The file that a command reads.
#[derive(Debug, Args)]
struct Input {
    /// 1.02 release, 1.03 update archive or image, raw or gzip-compressed.
    file: PathBuf,
}

/// The program that reads a root filesystem.
#[derive(Debug, Args)]
struct Tool {
    /// The program debugfs, as a name in PATH or as a path.
    #[arg(long, value_name = "PROGRAM", default_value = "debugfs")]
    debugfs: PathBuf,
}

fn rootfs_help() -> String {
    format!("{DEBUGFS_HELP}\n\n{ARCHIVE_HELP}")
}

/// Reads the name of a part.
fn part_parser() -> impl TypedValueParser<Value = Part> {
    let names = Part::ALL.map(|part| {
        PossibleValue::new(part.name()).help(match part {
            Part::Panel => "Software of the operation panel: the next four parts, kernels and data",
            Part::BootA => "Boot image of side A, for the partition fip-a",
            Part::BootB => "Boot image of side B, for the partition fip-b",
            Part::Rootfs => "Root filesystem of the operation panel, an ext4 image",
            Part::DeviceTree => "Device tree of the kernel, from the boot image of side A",
            Part::Deck => "Firmware of the main unit, which tmd750-emu-cli runs",
        })
    });
    PossibleValuesParser::new(names).try_map(|name| {
        Part::ALL
            .into_iter()
            .find(|part| part.name() == name)
            .ok_or("no part has this name")
    })
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Version {
    /// Firmware 1.02.
    V102,
    /// Firmware 1.03.
    V103,
}

impl From<Version> for FirmwareVersion {
    fn from(version: Version) -> Self {
        match version {
            Version::V102 => Self::V102,
            Version::V103 => Self::V103,
        }
    }
}

#[derive(Debug, Args)]
struct Manifest {
    /// 1.02 release or 1.03 update archive, as a path below DIRECTORY.
    file: Option<PathBuf>,
    /// Image of a partition: its number in Linux and a path below DIRECTORY, as
    /// in 6=rootfs.img. Can be repeated.
    #[arg(long, value_name = "NUMBER=PATH", value_parser = parse_partition)]
    partition: Vec<(PartitionNumber, PathBuf)>,
    /// Firmware version of the images. It is not compared with them. With FILE,
    /// the version is that of FILE.
    #[arg(
        long,
        value_enum,
        required_unless_present = "file",
        conflicts_with = "file"
    )]
    version: Option<Version>,
    /// Directory with the files.
    #[arg(long, value_name = "DIRECTORY")]
    root: PathBuf,
    /// The new manifest. An existing file is not replaced.
    #[arg(long, value_name = "NEW")]
    output: PathBuf,
}

fn parse_partition(text: &str) -> Result<(PartitionNumber, PathBuf), String> {
    let (index, path) = text.split_once('=').ok_or("expected NUMBER=PATH")?;
    let number = PartitionNumber::new(index.parse().map_err(|_| "expected partition number")?)
        .map_err(|e| e.to_string())?;
    Ok((number, PathBuf::from(path)))
}

fn main() -> Exit {
    cli_console::run(execute)
}

fn execute(cli: Cli) -> Result<Exit, Box<dyn Error + Send + Sync>> {
    let env = cli.env;
    match cli.command {
        Action::Inspect(input) => commands::inspect(&input.file, &env)?,
        Action::Extract {
            input,
            part,
            output,
        } => commands::extract(&input.file, &env, part, &output)?,
        Action::Files {
            input,
            output,
            tool,
        } => commands::files(&input.file, &env, &tool.debugfs, &output)?,
        Action::Inventory { input, tool } => {
            commands::inventory(&input.file, &env, &tool.debugfs)?;
        }
        Action::CompareRootfs {
            baseline,
            candidate,
            tool,
        } => return commands::compare_rootfs(&baseline, &candidate, &env, &tool.debugfs),
        Action::Dtb(input) => commands::device_tree(&input.file, &env)?,
        Action::Deck(input) => commands::deck(&input.file, &env)?,
        Action::Manifest(args) => commands::manifest(args)?,
        Action::Verify { manifest, root } => commands::verify(&manifest, &root)?,
        Action::Layout => commands::layout(),
        Action::Metadata { image } => commands::metadata(&image)?,
        Action::BootInfo { image } => commands::boot_info(&image)?,
    }
    Ok(Exit::Success)
}
