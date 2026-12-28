//! The host files of the memory card: the addresses of reflectors and
//! repeaters.

use std::collections::BTreeMap;
use std::fmt;
use std::net::Ipv4Addr;

use checked_newtype::checked_text_traits;

use crate::types::DstarCallsign;

use self::sealed::{Cells, Key, Line};

/// The name of a reflector in a host file: `REF`, `DCS` or `XRF` and three
/// digits.
///
/// ```
/// use kenwood_tmd750::file::ReflectorName;
///
/// let name: ReflectorName = "REF001".parse()?;
/// assert_eq!(name.to_string(), "REF001");
/// assert!("XLX001".parse::<ReflectorName>().is_err());
/// # Ok::<(), kenwood_tmd750::file::HostFileError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReflectorName([u8; 6]);

checked_text_traits!(ReflectorName, HostFileError);

impl ReflectorName {
    /// Check a name.
    ///
    /// # Errors
    ///
    /// Returns [`HostFileError::Reflector`] for any other name. The radio skips it.
    pub fn new(text: &str) -> Result<Self, HostFileError> {
        <[u8; 6]>::try_from(text.as_bytes())
            .ok()
            .filter(|name| {
                let (network, number) = name.split_at(3);
                matches!(network, b"REF" | b"DCS" | b"XRF") && number.iter().all(u8::is_ascii_digit)
            })
            .map(Self)
            .ok_or_else(|| HostFileError::Reflector {
                text: text.to_owned(),
            })
    }

    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        str::from_utf8(&self.0).unwrap_or_default()
    }
}

/// The address in a host file: an IPv4 address or the name of a host.
///
/// ```
/// use kenwood_tmd750::file::HostAddress;
///
/// let address: HostAddress = "192.0.2.1".parse()?;
/// assert_eq!(address.ip(), Some([192, 0, 2, 1].into()));
///
/// let address: HostAddress = "Host.Example.org".parse()?;
/// assert_eq!(address.as_str(), "host.example.org");
/// # Ok::<(), kenwood_tmd750::file::HostFileError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostAddress(String);

checked_text_traits!(HostAddress, HostFileError);

impl HostAddress {
    /// The greatest number of characters.
    pub const MAX_LEN: usize = 119;

    /// Check an address.
    ///
    /// The name of a host has parts of 1 to 63 letters, digits and hyphens with
    /// dots between them. No part begins or ends with a hyphen, and the last one is
    /// no number. Letters become lower case.
    ///
    /// # Errors
    ///
    /// Returns [`HostFileError::Address`] for any other text and for a longer name.
    /// The radio takes no IPv6 address, no port, no underscore and no dot at the
    /// end.
    pub fn new(text: &str) -> Result<Self, HostFileError> {
        if text.parse::<Ipv4Addr>().is_ok() || is_host_name(text) {
            Ok(Self(text.to_ascii_lowercase()))
        } else {
            Err(HostFileError::Address {
                text: text.to_owned(),
            })
        }
    }

    /// The address as it is in the file.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The IPv4 address, or `None` for the name of a host.
    #[must_use]
    pub fn ip(&self) -> Option<Ipv4Addr> {
        self.0.parse().ok()
    }
}

impl From<Ipv4Addr> for HostAddress {
    fn from(address: Ipv4Addr) -> Self {
        Self(address.to_string())
    }
}

