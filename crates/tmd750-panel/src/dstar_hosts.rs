//! The files with the hosts of D-STAR reflectors and repeaters.
//!
//! A [`HostFile`] has a [`Host`] in every line, [`REPEATER_HOSTS`] a
//! [`RepeaterHost`]. [`read_lines`] and [`write_lines`] work with both.
//! [`cache_path`] names the numbered caches. For reflector text with a
//! module letter use [`ReflectorCache`]. [`CacheRecord`] is a binary record.
//! [`download_command`] says how the panel downloads a list, and which answers
//! it takes.
//!
//! ```
//! use tmd750_panel::dstar_hosts::{Host, HostFile, read_lines, write_lines};
//!
//! let mut hosts: Vec<Host> = read_lines(b"# all\nREF001,192.0.2.1\nXLX001,xlx.example\n")?;
//! hosts.retain(|host| HostFile::for_reflector(&host.name) == Some(HostFile::DPlus));
//! assert_eq!(write_lines(&hosts), "REF001\t192.0.2.1\n");
//! # Ok::<(), tmd750_panel::Error>(())
//! ```

use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

use serde_json::{Map, Value};

use crate::Error;
use crate::binary::{Binary, read_all, take};
use crate::value::{checked_text, invalid, number, ranged_number, text_enum};

text_enum! {
    /// A file with one [`Host`] in every line.
    pub enum HostFile: "host file" {
        /// `DPlus` reflectors. Their names start with `REF`.
        DPlus = "/etc/dstar/irc_hotst/DPlus_Hosts.txt",
        /// DCS reflectors. Their names start with `DCS`.
        Dcs = "/etc/dstar/irc_hotst/DCS_Hosts.txt",
        /// `DExtra` reflectors. Their names start with `XRF`.
        DExtra = "/etc/dstar/irc_hotst/DExtra_Hosts.txt",
        /// CCS servers. Their names start with `CCS`.
        Ccs = "/etc/dstar/irc_hotst/CCS_Hosts.txt",
        /// XLX reflectors, as the name of the file says.
        DummyXlx = "/etc/dstar/irc_hotst/Dummy_XLX_Hosts.txt",
        /// The gateways that `ircddbgatewayd` reads.
        Gateway = "/etc/dstar/irc_hotst/Gateway_Hosts.txt",
        /// D-STAR repeaters. Their names are callsigns.
        Repeaters = "/etc/USTrust_Hosts_get.txt",
    }
}

impl HostFile {
    /// The file for the network of a reflector, `None` when the start of the
    /// name belongs to none of the first four files.
    ///
    /// The panel divides a downloaded list of reflectors in this way into the
    /// files for `REF`, `DCS` and `XRF`. It drops every other name, also those
    /// that start with `CCS` or `XLX`.
    #[must_use]
    pub fn for_reflector(name: &HostName) -> Option<Self> {
        let files = [
            ("REF", Self::DPlus),
            ("DCS", Self::Dcs),
            ("XRF", Self::DExtra),
            ("CCS", Self::Ccs),
        ];
        files
            .into_iter()
            .find(|(start, _file)| name.as_str().starts_with(start))
            .map(|(_start, file)| file)
    }
}

/// The file with one [`RepeaterHost`] in every line.
pub const REPEATER_HOSTS: &str = "/etc/rept_hostfile.json";

text_enum! {
    /// What the panel calls itself when it downloads a list of hosts.
    pub enum UserAgent: "user agent" {
        /// Firmware 1.02.
        Firmware102 = "JKC/000",
        /// Firmware 1.03.
        Firmware103 = "TM-D750/v1",
    }
}

impl UserAgent {
    /// The largest list of hosts that this firmware takes from a server, in
    /// bytes.
    #[must_use]
    pub const fn max_download(self) -> usize {
        match self {
            Self::Firmware102 => 61_440,
            Self::Firmware103 => 102_400,
        }
    }
}

