// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The settings: everything that the user enters or chooses in the window, and
//! its file.
//!
//! The file is `settings.toml` in this directory:
//! - macOS: `~/Library/Application Support/sextant`
//! - Windows: `%APPDATA%\sextant`
//! - Linux: `$XDG_CONFIG_HOME/sextant` or `~/.config/sextant`
//!
//! It has one `key = value` pair in each line. A value is a text in double
//! quotes with the escapes of TOML, or `true` or `false`. A key that is missing
//! has its default value, and an unknown one is ignored.
//!
//! A file that cannot be read, that has a wrong line or that does not say where
//! its reflector addresses come from is not used. The program then starts with
//! its defaults and renames the file, so that saving does not replace it.

use std::error::Error;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use dstar_gateway_core::types::{Module, ProtocolKind};
use tracing::{debug, warn};

pub(crate) use self::saved::SavedHost;
use crate::persistence::{FileError, read_file, save_file};

mod saved;

/// Name of the file.
const FILE: &str = "settings.toml";

/// How many links the list of recent ones keeps.
pub(crate) const RECENTS_CAP: usize = 8;
/// How many favorites there can be.
pub(crate) const FAVORITES_CAP: usize = 128;

/// Value of `reflector_address_epoch` in a file whose reflector addresses are
/// built into the program, were entered by hand or come from the `DPlus` login
/// server. The addresses in a file without it may come from a directory that
/// anyone can change, so nothing of that file is used.
const REFLECTOR_ADDRESS_EPOCH: &str = "bundled-manual-dplus-v1";

/// The clock of the times in the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TimeMode {
    /// That of the computer. It is UTC if the time zone is not known.
    #[default]
    Local,
    /// UTC.
    Utc,
}

impl TimeMode {
    /// The word in the settings file.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Utc => "utc",
        }
    }
}

impl FromStr for TimeMode {
    type Err = UnknownWord;

    fn from_str(word: &str) -> Result<Self, UnknownWord> {
        [Self::Local, Self::Utc]
            .into_iter()
            .find(|mode| mode.as_str() == word)
            .ok_or(UnknownWord)
    }
}

/// How received audio is played: "Enhance RX audio" in the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum RxAudioMode {
    /// As the decoder returns it.
    #[default]
    Raw,
    /// Through the enhancer of `mbelib-rs`, which delays it by 60 ms.
    Enhanced,
}

impl RxAudioMode {
    /// The word in the settings file.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Enhanced => "enhanced",
        }
    }

    /// Whether the audio goes through the enhancer.
    pub(crate) const fn is_enhanced(self) -> bool {
        matches!(self, Self::Enhanced)
    }
}

impl FromStr for RxAudioMode {
    type Err = UnknownWord;

    fn from_str(word: &str) -> Result<Self, UnknownWord> {
        [Self::Raw, Self::Enhanced]
            .into_iter()
            .find(|mode| mode.as_str() == word)
            .ok_or(UnknownWord)
    }
}

/// A word of the settings file that is none of the choices.
#[derive(Debug)]
pub(crate) struct UnknownWord;

/// Puts `entry` at the beginning of the list, where it stands only once. The
/// last one goes if the list is full.
pub(crate) fn push_recent(recents: &mut Vec<SavedHost>, entry: SavedHost) {
    recents.retain(|e| e != &entry);
    recents.insert(0, entry);
    recents.truncate(RECENTS_CAP);
}

