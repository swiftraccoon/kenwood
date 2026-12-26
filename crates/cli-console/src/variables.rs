//! Variables of a program, from the environment and from a file such as `.env`.
//!
//! A program says with [`Names`] which of its variables name a file and which
//! hold a secret. [`Variables::load`] reads them, the environment before the
//! file:
//!
//! ```no_run
//! use cli_console::variables::{Names, Variables};
//!
//! const NAMES: Names = Names {
//!     paths: &["STATION_LOG"],
//!     secrets: &["STATION_PASSCODE"],
//! };
//!
//! let variables = Variables::load(NAMES, None)?;
//! let log = variables.path("STATION_LOG")?;
//! let passcode: u16 = variables.secret("STATION_PASSCODE")?;
//! # let _used = (log, passcode);
//! # Ok::<(), cli_console::variables::VariableError>(())
//! ```
//!
//! # The file
//!
//! A line is `NAME=value`, and `export ` can stand before it. Blank lines and
//! lines that begin with `#` are skipped. A name has up to 256 ASCII letters,
//! digits and underscores. If a name comes twice, its last value counts.
//!
//! | Line | Value |
//! | --- | --- |
//! | `NAME='value'` | the text as it is |
//! | `NAME=value` | the text with the values of `$OTHER` and `${OTHER}` in it |
//! | `NAME="value"` | the same, after `\n`, `\t`, `\r`, `\"` and `\\` are replaced |
//!
//! `OTHER` is a variable on another line, before or after this one, or else a
//! variable of the environment. In the value of `OTHER` itself, it is the value
//! of an earlier line. A `$` without a name stays as it is.
//!
//! The file can have 64 KiB and 1024 variables, and a value 16 KiB. Values can
//! use each other 32 deep. Lines with other variables than those of the program
//! must have this form too. Their values are only worked out if a variable of
//! the program uses them.
//!
//! # Secrets
//!
//! A value is secret if the program says so, if the name of its variable ends
//! with `_KEY`, `_MASK`, `_SECRET`, `_TOKEN` or `_PASSWORD`, in upper or lower
//! case, or if another secret value is part of it. No message and no `Debug`
//! text shows a part of such a value, and it cannot be a path, because messages
//! show paths.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::{self, Display};
use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// The file that is read if the caller names none.
const DEFAULT_FILE: &str = ".env";

const MAX_FILE_BYTES: usize = 65_536;
const MAX_ENTRIES: usize = 1_024;
const MAX_NAME_BYTES: usize = 256;
const MAX_VALUE_BYTES: usize = 16_384;
const MAX_DEPTH: usize = 32;

const NAME_RULE: &str = "a name has 1 to 256 ASCII letters, digits and underscores";
const TOO_LONG: &str = "it has more than 16384 bytes";

/// The variables of a program.
#[derive(Clone, Copy, Debug)]
pub struct Names {
    /// Variables that name one file each.
    pub paths: &'static [&'static str],
    /// Variables that hold a key, a password or another secret.
    pub secrets: &'static [&'static str],
}

impl Names {
    fn iter(self) -> impl Iterator<Item = &'static str> {
        self.paths.iter().chain(self.secrets).copied()
    }

    /// Whether a variable of this name holds a secret.
    fn is_secret(self, name: &str) -> bool {
        const ENDINGS: [&str; 5] = ["_KEY", "_MASK", "_SECRET", "_TOKEN", "_PASSWORD"];
        let upper = name.to_ascii_uppercase();
        self.secrets.contains(&name)
            || (!self.paths.contains(&name) && ENDINGS.iter().any(|ending| upper.ends_with(ending)))
    }
}

/// The values of the variables that [`Names`] lists.
///
/// The [module](self) describes the file and says which values are secret.
/// `Debug` shows where each value comes from and not the value.
#[derive(Clone, Debug)]
pub struct Variables {
    names: Names,
    values: BTreeMap<&'static str, Value>,
}

