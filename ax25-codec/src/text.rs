//! The text form of a packet.

use alloc::format;
use alloc::vec::Vec;
use core::fmt::{self, Write as _};
use core::str::{self, Utf8Error};

use thiserror::Error;

use crate::control::CommandResponse;
use crate::error::Ax25Error;
use crate::frame::{Ax25Header, Ax25Packet};
use crate::path::{DigipeaterPath, DigipeaterPathError};

/// A packet as text, `SOURCE>DESTINATION,DIGIPEATER*,DIGIPEATER:information`,
/// divided at its separators.
///
/// The names stay as they are, because those of APRS-IS are not all AX.25
/// addresses. [`Ax25Packet::from_text`] reads a packet whose names are.
///
/// ```
/// use ax25_codec::PacketText;
///
/// let packet = PacketText::parse(b"N0CALL-TS>APRS,TCPIP*,qAC,SERVER:>on")?;
/// assert_eq!(packet.source(), "N0CALL-TS");
/// assert_eq!(packet.path().collect::<Vec<_>>(), ["TCPIP*", "qAC", "SERVER"]);
/// assert_eq!(packet.information(), b">on");
/// # Ok::<(), ax25_codec::PacketTextError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacketText<'a> {
    source: &'a str,
    destination: &'a str,
    path: Option<&'a str>,
    information: &'a [u8],
}

impl<'a> PacketText<'a> {
    /// Divide `text` at its first `:`, at the first `>` in front of that and at
    /// the commas behind the `>`.
    ///
    /// # Errors
    ///
    /// Returns [`PacketTextError::MissingSeparator`] without a `:` or a `>`,
    /// and [`PacketTextError::NotText`] when the names are not UTF-8.
    pub fn parse(text: &'a [u8]) -> Result<Self, PacketTextError> {
        let mut parts = text.splitn(2, |byte| *byte == b':');
        let names = parts.next().unwrap_or_default();
        let information = parts.next().ok_or(PacketTextError::MissingSeparator(':'))?;
        let (source, route) = str::from_utf8(names)
            .map_err(PacketTextError::NotText)?
            .split_once('>')
            .ok_or(PacketTextError::MissingSeparator('>'))?;
        let (destination, path) = route
            .split_once(',')
            .map_or((route, None), |(destination, path)| {
                (destination, Some(path))
            });
        Ok(Self {
            source,
            destination,
            path,
            information,
        })
    }

    /// Return the name of the station that sent the packet.
    #[must_use]
    pub const fn source(&self) -> &'a str {
        self.source
    }

    /// Return the name that the packet was sent to.
    #[must_use]
    pub const fn destination(&self) -> &'a str {
        self.destination
    }

    /// Return the names behind the destination in their order, each with its
    /// asterisk if it has one.
    pub fn path(&self) -> impl Iterator<Item = &'a str> {
        self.path.into_iter().flat_map(|path| path.split(','))
    }

    /// Return every byte behind the first `:`.
    #[must_use]
    pub const fn information(&self) -> &'a [u8] {
        self.information
    }
}

