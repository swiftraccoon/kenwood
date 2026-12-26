//! The commands of the program.

use std::error::Error;
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand, ValueEnum};
#[cfg(feature = "unicorn")]
use cli_console::variables::EnvFile;
use cli_console::{Exit, Stream, aprintln, emit};
use tmd750_emu::{
    CaptureLog, EmuError, FullSystemOptions, FullSystemPlan, HeadOptions, HeadRunPlan, Result,
    RunnerKind,
};

#[cfg(feature = "unicorn")]
use crate::{firmware, mcu_run, radio};

/// The end of the program's help.
fn end_of_help() -> String {
    let firmware = if cfg!(feature = "unicorn") {
        FIRMWARE_HELP
    } else {
        "This build has neither radio nor mcu-run. They need the cargo feature unicorn."
    };
    format!(
        "{firmware}\n\n\
         Exit codes: 0 success; 1 an error, such as a file that is not valid; 2 a wrong\n\
         command line; 3 compare found another reply."
    )
}

/// Where the firmware comes from, for the end of the program's help.
const FIRMWARE_HELP: &str = "\
FILE of --firmware is a release of firmware 1.02, an update archive of firmware
1.03, or a deck image, which is the firmware of the main unit alone. Its content
tells which it is. Without --firmware, a variable names the file. The mask and
the key of an update archive always come from variables. They stand in the
environment or in the file .env of the working directory:

  TMD750_V102_RELEASE      path of a 1.02 release
  TMD750_V103_ZIP          path of a 1.03 update archive, for --version v103
  TMD750_V103_PREFIX_MASK  mask of its prefix, 16 hexadecimal digits
  TMD750_V103_KEY          key of the release in it, 64 hexadecimal digits

The command variables shows which ones are set, and its help explains the file.";

/// The end of the help of `radio` and `mcu-run`.
#[cfg(feature = "unicorn")]
const VARIABLES_HELP: &str = "\
Without --firmware, the variable TMD750_V102_RELEASE names the file, or
TMD750_V103_ZIP with --version v103. An update archive also needs the variables
TMD750_V103_PREFIX_MASK and TMD750_V103_KEY, and 487 MB of memory. The end of
the program's help says more.";

/// The end of the help of `variables`.
#[cfg(feature = "unicorn")]
const FILE_HELP: &str = "\
The file is .env in the working directory, or the one that --env names, which
must exist. It has a line NAME=value for each variable. A line that begins with
# is a comment. $NAME and ${NAME} stand for the value of another variable,
except in single quotes.

The environment comes before the file. A path cannot be made from a key or the
mask. Keep the file out of version control and out of logs.

Only radio and mcu-run read variables. With --firmware they read none, except
the mask and the key for an update archive.";