impl Variables {
    /// Read the variables from the environment and from a file.
    ///
    /// A variable of the program that is set in the environment comes before the
    /// same one in the file, also where the value of another variable uses it.
    ///
    /// Without `file`, this is the file `.env` of the working directory, which
    /// need not exist.
    ///
    /// # Errors
    /// Returns [`VariableError::File`] when the file cannot be read, does not
    /// exist although `file` names it, is longer than 64 KiB or is no UTF-8 text,
    /// and [`VariableError::Line`] for the first line that is no entry.
    ///
    /// Returns [`VariableError::Value`] when the value of a variable is too long,
    /// is no Unicode in the environment, uses a variable that does not exist, or
    /// uses others too deep, as it does when it uses itself.
    pub fn load(names: Names, file: Option<&Path>) -> Result<Self, VariableError> {
        let path = file.unwrap_or_else(|| Path::new(DEFAULT_FILE));
        let text = match read(path) {
            Err(error) if file.is_none() && error.kind() == io::ErrorKind::NotFound => {
                String::new()
            }
            text => text.map_err(|source| VariableError::File {
                path: path.to_owned(),
                source,
            })?,
        };
        let entries = parse(&text).map_err(|(line, reason)| VariableError::Line {
            path: path.to_owned(),
            line,
            reason,
        })?;
        Self::resolve(names, &entries, &|name| std::env::var_os(name))
    }

    fn resolve(
        names: Names,
        entries: &[Entry<'_>],
        environment: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Self, VariableError> {
        let mut resolver = Resolver {
            names,
            entries,
            environment,
            done: BTreeMap::new(),
        };
        let mut values = BTreeMap::new();
        for name in names.iter() {
            if let Some(value) = resolver.variable(name, None)? {
                let _previous = values.insert(name, value);
            }
        }
        Ok(Self { names, values })
    }

    /// Whether a variable has a value. An empty text is none.
    #[must_use]
    pub fn is_set(&self, name: &str) -> bool {
        self.value(name).is_ok()
    }

    fn value(&self, name: &str) -> Result<&Value, VariableError> {
        self.values
            .get(name)
            .filter(|value| !value.text.is_empty())
            .ok_or_else(|| VariableError::NotSet {
                name: name.to_owned(),
            })
    }

    /// The path in a variable. Whether there is a file is not checked.
    ///
    /// # Errors
    /// Returns [`VariableError::NotSet`] without a value, and
    /// [`VariableError::Value`] when the value is secret.
    pub fn path(&self, name: &str) -> Result<PathBuf, VariableError> {
        let value = self.value(name)?;
        if value.secret {
            return Err(refused(name, "a path cannot have a secret in it"));
        }
        Ok(PathBuf::from(&value.text))
    }

    /// The secret in a variable, as the type of a key or a password.
    ///
    /// # Errors
    /// Returns [`VariableError::NotSet`] without a value, and
    /// [`VariableError::Value`] with the error of `T` when the text is no `T`.
    /// That error becomes part of the message, so it must not show the text.
    pub fn secret<T>(&self, name: &str) -> Result<T, VariableError>
    where
        T: FromStr<Err: Display>,
    {
        let text = &self.value(name)?.text;
        text.parse().map_err(|error| refused(name, error))
    }

    /// A line for each variable, for the command of a program that shows them.
    ///
    /// The line has the name, the path or `set`, and where the value comes from.
    /// It also tells whether there is a file with this path:
    ///
    /// ```text
    /// STATION_LOG: station.log [file], present
    /// STATION_BACKUP: not set
    /// STATION_PASSCODE: set [environment]
    /// ```
    ///
    /// # Errors
    /// Returns the error of [`Self::path`] for a path with a secret in it.
    pub fn report(&self) -> Result<Vec<String>, VariableError> {
        let line = |name| {
            let Ok(value) = self.value(name) else {
                return Ok(format!("{name}: not set"));
            };
            if self.names.secrets.contains(&name) {
                return Ok(format!("{name}: set {value:?}"));
            }
            let path = self.path(name)?;
            let state = if path.is_file() {
                "present"
            } else if path.exists() {
                "not a file"
            } else {
                "missing"
            };
            Ok(format!("{name}: {} {value:?}, {state}", path.display()))
        };
        self.names.iter().map(line).collect()
    }
}

/// The option `--env` of a program that reads variables.
///
/// ```no_run
/// use cli_console::variables::{EnvFile, Names};
/// use cli_console::{Exit, aprintln, run};
///
/// const NAMES: Names = Names {
///     paths: &["STATION_LOG"],
///     secrets: &[],
/// };
///
/// /// Show the variables of the station.
/// #[derive(clap::Parser)]
/// struct Arguments {
///     #[command(flatten)]
///     env: EnvFile,
/// }
///
/// fn show(arguments: Arguments) -> Result<(), cli_console::variables::VariableError> {
///     for line in arguments.env.load(NAMES)?.report()? {
///         aprintln!("{line}");
///     }
///     Ok(())
/// }
///
/// fn main() -> Exit {
///     run(show)
/// }
/// ```
#[cfg(feature = "clap")]
#[derive(Clone, Debug, clap::Args)]
pub struct EnvFile {
    /// File with variables, in place of .env in the working directory.
    #[arg(long, global = true, value_name = "FILE")]
    env: Option<PathBuf>,
}

#[cfg(feature = "clap")]
impl EnvFile {
    /// Read the variables from the environment and from the file that the option
    /// names.
    ///
    /// # Errors
    /// Returns the errors of [`Variables::load`].
    pub fn load(&self, names: Names) -> Result<Variables, VariableError> {
        Variables::load(names, self.env.as_deref())
    }
}

/// Why the variables of a program cannot be used.
///
/// A message names the variable or the line. It shows no part of a secret, and
/// of another value only the name of a variable that is missing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum VariableError {
    /// The file cannot be read, is too long or is no UTF-8 text.
    #[error("cannot read {}: {source}", path.display())]
    File {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        source: io::Error,
    },
    /// A line of the file is no entry.
    #[error("line {line} of {}: {reason}", path.display())]
    Line {
        /// The file.
        path: PathBuf,
        /// Number of the line, from one.
        line: usize,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// A variable that the program needs has no value.
    #[error("set {name} in the environment or in the .env file")]
    NotSet {
        /// Name of the variable.
        name: String,
    },
    /// The value of a variable cannot be used.
    #[error("{name}: {reason}")]
    Value {
        /// Name of the variable.
        name: String,
        /// What is wrong with the value.
        reason: String,
    },
}

fn refused(name: &str, reason: impl Display) -> VariableError {
    VariableError::Value {
        name: name.to_owned(),
        reason: reason.to_string(),
    }
}

/// A value. `Debug` shows `[environment]` or `[file]`.
#[derive(Clone)]
struct Value {
    text: String,
    secret: bool,
    origin: &'static str,
}

impl fmt::Debug for Value {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "[{}]", self.origin)
    }
}

