// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! The settings of the recorder, from a TOML file or from code.

use std::collections::HashSet;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{Duration, Instant};

use checked_newtype::{checked_string_traits, checked_text_traits};
use dmr_rewind::{DestinationId, SubscriberId, SubscriptionKind};
use serde::Deserialize;

use crate::capture::{CaptureRecordLimit, CaptureRecordLimitError};

/// Why a configuration file was not read or a setting was refused.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The file could not be read.
    #[error("read {path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// Answer of the system.
        #[source]
        source: std::io::Error,
    },
    /// The text is not TOML, lacks a setting, has an unknown one, or has a value
    /// of another type.
    #[error("parse: {0}")]
    Parse(#[from] toml::de::Error),
    /// The limit of packets for a call was refused.
    #[error("max_capture_records_per_call: {0}")]
    CaptureLimit(#[from] CaptureRecordLimitError),
    /// The DMR ID of the user, a talkgroup or a private ID is out of its range.
    #[error("{0}")]
    Terminal(#[from] dmr_rewind::ConfigError),
    /// The path of the recordings directory is empty.
    #[error("recordings_dir must not be empty")]
    EmptyDirectory,
    /// There is no server.
    #[error("no [[master]] connections configured")]
    EmptyMasters,
    /// Two servers have the same name, or names that differ only in the case of
    /// ASCII letters.
    #[error("duplicate master name {name:?}")]
    DuplicateMaster {
        /// Name of the second one.
        name: String,
    },
    /// The name of a server is empty or only whitespace.
    #[error("master name must not be empty")]
    EmptyName,
    /// A host is neither an IP address nor a DNS name in ASCII.
    #[error("invalid master host {host:?}; use an IP literal or ASCII DNS name")]
    Host {
        /// Rejected host.
        host: String,
    },
    /// The name of a password variable has a character that is not allowed.
    #[error("invalid password environment name {name:?}; use [A-Za-z_][A-Za-z0-9_]*")]
    PasswordVariable {
        /// Rejected name.
        name: String,
    },
    /// The port of a server is zero.
    #[error("port must not be 0")]
    ZeroPort,
    /// One of the IP address of a server and the local address is IPv4, the
    /// other one IPv6.
    #[error("host and bind must both be IPv4 addresses or both IPv6 addresses")]
    AddressFamily,
    /// A server has no talkgroup.
    #[error("talkgroups must not be empty")]
    EmptyTalkgroups,
    /// A talkgroup or a private ID is there twice.
    #[error("{} {destination} is listed twice", match kind {
        SubscriptionKind::Group => "talkgroup",
        SubscriptionKind::Private => "private ID",
    })]
    DuplicateDestination {
        /// Which of the two it is.
        kind: SubscriptionKind,
        /// The talkgroup or ID.
        destination: DestinationId,
    },
    /// [`IntervalKind::CallHang`] is zero, or [`IntervalKind::ServerTimeout`] is
    /// 5 seconds or less.
    #[error(
        "{kind} must be more than {}, but is {}",
        .kind.minimum().as_secs(),
        .duration.as_secs_f64()
    )]
    Interval {
        /// Which of the two it is.
        kind: IntervalKind,
        /// Rejected interval.
        duration: Duration,
    },
    /// An interval is too long for the clock.
    #[error("{kind} is too large: {}", .duration.as_secs())]
    ClockRange {
        /// Which one it is.
        kind: IntervalKind,
        /// Rejected interval.
        duration: Duration,
    },
}

/// The two intervals of a [`Config`]. `Display` writes the name of the setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntervalKind {
    /// How long a call may pause, [`Config::call_hang`].
    CallHang,
    /// How long a server may be silent, [`Config::server_timeout`].
    ServerTimeout,
}

impl IntervalKind {
    /// An interval has to be longer than this.
    const fn minimum(self) -> Duration {
        match self {
            Self::CallHang => Duration::ZERO,
            Self::ServerTimeout => dmr_rewind::DEFAULT_KEEPALIVE_INTERVAL,
        }
    }
}