/// The settings. What the user types is kept as it stands in its field, also if
/// it is not valid yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    /// Callsign of the user. Without one nothing goes over the network.
    pub(crate) callsign: String,
    /// Host name or IP address of the reflector.
    pub(crate) reflector_host: String,
    /// Its UDP port.
    pub(crate) reflector_port: String,
    /// Its name, such as `REF030`.
    pub(crate) reflector_callsign: String,
    /// Its protocol.
    pub(crate) protocol: ProtocolKind,
    /// The own module.
    pub(crate) local_module: Module,
    /// The module of the reflector.
    pub(crate) reflector_module: Module,
    /// Link again when the reflector ends the link or stops answering.
    pub(crate) reconnect_on_drop: bool,
    /// Keep the list of the stations that were heard in its file.
    pub(crate) persist_heard_list: bool,
    /// The clock of the times in the window.
    pub(crate) time_mode: TimeMode,
    /// How received audio is played.
    pub(crate) rx_audio: RxAudioMode,
    /// The text to transmit, at most 20 printable ASCII characters.
    pub(crate) tx_message: String,
    /// Transmit the own position.
    pub(crate) tx_beacon_enabled: bool,
    /// Its latitude, in degrees.
    pub(crate) tx_lat: String,
    /// Its longitude, in degrees.
    pub(crate) tx_lon: String,
    /// Its symbol, a character of the primary APRS table.
    pub(crate) tx_symbol: String,
    /// The comment that goes with it.
    pub(crate) tx_comment: String,
    /// Name of the microphone; empty for the default one of the system.
    pub(crate) input_device: String,
    /// Name of the speaker; empty for the default one of the system.
    pub(crate) output_device: String,
    /// The reflectors with a star.
    pub(crate) favorites: Vec<SavedHost>,
    /// The last links, the newest first.
    pub(crate) recents: Vec<SavedHost>,
}

impl Default for Settings {
    /// The settings of the first start: no callsign, which the user has to
    /// enter, and module C of the POLARIS reflector on this computer.
    fn default() -> Self {
        let polaris = crate::hosts::polaris();
        Self {
            callsign: String::new(),
            reflector_host: polaris.endpoint.address.to_string(),
            reflector_port: polaris.endpoint.port.to_string(),
            reflector_callsign: polaris.name.to_string(),
            protocol: polaris.protocol,
            local_module: Module::C,
            reflector_module: Module::C,
            reconnect_on_drop: false,
            persist_heard_list: false,
            time_mode: TimeMode::default(),
            rx_audio: RxAudioMode::default(),
            tx_message: String::new(),
            tx_beacon_enabled: false,
            tx_lat: String::new(),
            tx_lon: String::new(),
            tx_symbol: "/".into(),
            tx_comment: String::new(),
            input_device: String::new(),
            output_device: String::new(),
            favorites: Vec::new(),
            recents: Vec::new(),
        }
    }
}

impl Settings {
    /// Reads the file in this directory. Without one, the settings are the
    /// defaults.
    ///
    /// # Errors
    ///
    /// There is a file, but it is not used.
    pub(crate) fn load(directory: Option<&Path>) -> Result<Self, UnusedSettings> {
        directory.map_or_else(
            || Ok(Self::default()),
            |directory| load_from(&directory.join(FILE)),
        )
    }

    /// Replaces the file in this directory.
    pub(crate) fn save(&self, directory: Option<&Path>) -> Result<(), FileError> {
        let directory = directory.ok_or(FileError::NoConfigurationDirectory)?;
        save_file(&directory.join(FILE), &serialize(self))
    }
}

/// Reads the settings from `path`, or renames the file if it is not used.
fn load_from(path: &Path) -> Result<Settings, UnusedSettings> {
    let problem = match read_file(path) {
        Ok(raw) => match raw.parse() {
            Ok(settings) => {
                debug!(path = %path.display(), "loaded settings");
                return Ok(settings);
            }
            Err(error) => SettingsProblem::Text(error),
        },
        Err(FileError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            debug!(path = %path.display(), "no settings file, using defaults");
            return Ok(Settings::default());
        }
        Err(error) => SettingsProblem::Read(error),
    };
    let unused = UnusedSettings {
        problem,
        renamed: set_aside(path),
    };
    warn!(path = %path.display(), %unused);
    Err(unused)
}

