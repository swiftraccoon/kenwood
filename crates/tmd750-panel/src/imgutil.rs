//! The program `imgutil`, which copies snapshots between banks and files.
//!
//! A [`Command`] is one call of the program, an [`Info`] what it prints for
//! `info`.

use std::fmt;
use std::str::FromStr;

use crate::Error;
use crate::command_line::{Options, arguments};
use crate::value::{Fields, checked_text, hexadecimal, invalid, number, switch};

/// The path of the program.
pub const PROGRAM: &str = "/usr/bin/imgutil";

checked_text! {
    /// The path of an image file.
    pub struct ImageFile:
        "image file",
        "a path of one word that does not start with -",
        |path| {
            let separates = |character: char| character.is_whitespace() || character.is_control();
            !path.is_empty() && !path.starts_with('-') && !path.contains(separates)
        };
}

/// The two banks of an update, which are different.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UpdateBanks {
    source: u8,
    destination: u8,
}

impl UpdateBanks {
    /// Combines two banks.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidValue`] when both are the same.
    pub fn new(source: u8, destination: u8) -> Result<Self, Error> {
        if source == destination {
            let bank = destination.to_string();
            return Err(invalid("destination bank", &bank, "another bank"));
        }
        Ok(Self {
            source,
            destination,
        })
    }

    /// The source bank.
    #[must_use]
    pub const fn source(self) -> u8 {
        self.source
    }

    /// The destination bank.
    #[must_use]
    pub const fn destination(self) -> u8 {
        self.destination
    }
}

/// One call of the program.
///
/// `Display` writes the arguments. `FromStr` reads them, with or without the
/// program in front; a value can follow its option directly (`-b0`). It fails
/// with [`Error::UnknownCommand`] when the program has no such command or not
/// with these options, and with the errors of the values.
///
/// ```
/// use tmd750_panel::imgutil::{Command, ImageFile, PROGRAM};
///
/// let file = ImageFile::new("/tmp/bank0.img")?;
/// let command = Command::Save { bank: 0, file };
/// let line = format!("{PROGRAM} {command}");
/// assert_eq!(line, "/usr/bin/imgutil save -b 0 /tmp/bank0.img");
/// assert_eq!(line.parse::<Command>()?, command);
/// # Ok::<(), tmd750_panel::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Command {
    /// `save -b <bank> <file>` writes a bank to a file.
    Save {
        /// The bank.
        bank: u8,
        /// The file.
        file: ImageFile,
    },
    /// `restore -b <bank> <file>` writes a file to a bank.
    Restore {
        /// The bank.
        bank: u8,
        /// The file.
        file: ImageFile,
    },
    /// `setbank -b <bank>` selects a bank.
    SetBank {
        /// The bank.
        bank: u8,
    },
    /// `getbank` prints the selected bank.
    GetBank,
    /// `update -s <source> -d <destination> <file>` applies an update file.
    Update {
        /// The source and the destination.
        banks: UpdateBanks,
        /// The update file.
        file: ImageFile,
    },
    /// `erase -b <bank>` erases a bank.
    Erase {
        /// The bank.
        bank: u8,
    },
    /// `info -b <bank>` prints an [`Info`].
    Info {
        /// The bank.
        bank: u8,
    },
}

impl fmt::Display for Command {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Save { bank, file } => write!(formatter, "save -b {bank} {file}"),
            Self::Restore { bank, file } => write!(formatter, "restore -b {bank} {file}"),
            Self::SetBank { bank } => write!(formatter, "setbank -b {bank}"),
            Self::GetBank => formatter.write_str("getbank"),
            Self::Update { banks, file } => {
                let (source, destination) = (banks.source, banks.destination);
                write!(formatter, "update -s {source} -d {destination} {file}")
            }
            Self::Erase { bank } => write!(formatter, "erase -b {bank}"),
            Self::Info { bank } => write!(formatter, "info -b {bank}"),
        }
    }
}

impl FromStr for Command {
    type Err = Error;

