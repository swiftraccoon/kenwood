//! The serial command server `ex5240-head`.
//!
//! `/usr/bin/ex5240-head` reads command lines from `/dev/ttySTM0`,
//! `/dev/ttyGS0` and `/dev/ttySTM4`. A [`Command`] is such a line and a
//! [`Reply`] a line of the answer. A [`Client`] holds a conversation: it says
//! which bytes to send and finds the [`Answer`] in the bytes that arrive.

use std::fmt;
use std::str::FromStr;

pub use client::{Answer, Client, ClientError, MAX_LINE_LENGTH, MAX_OTHER_LINES};

use crate::Error;
use crate::command_line::exactly;
use crate::value::{checked_text, hexadecimal, invalid, number, ranged_number, text_enum};

mod client;

text_enum! {
    /// The processor that a command is for.
    pub enum Cpu: "CPU" {
        /// The panel CPU.
        Panel = "p",
        /// The main CPU. Only the GPS commands take it.
        Main = "m",
    }
}

text_enum! {
    /// How many bits one memory access reads or writes.
    pub enum AccessWidth: "access width" {
        /// One byte.
        Bits8 = "8",
        /// Two bytes.
        Bits16 = "16",
        /// Four bytes.
        Bits32 = "32",
    }
}

impl AccessWidth {
    /// The width in bytes.
    #[must_use]
    pub const fn bytes(self) -> usize {
        match self {
            Self::Bits8 => 1,
            Self::Bits16 => 2,
            Self::Bits32 => 4,
        }
    }
}

ranged_number! {
    /// How many bytes `memd` reads.
    pub struct DumpSize(u32): "dump size", 1..=0x1_0000;
}

ranged_number! {
    /// How many values `memr` reads.
    pub struct ReadCount(u8): "read count", 1..=4;
}

ranged_number! {
    /// The number of a file on the SD card.
    pub struct SdFile(u8): "SD file number", 1..=10;
}

ranged_number! {
    /// The number of the data that `sdwrite` puts into a file.
    pub struct SdData(u8): "SD data number", 1..=10;
}

ranged_number! {
    /// The number of a path through the audio hardware.
    pub struct AudioRoute(u8): "audio route", 0..=6;
}

/// An address and the width of the memory access there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Location {
    address: u32,
    width: AccessWidth,
}

impl Location {
    /// Combines an address with an access width.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidValue`] when the address is not a multiple of
    /// the width.
    pub fn new(address: u32, width: AccessWidth) -> Result<Self, Error> {
        if usize::try_from(address).is_ok_and(|address| address.is_multiple_of(width.bytes())) {
            Ok(Self { address, width })
        } else {
            Err(invalid(
                "address",
                &format!("{address:#x}"),
                "a multiple of the access width",
            ))
        }
    }

    /// The address.
    #[must_use]
    pub const fn address(self) -> u32 {
        self.address
    }

    /// The access width.
    #[must_use]
    pub const fn width(self) -> AccessWidth {
        self.width
    }

    fn read(address: &str, width: &str) -> Result<Self, Error> {
        let address = hexadecimal("address", address, 0..=u32::MAX)?;
        Self::new(address, width.parse()?)
    }
}

/// Writes the address and the width as the memory commands take them.
impl fmt::Display for Location {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:x} {}", self.address, self.width)
    }
}

checked_text! {
    /// The last word of `gpsrcv` and `gpscmd`. The server requires it and does
    /// not use it.
    pub struct GpsArgument:
        "GPS argument",
        "one word without a comma",
        |text| !text.is_empty() && !text.contains(separates);
}

