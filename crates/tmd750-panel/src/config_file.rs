//! Files with lines of the form `name=value`.
//!
//! `BlueZ`, `systemd-networkd`, `wpa_supplicant` and `ircddbgateway` keep their
//! settings in such files. A [`ConfigFile`] is the text of one, a [`Key`] one
//! of its settings. The modules [`bluetooth`](crate::bluetooth),
//! [`dstar_gateway`](crate::dstar_gateway) and [`wlan`](crate::wlan) have the
//! keys of the programs.
//!
//! ```
//! use tmd750_panel::bluetooth::{CONTROLLER_MODE, ControllerMode};
//! use tmd750_panel::config_file::ConfigFile;
//!
//! let mut config = ConfigFile::from("[General]\n#ControllerMode = dual\n");
//! assert_eq!(config.get(&CONTROLLER_MODE)?, None);
//! config.set(&CONTROLLER_MODE, &ControllerMode::BrEdr)?;
//! assert_eq!(
//!     config.to_string(),
//!     "[General]\n#ControllerMode = dual\nControllerMode=bredr\n"
//! );
//! # Ok::<(), tmd750_panel::Error>(())
//! ```

use std::fmt;

use crate::Error;
use crate::value::{invalid, number};

/// The text of a configuration file.
///
/// A line `[name]` starts a section. The lines before the first section are in
/// the section with the empty name; a file without sections has only that one.
/// A line that starts with `#` or `;` is a comment. When a section has several
/// entries with the same name, the last one counts.
///
/// `From<&str>` takes any text and `Display` writes it. `Debug` shows only the
/// number of lines, because a value can be a password.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct ConfigFile {
    /// The lines with their line ends.
    lines: Vec<String>,
}

impl ConfigFile {
    /// An empty file.
    #[must_use]
    pub const fn new() -> Self {
        Self { lines: Vec::new() }
    }

    /// The value of a setting, `None` when the file does not have it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidValue`], [`Error::OutOfRange`] or
    /// [`Error::InvalidSecret`] when the text is not a value of the setting.
    pub fn get<T>(&self, key: &Key<T>) -> Result<Option<T::Owned>, Error>
    where
        T: ToOwned + ?Sized,
    {
        let entries = self.section(key.section).filter_map(|(_position, line)| {
            let Line::Entry(name, value) = line else {
                return None;
            };
            (name == key.name).then_some(value)
        });
        entries
            .last()
            .map(|value| (key.read)(key.name, value))
            .transpose()
    }

    /// Writes a setting into every entry that has its name. Without one it adds
    /// an entry at the end of the section, and without the section also the
    /// section at the end of the file. All other lines stay as they are.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidSecret`] and changes nothing when the value has
    /// a line break.
    pub fn set<T>(&mut self, key: &Key<T>, value: &T) -> Result<(), Error>
    where
        T: ToOwned + ?Sized,
    {
        let value = (key.write)(value);
        if value.contains(['\r', '\n']) {
            return Err(Error::InvalidSecret {
                field: key.name,
                expected: "a text of one line",
            });
        }
        let entry = format!("{}={value}\n", key.name);
        let positions = self.positions(key);
        for position in &positions {
            if let Some(line) = self.lines.get_mut(*position) {
                line.clone_from(&entry);
            }
        }
        if positions.is_empty() {
            let position = self.end_of(key.section);
            self.lines.insert(position, entry);
        }
        Ok(())
    }

    /// Removes every entry that has the name of a setting. The result says
    /// whether there was one.
    pub fn remove<T>(&mut self, key: &Key<T>) -> bool
    where
        T: ToOwned + ?Sized,
    {
        let positions = self.positions(key);
        for position in positions.iter().rev() {
            let _line = self.lines.remove(*position);
        }
        !positions.is_empty()
    }

    /// The positions of the entries that have the name of a setting.
    fn positions<T>(&self, key: &Key<T>) -> Vec<usize>
    where
        T: ToOwned + ?Sized,
    {
        self.section(key.section)
            .filter(|(_position, line)| matches!(line, Line::Entry(name, _) if *name == key.name))
            .map(|(position, _line)| position)
            .collect()
    }