    fn from_str(line: &str) -> Result<Self, Error> {
        let arguments = arguments(line, PROGRAM);
        let (name, arguments) = arguments.split_first().unwrap_or((&"", &[]));
        let mut split = Options::split(arguments, "b:d:s:")?;
        split.options.sort_unstable();
        let read_bank = |bank| number("bank", bank, 0..=u8::MAX);
        match (*name, split.options.as_slice(), split.others.as_slice()) {
            ("save", [('b', bank)], [file]) => Ok(Self::Save {
                bank: read_bank(bank)?,
                file: ImageFile::new(file)?,
            }),
            ("restore", [('b', bank)], [file]) => Ok(Self::Restore {
                bank: read_bank(bank)?,
                file: ImageFile::new(file)?,
            }),
            ("setbank", [('b', bank)], []) => Ok(Self::SetBank {
                bank: read_bank(bank)?,
            }),
            ("getbank", [], []) => Ok(Self::GetBank),
            ("update", [('d', destination), ('s', source)], [file]) => Ok(Self::Update {
                banks: UpdateBanks::new(read_bank(source)?, read_bank(destination)?)?,
                file: ImageFile::new(file)?,
            }),
            ("erase", [('b', bank)], []) => Ok(Self::Erase {
                bank: read_bank(bank)?,
            }),
            ("info", [('b', bank)], []) => Ok(Self::Info {
                bank: read_bank(bank)?,
            }),
            _ => Err(Error::UnknownCommand {
                command: line.to_owned(),
            }),
        }
    }
}

/// What `info` prints about a bank.
///
/// `Display` writes the lines as the program does and `FromStr` reads them.
///
/// ```
/// use tmd750_panel::imgutil::Info;
///
/// let text = "\
/// is_valid: 1
/// image_size: 1024KB
/// capacity: 2048KB
/// revision: 3
/// digest area: 0x1000(0x20)
/// ";
/// let info: Info = text.parse()?;
/// assert_eq!(info.capacity_kb, 2048);
/// assert_eq!(info.to_string(), text);
/// # Ok::<(), tmd750_panel::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Info {
    /// `is_valid`.
    pub is_valid: bool,
    /// `image_size` in KB.
    pub image_size_kb: u32,
    /// `capacity` in KB.
    pub capacity_kb: u32,
    /// `revision`.
    pub revision: u32,
    /// The start of the `digest area`.
    pub digest_start: u32,
    /// The size of the `digest area`.
    pub digest_size: u32,
}

impl fmt::Display for Info {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(formatter, "is_valid: {}", u8::from(self.is_valid))?;
        writeln!(formatter, "image_size: {}KB", self.image_size_kb)?;
        writeln!(formatter, "capacity: {}KB", self.capacity_kb)?;
        writeln!(formatter, "revision: {}", self.revision)?;
        let (start, size) = (self.digest_start, self.digest_size);
        writeln!(formatter, "digest area: {start:#x}({size:#x})")
    }
}

impl FromStr for Info {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        let fields = Fields::from_lines(text);
        let digest_area = fields.required("digest area")?;
        let (digest_start, digest_size) = digest_area
            .strip_suffix(')')
            .and_then(|area| area.split_once('('))
            .ok_or_else(|| invalid("digest area", digest_area, "start(size)"))?;
        Ok(Self {
            is_valid: switch("is_valid", fields.required("is_valid")?)?,
            image_size_kb: kilobytes("image_size", fields.required("image_size")?)?,
            capacity_kb: kilobytes("capacity", fields.required("capacity")?)?,
            revision: number("revision", fields.required("revision")?, 0..=u32::MAX)?,
            digest_start: hexadecimal("digest area", digest_start, 0..=u32::MAX)?,
            digest_size: hexadecimal("digest area", digest_size, 0..=u32::MAX)?,
        })
    }
}

fn kilobytes(field: &'static str, text: &str) -> Result<u32, Error> {
    let size = text
        .strip_suffix("KB")
        .ok_or_else(|| invalid(field, text, "a size in KB"))?;
    number(field, size, 0..=u32::MAX)
}

#[cfg(test)]
mod tests;