/// The end of the help of `compare`.
const RECORDING_HELP: &str = "\
A recording is a text file of up to 16 MiB with one exchange in each line. This
is the request ID with the answer ID TM-D750:

  {\"request_hex\": \"49440d\", \"response_hex\": \"494420544d2d443735300d\"}

An exchange can also have a text in \"label\".";

/// Run the firmware of the Kenwood TM-D750's main unit on this computer.
///
/// The command radio switches on an emulated radio that answers CAT commands.
/// Other commands run a program of the operation panel or a Linux kernel in
/// QEMU, and compare recordings of a serial line. None of them talks to a real
/// radio. The program tmd750-fw-cli takes firmware files apart.
#[derive(Debug, Parser)]
#[command(version, after_help = end_of_help())]
pub(crate) struct Cli {
    #[cfg(feature = "unicorn")]
    #[command(flatten)]
    env: EnvFile,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Switch on an emulated radio and send it CAT commands.
    ///
    /// The main unit of this radio runs its own firmware. Its other parts are
    /// stand-ins: it has no signal and no sound, and transmits nothing.
    ///
    /// Each answer is printed after its command. A byte that is no printable
    /// ASCII character appears as an escape such as \x00. "no answer" means that
    /// none came within a second of the radio's time. The refusals ? and N of the
    /// radio are answers like others. When a command makes the radio start again,
    /// the next one waits for the start.
    ///
    /// The radio's time passes only while it starts and answers, so the same
    /// commands get the same answers every time.
    #[cfg(feature = "unicorn")]
    #[command(after_help = VARIABLES_HELP)]
    Radio(radio::RadioArgs),
    /// Run a piece of the main unit's program and print what it did.
    ///
    /// The processor has memory and nothing else, so the program does not get
    /// through its start; the command radio runs the whole program. The image
    /// stands at 0xc0000000, its place in the radio, without its header of 0x270
    /// bytes.
    ///
    /// The output has the reason for the end and some registers. It also has the
    /// first 16 accesses to addresses without memory and the first 16 writes to
    /// the register window that --policy describes.
    ///
    /// The run succeeds if it gets through all --instructions. Every other end is
    /// an error, also the return of a function that was started with --entry. More
    /// than 256 such accesses or 1024 such writes are an error too.
    #[cfg(feature = "unicorn")]
    #[command(after_help = VARIABLES_HELP)]
    McuRun(mcu_run::McuRunArgs),
    /// Show which files, keys and mask are set.
    ///
    /// The output tells for each variable whether it is set in the environment
    /// or in the file, and for a path whether the file exists. A key or the mask
    /// is never printed.
    #[cfg(feature = "unicorn")]
    #[command(after_help = FILE_HELP)]
    Variables,
    /// Print or run the QEMU command for the operation panel's main program.
    ///
    /// The program is ex5240-Head_main. DIRECTORY/rootfs must have the files of
    /// the root filesystem, as the command files of tmd750-fw-cli writes them.
    /// DIRECTORY/root is for what the program gets: empty files in place of the
    /// devices, and scripts in place of the commands that it calls. The scripts
    /// write each call to DIRECTORY/root/var/log/tmd750-emu/commands.log.
    ///
    /// Without --prepare and --run, only the command is printed. QEMU alone does
    /// not keep the program from your files, so --run needs the sandbox bwrap,
    /// which only Linux has.
    HeadPlan(HeadPlanArgs),
    /// Print or run the QEMU command that boots a Linux kernel.
    ///
    /// QEMU does not have the board of the radio, so take a kernel that was
    /// built for its machine virt. The guest has a Cortex-A7, 256 MiB of memory,
    /// the root filesystem as a virtio disk, and no network. What it writes to
    /// its serial port is the output of QEMU.
    ///
    /// Without --run, the command is printed and no file is opened.
    FullSystemPlan(FullSystemPlanArgs),
    /// Compare the replies in two recordings of a serial line.
    ///
    /// Both recordings must have the same requests in the same order. The first
    /// reply that differs is printed and ends the comparison with the exit code 3.
    /// Different requests, exchanges that are left over, and a BASELINE without
    /// exchanges are errors.
    #[command(after_help = RECORDING_HELP)]
    Compare {
        /// Recording with the requests and the expected replies.
        baseline: PathBuf,
        /// The other recording. Without it, a made-up model of the panel's
        /// command server ex5240-head answers.
        #[arg(long, value_name = "FILE")]
        candidate: Option<PathBuf>,
    },
}

/// Arguments of `head-plan`.
#[derive(Debug, Args)]
pub(crate) struct HeadPlanArgs {
    /// Directory with the directory rootfs. The directory root is made in it, so
    /// take one that only you can write to.
    #[arg(long, value_name = "DIRECTORY")]
    workdir: PathBuf,
    /// How QEMU is started.
    #[arg(long, value_enum, default_value_t = RunnerArg::QemuArm)]
    runner: RunnerArg,
    /// The program qemu-arm. bwrap needs a static one with an absolute path.
    #[arg(long, value_name = "PROGRAM", default_value = "qemu-arm")]
    qemu: PathBuf,
    /// The program proot.
    #[arg(long, value_name = "PROGRAM", default_value = "proot")]
    proot: PathBuf,
    /// The program chroot.
    #[arg(long, value_name = "PROGRAM", default_value = "chroot")]
    chroot: PathBuf,
    /// Another program than ex5240-Head_main. For qemu-arm this is its path on
    /// this computer, and for the other runners its path in the radio.
    #[arg(long, value_name = "PATH")]
    program: Option<String>,
    /// An argument of the program. It can be repeated, and replaces the default
    /// argument -diSTM0.
    #[arg(long = "arg", value_name = "ARG")]
    args: Vec<String>,
    /// Also create DIRECTORY/root, which must not exist. On Windows the copy
    /// for inspection uses %3A for a colon and %25 for a percent sign in sys.
    #[arg(long)]
    prepare: bool,
    /// Create DIRECTORY/root, which must not exist, and run the command. Needs
    /// --runner bwrap. The program has 30 seconds and can write 1 MiB. More than
    /// this is an error, and so is an exit code that is not 0; the message has the
    /// output.
    #[arg(long)]
    run: bool,
}

/// How `head-plan` starts QEMU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum RunnerArg {
    /// In a sandbox of Linux, without network and without your files.
    Bwrap,
    /// As qemu-arm -L DIRECTORY/rootfs.
    #[value(name = "qemu-arm")]
    QemuArm,
    /// As proot -q QEMU -R DIRECTORY/root.
    #[value(name = "proot")]
    Proot,
    /// As chroot DIRECTORY/root QEMU.
    #[value(name = "chroot")]
    Chroot,
}