impl fmt::Display for IntervalKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::CallHang => "call_hang_secs",
            Self::ServerTimeout => "server_timeout_secs",
        })
    }
}

/// The name that the user gives a server, for the events, the metadata and the
/// paths of the recordings.
///
/// It has at least one character and no whitespace at its ends. The paths have
/// it as [`file_name_part`](recorder_core::file_name_part) writes it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MasterName(String);

impl MasterName {
    /// Accept a name, without the whitespace at its ends.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::EmptyName`] when nothing is left.
    pub fn new(value: &str) -> Result<Self, ConfigError> {
        let value = value.trim();
        if value.is_empty() {
            return Err(ConfigError::EmptyName);
        }
        Ok(Self(value.to_owned()))
    }

    /// Return the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_text_traits!(MasterName, ConfigError);

impl From<MasterName> for String {
    fn from(value: MasterName) -> Self {
        value.0
    }
}

/// The host of a server: an IP address or a DNS name, without a scheme or a
/// port.
///
/// A DNS name has up to 253 bytes besides a dot at its end. Its labels have up
/// to 63 ASCII letters, digits and hyphens, with no hyphen at either end. Only
/// the form is checked; whether the name exists shows when the recorder
/// connects.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MasterHost(String);

impl MasterHost {
    /// Accept a host, without the whitespace at its ends.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Host`] for a host of another form.
    pub fn new(value: &str) -> Result<Self, ConfigError> {
        let value = value.trim();
        let dns = value.strip_suffix('.').unwrap_or(value);
        let valid = value.parse::<IpAddr>().is_ok()
            || (!dns.is_empty()
                && dns.len() <= 253
                && dns.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && label
                            .as_bytes()
                            .first()
                            .is_some_and(u8::is_ascii_alphanumeric)
                        && label
                            .as_bytes()
                            .last()
                            .is_some_and(u8::is_ascii_alphanumeric)
                        && label
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                }));
        if valid {
            Ok(Self(value.to_owned()))
        } else {
            Err(ConfigError::Host {
                host: value.to_owned(),
            })
        }
    }

    /// Return the host.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_text_traits!(MasterHost, ConfigError);

impl From<MasterHost> for String {
    fn from(value: MasterHost) -> Self {
        value.0
    }
}

/// The name of the environment variable that has a password:
/// `[A-Za-z_][A-Za-z0-9_]*`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PasswordVariable(String);

impl PasswordVariable {
    /// Accept a name.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::PasswordVariable`] for a name of another form.
    pub fn new(value: &str) -> Result<Self, ConfigError> {
        Self::validate(value)?;
        Ok(Self(value.to_owned()))
    }

    fn validate(value: &str) -> Result<(), ConfigError> {
        let mut bytes = value.bytes();
        let valid = bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        if valid {
            Ok(())
        } else {
            Err(ConfigError::PasswordVariable {
                name: value.to_owned(),
            })
        }
    }

    /// Return the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

checked_string_traits!(PasswordVariable, ConfigError);

/// The settings of a recorder.
///
/// [`Config::load`] reads them from a TOML file and `str::parse` from a text;
/// the [table of the settings](crate#settings) names them all. [`Config::new`]
/// takes them from code.
///
/// ```
/// use std::time::Duration;
///
/// use pulsar::config::Config;
///
/// let config: Config = r#"
///     max_capture_records_per_call = 20000
///
///     [[master]]
///     name = "example"
///     host = "203.0.113.10"
///     dmr_id = 3101234
///     password_env = "PULSAR_PASSWORD"
///     talkgroups = [91]
/// "#
/// .parse()?;
/// assert_eq!(config.call_hang(), Duration::from_secs(3));
/// assert_eq!(config.masters()[0].port().get(), 54006);
/// # Ok::<(), pulsar::config::ConfigError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    recordings_dir: PathBuf,
    max_capture_records_per_call: CaptureRecordLimit,
    call_hang: Duration,
    server_timeout: Duration,
    masters: Vec<MasterConfig>,
}

