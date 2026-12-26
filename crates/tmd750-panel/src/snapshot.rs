//! The `QuickBoot` snapshots of the system.
//!
//! The script [`SCRIPT`] loads the kernel module [`MODULE`], whose device is
//! `/dev/falcon`, and controls it through the files in [`DRIVER`] and through
//! `/sys/power/state`. It reads the script [`HOOKS`] if there is one. A
//! [`Command`] is one call of the script, a [`Status`] the state of the
//! driver.
//!
//! The files in [`DRIVER`]:
//!
//! - `boot_status`, `load_status`, `loaded`, `idleload`, `revision` and, not
//!   always there, `learning` are the [`Status`].
//! - `learning_amount` and `learning_revision` have two more values.
//! - A write to `snap`, `wait` or `invalidate` starts an action.

use std::fmt;
use std::str::FromStr;

use crate::Error;
use crate::command_line::{Options, arguments, exactly};
use crate::value::{Fields, invalid, number, switch, text_enum};

/// The path of the script.
pub const SCRIPT: &str = "/home/root/snap.sh";
/// The path of the optional script with the hooks of the platform.
pub const HOOKS: &str = "/home/root/snap_platform";
/// The path of the kernel module.
pub const MODULE: &str = "/home/root/falcon.ko";
/// The directory with the files of the driver.
pub const DRIVER: &str = "/proc/falcon";

/// A place for a snapshot.
///
/// The text is the number of the bank, with an `h` after it for a hibernation
/// bank.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bank {
    /// A bank of `QuickBoot`.
    QuickBoot(u8),
    /// A bank of the hibernation.
    Hibernation(u8),
}

impl fmt::Display for Bank {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QuickBoot(bank) => write!(formatter, "{bank}"),
            Self::Hibernation(bank) => write!(formatter, "{bank}h"),
        }
    }
}

impl FromStr for Bank {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        text.strip_suffix(['h', 'H']).map_or_else(
            || number("bank", text, 0..=u8::MAX).map(Self::QuickBoot),
            |bank| number("bank", bank, 0..=u8::MAX).map(Self::Hibernation),
        )
    }
}

/// What the script does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// `-b <bank>` or no option: saves a snapshot.
    Save {
        /// Where to save it, `None` for a call without `-b`.
        bank: Option<Bank>,
    },
    /// `-i <0|1>`: turns `idleload` off or on.
    SetIdleLoad(bool),
    /// `-l <0|1>`: turns `learning` off or on.
    SetLearning(bool),
    /// `-i <0|1> -l <0|1>`: turns both off or on.
    SetIdleLoadAndLearning {
        /// Whether `idleload` is on.
        idle_load: bool,
        /// Whether `learning` is on.
        learning: bool,
    },
    /// `-s`: prints the [`Status`].
    ShowStatus,
    /// `-h`: prints the options.
    Help,
}

/// One call of the script.
///
/// `Display` writes the arguments. `FromStr` reads them, with or without the
/// script in front, as `getopts` does: options can share a hyphen (`-nv`) and a
/// value can follow its option directly (`-b0`). Of options for several
/// actions `-h` counts before `-s`, `-s` before `-i` and `-l`, and those before
/// `-b`.
///
/// ```
/// use tmd750_panel::snapshot::{Action, Bank, Command, SCRIPT};
///
/// let command = Command {
///     action: Action::Save { bank: Some(Bank::Hibernation(1)) },
///     no_wait: true,
///     verbose: false,
/// };
/// let line = format!("{SCRIPT} {command}");
/// assert_eq!(line, "/home/root/snap.sh -b 1h -n");
/// assert_eq!(line.parse::<Command>()?, command);
/// # Ok::<(), tmd750_panel::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Command {
    /// What the script does.
    pub action: Action,
    /// `-n`: the script does not wait for `qb_resume`.
    pub no_wait: bool,
    /// `-v`: the script prints more.
    pub verbose: bool,
}

/// The call without `-n` and `-v`.
impl From<Action> for Command {
    fn from(action: Action) -> Self {
        Self {
            action,
            no_wait: false,
            verbose: false,
        }
    }
}

impl fmt::Display for Command {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let action = match self.action {
            Action::Save { bank: None } => None,
            Action::Save { bank: Some(bank) } => Some(format!("-b {bank}")),
            Action::SetIdleLoad(on) => Some(format!("-i {}", u8::from(on))),
            Action::SetLearning(on) => Some(format!("-l {}", u8::from(on))),
            Action::SetIdleLoadAndLearning {
                idle_load,
                learning,
            } => Some(format!(
                "-i {} -l {}",
                u8::from(idle_load),
                u8::from(learning)
            )),
            Action::ShowStatus => Some("-s".to_owned()),
            Action::Help => Some("-h".to_owned()),
        };
        let words: Vec<String> = action
            .into_iter()
            .chain(self.no_wait.then(|| "-n".to_owned()))
            .chain(self.verbose.then(|| "-v".to_owned()))
            .collect();
        formatter.write_str(&words.join(" "))
    }
}