/// Arguments of `full-system-plan`.
#[derive(Debug, Args)]
struct FullSystemPlanArgs {
    /// Image of the kernel.
    #[arg(long, value_name = "FILE")]
    kernel: PathBuf,
    /// Raw image of the root filesystem, as the command extract of tmd750-fw-cli
    /// writes it.
    #[arg(long, value_name = "FILE")]
    rootfs: PathBuf,
    /// Device tree for the machine virt. That of the radio is refused.
    #[arg(long, value_name = "FILE")]
    dtb: Option<PathBuf>,
    /// Run QEMU with a copy of the root filesystem and print its output. QEMU has
    /// 30 seconds and can write 1 MiB. More than this is an error, and so is an
    /// exit code that is not 0; the message has the output.
    #[arg(long)]
    run: bool,
}

/// Run a command. It ends with [`Exit::Different`] if `compare` finds another
/// reply.
pub(crate) fn execute(cli: Cli) -> std::result::Result<Exit, Box<dyn Error + Send + Sync>> {
    match cli.command {
        #[cfg(feature = "unicorn")]
        Command::Radio(args) => radio::run(&args, &cli.env)?,
        #[cfg(feature = "unicorn")]
        Command::McuRun(args) => mcu_run::run(&args, &cli.env)?,
        #[cfg(feature = "unicorn")]
        Command::Variables => {
            for line in cli.env.load(firmware::NAMES)?.report()? {
                aprintln!("{line}");
            }
        }
        Command::HeadPlan(args) => run_head_plan(&args)?,
        Command::FullSystemPlan(args) => run_full_system_plan(args)?,
        Command::Compare {
            baseline,
            candidate,
        } => return Ok(compare(&baseline, candidate.as_deref())?),
    }
    Ok(Exit::Success)
}

/// Send the requests of a recording to a peer and compare the replies.
fn compare(baseline: &Path, candidate: Option<&Path>) -> Result<Exit> {
    use tmd750_emu::session::RadioBackend;
    let log = read_capture(baseline)?;
    if log.exchanges().is_empty() {
        return Err(EmuError::InvalidCapture {
            reason: "baseline contains no exchanges".to_owned(),
        });
    }
    let mut peer = match candidate {
        Some(path) => RadioBackend::recorded(&read_capture(path)?)?,
        None => RadioBackend::modeled(),
    };
    for (index, exchange) in log.exchanges().iter().enumerate() {
        let actual = peer.send_bytes(&exchange.request()?)?;
        let expected = exchange.response()?;
        if actual != expected {
            let offset = actual
                .iter()
                .zip(&expected)
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| actual.len().min(expected.len()));
            aprintln!(
                "first difference at exchange {index}, reply byte {offset} (expected {} bytes, observed {})",
                expected.len(),
                actual.len()
            );
            return Ok(Exit::Different);
        }
    }
    peer.finish()?;
    aprintln!("{} exchanges matched", log.exchanges().len());
    Ok(Exit::Success)
}