/// Why bytes are not a packet as text.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum PacketTextError {
    /// The `:` in front of the information or the `>` behind the source is
    /// missing.
    #[error("a packet as text needs {0:?}")]
    MissingSeparator(char),
    /// The names are not UTF-8.
    #[error("the names in front of the information are not text: {0}")]
    NotText(#[source] Utf8Error),
    /// The source is not an AX.25 address.
    #[error("source: {0}")]
    Source(#[source] Ax25Error),
    /// The destination is not an AX.25 address.
    #[error("destination: {0}")]
    Destination(#[source] Ax25Error),
    /// A digipeater is not an AX.25 address, or there are more than
    /// [`MAX_DIGIPEATERS`](crate::MAX_DIGIPEATERS).
    #[error(transparent)]
    Path(#[from] DigipeaterPathError),
}

impl Ax25Packet {
    /// Read a packet as text,
    /// `SOURCE>DESTINATION,DIGIPEATER*,DIGIPEATER:information`, into a frame as
    /// [`Self::ui`] makes it.
    ///
    /// An asterisk means that its digipeater and all in front of it have
    /// repeated the packet. The information is every byte behind the first `:`.
    ///
    /// ```
    /// use ax25_codec::Ax25Packet;
    ///
    /// let packet = Ax25Packet::from_text(b"N0CALL-7>APRS,W1AW-1,WIDE1*:>on")?;
    /// assert!(packet.header.digipeaters.iter().all(|entry| entry.has_repeated));
    /// # Ok::<(), ax25_codec::PacketTextError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns a [`PacketTextError`] if a separator is missing or a name is not
    /// the text of an [`Ax25Address`](crate::Ax25Address).
    pub fn from_text(text: &[u8]) -> Result<Self, PacketTextError> {
        let text = PacketText::parse(text)?;
        let mut digipeaters = DigipeaterPath::read(text.path(), str::parse)?;
        let used = digipeaters
            .iter()
            .rposition(|entry| entry.has_repeated)
            .map_or(0, |last| last + 1);
        for entry in digipeaters.iter_mut().take(used) {
            entry.has_repeated = true;
        }
        let header = Ax25Header {
            source: text.source.parse().map_err(PacketTextError::Source)?,
            destination: text
                .destination
                .parse()
                .map_err(PacketTextError::Destination)?,
            digipeaters,
            command_response: CommandResponse::Command,
        };
        Ok(Self::ui(header, text.information.to_vec()))
    }

    /// Write the packet as text, with an asterisk behind each digipeater that
    /// has repeated it and the bytes of its information as they are.
    ///
    /// Returns `None` for every frame but a
    /// [UI frame without layer 3](Self::is_ui_without_layer_3), because the text
    /// has no place for the kind of a frame. To show a packet to a person, use
    /// its [`Display`](fmt::Display).
    #[must_use]
    pub fn to_text(&self) -> Option<Vec<u8>> {
        self.is_ui_without_layer_3().then(|| {
            let mut text = format!("{}:", self.header).into_bytes();
            text.extend_from_slice(self.information());
            text
        })
    }
}

/// Writes the path of a packet, for example `WIDE1-1*,WIDE2-1`, where `*` marks
/// a digipeater that has repeated the packet. An empty path is empty text.
impl fmt::Display for DigipeaterPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, entry) in self.iter().enumerate() {
            if index > 0 {
                formatter.write_char(',')?;
            }
            entry.fmt(formatter)?;
        }
        Ok(())
    }
}

/// Writes the addresses as a packet as text has them, for example
/// `N0CALL-7>APRS,WIDE1-1*,WIDE2-1`.
impl fmt::Display for Ax25Header {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}>{}", self.source, self.destination)?;
        if !self.digipeaters.is_empty() {
            write!(formatter, ",{}", self.digipeaters)?;
        }
        Ok(())
    }
}

/// Writes the packet on one line for a person, for example
/// `N0CALL-7>APRS,WIDE1-1*:text`.
///
/// Every frame but a UI frame without layer 3 is named behind the addresses, as
/// in `N0CALL>W1AW <SABM P/F>`. A byte that is not part of printable UTF-8 text
/// is written as `<0x0d>`, so a received packet cannot control a terminal.
/// [`Ax25Packet::to_text`] gives the bytes as they are.
impl fmt::Display for Ax25Packet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.header.fmt(formatter)?;
        if !self.is_ui_without_layer_3() {
            write!(formatter, " <{}", self.control())?;
            if let Some(protocol) = self.protocol_identifier() {
                write!(formatter, " PID={:#04X}", protocol.as_byte())?;
                if let Some(extension) = protocol.extension_byte() {
                    write!(formatter, "{extension:02X}")?;
                }
            }
            formatter.write_char('>')?;
        }
        if self.has_information_field() {
            formatter.write_char(':')?;
            write_printable(self.information(), formatter)?;
        }
        Ok(())
    }
}