impl Config {
    /// Accept a directory, a limit for each call and the servers.
    ///
    /// A call may pause for 3 seconds and a server may be silent for 15;
    /// [`Self::with_call_hang`] and [`Self::with_server_timeout`] change that.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::EmptyDirectory`], [`ConfigError::EmptyMasters`] or
    /// [`ConfigError::DuplicateMaster`].
    pub fn new(
        recordings_dir: PathBuf,
        limit: CaptureRecordLimit,
        masters: Vec<MasterConfig>,
    ) -> Result<Self, ConfigError> {
        if recordings_dir.as_os_str().is_empty() {
            return Err(ConfigError::EmptyDirectory);
        }
        if masters.is_empty() {
            return Err(ConfigError::EmptyMasters);
        }
        let mut names = HashSet::new();
        for master in &masters {
            if !names.insert(master.name.as_str().to_ascii_lowercase()) {
                return Err(ConfigError::DuplicateMaster {
                    name: master.name.as_str().to_owned(),
                });
            }
        }
        Ok(Self {
            recordings_dir,
            max_capture_records_per_call: limit,
            call_hang: Duration::from_secs(3),
            server_timeout: Duration::from_secs(15),
            masters,
        })
    }

    /// Set how long a call may pause. It ends after this time without a packet.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Interval`] for zero, or [`ConfigError::ClockRange`]
    /// when the time is too long for the clock.
    pub fn with_call_hang(mut self, duration: Duration) -> Result<Self, ConfigError> {
        validate_interval(IntervalKind::CallHang, duration)?;
        self.call_hang = duration;
        Ok(self)
    }

    /// Set how long a server may be silent before the connection counts as lost.
    ///
    /// The time must be longer than the 5 seconds between two keepalives.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Interval`] for 5 seconds or less, or
    /// [`ConfigError::ClockRange`] when the time is too long for the clock.
    pub fn with_server_timeout(mut self, duration: Duration) -> Result<Self, ConfigError> {
        validate_interval(IntervalKind::ServerTimeout, duration)?;
        self.server_timeout = duration;
        Ok(self)
    }

    /// Return the directory of the recordings.
    #[must_use]
    pub fn recordings_dir(&self) -> &Path {
        &self.recordings_dir
    }
    /// Return how many packets a call may have.
    #[must_use]
    pub const fn max_capture_records_per_call(&self) -> CaptureRecordLimit {
        self.max_capture_records_per_call
    }
    /// Return how long a call may pause.
    #[must_use]
    pub const fn call_hang(&self) -> Duration {
        self.call_hang
    }
    /// Return how long a server may be silent.
    #[must_use]
    pub const fn server_timeout(&self) -> Duration {
        self.server_timeout
    }
    /// Return the servers in the order of the configuration.
    #[must_use]
    pub fn masters(&self) -> &[MasterConfig] {
        &self.masters
    }
    /// Return the servers, without the settings that they share.
    #[must_use]
    pub fn into_masters(self) -> Vec<MasterConfig> {
        self.masters
    }

    /// Read a TOML file.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Io`] when the file cannot be read, and any other
    /// [`ConfigError`] for its content.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        text.parse()
    }
}

impl FromStr for Config {
    type Err = ConfigError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let raw: RawConfig = toml::from_str(text)?;
        let masters = raw
            .masters
            .into_iter()
            .map(RawMaster::validate)
            .collect::<Result<Vec<_>, _>>()?;
        Self::new(
            raw.recordings_dir,
            CaptureRecordLimit::new(raw.max_capture_records_per_call)?,
            masters,
        )?
        .with_call_hang(Duration::from_secs(raw.call_hang_secs))?
        .with_server_timeout(Duration::from_secs(raw.server_timeout_secs))
    }
}