impl FromStr for Command {
    type Err = Error;

    fn from_str(line: &str) -> Result<Self, Error> {
        let options = Options::split(&arguments(line, SCRIPT), "b:hi:l:nsv")?;
        let [] = exactly("snap.sh", &options.others)?;
        let has = |letter| options.find(letter).is_some();
        let set = |letter, field| {
            let on = options.find(letter);
            on.map(|on| switch(field, on)).transpose()
        };
        let bank = options.find('b').map(str::parse).transpose()?;
        let action = match (set('i', "idleload")?, set('l', "learning")?) {
            _ if has('h') => Action::Help,
            _ if has('s') => Action::ShowStatus,
            (Some(idle_load), Some(learning)) => Action::SetIdleLoadAndLearning {
                idle_load,
                learning,
            },
            (Some(on), None) => Action::SetIdleLoad(on),
            (None, Some(on)) => Action::SetLearning(on),
            (None, None) => Action::Save { bank },
        };
        Ok(Self {
            action,
            no_wait: has('n'),
            verbose: has('v'),
        })
    }
}

text_enum! {
    /// The value of `boot_status`. The names are those of the driver; when it
    /// reports which one is unverified.
    pub enum BootStatus: "boot_status" {
        /// Normal.
        Normal = "normal",
        /// Load error.
        LoadError = "lerror",
        /// Error.
        Error = "error",
        /// Boot.
        Boot = "boot",
        /// Cancelled.
        Cancel = "cancel",
    }
}

text_enum! {
    /// The value of `load_status`: how far the loading of the snapshot is.
    pub enum LoadStatus: "load_status" {
        /// The driver loads the snapshot.
        Loading = "loading",
        /// The snapshot is loaded.
        Finished = "finished",
        /// Neither of the two.
        Unknown = "unknown",
    }
}

/// What the driver reports.
///
/// `FromStr` reads what `snap.sh -s` prints: lines of the form `name : value`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Status {
    /// `boot_status`.
    pub boot: BootStatus,
    /// `load_status`.
    pub load: LoadStatus,
    /// `loaded`: how much of the snapshot is loaded. The unit is unverified.
    pub loaded: u32,
    /// `idleload`.
    pub idle_load: bool,
    /// `revision`.
    pub revision: u32,
    /// `learning`, `None` when the driver has no such file.
    pub learning: Option<bool>,
}

impl Status {
    /// Takes the names and the contents of files in [`DRIVER`]. White space
    /// around a content and files of other names do not matter.
    ///
    /// ```
    /// use tmd750_panel::snapshot::Status;
    ///
    /// let status = Status::from_files([
    ///     ("boot_status", "boot\n"),
    ///     ("load_status", "finished\n"),
    ///     ("loaded", "24105\n"),
    ///     ("idleload", "enable\n"),
    ///     ("revision", "0\n"),
    /// ])?;
    /// assert_eq!(status.loaded, 24_105);
    /// assert_eq!(status.learning, None);
    /// # Ok::<(), tmd750_panel::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`Error::Missing`] when a file other than `learning` is not
    /// there, and [`Error::InvalidValue`] or [`Error::OutOfRange`] when a
    /// content is not a value of the driver.
    pub fn from_files<'a>(
        files: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<Self, Error> {
        let files: Fields<'_> = files.into_iter().collect();
        Ok(Self {
            boot: files.required("boot_status")?.parse()?,
            load: files.required("load_status")?.parse()?,
            loaded: number("loaded", files.required("loaded")?, 0..=u32::MAX)?,
            idle_load: setting("idleload", files.required("idleload")?)?,
            revision: number("revision", files.required("revision")?, 0..=u32::MAX)?,
            learning: files
                .get("learning")
                .map(|content| setting("learning", content))
                .transpose()?,
        })
    }
}

impl FromStr for Status {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        Self::from_files(text.lines().filter_map(|line| line.split_once(':')))
    }
}

/// Reads a setting as the driver writes it.
fn setting(field: &'static str, content: &str) -> Result<bool, Error> {
    match content {
        "disable" => Ok(false),
        "enable" => Ok(true),
        _ => Err(invalid(field, content, "enable or disable")),
    }
}

#[cfg(test)]
mod tests;