/// Write the printable UTF-8 text in `bytes` as it is and every other byte as
/// `<0x0d>`.
fn write_printable(bytes: &[u8], formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    for chunk in bytes.utf8_chunks() {
        for character in chunk.valid().chars() {
            if is_printable(character) {
                formatter.write_char(character)?;
            } else {
                write_hex(character.encode_utf8(&mut [0; 4]).as_bytes(), formatter)?;
            }
        }
        write_hex(chunk.invalid(), formatter)?;
    }
    Ok(())
}

fn write_hex(bytes: &[u8], formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    for byte in bytes {
        write!(formatter, "<{byte:#04x}>")?;
    }
    Ok(())
}

/// Whether `character` can be shown as it is. `escape_debug` escapes what is
/// not printable, and besides that only quotation marks and the backslash.
fn is_printable(character: char) -> bool {
    matches!(character, '\'' | '"' | '\\') || character.escape_debug().len() == 1
}

#[cfg(test)]
mod tests {
    use alloc::boxed::Box;
    use alloc::string::{String, ToString};
    use alloc::vec;

    use proptest::prelude::*;
    use proptest::test_runner::TestCaseError;

    use super::*;
    use crate::{Ax25Address, Ax25Control, Ax25Pid, RouteEntry};

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    fn to_test_err<E: fmt::Debug>(e: E) -> TestCaseError {
        TestCaseError::fail(format!("{e:?}"))
    }

    fn make_packet(
        control: u8,
        protocol: Option<Ax25Pid>,
        information: &[u8],
    ) -> Result<Ax25Packet, Ax25Error> {
        Ax25Packet::new(
            Ax25Header {
                source: Ax25Address::new("N0CALL", 7)?,
                destination: Ax25Address::new("W1AW", 0)?,
                digipeaters: DigipeaterPath::empty(),
                command_response: CommandResponse::Command,
            },
            Ax25Control::from(control),
            protocol,
            information.to_vec(),
        )
    }

    #[test]
    fn text_is_divided_at_the_first_separators() -> TestResult {
        let text = PacketText::parse(b"a b>c>d,e*,,f*g:h:i>j,k")?;
        assert_eq!(text.source(), "a b", "the source ends at the first `>`");
        assert_eq!(
            text.destination(),
            "c>d",
            "the destination ends at the first comma"
        );
        assert_eq!(
            text.path().collect::<Vec<_>>(),
            ["e*", "", "f*g"],
            "the path is divided at its commas"
        );
        assert_eq!(
            text.information(),
            b"h:i>j,k",
            "the information begins behind the first `:`"
        );

        let direct = PacketText::parse(b"N0CALL>APRS:\xFF")?;
        assert_eq!(direct.path().next(), None, "{direct:?}");
        assert_eq!(
            direct.information(),
            b"\xFF",
            "the information can be any bytes"
        );
        Ok(())
    }

    #[test]
    fn an_asterisk_marks_its_digipeater_and_all_in_front_of_it() -> TestResult {
        let packet = Ax25Packet::from_text(
            b"N0CALL-7>APRS,W1ABC-1,WIDE1*,WIDE2-1:!3903.50N/07201.75W-Test: a",
        )?;
        assert_eq!(
            packet,
            Ax25Packet::ui(
                Ax25Header {
                    source: Ax25Address::new("N0CALL", 7)?,
                    destination: Ax25Address::new("APRS", 0)?,
                    digipeaters: DigipeaterPath::new(vec![
                        RouteEntry::new("W1ABC", 1)?.marked_used(),
                        RouteEntry::new("WIDE1", 0)?.marked_used(),
                        RouteEntry::new("WIDE2", 1)?,
                    ])?,
                    command_response: CommandResponse::Command,
                },
                b"!3903.50N/07201.75W-Test: a".to_vec(),
            ),
            "the first two digipeaters are used"
        );

        let unused = Ax25Packet::from_text(b"N0CALL>APRS,WIDE1-1,WIDE2-1:>text")?;
        assert!(
            unused
                .header
                .digipeaters
                .iter()
                .all(|entry| !entry.has_repeated),
            "{unused}"
        );
        let direct = Ax25Packet::from_text(b"N0CALL>APRS:")?;
        assert!(direct.header.digipeaters.is_empty(), "{direct}");
        assert_eq!(direct.information(), b"", "{direct}");
        Ok(())
    }