/// The command line with which the panel downloads a list of hosts: the
/// reflectors, [`HostFile::Repeaters`] or [`REPEATER_HOSTS`].
///
/// A shell runs it as root. The address stands in it as the radio stores it,
/// without quotes, so the shell also runs what follows a `;` in the address.
/// `modified` is the `Last-Modified` of the last list that the panel took, or
/// empty.
///
/// The panel takes an answer with a status of 200 to 299 and a list of at most
/// [`UserAgent::max_download`] bytes. With 304 its old list counts as up to
/// date, and after any other answer it keeps the old one. Firmware 1.02 checks
/// nothing else, so a list that is empty or was cut off replaces the old one.
/// Firmware 1.03 also wants all of this:
///
/// - The command line ends with the exit code 0.
/// - The header has at most 8,192 bytes.
/// - The list has as many bytes as `Content-Length` says, if the header has
///   that.
/// - At least one line has a host. For reflectors this is a name of `REF`,
///   `DCS` or `XRF` and three digits, white space and an address. For
///   [`HostFile::Repeaters`] it is a name of up to eight letters, digits and
///   spaces with at least one letter and one digit, one tab or comma, and an
///   address. The panel does not check [`REPEATER_HOSTS`].
///
/// An address has letters, digits, `-` and `.`, with a letter or a digit at the
/// start and at the end.
///
/// ```
/// use tmd750_panel::dstar_hosts::{UserAgent, download_command};
///
/// let command = download_command(UserAgent::Firmware103, "http://192.0.2.1/hosts", "");
/// assert_eq!(
///     command,
///     "curl -s -i -H \"Accept-Language: ja-JP\" -H \"User-Agent: TM-D750/v1\" \
///      -H \"If-Modified-Since: \" http://192.0.2.1/hosts"
/// );
/// ```
#[must_use]
pub fn download_command(agent: UserAgent, address: &str, modified: &str) -> String {
    let headers = [
        "Accept-Language: ja-JP".to_owned(),
        format!("User-Agent: {agent}"),
        format!("If-Modified-Since: {modified}"),
    ];
    let options = headers.map(|header| format!(" -H \"{header}\"")).concat();
    format!("curl -s -i{options} {address}")
}

/// The paths of all files with hosts: every [`HostFile`], [`REPEATER_HOSTS`]
/// and the files of the caches.
pub fn paths() -> impl Iterator<Item = String> {
    let caches = CacheKind::ALL
        .iter()
        .flat_map(|kind| CacheSlot::RANGE.map(|slot| cache_path(*kind, CacheSlot(slot))));
    let files = HostFile::ALL.iter().map(HostFile::to_string);
    files.chain([REPEATER_HOSTS.to_owned()]).chain(caches)
}

/// Reads a file with one item in every line. Blank lines and lines that start
/// with `#` are ignored.
///
/// The file is UTF-8 text with or without a byte-order mark, or UTF-16LE text
/// with one.
///
/// # Errors
///
/// Returns [`Error::InvalidEncoding`] when the file is not such a text, and
/// [`Error::Line`] with the error of the first line that is not an item.
pub fn read_lines<T: FromStr<Err = Error>>(file: &[u8]) -> Result<Vec<T>, Error> {
    (1..)
        .zip(decode(file)?.lines().map(str::trim))
        .filter(|(_number, line)| !line.is_empty() && !line.starts_with('#'))
        .map(|(number, line)| {
            line.parse().map_err(|error| Error::Line {
                number,
                error: Box::new(error),
            })
        })
        .collect()
}

fn decode(file: &[u8]) -> Result<String, Error> {
    let Some(text) = file.strip_prefix(b"\xFF\xFE") else {
        let text = file.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(file);
        return String::from_utf8(text.to_vec())
            .map_err(|_error| Error::InvalidEncoding { encoding: "UTF-8" });
    };
    String::from_utf16le(text).map_err(|_error| Error::InvalidEncoding {
        encoding: "UTF-16LE",
    })
}

/// Writes a file with one item in every line.
#[must_use]
pub fn write_lines(items: &[impl fmt::Display]) -> String {
    items
        .iter()
        .fold(String::new(), |file, item| file + &item.to_string() + "\n")
}