/// A server, and the calls to receive from it.
///
/// ```
/// use dmr_rewind::{DestinationId, SubscriberId};
/// use pulsar::config::{MasterConfig, MasterHost, MasterName, PasswordVariable};
///
/// let master = MasterConfig::new(
///     MasterName::new("example")?,
///     MasterHost::new("master.example")?,
///     54_006.try_into()?,
///     SubscriberId::new(3_101_234)?,
///     PasswordVariable::new("PULSAR_PASSWORD")?,
///     vec![DestinationId::new(91)?],
/// )?
/// .with_private_ids(vec![DestinationId::new(3_101_234)?])?;
/// assert_eq!(master.talkgroups().len(), 1);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MasterConfig {
    name: MasterName,
    host: MasterHost,
    port: NonZeroU16,
    dmr_id: SubscriberId,
    password_env: PasswordVariable,
    bind: SocketAddr,
    talkgroups: Vec<DestinationId>,
    private_ids: Vec<DestinationId>,
}

impl MasterConfig {
    /// Accept a server and its talkgroups.
    ///
    /// The local address is any interface and a free port, with IPv6 if the host
    /// is an IPv6 address and with IPv4 otherwise.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::EmptyTalkgroups`] without a talkgroup, or
    /// [`ConfigError::DuplicateDestination`] when one is there twice.
    pub fn new(
        name: MasterName,
        host: MasterHost,
        port: NonZeroU16,
        dmr_id: SubscriberId,
        password_env: PasswordVariable,
        talkgroups: Vec<DestinationId>,
    ) -> Result<Self, ConfigError> {
        if talkgroups.is_empty() {
            return Err(ConfigError::EmptyTalkgroups);
        }
        validate_destinations(SubscriptionKind::Group, &talkgroups)?;
        let any_address = match host.as_str().parse() {
            Ok(IpAddr::V6(_)) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            _ => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        };
        Ok(Self {
            name,
            host,
            port,
            dmr_id,
            password_env,
            bind: SocketAddr::new(any_address, 0),
            talkgroups,
            private_ids: Vec::new(),
        })
    }

    /// Set the local address of the connection; port 0 is any free one.
    ///
    /// It also selects between IPv4 and IPv6: the recorder uses the first address
    /// of a host name that is of the same kind.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::AddressFamily`] when the host is an IP address of
    /// the other kind.
    pub fn with_bind(mut self, bind: SocketAddr) -> Result<Self, ConfigError> {
        if self
            .host()
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_ipv4() != bind.is_ipv4())
        {
            return Err(ConfigError::AddressFamily);
        }
        self.bind = bind;
        Ok(self)
    }

    /// Set the DMR IDs to which private calls are received, too.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::DuplicateDestination`] when an ID is there twice.
    pub fn with_private_ids(mut self, ids: Vec<DestinationId>) -> Result<Self, ConfigError> {
        validate_destinations(SubscriptionKind::Private, &ids)?;
        self.private_ids = ids;
        Ok(self)
    }

    /// Return the name that the user gave the server.
    #[must_use]
    pub fn name(&self) -> &str {
        self.name.as_str()
    }
    /// Return the host name or IP address.
    #[must_use]
    pub fn host(&self) -> &str {
        self.host.as_str()
    }
    /// Return the UDP port of the server.
    #[must_use]
    pub const fn port(&self) -> NonZeroU16 {
        self.port
    }
    /// Return the DMR ID of the login.
    #[must_use]
    pub const fn dmr_id(&self) -> SubscriberId {
        self.dmr_id
    }
    /// Return the name of the environment variable that has the password.
    #[must_use]
    pub fn password_env(&self) -> &str {
        self.password_env.as_str()
    }
    /// Return the local address.
    #[must_use]
    pub const fn bind(&self) -> SocketAddr {
        self.bind
    }
    /// Return the talkgroups.
    #[must_use]
    pub fn talkgroups(&self) -> &[DestinationId] {
        &self.talkgroups
    }
    /// Return the DMR IDs to which private calls are received.
    #[must_use]
    pub fn private_ids(&self) -> &[DestinationId] {
        &self.private_ids
    }

    /// Read the password from its environment variable.
    ///
    /// # Errors
    ///
    /// Returns a [`PasswordError`] when the variable is not set, is empty or is
    /// not Unicode.
    pub fn load_password(&self) -> Result<SecretString, PasswordError> {
        match std::env::var(self.password_env()) {
            Ok(value) if value.is_empty() => Err(PasswordError::Empty {
                variable: self.password_env().to_owned(),
            }),
            Ok(value) => Ok(SecretString(value)),
            Err(std::env::VarError::NotPresent) => Err(PasswordError::Missing {
                variable: self.password_env().to_owned(),
            }),
            Err(std::env::VarError::NotUnicode(_)) => Err(PasswordError::NotUnicode {
                variable: self.password_env().to_owned(),
            }),
        }
    }
}