/// One command line.
///
/// `Display` writes the line without its line ending. `FromStr` reads a line
/// with or without one. White space or commas separate the words, upper and
/// lower case are the same in the name and the CPU, and a hexadecimal number
/// can start with `0x`.
///
/// Reading fails with [`Error::UnknownCommand`], [`Error::ArgumentCount`],
/// [`Error::OutOfRange`], and [`Error::InvalidValue`], also for the CPU `m` in
/// a command that is only for the panel.
///
/// ```
/// use tmd750_panel::head::{AccessWidth, Command, Location, ReadCount};
///
/// let command = Command::MemRead {
///     location: Location::new(0x1000, AccessWidth::Bits16)?,
///     count: ReadCount::new(4)?,
/// };
/// assert_eq!(command.to_string(), "memr p 1000 16 4");
/// assert_eq!("MEMR P,0x1000,16,4".parse::<Command>()?, command);
/// # Ok::<(), tmd750_panel::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `cpuping p` asks for the firmware version.
    Ping,
    /// `memd p <address> <width> <size>` reads memory; the size is
    /// hexadecimal.
    MemDump {
        /// Where the dump starts.
        location: Location,
        /// How many bytes to read.
        size: DumpSize,
    },
    /// `memr p <address> <width> <count>` reads a few values.
    MemRead {
        /// Where the first value is.
        location: Location,
        /// How many values to read.
        count: ReadCount,
    },
    /// `memw p <address> <width> <value>` writes one value; the value is
    /// hexadecimal.
    MemWrite {
        /// Where to write.
        location: Location,
        /// What to write.
        value: u32,
    },
    /// `sdmnt p` mounts the SD card.
    SdMount,
    /// `sdnmnt p` unmounts the SD card.
    SdUnmount,
    /// `sdread p <file>` reads a file of the SD card.
    SdRead {
        /// The file.
        file: SdFile,
    },
    /// `sdwrite p <file> <data>` writes a file of the SD card.
    SdWrite {
        /// The file.
        file: SdFile,
        /// What to write.
        data: SdData,
    },
    /// `gpsstart <cpu>`.
    GpsStart {
        /// The processor.
        cpu: Cpu,
    },
    /// `gpsrcv <cpu> <argument>`.
    GpsReceive {
        /// The processor.
        cpu: Cpu,
        /// The last word.
        argument: GpsArgument,
    },
    /// `gpsstop <cpu>`.
    GpsStop {
        /// The processor.
        cpu: Cpu,
    },
    /// `gpscmd <cpu> <argument>`.
    GpsCommand {
        /// The processor.
        cpu: Cpu,
        /// The last word.
        argument: GpsArgument,
    },
    /// `audio p <route> <volume>` selects an audio path and its volume.
    Audio {
        /// The audio path.
        route: AudioRoute,
        /// The volume.
        volume: u8,
    },
    /// `exit` ends the server, which does not reply.
    Exit,
}

impl Command {
    /// The first word of the line, which the replies repeat.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Ping => "cpuping",
            Self::MemDump { .. } => "memd",
            Self::MemRead { .. } => "memr",
            Self::MemWrite { .. } => "memw",
            Self::SdMount => "sdmnt",
            Self::SdUnmount => "sdnmnt",
            Self::SdRead { .. } => "sdread",
            Self::SdWrite { .. } => "sdwrite",
            Self::GpsStart { .. } => "gpsstart",
            Self::GpsReceive { .. } => "gpsrcv",
            Self::GpsStop { .. } => "gpsstop",
            Self::GpsCommand { .. } => "gpscmd",
            Self::Audio { .. } => "audio",
            Self::Exit => "exit",
        }
    }

    /// The processor of a GPS command, `None` for any other command.
    #[must_use]
    pub const fn gps_cpu(&self) -> Option<Cpu> {
        match self {
            Self::GpsStart { cpu }
            | Self::GpsReceive { cpu, .. }
            | Self::GpsStop { cpu }
            | Self::GpsCommand { cpu, .. } => Some(*cpu),
            _ => None,
        }
    }
}

impl fmt::Display for Command {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.name();
        match self {
            Self::Ping | Self::SdMount | Self::SdUnmount => write!(formatter, "{name} p"),
            Self::MemDump { location, size } => {
                write!(formatter, "{name} p {location} {:x}", size.get())
            }
            Self::MemRead { location, count } => {
                write!(formatter, "{name} p {location} {count}")
            }
            Self::MemWrite { location, value } => {
                write!(formatter, "{name} p {location} {value:x}")
            }
            Self::SdRead { file } => write!(formatter, "{name} p {file}"),
            Self::SdWrite { file, data } => write!(formatter, "{name} p {file} {data}"),
            Self::GpsStart { cpu } | Self::GpsStop { cpu } => write!(formatter, "{name} {cpu}"),
            Self::GpsReceive { cpu, argument } | Self::GpsCommand { cpu, argument } => {
                write!(formatter, "{name} {cpu} {argument}")
            }
            Self::Audio { route, volume } => write!(formatter, "{name} p {route} {volume}"),
            Self::Exit => formatter.write_str(name),
        }
    }
}

impl FromStr for Command {
    type Err = Error;