impl Value {
    fn push(&mut self, text: &str) -> Result<(), &'static str> {
        self.text.push_str(text);
        if self.text.len() > MAX_VALUE_BYTES {
            return Err(TOO_LONG);
        }
        Ok(())
    }
}

/// A line of the file.
struct Entry<'a> {
    name: &'a str,
    text: Cow<'a, str>,
    /// Whether `$NAME` stands for the value of a variable.
    expands: bool,
}

/// Works out values from the lines of the file and from the environment.
struct Resolver<'a> {
    names: Names,
    entries: &'a [Entry<'a>],
    environment: &'a dyn Fn(&str) -> Option<OsString>,
    /// The finished values by the index of their entry.
    done: BTreeMap<usize, Value>,
}

/// The entry that uses a variable: its index, and how many use each other on
/// the way to it.
#[derive(Clone, Copy)]
struct User {
    index: usize,
    depth: usize,
}

impl<'a> Resolver<'a> {
    /// The value that `name` has for the program, or for the entry that uses it.
    fn variable(&mut self, name: &str, user: Option<User>) -> Result<Option<Value>, VariableError> {
        if self.names.iter().any(|known| known == name)
            && let Some(value) = self.in_environment(name)?
        {
            return Ok(Some(value));
        }
        let entries = self.entries;
        let own = |user: &User| entries.get(user.index).is_some_and(|own| own.name == name);
        // In its own value, a name has the value of an earlier line.
        let end = user.filter(own).map_or(entries.len(), |user| user.index);
        let mut earlier = entries.iter().enumerate().take(end);
        let Some((index, entry)) = earlier.rfind(|(_, entry)| entry.name == name) else {
            return self.in_environment(name);
        };
        let depth = user.map_or(0, |user| user.depth + 1);
        self.in_file(entry, User { index, depth }).map(Some)
    }