/// Renames `path` to `<path>.unused-<number>` with the first free number.
fn set_aside(path: &Path) -> io::Result<PathBuf> {
    for number in 1..=u16::MAX {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".unused-{number}"));
        let name = PathBuf::from(name);
        // Creating the file takes the name; renaming then replaces only it.
        match OpenOptions::new().write(true).create_new(true).open(&name) {
            Ok(placeholder) => drop(placeholder),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
        return match fs::rename(path, &name) {
            Ok(()) => Ok(name),
            Err(error) => {
                fs::remove_file(&name)?;
                Err(error)
            }
        };
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// A settings file that is there, but that the program does not use.
#[derive(Debug)]
pub(crate) struct UnusedSettings {
    problem: SettingsProblem,
    /// The name of the file now, or why it still has the old one.
    renamed: io::Result<PathBuf>,
}

/// Why a settings file is not used.
#[derive(Debug)]
enum SettingsProblem {
    /// It cannot be read, is too large or is not text.
    Read(FileError),
    /// Its text is not that of a settings file.
    Text(ParseError),
}

impl fmt::Display for UnusedSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("starting with default settings: ")?;
        match &self.problem {
            SettingsProblem::Read(error) => write!(f, "{error}")?,
            SettingsProblem::Text(error) => write!(f, "in the settings file, {error}")?,
        }
        match &self.renamed {
            Ok(name) => write!(f, "; the file is now {}", name.display()),
            Err(error) => write!(
                f,
                "; the file could not be renamed ({error}), saving replaces it"
            ),
        }
    }
}

impl Error for UnusedSettings {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.problem {
            SettingsProblem::Read(error) => Some(error),
            SettingsProblem::Text(error) => Some(error),
        }
    }
}

/// The text of the file.
fn serialize(s: &Settings) -> String {
    let mut out = String::with_capacity(256);
    out.push_str("# Settings of Sextant, which replaces this file when it saves them.\n");
    push_string(&mut out, "reflector_address_epoch", REFLECTOR_ADDRESS_EPOCH);
    push_string(&mut out, "callsign", &s.callsign);
    push_string(&mut out, "reflector_host", &s.reflector_host);
    push_string(&mut out, "reflector_port", &s.reflector_port);
    push_string(&mut out, "reflector_callsign", &s.reflector_callsign);
    push_string(&mut out, "protocol", s.protocol.name());
    push_string(&mut out, "local_module", &s.local_module.to_string());
    push_string(
        &mut out,
        "reflector_module",
        &s.reflector_module.to_string(),
    );
    push_bool(&mut out, "reconnect_on_drop", s.reconnect_on_drop);
    push_bool(&mut out, "persist_heard_list", s.persist_heard_list);
    push_string(&mut out, "time_mode", s.time_mode.as_str());
    push_string(&mut out, "rx_audio", s.rx_audio.as_str());
    push_string(&mut out, "tx_message", &s.tx_message);
    push_bool(&mut out, "tx_beacon_enabled", s.tx_beacon_enabled);
    push_string(&mut out, "tx_lat", &s.tx_lat);
    push_string(&mut out, "tx_lon", &s.tx_lon);
    push_string(&mut out, "tx_symbol", &s.tx_symbol);
    push_string(&mut out, "tx_comment", &s.tx_comment);
    push_string(&mut out, "input_device", &s.input_device);
    push_string(&mut out, "output_device", &s.output_device);
    for (i, f) in s.favorites.iter().enumerate() {
        push_string(&mut out, &format!("favorite.{i}"), &f.to_string());
    }
    for (i, r) in s.recents.iter().enumerate() {
        push_string(&mut out, &format!("recent.{i}"), &r.to_string());
    }
    out
}

/// Adds a line with a text.
fn push_string(out: &mut String, key: &str, value: &str) {
    out.push_str(key);
    out.push_str(" = \"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other if other.is_control() => {
                use std::fmt::Write as _;
                let _written = write!(out, "\\u{:04X}", u32::from(other));
            }
            other => out.push(other),
        }
    }
    out.push_str("\"\n");
}

/// Adds a line with `true` or `false`.
fn push_bool(out: &mut String, key: &str, value: bool) {
    out.push_str(key);
    out.push_str(if value { " = true\n" } else { " = false\n" });
}

/// What is wrong with the text of a settings file.
#[derive(Debug)]
pub(crate) enum ParseError {
    /// A line is wrong. The first one has the number 1.
    Line { number: usize, problem: LineProblem },
    /// No line has the present [`REFLECTOR_ADDRESS_EPOCH`].
    AddressOrigin,
}