checked_text! {
    /// The name of a reflector, such as `REF001`, or of another host.
    pub struct HostName:
        "host name",
        "a word of printable ASCII without a comma or a # at its start",
        |name| {
            let known = |byte: u8| byte.is_ascii_graphic() && byte != b',';
            !name.is_empty() && !name.starts_with('#') && name.bytes().all(known)
        };
}

checked_text! {
    /// The address of a host.
    pub struct HostAddress:
        "address",
        "an IP address or a DNS name",
        |address| address.parse::<IpAddr>().is_ok() || is_dns_name(address);
}

impl HostAddress {
    /// The IP address, `None` for a DNS name.
    #[must_use]
    pub fn ip(&self) -> Option<IpAddr> {
        self.0.parse().ok()
    }
}

/// Whether a text is a DNS name. A label can also have a `_`.
fn is_dns_name(name: &str) -> bool {
    let labels = name.strip_suffix('.').unwrap_or(name).split('.');
    let known = |byte: u8| byte.is_ascii_alphanumeric() || b"-_".contains(&byte);
    name.len() <= 253
        && labels.into_iter().all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(known)
        })
}

/// A line of a [`HostFile`].
///
/// `Display` writes a tab between the name and the address. `FromStr` takes any
/// number of tabs, spaces and commas there and fails with
/// [`Error::InvalidValue`]. In [`HostFile::Repeaters`] the panel takes only one
/// tab or one comma.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Host {
    /// The name.
    pub name: HostName,
    /// The address.
    pub address: HostAddress,
}

impl fmt::Display for Host {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}\t{}", self.name, self.address)
    }
}

impl FromStr for Host {
    type Err = Error;

    fn from_str(line: &str) -> Result<Self, Error> {
        let fields = line
            .split(['\t', ' ', ','])
            .filter(|field| !field.is_empty());
        let [name, address] = fields.collect::<Vec<_>>()[..] else {
            return Err(invalid("host", line, "a name and an address"));
        };
        Ok(Self {
            name: name.parse()?,
            address: address.parse()?,
        })
    }
}

checked_text! {
    /// The callsign of a repeater. It can have spaces.
    pub struct RepeaterCallsign:
        "callsign",
        "a text of printable ASCII that is not empty",
        |callsign| {
            let known = |byte: u8| byte == b' ' || byte.is_ascii_graphic();
            !callsign.is_empty() && callsign.bytes().all(known)
        };
}

/// A line of [`REPEATER_HOSTS`]: a JSON object with the names of the fields
/// here.
///
/// `Display` writes the object and `FromStr` reads one. Reading ignores other
/// names and takes a port also as a text. It fails with [`Error::Missing`] when
/// there is no callsign, and with [`Error::InvalidValue`] or
/// [`Error::OutOfRange`] for a wrong value.
///
/// ```
/// use tmd750_panel::dstar_hosts::{RepeaterHost, Status};
///
/// let line = r#"{"callsign":"W1AW B","port":20011,"status":1}"#;
/// let repeater: RepeaterHost = line.parse()?;
/// assert_eq!(repeater.port, Some(20011));
/// assert_eq!(repeater.status, Some(Status::Number(1)));
/// assert_eq!(repeater.to_string(), line);
/// # Ok::<(), tmd750_panel::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepeaterHost {
    /// The callsign.
    pub callsign: RepeaterCallsign,
    /// The second callsign, whose meaning is unverified.
    pub zr_call: Option<String>,
    /// The address.
    pub ip_address: Option<HostAddress>,
    /// The port.
    pub port: Option<u16>,
    /// The status, whose meaning is unverified.
    pub status: Option<Status>,
}

/// A status in a [`RepeaterHost`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Status {
    /// A JSON number.
    Number(i64),
    /// A JSON string.
    Text(String),
}

impl fmt::Display for RepeaterHost {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let address = self.ip_address.as_ref().map(HostAddress::as_str);
        let status = self.status.as_ref().map(|status| match status {
            Status::Number(number) => Value::from(*number),
            Status::Text(text) => Value::from(text.as_str()),
        });
        let callsign = Value::from(self.callsign.as_str());
        write!(formatter, "{{\"callsign\":{callsign}")?;
        for (name, value) in [
            ("zr_call", self.zr_call.as_deref().map(Value::from)),
            ("ip_address", address.map(Value::from)),
            ("port", self.port.map(Value::from)),
            ("status", status),
        ] {
            if let Some(value) = value {
                write!(formatter, ",\"{name}\":{value}")?;
            }
        }
        formatter.write_str("}")
    }
}