    fn in_environment(&self, name: &str) -> Result<Option<Value>, VariableError> {
        let Some(text) = (self.environment)(name) else {
            return Ok(None);
        };
        let text = text
            .into_string()
            .map_err(|_| refused(name, "it is not valid Unicode in the environment"))?;
        if text.len() > MAX_VALUE_BYTES {
            return Err(refused(name, TOO_LONG));
        }
        Ok(Some(Value {
            text,
            secret: self.names.is_secret(name),
            origin: "environment",
        }))
    }

    fn in_file(&mut self, entry: &'a Entry<'a>, user: User) -> Result<Value, VariableError> {
        if let Some(value) = self.done.get(&user.index) {
            return Ok(value.clone());
        }
        let invalid = |reason: &str| refused(entry.name, reason);
        if user.depth == MAX_DEPTH {
            return Err(invalid(
                "it uses itself, or more than 32 variables use each other",
            ));
        }
        let mut value = Value {
            text: String::new(),
            secret: self.names.is_secret(entry.name),
            origin: "file",
        };
        let mut rest = entry.text.as_ref();
        while entry.expands
            && let Some((before, after)) = rest.split_once('$')
        {
            let (name, after) = reference(after).map_err(invalid)?;
            value.push(before).map_err(invalid)?;
            rest = after;
            if name.is_empty() {
                value.push("$").map_err(invalid)?;
                continue;
            }
            let Some(other) = self.variable(name, Some(user))? else {
                // In a secret that has a `$` in it, the name is a part of it.
                return Err(if value.secret {
                    invalid("it uses a variable that does not exist; single quotes keep a $")
                } else {
                    invalid(&format!("no variable {name}; single quotes keep a $"))
                });
            };
            value.secret |= other.secret;
            value.push(&other.text).map_err(invalid)?;
        }
        value.push(rest).map_err(invalid)?;
        let _previous = self.done.insert(user.index, value.clone());
        Ok(value)
    }
}

/// Split the text after a `$` into the name of a variable and the rest.
///
/// The name is empty if the `$` stands for itself.
fn reference(text: &str) -> Result<(&str, &str), &'static str> {
    let braced = text.strip_prefix('{');
    let (name, rest) = if let Some(text) = braced {
        text.split_once('}').ok_or("a ${ has no }")?
    } else {
        let end = text.find(|character| !is_name_character(character));
        text.split_at(end.unwrap_or(text.len()))
    };
    if is_name(name) || (name.is_empty() && braced.is_none()) {
        Ok((name, rest))
    } else {
        Err(NAME_RULE)
    }
}

const fn is_name_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

fn is_name(text: &str) -> bool {
    (1..=MAX_NAME_BYTES).contains(&text.len()) && text.chars().all(is_name_character)
}

fn read(path: &Path) -> io::Result<String> {
    let invalid = |reason| io::Error::new(io::ErrorKind::InvalidData, reason);
    let mut bytes = Vec::new();
    let limit = u64::try_from(MAX_FILE_BYTES + 1).map_err(io::Error::other)?;
    let _length = File::open(path)?.take(limit).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(invalid("it has more than 65536 bytes"));
    }
    String::from_utf8(bytes).map_err(|_| invalid("it is no UTF-8 text"))
}

/// The entries of a file. An error has the number of the line.
fn parse(text: &str) -> Result<Vec<Entry<'_>>, (usize, &'static str)> {
    let mut entries = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let entry = parse_line(line).map_err(|reason| (index + 1, reason))?;
        if entries.len() == MAX_ENTRIES {
            return Err((index + 1, "the file has more than 1024 variables"));
        }
        entries.push(entry);
    }
    Ok(entries)
}

fn parse_line(line: &str) -> Result<Entry<'_>, &'static str> {
    let line = line.strip_prefix("export ").unwrap_or(line);
    let (name, value) = line.split_once('=').ok_or("expected NAME=value")?;
    let (name, value) = (name.trim(), value.trim());
    if !is_name(name) {
        return Err(NAME_RULE);
    }
    let (text, expands) = if let Some(text) = quoted(value, '"')? {
        (unescape(text).into(), true)
    } else if let Some(text) = quoted(value, '\'')? {
        (text.into(), false)
    } else {
        (value.into(), true)
    };
    Ok(Entry {
        name,
        text,
        expands,
    })
}

