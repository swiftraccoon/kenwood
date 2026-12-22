//! Command line of the extractor.

#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::{Args, Parser, Subcommand};
use cli_console::{Exit, aprintln};
use mcp_d75_extract::{
    BuildOptions, ExtractError, Manifest, RadioModel, build_manifest, check_outputs,
    diff_manifests, rust_text, write_outputs,
};
use tempfile::TempDir;
// These packages do their work in the library.
use {
    durable_file as _, fancy_regex as _, regex as _, serde as _, serde_json as _, sha2 as _,
    thiserror as _,
};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// The text of `--help` before the commands.
const LONG_ABOUT: &str = "\
Reads the memory layout of a TH-D75 or TM-D750 from Kenwood's programming software

The programs MCP-D75 and MCP-D750 have an address in the memory of the radio for
every menu setting. The command extract finds these addresses and saves them in
a JSON file, the manifest. The command diff compares two manifests. Neither of
them uses a radio.

The exit code is 0 for success, 1 after a failure, 2 for a wrong command line and
3 if diff found changes.";

/// The arguments of the program.
#[derive(Debug, Parser)]
#[command(version, about, long_about = LONG_ABOUT)]
struct Cli {
    #[command(subcommand)]
    action: Action,
}

/// What the program does.
#[derive(Debug, Subcommand)]
enum Action {
    /// Save the memory layout that a program has
    ///
    /// The program is a file of Kenwood's (--assembly), which ilspycmd decompiles
    /// into a temporary directory, or a C# project that ilspycmd has already
    /// written (--source-dir).
    ///
    /// Saves the manifest at --output and, if asked for, the Rust table of
    /// kenwood-thd75 or kenwood-tmd750 at --rust-output, and creates missing
    /// directories. If the program has a form that is not known, this is an
    /// error, and no file is written.
    #[command(verbatim_doc_comment)]
    Extract(ExtractArgs),
    /// Compare the manifests of two versions
    ///
    /// Prints a line for everything that is new (+), gone (-) or changed (~): the
    /// address of a setting, how it is stored, its accepted values and options,
    /// and the place and number of the records in a list. Other version numbers
    /// alone are no change.
    ///
    /// The exit code is 0 without a change and 3 with one.
    #[command(verbatim_doc_comment)]
    Diff(DiffArgs),
}

/// Arguments of `diff`.
#[derive(Debug, Args)]
struct DiffArgs {
    /// Manifest of the older version.
    old: PathBuf,
    /// Manifest of the newer version, for the same radio.
    new: PathBuf,
}

/// Arguments of `extract`.
#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("source").required(true).multiple(false)))]
struct ExtractArgs {
    /// The radio of the program.
    #[arg(long, value_enum)]
    model: RadioModel,
    /// Read this C# project, which `ilspycmd -p` has written.
    #[arg(long, value_name = "DIR", group = "source")]
    source_dir: Option<PathBuf>,
    /// Decompile this program: the exe file of MCP-D75 or MCP-D750.
    #[arg(long, value_name = "FILE", group = "source")]
    assembly: Option<PathBuf>,
    /// The program that decompiles.
    #[arg(long, value_name = "FILE", default_value = "ilspycmd")]
    ilspycmd: PathBuf,
    /// Version of the program, such as 1.03. It is only noted in the manifest.
    #[arg(long, value_name = "VERSION")]
    mcp_version: String,
    /// Firmware that the program is for. It is only noted in the manifest.
    #[arg(long, value_name = "VERSION")]
    firmware: String,
    /// Take the labels of the options from this file: English.lng of the program.
    #[arg(long, value_name = "FILE")]
    language_file: Option<PathBuf>,
    /// Save the manifest here.
    #[arg(long, value_name = "FILE")]
    output: PathBuf,
    /// Save the Rust table here.
    #[arg(long, value_name = "FILE")]
    rust_output: Option<PathBuf>,
    /// Fail if the program has more or fewer settings than the known version.
    #[arg(long)]
    strict_known_layout: bool,
    /// Write nothing, and fail if --output or --rust-output would change.
    #[arg(long)]
    check: bool,
}

fn main() -> Exit {
    cli_console::run(execute)
}

fn execute(cli: Cli) -> Result<Exit> {
    match cli.action {
        Action::Extract(args) => extract(&args).map(Exit::from),
        Action::Diff(args) => diff(&args),
    }
}

/// Extract a manifest. The content of all files is ready before one is written.
fn extract(args: &ExtractArgs) -> Result<()> {
    let model = args.model.specification();
    let mut options = BuildOptions::new(model, &args.mcp_version, &args.firmware)?
        .with_strict_known_layout(args.strict_known_layout);
    if let Some(path) = &args.language_file {
        options = options.with_language_file(path.clone());
    }
    let manifest = match (&args.source_dir, &args.assembly) {
        (Some(project), None) => build_manifest(project, &options)?,
        (None, Some(assembly)) => {
            let project = decompile(assembly, &args.ilspycmd)?;
            build_manifest(project.path(), &options)?
        }
        _ => return Err("give either --source-dir or --assembly".into()),
    };
    let json = manifest.to_json()?;
    let mut outputs = vec![(args.output.as_path(), json.as_str())];
    let registry;
    if let Some(path) = &args.rust_output {
        registry = rust_text(&manifest)?;
        outputs.push((path, &registry));
    }
    if args.check {
        check_outputs(&outputs)?;
    } else {
        write_outputs(&outputs)?;
    }
    Ok(())
}

/// Decompile a program into a temporary directory, and wait until this is done.
fn decompile(assembly: &Path, ilspycmd: &Path) -> Result<TempDir> {
    if !assembly.is_file() {
        return Err(format!("assembly not found: {}", assembly.display()).into());
    }
    let project = tempfile::Builder::new()
        .prefix("mcp-extract-ilspy-")
        .tempdir()
        .map_err(|source| ExtractError::Io {
            operation: "create decompiler temporary directory",
            path: std::env::temp_dir(),
            source,
        })?;
    let status = Command::new(ilspycmd)
        .arg("--disable-updatecheck")
        .arg("-p")
        .arg("-o")
        .arg(project.path())
        .arg(assembly)
        .status()
        .map_err(|source| ExtractError::Io {
            operation: "run decompiler",
            path: ilspycmd.to_owned(),
            source,
        })?;
    if status.success() {
        Ok(project)
    } else {
        Err(format!("ILSpy decompilation failed: {status}").into())
    }
}

/// Print the differences between two manifests.
fn diff(args: &DiffArgs) -> Result<Exit> {
    let read = |path: &Path| -> Result<Manifest> {
        let text = std::fs::read_to_string(path).map_err(|source| ExtractError::Io {
            operation: "read manifest",
            path: path.to_owned(),
            source,
        })?;
        Ok(Manifest::from_json(&text)?)
    };
    let report = diff_manifests(&read(&args.old)?, &read(&args.new)?)?;
    for line in &report.lines {
        aprintln!("{line}");
    }
    Ok(if report.differences == 0 {
        Exit::Success
    } else {
        Exit::Different
    })
}

#[test]
fn readme_commands_parse() -> std::result::Result<(), String> {
    cli_console::testing::parse_commands::<Cli>(include_str!("../README.md")).map(drop)
}