    fn from_str(line: &str) -> Result<Self, Error> {
        let mut words = line.split(separates).filter(|word| !word.is_empty());
        let name = words.next().unwrap_or_default();
        let arguments: Vec<&str> = words.collect();
        match name.to_ascii_lowercase().as_str() {
            "cpuping" => {
                let [] = for_panel("cpuping", &arguments)?;
                Ok(Self::Ping)
            }
            "memd" => {
                let [address, width, size] = for_panel("memd", &arguments)?;
                Ok(Self::MemDump {
                    location: Location::read(address, width)?,
                    size: DumpSize(hexadecimal("dump size", size, DumpSize::RANGE)?),
                })
            }
            "memr" => {
                let [address, width, count] = for_panel("memr", &arguments)?;
                Ok(Self::MemRead {
                    location: Location::read(address, width)?,
                    count: ReadCount(hexadecimal("read count", count, ReadCount::RANGE)?),
                })
            }
            "memw" => {
                let [address, width, value] = for_panel("memw", &arguments)?;
                Ok(Self::MemWrite {
                    location: Location::read(address, width)?,
                    value: hexadecimal("value", value, 0..=u32::MAX)?,
                })
            }
            "sdmnt" => {
                let [] = for_panel("sdmnt", &arguments)?;
                Ok(Self::SdMount)
            }
            "sdnmnt" => {
                let [] = for_panel("sdnmnt", &arguments)?;
                Ok(Self::SdUnmount)
            }
            "sdread" => {
                let [file] = for_panel("sdread", &arguments)?;
                Ok(Self::SdRead {
                    file: file.parse()?,
                })
            }
            "sdwrite" => {
                let [file, data] = for_panel("sdwrite", &arguments)?;
                Ok(Self::SdWrite {
                    file: file.parse()?,
                    data: data.parse()?,
                })
            }
            "gpsstart" => {
                let [cpu] = exactly("gpsstart", &arguments)?;
                Ok(Self::GpsStart {
                    cpu: read_cpu(cpu)?,
                })
            }
            "gpsrcv" => {
                let [cpu, argument] = exactly("gpsrcv", &arguments)?;
                Ok(Self::GpsReceive {
                    cpu: read_cpu(cpu)?,
                    argument: GpsArgument::new(argument)?,
                })
            }
            "gpsstop" => {
                let [cpu] = exactly("gpsstop", &arguments)?;
                Ok(Self::GpsStop {
                    cpu: read_cpu(cpu)?,
                })
            }
            "gpscmd" => {
                let [cpu, argument] = exactly("gpscmd", &arguments)?;
                Ok(Self::GpsCommand {
                    cpu: read_cpu(cpu)?,
                    argument: GpsArgument::new(argument)?,
                })
            }
            "audio" => {
                let [route, volume] = for_panel("audio", &arguments)?;
                Ok(Self::Audio {
                    route: route.parse()?,
                    volume: number("audio volume", volume, 0..=u8::MAX)?,
                })
            }
            "exit" => {
                let [] = exactly("exit", &arguments)?;
                Ok(Self::Exit)
            }
            _ => Err(Error::UnknownCommand {
                command: name.to_owned(),
            }),
        }
    }
}

/// One reply line.
///
/// `From<&str>` reads a line with or without its line ending; `Display` writes
/// it without one. Any text is a reply: a line of no known form is
/// [`Self::Other`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// `<command>_r OK,P` or `<command>_r OK,P,<data>`: the command is done.
    Done {
        /// The name of the command.
        command: String,
        /// What follows the CPU.
        data: Option<String>,
    },
    /// `<command>_c OK,P,<data>`: a part of a memory dump, before the last one.
    Part {
        /// The name of the command.
        command: String,
        /// What follows the CPU.
        data: String,
    },
    /// `<command>_r NG,<reason>`: the server refuses the command.
    Refused {
        /// The name of the command.
        command: String,
        /// What follows `NG`.
        reason: String,
    },
    /// `<cpu>,OK`: a GPS command is done.
    GpsDone {
        /// The processor.
        cpu: Cpu,
    },
    /// Any other line.
    Other {
        /// The line without white space around it.
        line: String,
    },
}

impl Reply {
    /// The line with which the server reports that `command` is done. A GPS
    /// command has no data.
    ///
    /// ```
    /// use tmd750_panel::head::{Command, Reply};
    ///
    /// let reply = Reply::done(&Command::Ping, Some("V1.02.000".to_owned()));
    /// assert_eq!(reply.to_string(), "cpuping_r OK,P,V1.02.000");
    /// ```
    #[must_use]
    pub fn done(command: &Command, data: Option<String>) -> Self {
        command.gps_cpu().map_or_else(
            || Self::Done {
                command: command.name().to_owned(),
                data,
            },
            |cpu| Self::GpsDone { cpu },
        )
    }
}