fn read_capture(path: &Path) -> Result<CaptureLog> {
    use std::io::Read as _;
    const MAX_CAPTURE_BYTES: usize = 16 << 20;
    let limit = u64::try_from(MAX_CAPTURE_BYTES.saturating_add(1)).map_err(|_| {
        EmuError::InvalidCapture {
            reason: "capture size limit does not fit in u64".to_owned(),
        }
    })?;
    let file = std::fs::File::open(path).map_err(|error| EmuError::io(path, error))?;
    let mut text = String::new();
    let count = file
        .take(limit)
        .read_to_string(&mut text)
        .map_err(|error| EmuError::io(path, error))?;
    if count > MAX_CAPTURE_BYTES {
        return Err(EmuError::InvalidCapture {
            reason: format!("{}: capture exceeds 16 MiB", path.display()),
        });
    }
    let mut log = CaptureLog::new();
    for (index, line) in text.lines().enumerate() {
        let line_number = index.saturating_add(1);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed = CaptureLog::from_jsonl(trimmed).map_err(|error| EmuError::InvalidCapture {
            reason: format!("{}:{line_number}: {error}", path.display()),
        })?;
        let exchange = parsed
            .exchanges()
            .first()
            .ok_or_else(|| EmuError::InvalidCapture {
                reason: format!("{}:{line_number}: missing exchange", path.display()),
            })?;
        log.push(exchange.clone())?;
    }
    Ok(log)
}

fn run_head_plan(args: &HeadPlanArgs) -> Result<()> {
    if args.run && args.runner != RunnerArg::Bwrap {
        return Err(EmuError::Unsupported {
            feature: "head execution requires --runner bwrap and a static --qemu executable",
        });
    }
    let workdir = absolute_path(&args.workdir)?;
    if workdir.to_str().is_none() {
        return Err(EmuError::InvalidPlan {
            reason: format!("work directory {} is not UTF-8", workdir.display()),
        });
    }
    for (path, what) in [
        (&args.qemu, "QEMU user-mode binary"),
        (&args.proot, "proot binary"),
        (&args.chroot, "chroot binary"),
    ] {
        if path.to_str().is_none() {
            return Err(EmuError::InvalidPlan {
                reason: format!("{what} path {} is not UTF-8", path.display()),
            });
        }
    }
    let root = workdir.join("root");
    let sysroot = workdir.join("rootfs");
    let program = head_program(args, &sysroot)?;
    let mut options = HeadOptions {
        runner: match args.runner {
            RunnerArg::Bwrap => RunnerKind::Bwrap,
            RunnerArg::QemuArm => RunnerKind::QemuArm,
            RunnerArg::Proot => RunnerKind::Proot,
            RunnerArg::Chroot => RunnerKind::Chroot,
        },
        qemu: args.qemu.clone(),
        proot: args.proot.clone(),
        chroot: args.chroot.clone(),
        root,
        sysroot,
        program,
        ..HeadOptions::default()
    };
    if !args.args.is_empty() {
        options.args.clone_from(&args.args);
    }
    let prepared = args.prepare || args.run;
    let plan = if prepared {
        HeadRunPlan::prepare(&options)?
    } else {
        HeadRunPlan::plan(&options)?
    };
    print_head_plan(&plan, prepared);
    if args.run {
        let result = plan.execute()?;
        if !result.success {
            return Err(external_command_failure(
                "head runner",
                result.exit_code,
                result.timed_out,
                result.truncated,
                result.drain_status,
                &result.stdout,
                &result.stderr,
            ));
        }
        print_run(result.exit_code, &result.stdout, &result.stderr);
    }
    Ok(())
}

fn head_program(args: &HeadPlanArgs, sysroot: &Path) -> Result<String> {
    let default_program = match args.runner {
        RunnerArg::QemuArm => {
            let program = sysroot.join("usr/bin/ex5240-Head_main");
            program
                .to_str()
                .ok_or_else(|| EmuError::InvalidPlan {
                    reason: format!("default program path {} is not UTF-8", program.display()),
                })?
                .to_owned()
        }
        RunnerArg::Bwrap | RunnerArg::Proot | RunnerArg::Chroot => {
            "/usr/bin/ex5240-Head_main".to_owned()
        }
    };
    match args.runner {
        RunnerArg::QemuArm => {
            let program = args.program.clone().unwrap_or(default_program);
            let path = Path::new(&program);
            if path.is_absolute() {
                Ok(program)
            } else {
                let absolute = absolute_path(path)?;
                absolute
                    .to_str()
                    .ok_or_else(|| EmuError::InvalidPlan {
                        reason: format!("program path {} is not UTF-8", path.display()),
                    })
                    .map(str::to_owned)
            }
        }
        RunnerArg::Bwrap | RunnerArg::Proot | RunnerArg::Chroot => {
            Ok(args.program.clone().unwrap_or(default_program))
        }
    }
}