    #[test]
    fn a_path_is_written_as_it_is_read() -> TestResult {
        for text in ["", "WIDE1-1", "WIDE1-1,WIDE2-2"] {
            assert_eq!(
                text.parse::<DigipeaterPath>()?.to_string(),
                text,
                "{text:?}"
            );
        }
        for (read, written) in [
            ("W1ABC-1,WIDE1*,WIDE2-1", "W1ABC-1*,WIDE1*,WIDE2-1"),
            ("W1ABC-1*,WIDE1,WIDE2*", "W1ABC-1*,WIDE1*,WIDE2*"),
        ] {
            let packet = Ax25Packet::from_text(format!("N0CALL>APRS,{read}:text").as_bytes())?;
            assert_eq!(
                packet.header.digipeaters.to_string(),
                written,
                "every used digipeater has an asterisk"
            );
        }
        Ok(())
    }

    #[test]
    fn an_error_names_what_is_wrong_with_the_text() -> TestResult {
        for (text, shown) in [
            (b"N0CALL>APRS".as_slice(), "a packet as text needs ':'"),
            (b"N0CALL,APRS:a>b", "a packet as text needs '>'"),
            (
                b"N0CALL>AP\xFFRS:text",
                "the names in front of the information are not text: \
                 invalid utf-8 sequence of 1 bytes from index 9",
            ),
            (b">APRS:text", "source: invalid callsign: must not be empty"),
            (
                b"N0CALL>aprs:text",
                "destination: invalid callsign: must be uppercase A-Z or digit 0-9",
            ),
            (
                b"N0CALL>APRS,WIDE1-1,WIDE2-16:text",
                "digipeater 2: invalid SSID: 16",
            ),
            (
                b"N0CALL>APRS,:text",
                "digipeater 1: invalid callsign: must not be empty",
            ),
            (
                b"N0CALL>APRS,A,B,C,D,E,F,G,H,I:text",
                "digipeater 9: AX.25 path has more than eight digipeater addresses",
            ),
        ] {
            let error = Ax25Packet::from_text(text)
                .err()
                .ok_or_else(|| format!("{} was read", text.escape_ascii()))?;
            assert_eq!(error.to_string(), shown, "{error:?}");
        }
        Ok(())
    }

    #[test]
    fn only_a_ui_frame_without_layer_3_has_a_text() -> TestResult {
        let packet = make_packet(0x13, Some(Ax25Pid::NoLayer3), b"a\r\xFF")?;
        assert_eq!(
            packet.to_text().as_deref(),
            Some(b"N0CALL-7>W1AW:a\r\xFF".as_slice()),
            "the poll bit does not matter and no byte is changed"
        );
        for (control, protocol) in [
            (0x03, Some(Ax25Pid::Ip)),
            (0x00, Some(Ax25Pid::NoLayer3)),
            (0x3F, None),
        ] {
            let packet = make_packet(control, protocol, b"")?;
            assert_eq!(packet.to_text(), None, "{packet}");
        }
        Ok(())
    }

    #[test]
    fn a_ui_packet_displays_as_one_monitor_line() -> TestResult {
        let text = b"N0CALL-7>APRS,WIDE1-1*,WIDE2-1:!4903.50N/07201.75W-Test";
        let packet = Ax25Packet::from_text(text)?;
        assert_eq!(
            packet.to_string().as_bytes(),
            text,
            "the packet is shown as its text"
        );
        assert_eq!(
            packet.header.to_string(),
            "N0CALL-7>APRS,WIDE1-1*,WIDE2-1",
            "the header has no `:`"
        );
        let polled = make_packet(0x13, Some(Ax25Pid::NoLayer3), b"")?;
        assert_eq!(
            polled.to_string(),
            "N0CALL-7>W1AW:",
            "the poll bit is not shown"
        );
        Ok(())
    }