/// What a wrong line should have.
#[derive(Debug)]
pub(crate) enum LineProblem {
    /// A key, an equals sign and a value.
    Assignment,
    /// A text in double quotes.
    QuotedString,
    /// `true` or `false`.
    Boolean,
    /// The name of a protocol.
    Protocol,
    /// The letter of a module.
    Module,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (number, problem) = match self {
            Self::Line { number, problem } => (number, problem),
            Self::AddressOrigin => {
                return f.write_str("the origin of the reflector addresses is not known");
            }
        };
        let expected = match problem {
            LineProblem::Assignment => "a key = value pair",
            LineProblem::QuotedString => "a text in double quotes",
            LineProblem::Boolean => "true or false",
            LineProblem::Protocol => "DPlus, DExtra or DCS",
            LineProblem::Module => "a module letter, such as C",
        };
        write!(f, "line {number}: expected {expected}")
    }
}

impl Error for ParseError {}

/// Adds a favorite or a recent link. One that cannot be read, that is there
/// already or for which there is no room is left out.
fn restore_saved(settings: &mut Settings, key: &str, encoded: &str) {
    let favorite = key.starts_with("favorite.");
    let numbered = key
        .split_once('.')
        .is_some_and(|(_, index)| index.parse::<usize>().is_ok());
    let entry = match encoded.parse::<SavedHost>() {
        Ok(entry) if numbered => entry,
        _ => {
            warn!(key, "skipped a saved reflector that cannot be read");
            return;
        }
    };
    let (entries, limit) = if favorite {
        (&mut settings.favorites, FAVORITES_CAP)
    } else {
        (&mut settings.recents, RECENTS_CAP)
    };
    if entries.len() < limit && !entries.contains(&entry) {
        entries.push(entry);
    } else {
        warn!(
            key,
            "skipped a saved reflector that is there twice or one too many"
        );
    }
}

/// Reads the text of a settings file, which needs the present
/// [`REFLECTOR_ADDRESS_EPOCH`].
impl FromStr for Settings {
    type Err = ParseError;

    fn from_str(raw: &str) -> Result<Self, ParseError> {
        let mut out = Self::default();
        let mut address_origin_known = false;
        for (index, line) in raw.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let failure = |problem| ParseError::Line {
                number: index + 1,
                problem,
            };
            let (key, value) = split_kv(trimmed).ok_or_else(|| failure(LineProblem::Assignment))?;
            if key.starts_with("favorite.") || key.starts_with("recent.") {
                let value =
                    parse_quoted(value).ok_or_else(|| failure(LineProblem::QuotedString))?;
                restore_saved(&mut out, key, &value);
                continue;
            }
            if key == "reconnect_on_drop"
                || key == "persist_heard_list"
                || key == "tx_beacon_enabled"
            {
                let flag = match value {
                    "true" => true,
                    "false" => false,
                    _ => return Err(failure(LineProblem::Boolean)),
                };
                match key {
                    "reconnect_on_drop" => out.reconnect_on_drop = flag,
                    "persist_heard_list" => out.persist_heard_list = flag,
                    _ => out.tx_beacon_enabled = flag,
                }
                continue;
            }
            let value = parse_quoted(value).ok_or_else(|| failure(LineProblem::QuotedString))?;
            match key {
                "reflector_address_epoch" => {
                    address_origin_known = value == REFLECTOR_ADDRESS_EPOCH;
                }
                "callsign" => out.callsign = value,
                "reflector_host" => out.reflector_host = value,
                "reflector_port" => out.reflector_port = value,
                "reflector_callsign" => out.reflector_callsign = value,
                "protocol" => {
                    out.protocol = value.parse().map_err(|_| failure(LineProblem::Protocol))?;
                }
                "local_module" | "reflector_module" => {
                    let module = value.parse().map_err(|_| failure(LineProblem::Module))?;
                    if key == "local_module" {
                        out.local_module = module;
                    } else {
                        out.reflector_module = module;
                    }
                }
                "time_mode" => out.time_mode = value.parse().unwrap_or_default(),
                "rx_audio" => out.rx_audio = value.parse().unwrap_or_default(),
                "tx_message" => out.tx_message = value,
                "tx_lat" => out.tx_lat = value,
                "tx_lon" => out.tx_lon = value,
                "tx_symbol" => out.tx_symbol = value,
                "tx_comment" => out.tx_comment = value,
                "input_device" => out.input_device = value,
                "output_device" => out.output_device = value,
                _ => {}
            }
        }
        if address_origin_known {
            Ok(out)
        } else {
            Err(ParseError::AddressOrigin)
        }
    }
}