impl FromStr for RepeaterHost {
    type Err = Error;

    fn from_str(line: &str) -> Result<Self, Error> {
        let object: Map<String, Value> = serde_json::from_str(line)
            .map_err(|_error| invalid("repeater", line, "a JSON object"))?;
        let text = |name| {
            let value = object.get(name).filter(|value| !value.is_null())?;
            let text = value.as_str().map(str::to_owned);
            Some(text.unwrap_or_else(|| value.to_string()))
        };
        let status = object.get("status").and_then(Value::as_i64);
        Ok(Self {
            callsign: text("callsign")
                .ok_or(Error::Missing { field: "callsign" })?
                .parse()?,
            zr_call: text("zr_call"),
            ip_address: text("ip_address").map(|text| text.parse()).transpose()?,
            port: text("port")
                .map(|text| number("port", &text, 0..=u16::MAX))
                .transpose()?,
            status: status
                .map(Status::Number)
                .or_else(|| text("status").map(Status::Text)),
        })
    }
}

text_enum! {
    /// The kind of hosts that a cache is for.
    pub enum CacheKind: "kind of cache" {
        /// Reflectors.
        Reflector = "Reflector",
        /// Repeaters.
        Repeater = "Repeater",
    }
}

ranged_number! {
    /// The number of a cache.
    pub struct CacheSlot(u8): "cache slot", 0..=9;
}

/// The path of the file of a cache, such as `/etc/Reflector_Host_Cache_0.txt`.
///
/// On a panel running 1.03, reflector slot 0 held text with three fields
/// per line and repeater slot 0 held two. Their origin and the contents of
/// the other slots are unverified.
#[must_use]
pub fn cache_path(kind: CacheKind, slot: CacheSlot) -> String {
    format!("/etc/{kind}_Host_Cache_{slot}.txt")
}

checked_text! {
    /// A single uppercase ASCII letter between a reflector and its address.
    pub struct ModuleLetter:
        "module letter",
        "one letter from A to Z",
        |text| matches!(text.as_bytes(), [b'A'..=b'Z']);
}

checked_text! {
    /// A reflector name with three uppercase letters and three digits.
    pub struct ReflectorName:
        "reflector",
        "three uppercase ASCII letters and three digits",
        |text| matches!(text.as_bytes(), [b'A'..=b'Z', b'A'..=b'Z', b'A'..=b'Z', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9']);
}

/// One reflector, an optional module letter and its address.
///
/// [`FromStr`] accepts spaces, tabs and commas as in [`Host`]. It returns
/// [`Error::InvalidValue`] for a bad field or field count. [`fmt::Display`]
/// separates the fields with spaces. The meaning of the letter to the
/// panel and its selection among repeated names are unverified.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReflectorEntry {
    /// The reflector, for example `XLX001`.
    pub name: ReflectorName,
    /// The middle field, if present.
    pub module: Option<ModuleLetter>,
    /// The last field.
    pub address: HostAddress,
}

impl FromStr for ReflectorEntry {
    type Err = Error;

    fn from_str(line: &str) -> Result<Self, Error> {
        let fields: Vec<_> = line
            .split([' ', '\t', ','])
            .filter(|field| !field.is_empty())
            .collect();
        let (name, module, address) = match fields[..] {
            [name, address] => (name, None, address),
            [name, letter, address] => (name, Some(letter.parse()?), address),
            _ => {
                return Err(invalid(
                    "reflector entry",
                    line,
                    "a reflector, optional letter and address",
                ));
            }
        };
        Ok(Self {
            name: name.parse()?,
            module,
            address: address.parse()?,
        })
    }
}

impl fmt::Display for ReflectorEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} ", self.name)?;
        if let Some(module) = &self.module {
            write!(formatter, "{module} ")?;
        }
        self.address.fmt(formatter)
    }
}

