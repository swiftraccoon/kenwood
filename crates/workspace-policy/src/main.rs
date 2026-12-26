#![doc = include_str!("../README.md")]
#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::error::Error;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::{Parser, Subcommand};
use cli_console::{Exit, aprintln};

mod config;
mod lints;
mod prose;
#[cfg(test)]
mod tests;
mod verify;

type PolicyResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// Check the packages, the lint settings and the documents of a Rust workspace.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Arguments {
    #[command(subcommand)]
    operation: Operation,
    /// Directory of the workspace.
    #[arg(long, global = true, value_name = "DIRECTORY", default_value = ".")]
    root: PathBuf,
}

#[derive(Debug, Subcommand)]
enum Operation {
    /// Compare the members and their lint tables with the policy file.
    Check,
    /// Check, then run Clippy and the tests of each package by itself.
    Ci {
        /// Packages to lint and test; without any, the whole workspace.
        #[arg(value_name = "PACKAGE")]
        packages: Vec<String>,
    },
    /// Print Cargo's arguments for each feature set besides the default one.
    Features {
        /// Packages to list; without any, the whole workspace.
        #[arg(value_name = "PACKAGE")]
        packages: Vec<String>,
    },
    /// Check the width of lines, the length of documents, dashes and links.
    Prose {
        /// Files and directories to read; without any, the whole workspace.
        #[arg(value_name = "PATH")]
        paths: Vec<PathBuf>,
    },
    /// Break the lines of documents and comments that are too wide.
    Wrap {
        /// Files and directories to change; without any, the whole workspace.
        #[arg(value_name = "PATH")]
        paths: Vec<PathBuf>,
    },
}

/// The Cargo commands that check a package: with its default features, then
/// with each other feature set.
fn commands(package: &config::Package) -> impl Iterator<Item = Vec<&str>> {
    let sets = package.features.iter().map(config::FeatureSet::arguments);
    std::iter::once(&[][..]).chain(sets).flat_map(|features| {
        let features: Vec<_> = features.iter().map(String::as_str).collect();
        [
            [
                &["clippy", "--all-targets"],
                features.as_slice(),
                &["--", "-D", "warnings"],
            ]
            .concat(),
            [&["test"], features.as_slice()].concat(),
        ]
    })
}

fn isolated_ci(root: &Path, packages: &[&config::Package]) -> PolicyResult<()> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    for package in packages {
        for command in commands(package) {
            let text = format!("{}: cargo {}", package.name, command.join(" "));
            aprintln!("{text}");
            let status = Command::new(&cargo)
                .args(command)
                .current_dir(root.join(&package.path))
                .status()?;
            if !status.success() {
                return Err(format!("{text} failed with {status}").into());
            }
        }
    }
    Ok(())
}

fn main() -> Exit {
    cli_console::run(|arguments: Arguments| run(&arguments))
}

fn run(arguments: &Arguments) -> PolicyResult<()> {
    let root = &arguments.root;
    let policy = config::Policy::read(root)?;
    match &arguments.operation {
        Operation::Check => {
            verify::check(root, &policy)?;
            aprintln!(
                "policy inventory checked for {} packages",
                policy.packages.len()
            );
        }
        Operation::Ci { packages } => {
            let packages = policy.select(packages)?;
            verify::check(root, &policy)?;
            isolated_ci(root, &packages)?;
        }
        Operation::Features { packages } => {
            for package in policy.select(packages)? {
                for features in &package.features {
                    aprintln!("-p {} {features}", package.name);
                }
            }
        }
        Operation::Prose { paths } => {
            let files = prose::check(root, &policy, paths)?;
            aprintln!("prose checked in {files} files");
        }
        Operation::Wrap { paths } => {
            for path in prose::wrap(root, &policy, paths)? {
                aprintln!("wrapped {}", path.display());
            }
        }
    }
    Ok(())
}