/// The key and the value of a line.
fn split_kv(line: &str) -> Option<(&str, &str)> {
    let eq = line.find('=')?;
    let (key, rest) = line.split_at(eq);
    let value = rest.get(1..)?.trim_start();
    Some((key.trim_end(), value))
}

/// The text between the quotes, with its escapes replaced.
fn parse_quoted(value: &str) -> Option<String> {
    let inner = value.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let code: String = chars.by_ref().take(4).collect();
                    if code.len() != 4 {
                        return None;
                    }
                    out.push(char::from_u32(u32::from_str_radix(&code, 16).ok()?)?);
                }
                _ => return None,
            }
        } else if ch == '"' || ch.is_control() {
            return None;
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use dstar_gateway_core::hosts::HostEndpoint;
    use dstar_gateway_core::types::{Module, ProtocolKind};
    use tempfile::TempDir;

    use super::{
        LineProblem, ParseError, RECENTS_CAP, REFLECTOR_ADDRESS_EPOCH, RxAudioMode, SavedHost,
        Settings, SettingsProblem, TimeMode, load_from, push_recent, serialize,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The text of a settings file with the line that every file needs, and
    /// with `lines` from the second line on.
    fn file(lines: &str) -> String {
        format!("reflector_address_epoch = \"{REFLECTOR_ADDRESS_EPOCH}\"\n{lines}")
    }

    #[test]
    fn the_first_start_uses_polaris_on_this_computer() {
        let s = Settings::default();
        assert_eq!(s.callsign, "", "nobody has entered a callsign");
        assert_eq!(s.reflector_host, "127.0.0.1");
        assert_eq!(s.reflector_port, "30001");
        assert_eq!(s.reflector_callsign, "POLARIS");
        assert_eq!(s.protocol, ProtocolKind::DExtra, "protocol");
        assert_eq!(s.local_module, Module::C, "local module");
        assert_eq!(s.reflector_module, Module::C, "reflector module");
    }

    #[test]
    fn the_file_keeps_every_setting() -> TestResult {
        let original = Settings {
            callsign: "W1AW".into(),
            reflector_host: "ref030.example.org".into(),
            reflector_port: "30001".into(),
            reflector_callsign: "REF030".into(),
            protocol: ProtocolKind::DPlus,
            local_module: Module::A,
            reflector_module: Module::B,
            reconnect_on_drop: true,
            persist_heard_list: true,
            time_mode: TimeMode::Utc,
            rx_audio: RxAudioMode::Enhanced,
            tx_message: "CQ TEST".into(),
            tx_beacon_enabled: true,
            tx_lat: "40.5".into(),
            tx_lon: "-60.25".into(),
            tx_symbol: "-".into(),
            tx_comment: "at sea".into(),
            input_device: "Built-in Microphone".into(),
            output_device: "External Headphones".into(),
            favorites: vec![saved("REF001")?],
            recents: vec![saved("XRF757")?],
        };
        assert_eq!(
            serialize(&original).parse::<Settings>()?,
            original,
            "the settings"
        );
        Ok(())
    }

    #[test]
    fn the_error_names_the_wrong_line() {
        let raw = file("callsign = \"W1AW\"\na line without a value\n");
        let result = raw.parse::<Settings>();
        assert!(
            matches!(
                result,
                Err(ParseError::Line {
                    number: 3,
                    problem: LineProblem::Assignment
                })
            ),
            "{result:?}"
        );
    }

    #[test]
    fn a_protocol_or_module_that_does_not_exist_is_refused() {
        for (lines, expected) in [
            ("protocol = \"XLX\"\n", 2),
            ("callsign = \"W1AW\"\nlocal_module = \"CC\"\n", 3),
            ("reflector_module = \"\"\n", 2),
        ] {
            let result = file(lines).parse::<Settings>();
            assert!(
                matches!(
                    result,
                    Err(ParseError::Line {
                        number,
                        problem: LineProblem::Protocol | LineProblem::Module
                    }) if number == expected
                ),
                "{lines:?}: {result:?}"
            );
        }
    }

    #[test]
    fn the_file_has_a_word_for_each_choice_and_unknown_ones_are_the_defaults() -> TestResult {
        for (clock, audio, time_mode, rx_audio) in [
            ("local", "raw", TimeMode::Local, RxAudioMode::Raw),
            ("utc", "enhanced", TimeMode::Utc, RxAudioMode::Enhanced),
            ("martian", "loud", TimeMode::Local, RxAudioMode::Raw),
        ] {
            let lines = format!("time_mode = \"{clock}\"\nrx_audio = \"{audio}\"\n");
            let parsed: Settings = file(&lines).parse()?;
            assert_eq!(parsed.time_mode, time_mode, "{clock}");
            assert_eq!(parsed.rx_audio, rx_audio, "{audio}");
        }
        Ok(())
    }

    #[test]
    fn unknown_keys_are_ignored() -> TestResult {
        let parsed: Settings = file("callsign = \"W1AW\"\nother_key = \"value\"\n").parse()?;
        assert_eq!(parsed.callsign, "W1AW");
        Ok(())
    }

    #[test]
    fn comments_and_blank_lines_are_skipped() -> TestResult {
        let raw = file("# comment\n\ncallsign = \"W1AW\"\n# another\n");
        let parsed: Settings = raw.parse()?;
        assert_eq!(parsed.callsign, "W1AW");
        Ok(())
    }

    fn saved(callsign: &str) -> Result<SavedHost, Box<dyn std::error::Error>> {
        Ok(SavedHost::new(
            callsign.parse()?,
            HostEndpoint::from_parts("example.org", "20001")?,
            ProtocolKind::DPlus,
            Module::C,
        )?)
    }

    #[test]
    fn favorites_and_recent_links_keep_their_order() -> TestResult {
        let original = Settings {
            favorites: vec![saved("REF030")?, saved("XRF757")?],
            recents: vec![saved("DCS001")?],
            ..Settings::default()
        };
        let parsed: Settings = serialize(&original).parse()?;
        assert_eq!(parsed.favorites, original.favorites);
        assert_eq!(parsed.recents, original.recents);
        Ok(())
    }

    #[test]
    fn a_first_start_uses_the_defaults_and_creates_no_file() -> TestResult {
        let directory = TempDir::new()?;
        let settings = load_from(&directory.path().join("settings.toml"))?;
        assert_eq!(settings, Settings::default(), "settings");
        let files = fs::read_dir(directory.path())?.count();
        assert_eq!(files, 0, "files");
        Ok(())
    }

    #[test]
    fn a_saved_file_is_read_and_keeps_its_name() -> TestResult {
        let directory = TempDir::new()?;
        let path = directory.path().join("settings.toml");
        let original = Settings {
            reflector_host: "manual.example".into(),
            favorites: vec![saved("XRF757")?],
            ..Settings::default()
        };
        fs::write(&path, serialize(&original))?;
        assert_eq!(load_from(&path)?, original, "settings");
        let content = fs::read_to_string(&path)?;
        assert_eq!(content, serialize(&original), "the file is unchanged");
        let files = fs::read_dir(directory.path())?.count();
        assert_eq!(files, 1, "files");
        Ok(())
    }

    #[test]
    fn a_file_with_addresses_of_unknown_origin_is_not_used_and_not_lost() -> TestResult {
        let lines = concat!(
            "callsign = \"W1AW\"\n",
            "reflector_host = \"unknown.example\"\n",
            "favorite.0 = \"XLX999|unknown.example|30001|DExtra|C\"\n",
        );
        let other_origin = format!("reflector_address_epoch = \"other\"\n{lines}");
        let directory = TempDir::new()?;
        let path = directory.path().join("settings.toml");
        for (text, name) in [
            (lines, "settings.toml.unused-1"),
            (other_origin.as_str(), "settings.toml.unused-2"),
        ] {
            fs::write(&path, text)?;
            let unused = load_from(&path).err().ok_or("the file was used")?;
            assert!(
                matches!(
                    unused.problem,
                    SettingsProblem::Text(ParseError::AddressOrigin)
                ),
                "{unused:?}"
            );
            let kept = directory.path().join(name);
            assert!(
                unused.to_string().ends_with(&kept.display().to_string()),
                "the message does not name {name}: {unused}"
            );
            assert_eq!(fs::read_to_string(kept)?, text, "{name}");
            assert!(!path.exists(), "saving would replace the file");
        }
        assert_eq!(
            fs::read_to_string(directory.path().join("settings.toml.unused-1"))?,
            lines,
            "the second file replaced the first"
        );
        Ok(())
    }

    #[test]
    fn a_file_that_cannot_be_read_is_kept_too() -> TestResult {
        let directory = TempDir::new()?;
        let path = directory.path().join("settings.toml");
        for (content, name) in [
            (
                b"callsign without a value".as_slice(),
                "settings.toml.unused-1",
            ),
            (b"\xff\xfe", "settings.toml.unused-2"),
        ] {
            fs::write(&path, content)?;
            assert!(load_from(&path).is_err(), "{name}");
            let kept = fs::read(directory.path().join(name))?;
            assert_eq!(kept, content, "{name}");
            assert!(!path.exists(), "saving would replace the file");
        }
        Ok(())
    }

    #[test]
    fn a_favorite_that_cannot_be_read_is_skipped() -> TestResult {
        let raw = file("callsign = \"W1AW\"\nfavorite.0 = \"only|three|fields\"\n");
        let parsed: Settings = raw.parse()?;
        assert!(parsed.favorites.is_empty(), "the favorite");
        assert_eq!(parsed.callsign, "W1AW", "the other lines");
        Ok(())
    }

    #[test]
    fn recent_links_are_there_once_and_the_newest_comes_first() -> TestResult {
        let mut recents = Vec::new();
        for i in 0..10 {
            push_recent(&mut recents, saved(&format!("REF{i:03}"))?);
        }
        assert_eq!(recents.len(), RECENTS_CAP, "links");
        assert_eq!(
            recents.first().map(|r| r.callsign().to_string()),
            Some("REF009".to_owned()),
            "the newest link"
        );
        push_recent(&mut recents, saved("REF005")?);
        assert_eq!(recents.len(), RECENTS_CAP, "links");
        assert_eq!(
            recents.first().map(|r| r.callsign().to_string()),
            Some("REF005".to_owned()),
            "a link that was in the list"
        );
        let count = recents
            .iter()
            .filter(|r| r.callsign().to_string() == "REF005")
            .count();
        assert_eq!(count, 1, "it is there once");
        Ok(())
    }

    #[test]
    fn the_file_keeps_a_quote_in_a_text() -> TestResult {
        let original = Settings {
            callsign: "W\"AW".into(),
            ..Settings::default()
        };
        let parsed: Settings = serialize(&original).parse()?;
        assert_eq!(parsed.callsign, "W\"AW", "a quote in a value");
        Ok(())
    }

    #[test]
    fn the_file_keeps_line_ends_and_control_characters() -> TestResult {
        let original = Settings {
            tx_message: "first\nsecond\r\t\0\u{7f}\"\\".to_owned(),
            input_device: "Audio\nDevice".to_owned(),
            ..Settings::default()
        };
        let serialized = serialize(&original);
        assert_eq!(serialized.parse::<Settings>()?, original, "the settings");
        assert!(!serialized.contains("first\nsecond"), "one line for each");
        assert!(
            super::parse_quoted("\"unescaped\"quote\"").is_none(),
            "a quote without its escape"
        );
        Ok(())
    }
}
