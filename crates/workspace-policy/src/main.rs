#![doc = include_str!("../README.md")]
#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::error::Error;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::{Parser, Subcommand};
use cli_console::{Exit, aprintln};

mod boundaries;
mod commits;
mod config;
mod git;
mod lints;
mod prose;
#[cfg(test)]
mod tests;
mod verify;

type PolicyResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// Check the packages, lint settings, documents and commits of a workspace.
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
    /// Compare the packages, their dependencies on each other and their lint
    /// tables with the policy file.
    Check,
    /// Check, then run Clippy and the tests of each package by itself.
    Ci {
        /// Only run Clippy, for another system such as `x86_64-pc-windows-gnu`.
        #[arg(long, value_name = "TARGET")]
        target: Option<String>,
        /// Packages to lint and test; without any, the whole workspace.
        #[arg(value_name = "PACKAGE")]
        packages: Vec<String>,
    },
    /// Check the commits that a push would publish.
    Commits {
        /// Commits to check, such as `origin/main..HEAD`; without it, those that
        /// the upstream branch does not have.
        #[arg(value_name = "RANGE")]
        range: Option<String>,
        /// File with texts that must not be published, one a line; without it,
        /// the one that Git's setting `policy.private` names.
        #[arg(long, value_name = "FILE")]
        private: Option<PathBuf>,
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
/// with each other feature set. For another system they lint it and run no
/// tests.
fn commands<'a>(
    package: &'a config::Package,
    target: Option<&'a str>,
) -> impl Iterator<Item = Vec<&'a str>> {
    let sets = package.features.iter().map(config::FeatureSet::arguments);
    std::iter::once(&[][..])
        .chain(sets)
        .flat_map(move |features| {
            let target = target.map(|target| ["--target", target]);
            let features = features.iter().map(String::as_str);
            let options: Vec<_> = target.into_iter().flatten().chain(features).collect();
            let lint = [
                &["clippy", "--all-targets"],
                options.as_slice(),
                &["--", "-D", "warnings"],
            ]
            .concat();
            let test = || [&["test", "--no-fail-fast"], options.as_slice()].concat();
            [Some(lint), target.is_none().then(test)]
        })
        .flatten()
}

/// Lint and test each package by itself. A failure ends nothing, so that one
/// run shows all of them.
fn isolated_ci(
    root: &Path,
    packages: &[&config::Package],
    target: Option<&str>,
) -> PolicyResult<()> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let mut failed = Vec::new();
    for package in packages {
        for command in commands(package, target) {
            let text = format!("{}: cargo {}", package.name, command.join(" "));
            aprintln!("{text}");
            let status = Command::new(&cargo)
                .args(command)
                .current_dir(root.join(&package.path))
                .status()?;
            if !status.success() {
                failed.push(format!("{text} failed with {status}"));
            }
        }
    }
    if failed.is_empty() {
        return Ok(());
    }
    Err(format!("failed commands: {}\n{}", failed.len(), failed.join("\n")).into())
}

/// Print the branches with work that the current one does not have, so that
/// none is forgotten.
fn tell_other_branches(root: &Path) -> PolicyResult<()> {
    for branch in commits::other_branches(root)? {
        aprintln!(
            "not on this branch: {}, {} commits, the last one {}",
            branch.name,
            branch.commits,
            branch.age
        );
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
        Operation::Ci { target, packages } => {
            let packages = policy.select(packages)?;
            verify::check(root, &policy)?;
            isolated_ci(root, &packages, target.as_deref())?;
        }
        Operation::Commits { range, private } => {
            tell_other_branches(root)?;
            let checked = commits::check(root, &policy, range.as_deref(), private.as_deref())?;
            aprintln!("{} commits checked", checked.commits);
            match checked.private_texts {
                Some(texts) => aprintln!("none of the {texts} private texts is in them"),
                None => aprintln!(
                    "not looked for private texts: neither --private nor Git's setting policy.private names a list"
                ),
            }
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