fn print_head_plan(plan: &HeadRunPlan, prepared: bool) {
    aprintln!("{}", plan.render());
    aprintln!("prepared: {prepared}");
    let runner = plan.runner();
    match runner.working_directory() {
        Some(directory) => aprintln!("working directory: {}", directory.display()),
        None => aprintln!("working directory: none"),
    }
    for (key, value) in runner.env() {
        aprintln!("env {key}={value}");
    }
    aprintln!("program: {}", runner.program());
    aprintln!("args: {:?}", runner.args());
    aprintln!("fake root: {}", plan.root().display());
    aprintln!("stub bin: {}", plan.stub_bin().display());
    aprintln!("log dir: {}", plan.log_dir().display());
    for note in runner.notes() {
        aprintln!("note: {note}");
    }
}

fn absolute_path(path: &Path) -> Result<PathBuf> {
    std::path::absolute(path).map_err(|error| EmuError::io(path, error))
}

fn external_command_failure(
    program: &str,
    exit_code: Option<i32>,
    timed_out: bool,
    truncated: bool,
    drain: tmd750_emu::runner::DrainStatus,
    stdout: &str,
    stderr: &str,
) -> EmuError {
    EmuError::ExternalCommand {
        program: program.to_owned(),
        status: format!(
            "exit_code={exit_code:?}, timed_out={timed_out}, truncated={truncated}, drain={drain:?}"
        ),
        stderr: format!("stdout:\n{stdout}\nstderr:\n{stderr}"),
    }
}

/// Print how a successful external command ended, and what it wrote.
fn print_run(exit_code: Option<i32>, stdout: &str, stderr: &str) {
    aprintln!("exit code: {exit_code:?}");
    aprintln!("success: true");
    for (stream, text) in [(Stream::Stdout, stdout), (Stream::Stderr, stderr)] {
        emit(stream, format_args!("{stream}:"));
        for line in text.lines() {
            emit(stream, format_args!("{line}"));
        }
    }
}

fn run_full_system_plan(args: FullSystemPlanArgs) -> Result<()> {
    let mut options = FullSystemOptions::virt(args.rootfs, args.kernel);
    options.dtb = args.dtb;
    let plan = FullSystemPlan::new(options)?;
    aprintln!("{}", plan.render());
    for note in plan.notes() {
        aprintln!("note: {note}");
    }
    if args.run {
        let result = plan.execute()?;
        if !result.success {
            return Err(external_command_failure(
                "system QEMU",
                result.exit_code,
                result.timed_out,
                result.truncated,
                result.drain_status,
                &result.stdout,
                &result.stderr,
            ));
        }
        print_run(result.exit_code, &result.stdout, &result.stderr);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::error::ErrorKind;

    use super::*;

    const README: &str = include_str!("../README.md");
    /// The other program writes the files that some commands need.
    const OTHER_README: &str = include_str!("../../tmd750-fw-cli/README.md");

    #[test]
    fn readme_commands_parse() -> std::result::Result<(), Box<dyn Error>> {
        for readme in [README, OTHER_README] {
            let commands = cli_console::testing::commands(readme, env!("CARGO_PKG_NAME"));
            assert!(!commands.is_empty(), "expected command examples");
            for command in commands {
                let needs_unicorn = command
                    .iter()
                    .any(|word| matches!(word.as_str(), "radio" | "mcu-run" | "variables"));
                let parsed = Cli::try_parse_from(&command);
                if !cfg!(feature = "unicorn") && needs_unicorn {
                    assert!(
                        matches!(&parsed, Err(error) if error.kind() == ErrorKind::InvalidSubcommand),
                        "{command:?} needs the feature unicorn"
                    );
                } else {
                    let _parsed = parsed?;
                }
            }
        }
        Ok(())
    }

    #[test]
    fn readmes_extract_files_before_head_plan() -> std::result::Result<(), Box<dyn Error>> {
        for readme in [README, OTHER_README] {
            let files = readme
                .lines()
                .position(|line| line.starts_with("tmd750-fw-cli files "))
                .ok_or("the README has no files command")?;
            let plan = readme
                .lines()
                .position(|line| line == "tmd750-emu-cli head-plan --workdir work")
                .ok_or("the README has no head-plan command for the work directory")?;
            assert!(files < plan, "files must precede head-plan");
        }
        Ok(())
    }
}