impl fmt::Display for Reply {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Done {
                command,
                data: Some(data),
            } => write!(formatter, "{command}_r OK,P,{data}"),
            Self::Done {
                command,
                data: None,
            } => write!(formatter, "{command}_r OK,P"),
            Self::Part { command, data } => write!(formatter, "{command}_c OK,P,{data}"),
            Self::Refused { command, reason } => write!(formatter, "{command}_r NG,{reason}"),
            Self::GpsDone { cpu } => write!(formatter, "{cpu},OK"),
            Self::Other { line } => formatter.write_str(line),
        }
    }
}

impl From<&str> for Reply {
    fn from(line: &str) -> Self {
        let line = line.trim();
        read_gps_done(line)
            .or_else(|| read_reply(line))
            .unwrap_or_else(|| Self::Other {
                line: line.to_owned(),
            })
    }
}

/// Values that `memd` or `memr` has read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memory {
    /// The address of the first value.
    pub address: u32,
    /// The values, each of the access width of the command.
    pub values: Vec<u32>,
}

impl Memory {
    /// The data of a reply line: the address with eight and every value with
    /// all its hexadecimal digits, separated by commas.
    ///
    /// ```
    /// use tmd750_panel::head::{AccessWidth, Memory};
    ///
    /// let memory = Memory { address: 0x1000, values: vec![1, 0xAB] };
    /// let data = memory.to_data(AccessWidth::Bits16);
    /// assert_eq!(data, "00001000,0001,00ab");
    /// assert_eq!(Memory::from_data(&data), Some(memory));
    /// ```
    #[must_use]
    pub fn to_data(&self, width: AccessWidth) -> String {
        let digits = 2 * width.bytes();
        let values = self
            .values
            .iter()
            .map(|value| format!(",{value:0digits$x}"));
        std::iter::once(format!("{:08x}", self.address))
            .chain(values)
            .collect()
    }

    /// Reads the data of a reply line, `None` when it is not an address
    /// followed by any number of values.
    #[must_use]
    pub fn from_data(data: &str) -> Option<Self> {
        let mut numbers = data
            .split(',')
            .map(|number| hexadecimal("memory value", number.trim(), 0..=u32::MAX));
        let address = numbers.next()?.ok()?;
        let values = numbers.collect::<Result<_, _>>().ok()?;
        Some(Self { address, values })
    }
}

/// Whether a character separates the words of a command.
const fn separates(character: char) -> bool {
    character.is_whitespace() || character == ','
}

fn read_cpu(text: &str) -> Result<Cpu, Error> {
    text.to_ascii_lowercase().parse()
}

/// The arguments after the CPU of a command that is only for the panel.
fn for_panel<'a, const N: usize>(
    command: &'static str,
    arguments: &[&'a str],
) -> Result<[&'a str; N], Error> {
    let count = Error::ArgumentCount {
        command,
        expected: N + 1,
        actual: arguments.len(),
    };
    let Some((cpu, rest)) = arguments.split_first() else {
        return Err(count);
    };
    let rest = rest.try_into().map_err(|_error| count)?;
    match read_cpu(cpu)? {
        Cpu::Panel => Ok(rest),
        Cpu::Main => Err(invalid("CPU", cpu, "p, the only one for this command")),
    }
}

/// Reads `<cpu>,OK`.
fn read_gps_done(line: &str) -> Option<Reply> {
    let cpu = read_cpu(line.strip_suffix(",OK")?).ok()?;
    Some(Reply::GpsDone { cpu })
}

/// Reads `<command>_r <status>` and `<command>_c <status>`.
fn read_reply(line: &str) -> Option<Reply> {
    let (word, rest) = line.split_once(' ')?;
    let (command, is_part) = match word.strip_suffix("_c") {
        Some(command) => (command, true),
        None => (word.strip_suffix("_r")?, false),
    };
    let command = command.to_owned();
    let (status, rest) = split_first_field(rest);
    match status {
        "NG" => Some(Reply::Refused {
            command,
            reason: rest.unwrap_or_default().to_owned(),
        }),
        "OK" => {
            let (cpu, data) = rest.map_or(("P", None), split_first_field);
            let data = data.map(str::to_owned);
            if !cpu.eq_ignore_ascii_case(Cpu::Panel.as_str()) {
                None
            } else if is_part {
                let data = data.unwrap_or_default();
                Some(Reply::Part { command, data })
            } else {
                Some(Reply::Done { command, data })
            }
        }
        _ => None,
    }
}

/// Splits a text at its first comma.
fn split_first_field(text: &str) -> (&str, Option<&str>) {
    text.split_once(',')
        .map_or((text, None), |(first, rest)| (first, Some(rest)))
}

#[cfg(test)]
mod tests;