/// A password. Its `Debug` output does not show it.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    /// Return the password. Never write it to a log or a file.
    #[must_use]
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretString([REDACTED])")
    }
}

/// Why there is no password. The message names the variable, not its value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PasswordError {
    /// The variable is not set.
    #[error("password environment variable {variable:?} is not set")]
    Missing {
        /// Name of the variable.
        variable: String,
    },
    /// The value is not Unicode.
    #[error("password environment variable {variable:?} is not valid Unicode")]
    NotUnicode {
        /// Name of the variable.
        variable: String,
    },
    /// The value is empty.
    #[error("password environment variable {variable:?} is empty")]
    Empty {
        /// Name of the variable.
        variable: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default = "default_recordings_dir")]
    recordings_dir: PathBuf,
    max_capture_records_per_call: u64,
    #[serde(default = "default_call_hang_secs")]
    call_hang_secs: u64,
    #[serde(default = "default_server_timeout_secs")]
    server_timeout_secs: u64,
    #[serde(default, rename = "master")]
    masters: Vec<RawMaster>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMaster {
    name: String,
    host: String,
    #[serde(default = "default_master_port")]
    port: u16,
    dmr_id: u32,
    password_env: String,
    bind: Option<SocketAddr>,
    talkgroups: Vec<u32>,
    #[serde(default)]
    private_ids: Vec<u32>,
}

impl RawMaster {
    fn validate(self) -> Result<MasterConfig, ConfigError> {
        let mut master = MasterConfig::new(
            MasterName::new(&self.name)?,
            MasterHost::new(&self.host)?,
            NonZeroU16::new(self.port).ok_or(ConfigError::ZeroPort)?,
            SubscriberId::new(self.dmr_id)?,
            PasswordVariable::try_from(self.password_env)?,
            self.talkgroups
                .into_iter()
                .map(DestinationId::new)
                .collect::<Result<_, _>>()?,
        )?;
        if let Some(bind) = self.bind {
            master = master.with_bind(bind)?;
        }
        master.with_private_ids(
            self.private_ids
                .into_iter()
                .map(DestinationId::new)
                .collect::<Result<_, _>>()?,
        )
    }
}

fn validate_destinations(kind: SubscriptionKind, ids: &[DestinationId]) -> Result<(), ConfigError> {
    let mut seen = HashSet::new();
    for &destination in ids {
        if !seen.insert(destination) {
            return Err(ConfigError::DuplicateDestination { kind, destination });
        }
    }
    Ok(())
}

fn validate_interval(kind: IntervalKind, duration: Duration) -> Result<(), ConfigError> {
    if duration <= kind.minimum() {
        return Err(ConfigError::Interval { kind, duration });
    }
    if Instant::now().checked_add(duration).is_none() {
        return Err(ConfigError::ClockRange { kind, duration });
    }
    Ok(())
}