/// The text between quotes, or `None` for a value that does not begin with one.
fn quoted(value: &str, quote: char) -> Result<Option<&str>, &'static str> {
    let Some(text) = value.strip_prefix(quote) else {
        return Ok(None);
    };
    text.strip_suffix(quote)
        .map(Some)
        .ok_or("the quote at the start of the value is not closed")
}

/// Replace the escapes in double quotes. A backslash before another character
/// stays.
fn unescape(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            output.push(character);
            continue;
        }
        match characters.next() {
            Some('n') => output.push('\n'),
            Some('t') => output.push('\t'),
            Some('r') => output.push('\r'),
            Some(same @ ('"' | '\\')) => output.push(same),
            other => {
                output.push('\\');
                output.extend(other);
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const NAMES: Names = Names {
        paths: &["LOG", "BACKUP"],
        secrets: &["PASSCODE", "CALL_KEY"],
    };

    /// Read a file with this text, with these variables in the environment.
    fn variables(text: &str, environment: &[(&str, &str)]) -> Result<Variables, VariableError> {
        let entries = parse(text).map_err(|(line, reason)| VariableError::Line {
            path: "test.env".into(),
            line,
            reason,
        })?;
        Variables::resolve(NAMES, &entries, &|name| {
            let mut found = environment.iter().filter(|(key, _)| *key == name);
            found.next().map(|(_, value)| value.into())
        })
    }

    /// The message that a file with this text gives.
    fn message(text: &str) -> Result<String, String> {
        match variables(text, &[]) {
            Ok(variables) => Err(format!("no error: {variables:?}")),
            Err(error) => Ok(error.to_string()),
        }
    }

    #[test]
    fn a_file_has_paths_and_secrets() -> TestResult {
        let text = "# The station.\n\
                    \n\
                    export HOME_DIRECTORY = \"/station logs\"\n\
                    LOG=${HOME_DIRECTORY}/today$\n\
                    \x20 BACKUP = $HOME_DIRECTORY/old.log \n\
                    PASSCODE=12345\r\n\
                    CALL_KEY='$PASSCODE'\n";
        let variables = variables(text, &[])?;
        for (name, path) in [
            ("LOG", "/station logs/today$"),
            ("BACKUP", "/station logs/old.log"),
        ] {
            assert_eq!(variables.path(name)?, Path::new(path), "{name}");
        }
        assert_eq!(variables.secret::<u16>("PASSCODE")?, 12_345, "a number");
        assert_eq!(
            variables.secret::<String>("CALL_KEY")?,
            "$PASSCODE",
            "single quotes keep the text"
        );
        Ok(())
    }

    #[test]
    fn double_quotes_have_escapes() -> TestResult {
        for (value, text) in [
            (r#""a\nb\tc\rd""#, "a\nb\tc\rd"),
            (r#""\"a\" \\ \x \""#, "\"a\" \\ \\x \\"),
            (r#""$OTHER""#, "other"),
            (r#""""#, ""),
            (r"a\nb", r"a\nb"),
            ("'it''s'", "it''s"),
        ] {
            let variables = variables(&format!("OTHER=other\nNAME={value}\nLOG=<$NAME>"), &[])?;
            let path = variables.path("LOG")?;
            assert_eq!(path, PathBuf::from(format!("<{text}>")), "{value}");
        }
        Ok(())
    }

    #[test]
    fn a_variable_without_a_value_is_named() -> TestResult {
        for text in ["", "LOG=\nPASSCODE=''\nCALL_KEY=\"\""] {
            let variables = variables(text, &[])?;
            for name in ["LOG", "BACKUP", "PASSCODE", "CALL_KEY", "OTHER"] {
                assert!(!variables.is_set(name), "{name} has no value");
                let expected = format!("set {name} in the environment or in the .env file");
                for error in [
                    variables.path(name).err(),
                    variables.secret::<String>(name).err(),
                ] {
                    let error = error.map(|error| error.to_string());
                    assert_eq!(error.as_ref(), Some(&expected), "{text:?}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn the_environment_comes_before_the_file() -> TestResult {
        let text = "LOG=/file/log\nBACKUP=${LOG}.old\nPASSCODE=1";
        let names = |environment| -> Result<_, VariableError> {
            let variables = variables(text, environment)?;
            Ok((variables.path("LOG")?, variables.path("BACKUP")?))
        };
        assert_eq!(
            names(&[])?,
            ("/file/log".into(), "/file/log.old".into()),
            "only the file"
        );
        assert_eq!(
            names(&[("LOG", "/its/log")])?,
            ("/its/log".into(), "/its/log.old".into()),
            "a path made from it follows"
        );
        assert_eq!(
            names(&[("LOG", "/its/log"), ("BACKUP", "/its/own")])?,
            ("/its/log".into(), "/its/own".into()),
            "unless it has a value of its own"
        );
        let hidden = variables(text, &[("LOG", ""), ("PASSCODE", "2")])?;
        assert!(!hidden.is_set("LOG"), "an empty value hides the other one");
        assert_eq!(hidden.secret::<u8>("PASSCODE")?, 2, "a secret");
        Ok(())
    }

    #[test]
    fn values_use_each_other() -> TestResult {
        for (text, path) in [
            ("LOG=$A/$B\nA=$B/a\nB=b", "b/a/b"),
            ("LOG=/a\nLOG=$LOG/b\nLOG=${LOG}/c", "/a/b/c"),
            ("LOG=$LOG/b", "/environment/b"),
            ("LOG=$OTHER", "/other"),
            ("OTHER=/file\nLOG=$OTHER", "/file"),
            ("LOG=$A\nA=1\nA=2", "2"),
            ("LOG=$ $/$$A$\nA=1", "$ $/$1$"),
        ] {
            let environment = [("OTHER", "/other"), ("LOG", "/environment")];
            // Here `LOG` is a variable like any other one.
            let entries = parse(text).map_err(|error| format!("{error:?}"))?;
            let mut resolver = Resolver {
                names: Names {
                    paths: &[],
                    secrets: &[],
                },
                entries: &entries,
                environment: &|name| {
                    let mut found = environment.iter().filter(|(key, _)| *key == name);
                    found.next().map(|(_, value)| value.into())
                },
                done: BTreeMap::new(),
            };
            let value = resolver.variable("LOG", None)?.ok_or("no value")?;
            assert_eq!(value.text, path, "{text:?}");
        }
        Ok(())
    }

    #[test]
    fn only_what_the_program_uses_is_worked_out() -> TestResult {
        let text = "PROMPT=$NOT_HERE\nLOG=today.log";
        let variables = variables(text, &[])?;
        assert_eq!(variables.path("LOG")?, Path::new("today.log"), "{text}");
        assert!(message("PROMPT=$NOT_HERE\nLOG=$PROMPT").is_ok(), "used");
        Ok(())
    }

    #[test]
    fn a_value_that_cannot_be_used_is_refused_with_its_name() -> TestResult {
        for (text, expected) in [
            (
                "LOG=$MISSING/log",
                "LOG: no variable MISSING; single quotes keep a $",
            ),
            ("LOG=${A/log\nA=1", "LOG: a ${ has no }"),
            ("LOG=${}", &format!("LOG: {NAME_RULE}")),
            ("LOG=${A B}\nA=1", &format!("LOG: {NAME_RULE}")),
            ("LOG=${A\0B}", &format!("LOG: {NAME_RULE}")),
            ("LOG=$LOG", "LOG: no variable LOG; single quotes keep a $"),
        ] {
            assert_eq!(message(text)?, expected, "{text:?}");
        }
        let loops = message("LOG=$BACKUP\nBACKUP=$LOG")?;
        assert!(loops.contains("it uses itself"), "a loop: {loops}");
        Ok(())
    }

    #[test]
    fn a_line_that_is_no_entry_is_refused_with_its_number() -> TestResult {
        let not_closed = "the quote at the start of the value is not closed";
        for (line, reason) in [
            ("no equals sign", "expected NAME=value"),
            ("=value", NAME_RULE),
            ("TWO WORDS=value", NAME_RULE),
            ("NAME=\"value", not_closed),
            ("NAME=\"", not_closed),
            ("NAME='value", not_closed),
        ] {
            assert_eq!(
                message(&format!("# comment\nLOG=log\n{line}\n"))?,
                format!("line 3 of test.env: {reason}"),
                "{line:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_secret_is_part_of_no_path_and_no_message() -> TestResult {
        let secret = "MARKER";
        for text in [
            "LOG=$PASSCODE",
            "LOG=/tmp/${CALL_KEY}.log",
            "ALIAS=$PASSCODE\nLOG=$ALIAS",
            "MORSE_TOKEN=MARKER\nLOG=$MORSE_TOKEN",
            "morse_password=MARKER\nLOG=$morse_password",
            "LOG=$DOOR_SECRET",
        ] {
            let environment = [("PASSCODE", secret), ("CALL_KEY", secret)];
            let environment = [environment.as_slice(), &[("DOOR_SECRET", secret)]].concat();
            let variables = variables(text, &environment)?;
            let debug = format!("{variables:?}");
            assert!(!debug.contains(secret), "{text:?}: {debug}");
            for error in [variables.path("LOG").err(), variables.report().err()] {
                assert_eq!(
                    error.map(|error| error.to_string()).as_deref(),
                    Some("LOG: a path cannot have a secret in it"),
                    "{text:?}"
                );
            }
        }
        let variables = variables("PASSCODE=MARKER", &[])?;
        let error = variables
            .secret::<u16>("PASSCODE")
            .err()
            .ok_or("a number")?;
        assert_eq!(
            error.to_string(),
            "PASSCODE: invalid digit found in string",
            "the error of the type"
        );
        Ok(())
    }

    #[test]
    fn a_path_can_have_the_name_of_a_secret() -> TestResult {
        const NAMES: Names = Names {
            paths: &["HOST_KEY"],
            secrets: &[],
        };
        let entries = parse("HOST_KEY=/etc/host").map_err(|error| format!("{error:?}"))?;
        let variables = Variables::resolve(NAMES, &entries, &|_| None)?;
        assert_eq!(
            variables.path("HOST_KEY")?,
            Path::new("/etc/host"),
            "the program says that it is a path"
        );
        Ok(())
    }

    #[test]
    fn limits_are_kept_and_named() -> TestResult {
        let longest = "a".repeat(MAX_VALUE_BYTES);
        let half = "a".repeat(MAX_VALUE_BYTES / 2);
        let name = "A".repeat(MAX_NAME_BYTES);
        let chain = |length: usize| {
            let link = |index| format!("A{index}=$A{}\n", index + 1);
            let links: String = (1..length).map(link).collect();
            format!("LOG=$A1\n{links}A{length}=end")
        };
        for text in [
            format!("LOG={longest}"),
            format!("LOG='{longest}'"),
            format!("H={half}\nLOG=$H$H"),
            format!("{name}=x\nLOG=${name}"),
            "A=x\n".repeat(MAX_ENTRIES),
            chain(MAX_DEPTH - 1),
        ] {
            let _variables = variables(&text, &[])?;
        }
        for (text, limit) in [
            (format!("LOG={longest}a"), MAX_VALUE_BYTES),
            (format!("LOG='{longest}a'"), MAX_VALUE_BYTES),
            (format!("H={half}\nLOG=$H$H/"), MAX_VALUE_BYTES),
            (format!("{name}A=x"), MAX_NAME_BYTES),
            (format!("LOG=${name}A"), MAX_NAME_BYTES),
            (format!("LOG=${{{name}A}}"), MAX_NAME_BYTES),
            ("A=x\n".repeat(MAX_ENTRIES + 1), MAX_ENTRIES),
            (chain(MAX_DEPTH), MAX_DEPTH),
        ] {
            let message = message(&text)?;
            assert!(message.contains(&limit.to_string()), "{limit}: {message}");
            assert!(message.len() < 120, "a short message: {message}");
        }
        // Each value is worked out once, also if others use it twice.
        let twice = |index| format!("A{index}=$A{0}$A{0}\n", index + 1);
        let twice: String = (1..MAX_DEPTH - 1).map(twice).collect();
        let _variables = variables(&format!("LOG=$A1$A1\n{twice}A31=\n"), &[])?;
        let long = [("LOG", format!("{longest}a"))];
        let long = long.each_ref().map(|(name, value)| (*name, value.as_str()));
        let error = variables("", &long).err().map(|error| error.to_string());
        assert_eq!(error, Some(format!("LOG: {TOO_LONG}")), "environment");
        Ok(())
    }

    #[test]
    fn a_file_must_exist_if_it_is_named() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("station.env");
        let load = || Variables::load(NAMES, Some(&path));
        let missing = load();
        assert!(
            matches!(&missing, Err(VariableError::File { path: named, source })
                if named == &path && source.kind() == io::ErrorKind::NotFound),
            "{missing:?}"
        );
        std::fs::write(&path, "PASSCODE=7\n")?;
        assert_eq!(load()?.secret::<u8>("PASSCODE")?, 7, "a file");
        let limit = "#".repeat(MAX_FILE_BYTES);
        std::fs::write(&path, &limit)?;
        assert!(!load()?.is_set("PASSCODE"), "the longest file");
        for (content, reason) in [
            (format!("{limit}#").into_bytes(), "65536 bytes"),
            (vec![b'#', 0xFF], "UTF-8"),
        ] {
            std::fs::write(&path, content)?;
            let error = load().err().ok_or(reason)?.to_string();
            assert!(
                error.starts_with("cannot read ") && error.contains(reason),
                "{error}"
            );
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn text_that_is_no_unicode_is_refused() -> TestResult {
        use std::os::unix::ffi::OsStringExt as _;

        for text in ["", "LOG=$OTHER"] {
            let entries = parse(text).map_err(|error| format!("{error:?}"))?;
            let name = if text.is_empty() { "LOG" } else { "OTHER" };
            let result = Variables::resolve(NAMES, &entries, &|asked| {
                (asked == name).then(|| OsString::from_vec(vec![0xFF, b'x']))
            });
            assert_eq!(
                result.err().map(|error| error.to_string()),
                Some(format!(
                    "{name}: it is not valid Unicode in the environment"
                )),
                "{text:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_report_shows_paths_and_no_secret() -> TestResult {
        let directory = tempfile::tempdir()?;
        let log = directory.path().join("log");
        std::fs::write(&log, "")?;
        let text = format!("BACKUP='{}'\nPASSCODE=MARKER", log.display());
        let path = directory.path().display().to_string();
        let variables = variables(&text, &[("LOG", &path), ("CALL_KEY", "MARKER")])?;
        assert_eq!(
            variables.report()?,
            [
                format!("LOG: {path} [environment], not a file"),
                format!("BACKUP: {} [file], present", log.display()),
                "PASSCODE: set [file]".to_owned(),
                "CALL_KEY: set [environment]".to_owned(),
            ],
            "paths before secrets"
        );
        std::fs::remove_file(&log)?;
        let missing = variables.report()?.into_iter().nth(1);
        assert_eq!(
            missing,
            Some(format!("BACKUP: {} [file], missing", log.display())),
            "looked for each time"
        );
        Ok(())
    }

    proptest! {
        /// Whatever a secret looks like, a message about it is one of a few
        /// that do not depend on it.
        #[test]
        fn no_message_depends_on_a_secret(secret in "[ -~é]{0,40}") {
            let messages = [
                "line 1 of test.env: the quote at the start of the value is not closed",
                "PASSCODE: a ${ has no }",
                "PASSCODE: it uses a variable that does not exist; single quotes keep a $",
                "PASSCODE: a name has 1 to 256 ASCII letters, digits and underscores",
                "PASSCODE: invalid digit found in string",
                "set PASSCODE in the environment or in the .env file",
            ];
            let result = variables(&format!("PASSCODE={secret}"), &[])
                .and_then(|variables| variables.secret::<u16>("PASSCODE"));
            if let Err(error) = result {
                let message = error.to_string();
                prop_assert!(
                    messages.contains(&message.as_str())
                        || message == "PASSCODE: number too large to fit in target type",
                    "{message}"
                );
            }
        }
    }
}