    #[test]
    fn every_other_frame_displays_its_kind() -> TestResult {
        let none = None;
        for (control, protocol, information, shown) in [
            (0x3F, none, b"".as_slice(), " <SABM P/F>"),
            (0x6F, none, b"", " <SABME>"),
            (0x43, none, b"", " <DISC>"),
            (0x0F, none, b"", " <DM>"),
            (0x73, none, b"", " <UA P/F>"),
            (0x87, none, b"abc", " <FRMR>:abc"),
            (0xAF, none, b"abc", " <XID>:abc"),
            (0xE3, none, b"abc", " <TEST>:abc"),
            (0x0B, none, b"", " <U 0x0B>:"),
            (0x81, none, b"", " <RR N(R)=4>"),
            (0x25, none, b"", " <RNR N(R)=1>"),
            (0x49, none, b"", " <REJ N(R)=2>"),
            (0xFD, none, b"", " <SREJ N(R)=7 P/F>"),
            (
                0xC6,
                Some(Ax25Pid::NoLayer3),
                b"hello",
                " <I N(S)=3 N(R)=6 PID=0xF0>:hello",
            ),
            (0x03, Some(Ax25Pid::NetRom), b"", " <UI PID=0xCF>:"),
            (0x03, Some(Ax25Pid::escaped(0x0C)), b"", " <UI PID=0xFF0C>:"),
        ] {
            let packet = make_packet(control, protocol, information)?;
            assert_eq!(
                packet.to_string(),
                format!("N0CALL-7>W1AW{shown}"),
                "control field {control:#04x}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_displayed_packet_cannot_control_a_terminal() -> TestResult {
        for (information, shown) in [
            (
                br#"=4903.50N\07201.75W"it's""#.as_slice(),
                r#"=4903.50N\07201.75W"it's""#,
            ),
            (
                b"red\x1b[31m\r\n\0\x7f",
                "red<0x1b>[31m<0x0d><0x0a><0x00><0x7f>",
            ),
            ("caf\u{e9} 20\u{b0}".as_bytes(), "caf\u{e9} 20\u{b0}"),
            (b"caf\xe9!", "caf<0xe9>!"),
            (
                "a\u{202e}b\u{85}".as_bytes(),
                "a<0xe2><0x80><0xae>b<0xc2><0x85>",
            ),
        ] {
            let packet = make_packet(0x03, Some(Ax25Pid::NoLayer3), information)?;
            assert_eq!(
                packet.to_string(),
                format!("N0CALL-7>W1AW:{shown}"),
                "{}",
                information.escape_ascii()
            );
        }
        Ok(())
    }

    fn arb_name() -> impl Strategy<Value = String> {
        "[A-Z0-9]{1,6}(-([1-9]|1[0-5]))?"
    }

    /// The text of a packet whose first digipeaters all have an asterisk.
    fn arb_text() -> impl Strategy<Value = Vec<u8>> {
        (
            arb_name(),
            arb_name(),
            proptest::collection::vec(arb_name(), 0..=8),
            0_usize..=8,
            proptest::collection::vec(any::<u8>(), 0..=256),
        )
            .prop_map(|(source, destination, path, used, information)| {
                let mut text = format!("{source}>{destination}").into_bytes();
                for (index, name) in path.iter().enumerate() {
                    let asterisk = if index < used { "*" } else { "" };
                    text.extend_from_slice(format!(",{name}{asterisk}").as_bytes());
                }
                text.push(b':');
                text.extend(information);
                text
            })
    }

    proptest! {
        /// Reading a packet and writing it gives the same bytes.
        #[test]
        fn text_survives_reading_and_writing(text in arb_text()) {
            let packet = Ax25Packet::from_text(&text).map_err(to_test_err)?;
            prop_assert_eq!(packet.to_text(), Some(text), "written as it was read");
        }

        /// Arbitrary bytes are a packet or an error.
        #[test]
        fn reading_text_never_panics(text in proptest::collection::vec(any::<u8>(), 0..=512)) {
            drop(Ax25Packet::from_text(&text));
        }
    }
}
