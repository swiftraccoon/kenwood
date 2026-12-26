//! The `variables` subcommand: what it tells about the environment and a file.
//! The tests of `cli-console` have the rules for the values.

use std::error::Error;
use std::fs;
use std::process::Command;

use clap as _;
use cli_console::Exit;
use cli_console::testing::final_error;
use durable_file as _;
use kenwood_transport as _;
use tempfile::TempDir;
use tmd750_emu as _;
use tmd750_fw as _;
use tokio as _;

mod common;
use common::{cli, finish};

type TestResult = Result<(), Box<dyn Error>>;

const SECRET: &str = "MADE_UP_SECRET";

/// The subcommand in this directory, with this text in its file `.env`.
fn variables(directory: &TempDir, file: &str) -> std::io::Result<Command> {
    fs::write(directory.path().join(".env"), file)?;
    let mut command = cli();
    let _command = command.current_dir(directory.path()).arg("variables");
    Ok(command)
}

/// The lines of a report.
fn report(command: &mut Command) -> Result<Vec<String>, Box<dyn Error>> {
    let (code, stdout, stderr) = finish(command.output()?)?;
    assert_eq!(code, Some(0), "no report: {stderr}");
    Ok(stdout.lines().map(str::to_owned).collect())
}

/// The error of a command that prints nothing else.
fn failure(command: &mut Command) -> Result<String, Box<dyn Error>> {
    Ok(final_error(&command.output()?, Exit::Failure)?)
}

#[test]
fn nothing_has_to_be_set() -> TestResult {
    let directory = TempDir::new()?;
    let mut command = cli();
    let _command = command.current_dir(directory.path()).arg("variables");
    assert_eq!(
        report(&mut command)?,
        [
            "TMD750_V102_RELEASE: not set",
            "TMD750_V103_ZIP: not set",
            "TMD750_V103_KEY: not set",
            "TMD750_V103_PREFIX_MASK: not set",
        ],
        "every variable, and no path that comes from nowhere"
    );
    Ok(())
}

#[test]
fn a_report_tells_what_each_path_leads_to() -> TestResult {
    let directory = TempDir::new()?;
    fs::write(directory.path().join("anything"), "")?;
    fs::create_dir(directory.path().join("directory"))?;
    for (path, state) in [
        ("anything", "present"),
        ("directory", "not a file"),
        ("nothing", "missing"),
    ] {
        let lines = report(&mut variables(
            &directory,
            &format!("TMD750_V102_RELEASE={path}\n"),
        )?)?;
        assert_eq!(
            lines.first(),
            Some(&format!("TMD750_V102_RELEASE: {path} [file], {state}")),
            "the file .env of the working directory is read"
        );
    }
    Ok(())
}

#[test]
fn the_environment_comes_before_the_file() -> TestResult {
    let directory = TempDir::new()?;
    let file = "TMD750_V102_RELEASE=/from/file\nTMD750_V103_ZIP=${TMD750_V102_RELEASE}.zip\n";
    let mut command = variables(&directory, file)?;
    let lines = report(command.env("TMD750_V102_RELEASE", "/from/environment"))?;
    assert_eq!(
        lines.get(..2).ok_or("two paths")?,
        [
            "TMD750_V102_RELEASE: /from/environment [environment], missing",
            "TMD750_V103_ZIP: /from/environment.zip [file], missing",
        ],
        "also where another value uses it"
    );
    Ok(())
}

#[test]
fn env_names_another_file() -> TestResult {
    let directory = TempDir::new()?;
    let mut command = variables(&directory, "TMD750_V102_RELEASE=default\n")?;
    let _command = command.args(["--env", "other.env"]);
    let error = failure(&mut command)?;
    assert!(
        error.starts_with("cannot read other.env: "),
        "it must exist: {error}"
    );
    fs::write(
        directory.path().join("other.env"),
        "TMD750_V102_RELEASE=other\n",
    )?;
    let lines = report(&mut command)?;
    assert_eq!(
        lines.first().map(String::as_str),
        Some("TMD750_V102_RELEASE: other [file], missing"),
        "in place of .env"
    );
    Ok(())
}

#[test]
fn the_example_has_every_variable() -> TestResult {
    let directory = TempDir::new()?;
    let example = include_str!("../../tmd750-fw-cli/.env.example");
    assert_eq!(
        report(&mut variables(&directory, example)?)?,
        [
            "TMD750_V102_RELEASE: /path/to/release.bin.gz [file], missing",
            "TMD750_V103_ZIP: /path/to/update.zip [file], missing",
            "TMD750_V103_KEY: set [file]",
            "TMD750_V103_PREFIX_MASK: set [file]",
        ],
        "and no other"
    );
    Ok(())
}

#[test]
fn a_secret_is_not_shown_and_not_checked() -> TestResult {
    let directory = TempDir::new()?;
    let mut command = variables(&directory, "TMD750_V103_KEY=zz\n")?;
    let lines = report(command.env("TMD750_V103_PREFIX_MASK", SECRET))?;
    assert_eq!(
        lines.get(2..).ok_or("two secrets")?,
        [
            "TMD750_V103_KEY: set [file]",
            "TMD750_V103_PREFIX_MASK: set [environment]",
        ],
        "a value that is no key is still there"
    );
    Ok(())
}

#[test]
fn a_path_with_a_secret_is_refused_without_its_value() -> TestResult {
    let directory = TempDir::new()?;
    for secret in ["TMD750_V103_KEY", "TMD750_V103_PREFIX_MASK"] {
        for (path, file) in [
            (
                "TMD750_V102_RELEASE",
                format!("TMD750_V102_RELEASE=${secret}\n"),
            ),
            (
                "TMD750_V103_ZIP",
                format!("ALIAS=${secret}\nTMD750_V103_ZIP=/path/$ALIAS\n"),
            ),
        ] {
            let mut in_environment = variables(&directory, &file)?;
            let expected = format!("{path}: a path cannot have a secret in it");
            assert_eq!(
                failure(in_environment.env(secret, SECRET))?,
                expected,
                "{secret} in the environment"
            );
            let mut in_file = variables(&directory, &format!("{secret}={SECRET}\n{file}"))?;
            assert_eq!(failure(&mut in_file)?, expected, "{secret} in the file");
        }
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_value_that_is_no_text_is_refused_with_its_name() -> TestResult {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let directory = TempDir::new()?;
    let value = OsStr::from_bytes(b"\xffx");
    for (variable, file) in [
        ("TMD750_V102_RELEASE", "TMD750_V102_RELEASE=/from/file\n"),
        ("OTHER", "TMD750_V102_RELEASE=$OTHER\n"),
    ] {
        assert_eq!(
            failure(variables(&directory, file)?.env(variable, value))?,
            format!("{variable}: it is not valid Unicode in the environment"),
            "{file}"
        );
    }
    Ok(())
}
