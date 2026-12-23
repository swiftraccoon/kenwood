// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The settings of the recorder, a TOML file. The sample
//! `stargazer.example.toml` in the workspace explains each of them.
//!
//! A `[[record]]` table names a reflector and one or more of its modules.
//! [`Config::targets`] has a [`Target`] for each module.

use std::collections::HashSet;
use std::fmt;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use checked_newtype::checked_text_traits;
use dstar_gateway_core::hosts::{HostAddressError, HostEndpoint};
use dstar_gateway_core::{ClientProtocol, Module, ProtocolKind, RoutingCallsign};
use serde::Deserialize;

use crate::capture::{CaptureDurationLimit, ConcurrentCaptureLimit};

/// The name of a reflector in upper case, such as `REF030`.
///
/// It is also a part of the name of a directory, so it has only characters that
/// Windows, macOS and Linux allow there.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReflectorName {
    text: String,
    routing: RoutingCallsign,
}

impl ReflectorName {
    /// Check a name of 1 to 7 ASCII characters. Lower case becomes upper case.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::ReflectorName`] for a name of another length, one
    /// with a control character or one of `<>:"/\|?*`, one that ends in a space
    /// or a dot, and one that Windows keeps for a device, such as `CON`,
    /// `COM1` or `NUL.txt`.
    pub fn new(value: &str) -> Result<Self, ConfigError> {
        if value.is_empty()
            || value.len() > 7
            || value.ends_with([' ', '.'])
            || value
                .bytes()
                .any(|byte| !(b' '..=b'~').contains(&byte) || b"<>:\"/\\|?*".contains(&byte))
        {
            return Err(ConfigError::ReflectorName);
        }
        let mut upper = [b' '; 7];
        for (output, input) in upper.iter_mut().zip(value.bytes()) {
            *output = input.to_ascii_uppercase();
        }
        let device = upper.split(|byte| *byte == b'.').next().unwrap_or_default();
        let device = device.trim_ascii_end();
        if matches!(device, b"CON" | b"PRN" | b"AUX" | b"NUL")
            || matches!(
                device,
                [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
            )
        {
            return Err(ConfigError::ReflectorName);
        }
        Ok(Self {
            text: value.to_ascii_uppercase(),
            routing: RoutingCallsign::from_padded_bytes(upper).map_err(ConfigError::Callsign)?,
        })
    }

    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The name as the headers of the reflector have it.
    #[must_use]
    pub const fn routing_callsign(&self) -> RoutingCallsign {
        self.routing
    }
}

checked_text_traits!(ReflectorName, ConfigError);

impl Ord for ReflectorName {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.text.cmp(&other.text)
    }
}
impl PartialOrd for ReflectorName {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// A module of a reflector, written as `REF030-C`.
///
/// This names a target of the recorder and the directory of its recordings.
///
/// ```
/// use stargazer::config::TargetKey;
///
/// let target: TargetKey = "ref030-c".parse()?;
/// assert_eq!(target.to_string(), "REF030-C");
/// # Ok::<(), stargazer::config::ConfigError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TargetKey {
    reflector: ReflectorName,
    module: Module,
}
impl TargetKey {
    /// This module of this reflector.
    #[must_use]
    pub const fn new(reflector: ReflectorName, module: Module) -> Self {
        Self { reflector, module }
    }
    /// The name of the reflector.
    #[must_use]
    pub const fn reflector(&self) -> &ReflectorName {
        &self.reflector
    }
    /// The module.
    #[must_use]
    pub const fn module(&self) -> Module {
        self.module
    }
}
impl fmt::Display for TargetKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.reflector, self.module)
    }
}
impl FromStr for TargetKey {
    type Err = ConfigError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (name, module) = value.rsplit_once('-').ok_or(ConfigError::TargetKey)?;
        Ok(Self::new(ReflectorName::new(name)?, parse_module(module)?))
    }
}

/// A module that is recorded, and how to reach its reflector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    reflector: ReflectorName,
    protocol: ClientProtocol,
    endpoint: HostEndpoint,
    module: Module,
}

impl Target {
    /// A target for one module of a reflector.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Callsign`] for [`ProtocolKind::Dcs`] and a
    /// reflector whose name does not begin with `DCS`.
    pub fn new(
        reflector: ReflectorName,
        protocol: ProtocolKind,
        endpoint: HostEndpoint,
        module: Module,
    ) -> Result<Self, ConfigError> {
        let protocol = ClientProtocol::for_reflector(protocol, reflector.routing_callsign())
            .map_err(ConfigError::Callsign)?;
        Ok(Self {
            reflector,
            protocol,
            endpoint,
            module,
        })
    }
    /// The reflector and the module.
    #[must_use]
    pub fn key(&self) -> TargetKey {
        TargetKey::new(self.reflector.clone(), self.module)
    }
    /// The name of the reflector.
    #[must_use]
    pub const fn reflector(&self) -> &ReflectorName {
        &self.reflector
    }
    /// The protocol of the reflector.
    #[must_use]
    pub const fn protocol(&self) -> ClientProtocol {
        self.protocol
    }
    /// The host and the UDP port. Each attempt to connect looks the host up.
    #[must_use]
    pub const fn endpoint(&self) -> &HostEndpoint {
        &self.endpoint
    }
    /// The module of the reflector.
    #[must_use]
    pub const fn module(&self) -> Module {
        self.module
    }
}