/// Whether [`HostAddress::new`] takes `text` as the name of a host.
fn is_host_name(text: &str) -> bool {
    let is_part = |part: &str| {
        (1..=63).contains(&part.len())
            && !part.starts_with('-')
            && !part.ends_with('-')
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    let last = text.rsplit('.').next().unwrap_or(text);
    text.len() <= HostAddress::MAX_LEN
        && text.split('.').all(is_part)
        && !last.bytes().all(|byte| byte.is_ascii_digit())
}

/// The addresses of reflectors, for Menu 664 (Reflector Hosts).
///
/// ```
/// use kenwood_tmd750::file::ReflectorHosts;
///
/// let file = b"# My reflectors\nREF001,192.0.2.1\nXLX004\t192.0.2.4\n";
/// let (mut hosts, skipped) = ReflectorHosts::read(file);
/// for line in &skipped {
///     // line 2: the radio needs the name, one tab, the address and the end of the line
///     // line 3: it begins with no name that the radio takes
///     println!("{line}");
/// }
/// assert_eq!(skipped.len(), 2);
///
/// hosts.set("DCS002".parse()?, "host.example.org".parse()?);
/// let file = hosts.to_bytes()?;
/// assert_eq!(file, b"DCS002\thost.example.org\nREF001\t192.0.2.1\n");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// [`HostFile`] says where the file belongs and what its lines look like.
pub type ReflectorHosts = HostFile<ReflectorName>;

/// The addresses of repeaters, for Menu 681 (Repeater Hosts) and the Repeater
/// Monitor.
///
/// The radio takes the callsign of the repeater up to its first space, and the
/// first line that has this text anywhere in it. One line is therefore enough
/// for all modules of a repeater, unless its callsign has seven characters:
/// then the letter of the module follows without a space, and each module needs
/// a line.
///
/// ```
/// use kenwood_tmd750::file::RepeaterHosts;
/// use kenwood_tmd750::types::DstarCallsign;
///
/// let module_b = DstarCallsign::with_module("W1AW", 'B')?;
/// let module_c = DstarCallsign::with_module("W1AW", 'C')?;
///
/// let mut hosts = RepeaterHosts::new();
/// hosts.set(module_b, "192.0.2.1".parse()?)?;
/// assert_eq!(hosts.get(module_c), hosts.get(module_b));
/// assert_eq!(hosts.to_bytes()?, b"W1AW\t192.0.2.1\n");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub type RepeaterHosts = HostFile<DstarCallsign>;

/// What a line of a [`HostFile`] begins with: a [`ReflectorName`], or the
/// [`DstarCallsign`] of a repeater.
///
/// The trait is sealed.
pub trait HostKey: Key {}

impl<T: Key> HostKey for T {}

/// A host file of the memory card: [`ReflectorHosts`] or [`RepeaterHosts`].
///
/// The radio takes these addresses from the internet, or from a file when the
/// menu says `SD Card`: Menu 664 (Reflector Hosts) for [`ReflectorHosts`], Menu
/// 681 (Repeater Hosts) for [`RepeaterHosts`]. The files are in the folder
/// `KENWOOD/TM-D750/DV_HOST` of the card and their names end in `.txt`.
///
/// # Format
///
/// Each line has a name, a tab and an address. Empty lines and those that begin
/// with `#` say nothing. The radio skips every other line that has not this
/// form, and does not say so:
///
/// | | [`ReflectorHosts`] | [`RepeaterHosts`] |
/// |---|---|---|
/// | name | a [`ReflectorName`] without a space before it | a callsign, as said there |
/// | between name and address | tabs or spaces | one tab or one comma |
/// | address | a [`HostAddress`] | a [`HostAddress`] of up to 49 characters |
/// | behind the address | nothing, or a space and any text | nothing |
/// | length of a line | up to 126 bytes | up to 498 bytes |
/// | last line | can lack its line feed | needs its line feed |
/// | text | UTF-8 without a byte-order mark | UTF-8 |
///
/// The radio reads the first 61,440 bytes of a file. It uses every line of a
/// file that [`Self::to_bytes`] wrote.
///
/// The manual allows a tab, a space or a comma in both files. Firmware 1.02 and
/// 1.03 take no space in a file with repeaters, and 1.03 takes no comma in one
/// with reflectors.
///
/// The rules were tried with the firmware of the operation panel, 1.02 and
/// 1.03, running in an emulator. No such file was used in a radio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostFile<N> {
    hosts: BTreeMap<N, HostAddress>,
}

impl<N> Default for HostFile<N> {
    fn default() -> Self {
        Self {
            hosts: BTreeMap::new(),
        }
    }
}

impl<N: HostKey> HostFile<N> {
    /// The greatest size of a file in bytes. The radio does not read what follows.
    pub const MAX_SIZE: usize = 61_440;