fn default_recordings_dir() -> PathBuf {
    PathBuf::from("dmr-recordings")
}
const fn default_call_hang_secs() -> u64 {
    3
}
const fn default_server_timeout_secs() -> u64 {
    15
}
const fn default_master_port() -> u16 {
    dmr_rewind_core::DEFAULT_OPEN_TERMINAL_PORT
}

#[cfg(test)]
mod tests {
    use super::*;
    type TestResult = Result<(), Box<dyn std::error::Error>>;
    const GOOD: &str = "max_capture_records_per_call = 20000\n[[master]]\nname = 'BM-US'\nhost = 'localhost'\ndmr_id = 3101234\npassword_env = 'PULSAR_PASSWORD'\ntalkgroups = [91, 3100]\nprivate_ids = [1234567]";

    #[test]
    fn toml_and_programmatic_construction_share_validation() -> TestResult {
        let config: Config = GOOD.parse()?;
        assert_eq!(config.recordings_dir(), Path::new("dmr-recordings"));
        assert_eq!(config.max_capture_records_per_call().get(), 20_000);
        assert_eq!(config.call_hang(), Duration::from_secs(3));
        assert_eq!(config.server_timeout(), Duration::from_secs(15));
        let master = config.masters().first().ok_or("missing master")?;
        assert_eq!(master.dmr_id().get(), 3_101_234);
        assert_eq!(
            master
                .talkgroups()
                .iter()
                .map(|id| id.get())
                .collect::<Vec<_>>(),
            [91, 3100]
        );
        assert!(matches!(
            config.clone().with_call_hang(Duration::ZERO),
            Err(ConfigError::Interval {
                kind: IntervalKind::CallHang,
                ..
            })
        ));
        assert!(matches!(
            config.clone().with_server_timeout(Duration::from_secs(5)),
            Err(ConfigError::Interval {
                kind: IntervalKind::ServerTimeout,
                ..
            })
        ));
        let overflow = config
            .clone()
            .with_call_hang(Duration::MAX)
            .err()
            .ok_or("the clock accepted Duration::MAX")?;
        assert!(matches!(overflow, ConfigError::ClockRange { .. }));
        assert_eq!(
            overflow.to_string(),
            format!("call_hang_secs is too large: {}", Duration::MAX.as_secs())
        );
        assert!(matches!(
            Config::new(
                PathBuf::new(),
                config.max_capture_records_per_call(),
                config.masters().to_vec()
            ),
            Err(ConfigError::EmptyDirectory)
        ));
        assert!(matches!(
            Config::new(
                "output".into(),
                config.max_capture_records_per_call(),
                vec![master.clone(), master.clone()]
            ),
            Err(ConfigError::DuplicateMaster { .. })
        ));
        let duplicate = master
            .clone()
            .with_private_ids(vec![DestinationId::new(91)?, DestinationId::new(91)?]);
        assert!(matches!(
            duplicate,
            Err(ConfigError::DuplicateDestination {
                kind: SubscriptionKind::Private,
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn scalar_names_ports_ids_and_lists_reject_invalid_input() -> TestResult {
        for host in ["localhost", "127.0.0.1", "::1", "a-b.example."] {
            let _valid = MasterHost::new(host)?;
        }
        for host in [
            "",
            "a..b",
            "-x",
            "x-",
            "https://localhost",
            "[::1]:4",
            "a b",
            "é.test",
        ] {
            assert!(
                matches!(MasterHost::new(host), Err(ConfigError::Host { .. })),
                "{host}"
            );
        }
        for name in ["", "1PASSWORD", "A=B", "A\0B", "A B"] {
            assert!(matches!(
                PasswordVariable::new(name),
                Err(ConfigError::PasswordVariable { .. })
            ));
        }
        for name in ["_", "PASSWORD", "Password_01"] {
            let _valid = PasswordVariable::new(name)?;
        }
        assert!(matches!(
            MasterName::new(" \t"),
            Err(ConfigError::EmptyName)
        ));
        for (before, after) in [
            ("dmr_id = 3101234", "dmr_id = 0"),
            ("talkgroups = [91, 3100]", "talkgroups = [0]"),
            ("talkgroups = [91, 3100]", "talkgroups = [16777216]"),
        ] {
            assert!(matches!(
                GOOD.replace(before, after).parse::<Config>(),
                Err(ConfigError::Terminal(_))
            ));
        }
        assert!(matches!(
            GOOD.replace("host =", "port = 0\nhost =").parse::<Config>(),
            Err(ConfigError::ZeroPort)
        ));
        assert!(matches!(
            GOOD.replace("[91, 3100]", "[]").parse::<Config>(),
            Err(ConfigError::EmptyTalkgroups)
        ));
        assert!(matches!(
            GOOD.replace("[91, 3100]", "[91,91]").parse::<Config>(),
            Err(ConfigError::DuplicateDestination { .. })
        ));
        assert!(matches!(
            "max_capture_records_per_call = 1".parse::<Config>(),
            Err(ConfigError::EmptyMasters)
        ));
        assert!(matches!(
            GOOD.replace("20000", "0").parse::<Config>(),
            Err(ConfigError::CaptureLimit(CaptureRecordLimitError::Zero))
        ));
        Ok(())
    }

    #[test]
    fn the_largest_toml_interval_uses_the_host_clock_range() -> TestResult {
        let seconds = i64::MAX;
        let interval = Duration::from_secs(u64::try_from(seconds)?);
        let result = format!("call_hang_secs = {seconds}\n{GOOD}").parse::<Config>();
        if Instant::now().checked_add(interval).is_some() {
            assert_eq!(result?.call_hang(), interval);
        } else {
            assert!(matches!(
                result,
                Err(ConfigError::ClockRange {
                    kind: IntervalKind::CallHang,
                    duration,
                }) if duration == interval
            ));
        }
        Ok(())
    }

    #[test]
    fn an_error_names_the_setting_as_the_file_does() {
        for (before, after, error) in [
            (
                "20000\n",
                "20000\ncall_hang_secs = 0\n",
                "call_hang_secs must be more than 0, but is 0",
            ),
            (
                "20000\n",
                "20000\nserver_timeout_secs = 5\n",
                "server_timeout_secs must be more than 5, but is 5",
            ),
            ("[91, 3100]", "[91, 91]", "talkgroup 91 is listed twice"),
            (
                "[1234567]",
                "[1234567, 1234567]",
                "private ID 1234567 is listed twice",
            ),
            ("host =", "port = 0\nhost =", "port must not be 0"),
            (
                "'localhost'",
                "'::1'\nbind = '0.0.0.0:0'",
                "host and bind must both be IPv4 addresses or both IPv6 addresses",
            ),
        ] {
            let result = GOOD.replace(before, after).parse::<Config>();
            let text = result.err().map(|error| error.to_string());
            assert_eq!(text.as_deref(), Some(error), "{after}");
        }
    }

    #[test]
    fn the_local_address_follows_the_host_if_it_is_not_set() -> TestResult {
        for (host, local) in [
            ("'localhost'", "0.0.0.0:0"),
            ("'203.0.113.10'", "0.0.0.0:0"),
            ("'2001:db8::10'", "[::]:0"),
            ("'localhost'\nbind = '[::]:4000'", "[::]:4000"),
        ] {
            let config: Config = GOOD.replace("'localhost'", host).parse()?;
            let master = config.masters().first().ok_or("missing master")?;
            assert_eq!(master.bind(), local.parse()?, "{host}");
        }
        Ok(())
    }

    #[test]
    fn secret_debug_is_redacted() {
        let secret = SecretString("do-not-print-me".to_owned());
        assert_eq!(format!("{secret:?}"), "SecretString([REDACTED])");
        assert_eq!(secret.expose_secret(), "do-not-print-me");
    }
}
