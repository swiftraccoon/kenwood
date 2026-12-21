//! The firmware that `radio` and `mcu-run` take, and the variables that name
//! it.

use std::error::Error;
use std::path::PathBuf;

use clap::{Args, ValueEnum};
use cli_console::variables::{EnvFile, Names, VariableError};
use tmd750_fw::firmware::FirmwareError;
use tmd750_fw::release::{FirmwareFile, FirmwareVersion};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// Variable with the path of a release of firmware 1.02.
const RELEASE: &str = "TMD750_V102_RELEASE";
/// Variable with the path of an update archive of firmware 1.03.
const ARCHIVE: &str = "TMD750_V103_ZIP";
/// Variable with the key of the release in an archive.
const KEY: &str = "TMD750_V103_KEY";
/// Variable with the mask of an archive's prefix.
const PREFIX_MASK: &str = "TMD750_V103_PREFIX_MASK";

/// The variables of the program.
pub(crate) const NAMES: Names = Names {
    paths: &[RELEASE, ARCHIVE],
    secrets: &[KEY, PREFIX_MASK],
};

/// The options that say which firmware runs.
#[derive(Debug, Args)]
pub(crate) struct FirmwareArgs {
    /// Release, update archive or deck image with the firmware. Its content tells
    /// which it is. Every file except the archive can be gzip-compressed.
    #[arg(long, value_name = "FILE")]
    firmware: Option<PathBuf>,
    /// Version of the firmware, if there is no --firmware. It selects the variable
    /// that names the file.
    #[arg(long, value_enum, default_value_t = Version::V102, conflicts_with = "firmware")]
    version: Version,
}

/// A version of the firmware.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum Version {
    /// Firmware 1.02.
    V102,
    /// Firmware 1.03.
    V103,
}

impl FirmwareArgs {
    /// Open the firmware file. The variables are read only for what the options do
    /// not say.
    pub(crate) fn open(&self, env: &EnvFile) -> Result<FirmwareFile> {
        let (variable, version) = match self.version {
            Version::V102 => (RELEASE, FirmwareVersion::V102),
            Version::V103 => (ARCHIVE, FirmwareVersion::V103),
        };
        let mut file = match &self.firmware {
            Some(path) => FirmwareFile::open(path)?,
            None => FirmwareFile::open(configured_path(env, variable)?)?,
        };
        if file.is_locked() {
            let variables = env.load(NAMES)?;
            file.unlock(variables.secret(PREFIX_MASK)?, variables.secret(KEY)?)
                .map_err(name_variable)?;
        }
        // The name of the variable promises this version.
        if self.firmware.is_none() && file.version().is_some_and(|found| found != version) {
            let path = file.path().display();
            return Err(format!("{variable}: {path} has another firmware version").into());
        }
        Ok(file)
    }
}

/// The path in a variable. Without one, the error also names the option.
fn configured_path(env: &EnvFile, variable: &str) -> Result<PathBuf> {
    env.load(NAMES)?
        .path(variable)
        .map_err(|error| match error {
            VariableError::NotSet { .. } => {
                format!("{error}, or name the file with --firmware").into()
            }
            error => error.into(),
        })
}

/// Begin the error about a wrong mask or key with the name of its variable.
fn name_variable(error: tmd750_fw::Error) -> Box<dyn Error + Send + Sync> {
    match error {
        tmd750_fw::Error::Firmware(error @ FirmwareError::PrefixMaskMismatch) => {
            format!("{PREFIX_MASK}: {error}").into()
        }
        tmd750_fw::Error::Firmware(error @ FirmwareError::KeyMismatch) => {
            format!("{KEY}: {error}").into()
        }
        error => error.into(),
    }
}