    /// A file without a host.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Read a file, and name the lines that the radio skips.
    ///
    /// Every line with a name and an address that the radio takes is in the result,
    /// also when the radio skips it for another [`SkipReason`]. Writing the file
    /// mends such a line. When a name comes twice, the first line counts.
    #[must_use]
    pub fn read(file: &[u8]) -> (Self, Vec<SkippedLine>) {
        let utf16 = match file {
            [0xFF, 0xFE, text @ ..] => Some(String::from_utf16le_lossy(text)),
            [0xFE, 0xFF, text @ ..] => Some(String::from_utf16be_lossy(text)),
            _ => None,
        };
        let file = utf16.as_ref().map_or(file, |text| text.as_bytes());

        let mut hosts = Self::new();
        let mut skipped = Vec::new();
        let mut above: Vec<Line<N>> = Vec::new();
        let mut end = 0;
        for (number, bytes) in (1..).zip(file.split_inclusive(|&byte| byte == b'\n')) {
            end += bytes.len();
            let line = String::from_utf8_lossy(bytes);
            let text = line.trim_start_matches('\u{FEFF}');
            let is_marked = text.len() < line.len();
            let mut name = None;
            if !text.starts_with('#') && !text.trim().is_empty() {
                let cells = N::split(text);
                let reason = match (N::read(cells.name), HostAddress::new(cells.address)) {
                    (None, _) => Some(SkipReason::Name),
                    (Some(key), Ok(address)) if N::takes(&address) => {
                        name = Some(key);
                        let _first = hosts.hosts.entry(key).or_insert(address);
                        if utf16.is_some() || is_marked && !N::TAKES_MARK {
                            Some(SkipReason::Encoding)
                        } else if end > Self::MAX_SIZE {
                            Some(SkipReason::BeyondLimit)
                        } else if let Some(line) = above.iter().find(|line| key.is_in(line)) {
                            Some(SkipReason::Repeated { line: line.number })
                        } else if !cells.is_formed || bytes.len() > N::MAX_LINE {
                            Some(SkipReason::Form)
                        } else {
                            None
                        }
                    }
                    (Some(_), _) => Some(SkipReason::Address),
                };
                skipped.extend(reason.map(|reason| SkippedLine {
                    number,
                    text: text.trim().to_owned(),
                    reason,
                }));
            }
            // Behind a byte-order mark, the radio does not see that a line is a comment.
            if !line.starts_with('#') && end <= Self::MAX_SIZE {
                above.push(Line {
                    number,
                    text: line.into_owned(),
                    name,
                });
            }
        }
        (hosts, skipped)
    }

    /// The number of hosts.
    #[must_use]
    pub fn len(&self) -> usize {
        self.hosts.len()
    }

    /// Whether the file has no host.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty()
    }

    /// The names with their addresses, in the order of the names.
    pub fn iter(&self) -> impl Iterator<Item = (N, &HostAddress)> {
        self.hosts.iter().map(|(name, address)| (*name, address))
    }

    /// The address of a host.
    #[must_use]
    pub fn get(&self, name: N) -> Option<&HostAddress> {
        self.hosts.get(&name.in_file()?)
    }

    /// Take a host out, and return its address.
    pub fn remove(&mut self, name: N) -> Option<HostAddress> {
        self.hosts.remove(&name.in_file()?)
    }

    /// The file with these hosts. It has no comments.
    ///
    /// A callsign that is part of another one comes first, because the radio takes
    /// the first line that has it.
    ///
    /// # Errors
    ///
    /// Returns [`HostFileError::FileTooLong`] when the file would be longer than
    /// [`Self::MAX_SIZE`].
    pub fn to_bytes(&self) -> Result<Vec<u8>, HostFileError> {
        let mut hosts: Vec<(&str, &str)> = self
            .hosts
            .iter()
            .map(|(name, address)| (name.as_ref(), address.as_str()))
            .collect();
        hosts.sort_by_key(|(name, _)| name.len());

        let mut file = String::new();
        for (name, address) in hosts {
            file.extend([name, "\t", address, "\n"]);
        }
        if file.len() > Self::MAX_SIZE {
            return Err(HostFileError::FileTooLong { size: file.len() });
        }
        Ok(file.into_bytes())
    }
}

impl ReflectorHosts {
    /// Give a reflector an address, in place of the one that it has.
    pub fn set(&mut self, name: ReflectorName, address: HostAddress) {
        let _old = self.hosts.insert(name, address);
    }
}