/// The checked settings.
///
/// ```
/// use stargazer::config::Config;
///
/// let config: Config = r#"
///     callsign = "N0CALL"
///     max_capture_seconds = 3600
///     max_concurrent_captures = 4
///
///     [[record]]
///     reflector = "XRF000"
///     protocol = "dextra"
///     host = "127.0.0.1"
///     modules = ["A", "B"]
/// "#
/// .parse()?;
/// let targets: Vec<_> = config.targets().iter().map(|target| target.key().to_string()).collect();
/// assert_eq!(targets, ["XRF000-A", "XRF000-B"]);
/// # Ok::<(), stargazer::config::ConfigError>(())
/// ```
#[derive(Debug, Clone)]
pub struct Config {
    pub(crate) callsign: RoutingCallsign,
    pub(crate) recordings_dir: PathBuf,
    pub(crate) write_wav: bool,
    pub(crate) capture_limit: CaptureDurationLimit,
    pub(crate) concurrent_capture_limit: ConcurrentCaptureLimit,
    pub(crate) local_module: Module,
    pub(crate) targets: Vec<Target>,
}

/// Why a settings file is not used. The text names the file.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// It cannot be read.
    #[error("read {}: {source}", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// What the system reports.
        source: std::io::Error,
    },
    /// It says something that is not allowed.
    #[error("{}: {source}", path.display())]
    Settings {
        /// The file.
        path: PathBuf,
        /// What is wrong in it.
        source: ConfigError,
    },
}