/// A nonempty list of reflector entries in file order.
///
/// Use [`Self::replace`] only after a successful transfer. The caller checks
/// the transport status and supplies the complete body. A syntactically valid
/// prefix alone cannot reveal a truncated download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflectorCache(Vec<ReflectorEntry>);

impl ReflectorCache {
    /// Read the text with [`read_lines`], retaining repeated names.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`read_lines`] or [`Error::Missing`] when
    /// the file has no entries.
    pub fn from_bytes(file: &[u8]) -> Result<Self, Error> {
        let entries = read_lines(file)?;
        if entries.is_empty() {
            return Err(Error::Missing {
                field: "reflector entry",
            });
        }
        Ok(Self(entries))
    }

    /// Replace all entries together. On failure the old list stays intact.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::from_bytes`].
    pub fn replace(&mut self, file: &[u8]) -> Result<(), Error> {
        *self = Self::from_bytes(file)?;
        Ok(())
    }

    /// All entries in file order, suitable for [`write_lines`].
    #[must_use]
    pub fn entries(&self) -> &[ReflectorEntry] {
        &self.0
    }

    /// All occurrences of this exact name, across modules, in file order.
    pub fn lookup<'a>(
        &'a self,
        name: &'a ReflectorName,
    ) -> impl Iterator<Item = &'a ReflectorEntry> {
        self.0.iter().filter(move |entry| &entry.name == name)
    }
}

/// A text in a [`CacheRecord`]: printable ASCII that is shorter than the
/// `SIZE` bytes of its field.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheText<const SIZE: usize>(String);

impl<const SIZE: usize> CacheText<SIZE> {
    /// Takes a text.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidValue`] when the text has another character than
    /// a printable one of ASCII, and [`Error::TooLong`].
    pub fn new(text: &str) -> Result<Self, Error> {
        let field = "text in a cache";
        if !text.bytes().all(|byte| matches!(byte, b' '..=b'~')) {
            return Err(invalid(field, text, "printable ASCII"));
        }
        if text.len() >= SIZE {
            return Err(Error::TooLong {
                field,
                length: text.len(),
                maximum: SIZE - 1,
            });
        }
        Ok(Self(text.to_owned()))
    }

    /// The text.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// The text and then zeros.
impl<const SIZE: usize> Binary for CacheText<SIZE> {
    fn write(&self, data: &mut Vec<u8>) {
        let end = data.len() + SIZE;
        data.extend(self.0.as_bytes());
        data.resize(end, 0);
    }

    fn read(data: &mut &[u8]) -> Result<Self, Error> {
        let field = take::<SIZE>(data)?;
        Self::new(String::from_utf8_lossy(&field).trim_end_matches('\0'))
    }
}

/// Where a file with hosts comes from. The form of the record is unverified.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheRecord {
    /// The name of the server.
    pub host_name: CacheText<97>,
    /// The URL of the file.
    pub url: CacheText<64>,
    /// The date of the file, as HTTP writes it.
    pub date: CacheText<64>,
    /// The path to which the panel wrote the file.
    pub path: CacheText<256>,
}

impl CacheRecord {
    /// The number of bytes of a record.
    pub const SIZE: usize = 97 + 64 + 64 + 256;

    /// Reads a record.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Truncated`] or [`Error::TrailingBytes`] when there are
    /// not [`Self::SIZE`] bytes, and [`Error::InvalidValue`] or
    /// [`Error::TooLong`] for a field without a [`CacheText`].
    pub fn from_bytes(data: &[u8]) -> Result<Self, Error> {
        read_all(data)
    }

    /// Writes the record.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut data = Vec::with_capacity(Self::SIZE);
        self.write(&mut data);
        data
    }
}

impl Binary for CacheRecord {
    fn write(&self, data: &mut Vec<u8>) {
        self.host_name.write(data);
        self.url.write(data);
        self.date.write(data);
        self.path.write(data);
    }

    fn read(data: &mut &[u8]) -> Result<Self, Error> {
        Ok(Self {
            host_name: Binary::read(data)?,
            url: Binary::read(data)?,
            date: Binary::read(data)?,
            path: Binary::read(data)?,
        })
    }
}

#[cfg(test)]
mod tests;