impl RepeaterHosts {
    /// Give a repeater an address, in place of the one that it has.
    ///
    /// # Errors
    ///
    /// Returns [`HostFileError::Callsign`] for a callsign that begins with a space
    /// or has no letter up to its first space, and
    /// [`HostFileError::AddressTooLong`] for an address of more than 49 characters.
    pub fn set(
        &mut self,
        repeater: DstarCallsign,
        address: HostAddress,
    ) -> Result<(), HostFileError> {
        let Some(name) = repeater.in_file() else {
            return Err(HostFileError::Callsign { callsign: repeater });
        };
        if !DstarCallsign::takes(&address) {
            return Err(HostFileError::AddressTooLong { address });
        }
        let _old = self.hosts.insert(name, address);
        Ok(())
    }
}

mod sealed {
    use std::fmt;

    use super::HostAddress;

    /// How the radio reads a line of a host file.
    pub trait Key: Copy + Ord + AsRef<str> + fmt::Debug + fmt::Display {
        /// The most bytes of a line with its line feed. The radio reads a longer one
        /// in parts.
        const MAX_LINE: usize;
        /// Whether a byte-order mark before the name does no harm.
        const TAKES_MARK: bool;

        /// The parts of a line, also when the radio does not find them.
        fn split(text: &str) -> Cells<'_>;
        /// The name in the first part.
        fn read(text: &str) -> Option<Self>;
        /// The name as the radio looks for it, or `None` when it finds none.
        fn in_file(self) -> Option<Self>;
        /// Whether the radio has room for the address.
        fn takes(address: &HostAddress) -> bool;
        /// Whether a line above is one for this name.
        fn is_in(self, line: &Line<Self>) -> bool;
    }

    /// The parts of a line.
    #[derive(Debug)]
    pub struct Cells<'a> {
        /// The text before the address.
        pub name: &'a str,
        /// The address.
        pub address: &'a str,
        /// Whether the radio finds both.
        pub is_formed: bool,
    }

    /// A line that was read.
    #[derive(Debug)]
    pub struct Line<N> {
        /// Its number, from 1.
        pub number: usize,
        /// Its text.
        pub text: String,
        /// The name, if the line has one and an address.
        pub name: Option<N>,
    }
}

/// Whether `isspace` of C takes this character.
const fn is_space(character: char) -> bool {
    matches!(character, ' ' | '\t'..='\r')
}

/// Whether a character can stand between a name and an address.
const fn is_gap(character: char) -> bool {
    is_space(character) || character == ','
}

/// Splits a text before the first character for which `is_end` is true.
fn split_word(text: &str, is_end: fn(char) -> bool) -> (&str, &str) {
    text.split_at(text.find(is_end).unwrap_or(text.len()))
}

impl Key for ReflectorName {
    const MAX_LINE: usize = 127;
    const TAKES_MARK: bool = false;

    fn split(text: &str) -> Cells<'_> {
        let (name, rest) = split_word(text.trim_start_matches(is_space), is_gap);
        let (gap, rest) = split_word(rest, |character| !is_gap(character));
        let (address, rest) = split_word(rest, is_gap);
        Cells {
            name,
            address,
            is_formed: !text.starts_with(is_space) && !gap.contains(',') && !rest.starts_with(','),
        }
    }

    fn read(text: &str) -> Option<Self> {
        Self::new(text).ok()
    }

    fn in_file(self) -> Option<Self> {
        Some(self)
    }

    fn takes(_address: &HostAddress) -> bool {
        true
    }

    fn is_in(self, line: &Line<Self>) -> bool {
        line.name == Some(self)
    }
}

impl Key for DstarCallsign {
    const MAX_LINE: usize = 499;
    const TAKES_MARK: bool = true;