    /// The position after the last line of a section that is not blank. A file
    /// without the section gets it, and a last line without a line end gets
    /// one.
    fn end_of(&mut self, section: &str) -> usize {
        if let Some(line) = self.lines.last_mut().filter(|line| !line.ends_with('\n')) {
            line.push('\n');
        }
        let last = self
            .section(section)
            .filter(|(_position, line)| !matches!(line, Line::Blank))
            .last()
            .map(|(position, _line)| position);
        if let Some(last) = last {
            last + 1
        } else if section.is_empty() {
            0
        } else {
            self.lines.push(format!("[{section}]\n"));
            self.lines.len()
        }
    }

    /// The lines of a section, with its first line, and their positions.
    fn section<'a>(&'a self, section: &str) -> impl Iterator<Item = (usize, Line<'a>)> {
        let mut current = "";
        let lines = self.lines.iter().map(|line| Line::read(line)).enumerate();
        lines.filter(move |(_position, line)| {
            if let Line::Section(name) = line {
                current = name;
            }
            current == section
        })
    }
}

impl fmt::Debug for ConfigFile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ConfigFile({} lines)", self.lines.len())
    }
}

impl fmt::Display for ConfigFile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.lines
            .iter()
            .try_for_each(|line| formatter.write_str(line))
    }
}

impl From<&str> for ConfigFile {
    fn from(text: &str) -> Self {
        Self {
            lines: text.split_inclusive('\n').map(str::to_owned).collect(),
        }
    }
}

/// What a line of a file is.
#[derive(Clone, Copy)]
enum Line<'a> {
    Blank,
    Section(&'a str),
    /// A name and its value. White space before the value is not a part of it.
    Entry(&'a str, &'a str),
    /// A comment or a line without a `=`.
    Other,
}

impl<'a> Line<'a> {
    fn read(line: &'a str) -> Self {
        let line = line.trim_end_matches(['\r', '\n']).trim_start();
        let header = line.trim_end().strip_prefix('[');
        if line.is_empty() {
            Self::Blank
        } else if line.starts_with(['#', ';']) {
            Self::Other
        } else if let Some(name) = header.and_then(|name| name.strip_suffix(']')) {
            Self::Section(name.trim())
        } else {
            line.split_once('=').map_or(Self::Other, |(name, value)| {
                Self::Entry(name.trim_end(), value.trim_start())
            })
        }
    }
}

/// A setting: its section, its name and the way its value is written.
///
/// The constructors take the name of the section, which is empty for a file
/// without sections, and the name of the setting.
pub struct Key<T: ToOwned + ?Sized> {
    section: &'static str,
    name: &'static str,
    /// Reads a value. The first argument is the name, for the error.
    read: fn(&'static str, &str) -> Result<T::Owned, Error>,
    write: fn(&T) -> String,
}

impl<T: ToOwned + ?Sized> Key<T> {
    /// A setting with its own way to read and to write a value.
    pub(crate) const fn new(
        section: &'static str,
        name: &'static str,
        read: fn(&'static str, &str) -> Result<T::Owned, Error>,
        write: fn(&T) -> String,
    ) -> Self {
        Self {
            section,
            name,
            read,
            write,
        }
    }
}

impl<T: ToOwned + ?Sized> fmt::Debug for Key<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Key([{}] {})", self.section, self.name)
    }
}

impl Key<str> {
    /// A setting that is a text. White space at its end is a part of it.
    #[must_use]
    pub const fn text(section: &'static str, name: &'static str) -> Self {
        Self::new(
            section,
            name,
            |_name, text| Ok(text.to_owned()),
            str::to_owned,
        )
    }
}

impl Key<bool> {
    /// A setting that is `true` or `false`. Reading also takes `1` and `0`.
    #[must_use]
    pub const fn boolean(section: &'static str, name: &'static str) -> Self {
        Self::new(section, name, read_boolean, bool::to_string)
    }

    /// A setting that is `1` or `0`. Reading also takes `true` and `false`.
    #[must_use]
    pub const fn flag(section: &'static str, name: &'static str) -> Self {
        Self::new(section, name, read_boolean, |on| u8::from(*on).to_string())
    }
}

impl Key<u32> {
    /// A setting that is a decimal number.
    #[must_use]
    pub const fn number(section: &'static str, name: &'static str) -> Self {
        Self::new(
            section,
            name,
            |name, text| number(name, text.trim_end(), 0..=u32::MAX),
            u32::to_string,
        )
    }
}

fn read_boolean(name: &'static str, text: &str) -> Result<bool, Error> {
    match text.trim_end() {
        "0" | "false" => Ok(false),
        "1" | "true" => Ok(true),
        _ => Err(invalid(name, text, "0, 1, true or false")),
    }
}

#[cfg(test)]
mod tests;