/// What is wrong in a settings file, or in the name of a target.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The text is not TOML, or a setting is missing, unknown or of the wrong
    /// kind.
    #[error(transparent)]
    Parse(#[from] toml::de::Error),
    /// `callsign` is not one of 1 to 7 ASCII characters, or the name of a
    /// reflector with the protocol DCS does not begin with `DCS`.
    #[error(transparent)]
    Callsign(dstar_gateway_core::TypeError),
    /// The text is no [`ReflectorName`].
    #[error("reflector must be 1 to 7 characters that a directory name can have, such as REF030")]
    ReflectorName,
    /// The text is no [`TargetKey`].
    #[error("a target must be a reflector and a module, such as REF030-C")]
    TargetKey,
    /// `protocol` has another value.
    #[error("protocol must be dplus, dextra or dcs")]
    Protocol,
    /// A module is not one letter.
    #[error("a module must be a letter from A to Z")]
    Module,
    /// `local_module` is another letter.
    #[error("local_module must be a letter from A to E")]
    LocalModule,
    /// `host` is neither a host name nor an IP address.
    #[error("host: {0}")]
    Host(#[source] HostAddressError),
    /// `modules` is empty.
    #[error("modules must have at least one letter")]
    NoModules,
    /// A module of a reflector is there twice.
    #[error("{0} is there twice")]
    Duplicate(TargetKey),
    /// There is no `[[record]]` table.
    #[error("there is no [[record]] table")]
    NoTargets,
    /// `max_capture_seconds` is 0 or too large.
    #[error("max_capture_seconds: {0}")]
    CaptureLimit(#[source] crate::capture::CaptureLimitError),
    /// `max_concurrent_captures` is 0 or too large.
    #[error("max_concurrent_captures: {0}")]
    ConcurrentLimit(#[source] crate::capture::ConcurrentCaptureLimitError),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    callsign: String,
    #[serde(default = "default_recordings_dir")]
    recordings_dir: PathBuf,
    #[serde(default = "default_true")]
    write_wav: bool,
    max_capture_seconds: u64,
    max_concurrent_captures: u64,
    #[serde(default = "default_local_module")]
    local_module: String,
    #[serde(default, rename = "record")]
    records: Vec<RawRecord>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRecord {
    reflector: String,
    protocol: String,
    host: String,
    port: Option<NonZeroU16>,
    modules: Vec<String>,
}

fn default_recordings_dir() -> PathBuf {
    PathBuf::from("recordings")
}

const fn default_true() -> bool {
    true
}

fn default_local_module() -> String {
    "D".to_string()
}

impl FromStr for Config {
    type Err = ConfigError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let raw: RawConfig = toml::from_str(text)?;

        let callsign = raw.callsign.parse().map_err(ConfigError::Callsign)?;

        let local_module = parse_module(&raw.local_module)?;
        if !matches!(local_module.as_char(), 'A'..='E') {
            return Err(ConfigError::LocalModule);
        }

        let capture_limit = CaptureDurationLimit::new(raw.max_capture_seconds)
            .map_err(ConfigError::CaptureLimit)?;
        let concurrent_capture_limit = ConcurrentCaptureLimit::new(raw.max_concurrent_captures)
            .map_err(ConfigError::ConcurrentLimit)?;

        let mut targets = Vec::new();
        let mut seen = HashSet::new();
        for rec in &raw.records {
            let reflector = ReflectorName::new(rec.reflector.trim())?;
            let protocol: ProtocolKind = rec.protocol.parse().map_err(|_| ConfigError::Protocol)?;
            let endpoint = HostEndpoint {
                address: rec.host.parse().map_err(ConfigError::Host)?,
                port: rec.port.unwrap_or_else(|| protocol.default_port()),
            };
            if rec.modules.is_empty() {
                return Err(ConfigError::NoModules);
            }
            for m in &rec.modules {
                let module = parse_module(m)?;
                let key = TargetKey::new(reflector.clone(), module);
                if !seen.insert(key.clone()) {
                    return Err(ConfigError::Duplicate(key));
                }
                targets.push(Target::new(
                    reflector.clone(),
                    protocol,
                    endpoint.clone(),
                    module,
                )?);
            }
        }
        if targets.is_empty() {
            return Err(ConfigError::NoTargets);
        }

        Ok(Self {
            callsign,
            recordings_dir: raw.recordings_dir,
            write_wav: raw.write_wav,
            capture_limit,
            concurrent_capture_limit,
            local_module,
            targets,
        })
    }
}

impl Config {
    /// Read a settings file.
    ///
    /// # Errors
    ///
    /// Returns [`LoadError::Read`] for a file that cannot be read, and
    /// [`LoadError::Settings`] for one that says something wrong.
    pub fn load(path: &Path) -> Result<Self, LoadError> {
        let text = std::fs::read_to_string(path).map_err(|source| LoadError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        text.parse().map_err(|source| LoadError::Settings {
            path: path.to_path_buf(),
            source,
        })
    }

    /// The callsign that links to the reflectors.
    #[must_use]
    pub const fn callsign(&self) -> RoutingCallsign {
        self.callsign
    }
    /// The directory of the recordings.
    #[must_use]
    pub fn recordings_dir(&self) -> &Path {
        &self.recordings_dir
    }
    /// Whether a recording gets a WAV file.
    #[must_use]
    pub const fn write_wav(&self) -> bool {
        self.write_wav
    }
    /// How much of a transmission is recorded.
    #[must_use]
    pub const fn capture_limit(&self) -> CaptureDurationLimit {
        self.capture_limit
    }
    /// How many transmissions are recorded at the same time on one module.
    #[must_use]
    pub const fn concurrent_capture_limit(&self) -> ConcurrentCaptureLimit {
        self.concurrent_capture_limit
    }
    /// The letter, A to E, with which the recorder tells its module to the
    /// reflector.
    #[must_use]
    pub const fn local_module(&self) -> Module {
        self.local_module
    }
    /// The modules to record, in the order of the file.
    #[must_use]
    pub fn targets(&self) -> &[Target] {
        &self.targets
    }
}

fn parse_module(text: &str) -> Result<Module, ConfigError> {
    text.trim().parse().map_err(|_| ConfigError::Module)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const GOOD: &str = r#"
callsign = "W1AW"
max_capture_seconds = 3600
max_concurrent_captures = 4

[[record]]
reflector = "ref030"
protocol = "dplus"
host = "ref030.dstargateway.org"
modules = ["C"]

[[record]]
reflector = "XLX039"
protocol = "dextra"
host = "xlx039.example.org"
port = 30201
modules = ["A", "B"]
"#;

    #[test]
    fn parses_and_expands_targets() -> TestResult {
        let cfg: Config = GOOD.parse()?;
        assert_eq!(cfg.targets.len(), 3);
        assert_eq!(cfg.recordings_dir, PathBuf::from("recordings"));
        assert!(cfg.write_wav);
        assert_eq!(cfg.capture_limit.as_seconds(), 3600);
        assert_eq!(cfg.capture_limit.as_frames(), 180_000);
        assert_eq!(cfg.concurrent_capture_limit.get(), 4);
        assert_eq!(cfg.local_module, Module::D);
        let t0 = cfg.targets.first().ok_or("no target 0")?;
        assert_eq!(t0.reflector.as_str(), "REF030", "reflector is uppercased");
        assert_eq!(t0.endpoint.port.get(), 20001, "dplus default port");
        assert_eq!(t0.module, Module::C);
        let t2 = cfg.targets.get(2).ok_or("no target 2")?;
        assert_eq!(t2.endpoint.port.get(), 30201, "explicit port wins");
        assert_eq!(t2.module, Module::B);
        Ok(())
    }

    #[test]
    fn the_sample_has_the_default_of_each_optional_setting() -> TestResult {
        const SAMPLE: &str = include_str!("../../stargazer.example.toml");
        let config: Config = SAMPLE.parse()?;
        let target = config.targets.first().ok_or("no target")?;
        assert_eq!(target.key().to_string(), "REF030-C", "the target");

        let optional = ["recordings_dir", "write_wav", "local_module", "port"];
        let required: Vec<&str> = SAMPLE
            .lines()
            .filter(|line| !optional.iter().any(|name| line.starts_with(name)))
            .collect();
        assert_eq!(
            required.len() + optional.len(),
            SAMPLE.lines().count(),
            "the sample has all of them"
        );
        let defaults: Config = required.join("\n").parse()?;
        assert_eq!(format!("{config:?}"), format!("{defaults:?}"), "the values");
        Ok(())
    }

    #[test]
    fn rejects_unknown_protocol() {
        let result = GOOD.replace("dextra", "dmr").parse::<Config>();
        assert!(
            matches!(result, Err(ConfigError::Protocol)),
            "got {result:?}"
        );
    }

    #[test]
    fn rejects_bad_module() {
        let result = GOOD.replace("\"C\"", "\"CC\"").parse::<Config>();
        assert!(matches!(result, Err(ConfigError::Module)), "got {result:?}");
    }

    #[test]
    fn rejects_local_module_outside_a_to_e() {
        let result = format!("local_module = \"G\"\n{GOOD}").parse::<Config>();
        assert!(
            matches!(result, Err(ConfigError::LocalModule)),
            "got {result:?}"
        );
    }

    #[test]
    fn rejects_duplicate_target() {
        let result = GOOD
            .replace("[\"A\", \"B\"]", "[\"A\", \"A\"]")
            .parse::<Config>();
        assert!(
            matches!(result, Err(ConfigError::Duplicate(_))),
            "got {result:?}"
        );
    }

    #[test]
    fn rejects_empty_config() {
        let result = "callsign = \"W1AW\"\nmax_capture_seconds = 60\nmax_concurrent_captures = 1\n"
            .parse::<Config>();
        assert!(
            matches!(result, Err(ConfigError::NoTargets)),
            "got {result:?}"
        );
    }

    #[test]
    fn target_path_and_endpoint_boundaries_are_checked() -> TestResult {
        for value in [
            "", "../..", "a/b", "a\\b", "a:b", "CON", "NUL.txt", "COM1", "LPT9", "name.", "name ",
            "a?b", "abcdefgh",
        ] {
            assert!(ReflectorName::new(value).is_err(), "accepted {value:?}");
        }
        assert_eq!(ReflectorName::new("ref030")?.as_str(), "REF030");
        let target = "REF030-C".parse::<TargetKey>()?;
        assert_eq!(target.to_string(), "REF030-C");
        assert!("../..-C".parse::<TargetKey>().is_err());
        assert!("REF030-C/D".parse::<TargetKey>().is_err());
        for (old, new) in [
            ("port = 30201", "port = 0"),
            ("xlx039.example.org", "https://example.org"),
            ("dextra", "dcs"),
            ("W1AW", "12345678"),
        ] {
            let result = GOOD.replace(old, new).parse::<Config>();
            assert!(result.is_err(), "accepted {new:?}: {result:?}");
        }
        Ok(())
    }

    #[test]
    fn capture_limit_is_required_and_positive() {
        let missing = GOOD.replace("max_capture_seconds = 3600\n", "");
        assert!(
            matches!(missing.parse::<Config>(), Err(ConfigError::Parse(_))),
            "max_capture_seconds has no default"
        );

        let zero = GOOD.replace("max_capture_seconds = 3600", "max_capture_seconds = 0");
        let result = zero.parse::<Config>();
        assert!(
            matches!(
                result,
                Err(ConfigError::CaptureLimit(
                    crate::capture::CaptureLimitError::Zero
                ))
            ),
            "got {result:?}"
        );

        let missing_concurrent = GOOD.replace("max_concurrent_captures = 4\n", "");
        assert!(
            matches!(
                missing_concurrent.parse::<Config>(),
                Err(ConfigError::Parse(_))
            ),
            "max_concurrent_captures has no default"
        );

        let zero_concurrent =
            GOOD.replace("max_concurrent_captures = 4", "max_concurrent_captures = 0");
        let result = zero_concurrent.parse::<Config>();
        assert!(
            matches!(
                result,
                Err(ConfigError::ConcurrentLimit(
                    crate::capture::ConcurrentCaptureLimitError::Zero
                ))
            ),
            "got {result:?}"
        );
    }
}