    fn split(text: &str) -> Cells<'_> {
        let ended = text.strip_suffix('\n');
        let text = ended.map_or(text, |text| text.strip_suffix('\r').unwrap_or(text));
        let text = text.trim_start_matches(is_space);
        // The radio looks for a tab first, wherever a comma is.
        if let Some((name, rest)) = text.split_once('\t').or_else(|| text.split_once(',')) {
            let (address, _remark) = split_word(rest.trim_start_matches(is_gap), is_gap);
            return Cells {
                name,
                address,
                is_formed: ended.is_some() && address == rest,
            };
        }
        // Without both, the address is the second word when there are only two.
        let (name, rest) = split_word(text, is_space);
        let address = rest.trim_matches(is_space);
        Cells {
            name,
            address: if address.contains(is_space) {
                ""
            } else {
                address
            },
            is_formed: false,
        }
    }

    fn read(text: &str) -> Option<Self> {
        let (callsign, _module) = split_word(text, is_gap);
        Self::new(callsign).ok()?.in_file()
    }

    fn in_file(self) -> Option<Self> {
        let (callsign, _module) = split_word(self.as_str(), is_space);
        let has_letter = callsign.bytes().any(|byte| byte.is_ascii_uppercase());
        has_letter.then(|| Self::new(callsign).ok()).flatten()
    }

    fn takes(address: &HostAddress) -> bool {
        address.as_str().len() <= 49
    }

    fn is_in(self, line: &Line<Self>) -> bool {
        line.text.contains(self.as_str())
    }
}

/// A line of a host file that the radio skips.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SkippedLine {
    /// Its number in the file, from 1.
    pub number: usize,
    /// Its text, without the white space around it.
    pub text: String,
    /// Why the radio skips it.
    pub reason: SkipReason,
}

impl fmt::Display for SkippedLine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "line {}: {}", self.number, self.reason)
    }
}

/// Why the radio skips a line of a host file. The first reason that holds is
/// given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SkipReason {
    /// The line begins with no [`ReflectorName`], or with no callsign.
    Name,
    /// There is no [`HostAddress`], or it is too long for the radio.
    Address,
    /// The text is UTF-16, or it has a byte-order mark before a reflector.
    Encoding,
    /// The line ends behind [`HostFile::MAX_SIZE`].
    BeyondLimit,
    /// A line above has the same reflector, or the callsign of this repeater
    /// anywhere in it.
    ///
    /// For a repeater the radio takes the line above. Which one it takes for a
    /// reflector is unknown.
    Repeated {
        /// The number of the line above.
        line: usize,
    },
    /// The line has another form than the [`HostFile`] says.
    ///
    /// When a line with a reflector is too long, the radio can take it and lose the
    /// next one.
    Form,
}

impl fmt::Display for SkipReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Name => "it begins with no name that the radio takes",
            Self::Address => "it has no address that the radio takes",
            Self::Encoding => "the radio needs text in UTF-8 without a byte-order mark",
            Self::BeyondLimit => "the radio reads only the first 61440 bytes of a file",
            Self::Repeated { line } => return write!(formatter, "line {line} has its name too"),
            Self::Form => "the radio needs the name, one tab, the address and the end of the line",
        })
    }
}

/// What a host file cannot have.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HostFileError {
    /// The text is no [`ReflectorName`].
    #[error(
        "the radio takes no reflector {text:?} from a file: it needs REF, DCS or XRF and three digits"
    )]
    Reflector {
        /// The text.
        text: String,
    },
    /// The radio finds no line for this callsign, because it begins with a space or
    /// has no letter up to its first space.
    #[error("the radio finds no line for the callsign {:?}: it needs a letter before the first space", .callsign.as_str())]
    Callsign {
        /// The callsign.
        callsign: DstarCallsign,
    },
    /// The text is no [`HostAddress`].
    #[error(
        "the radio takes no address {text:?} from a file: it needs an IPv4 address or a host name of up to 119 letters, digits, hyphens and dots"
    )]
    Address {
        /// The text.
        text: String,
    },
    /// The address has more characters than the radio takes for a repeater.
    #[error("the address {address} is too long for a repeater: the radio takes 49 characters")]
    AddressTooLong {
        /// The address.
        address: HostAddress,
    },
    /// The file would be longer than [`HostFile::MAX_SIZE`].
    #[error("the file would have {size} bytes; the radio reads only the first 61440")]
    FileTooLong {
        /// Its size in bytes.
        size: usize,
    },
}

#[cfg(test)]
mod tests;
