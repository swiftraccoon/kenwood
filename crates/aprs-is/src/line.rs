//! Packets as servers send them, and the names in them.

use std::fmt::{self, Write as _};

use ax25_codec::{PacketText, PacketTextError};

use crate::q_construct::QConstruct;

/// Return `line` without the `CR` and `LF` bytes at its end.
pub(crate) const fn without_line_end(mut line: &[u8]) -> &[u8] {
    while let [rest @ .., b'\r' | b'\n'] = line {
        line = rest;
    }
    line
}

/// The place of a name in a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AprsIsAddressField {
    /// The sender, in front of the `>`.
    Source,
    /// The destination, behind the `>`.
    Destination,
    /// A name in the path.
    Path,
}

impl fmt::Display for AprsIsAddressField {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Source => "source",
            Self::Destination => "destination",
            Self::Path => "path",
        })
    }
}

/// What is wrong with the line of a packet.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AprsIsLineError {
    /// The line is empty.
    #[error("APRS-IS packet line is empty")]
    Empty,
    /// The line begins with `#`: it is a comment of the server.
    #[error("APRS-IS server comment is not a packet line")]
    Comment,
    /// A `CR` or `LF` stands inside the line.
    #[error("APRS-IS packet body contains framing byte {byte:#04X} at byte index {index}")]
    EmbeddedNewline {
        /// Where the byte is, counted from 0.
        index: usize,
        /// The byte.
        byte: u8,
    },
    /// The line lacks a separator of a packet, or its names are not text.
    #[error(transparent)]
    Text(#[from] PacketTextError),
    /// A name breaks a rule of [`AprsIsIdentity`].
    #[error("invalid APRS-IS {field} identity {value:?}: {reason}")]
    InvalidIdentity {
        /// Where the name stands.
        field: AprsIsAddressField,
        /// The name.
        value: String,
        /// The rule.
        reason: &'static str,
    },
    /// The path has more than one Q-construct.
    #[error("APRS-IS path contains more than one Q-construct")]
    MultipleQConstructs,
    /// An asterisk stands behind a Q-construct, which no digipeater repeats.
    #[error("APRS-IS Q-construct {value:?} has an asterisk")]
    RepeatedQConstruct {
        /// The Q-construct with its asterisk.
        value: String,
    },
}

/// The name of a station or server on APRS-IS, such as `N0CALL-TS`.
///
/// It has at most nine ASCII characters: letters and digits, and then perhaps a
/// hyphen with an SSID of one or two letters or digits, but not `0`. The name
/// of a source has at least three characters in front of the hyphen. An address
/// on the radio is narrower: its SSID is a number up to 15.
///
/// The case of the letters stays as it is.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AprsIsIdentity(Box<str>);

impl AprsIsIdentity {
    /// Make a name for a place in a packet.
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsLineError::InvalidIdentity`] with the rule that `value`
    /// breaks.
    pub fn new(value: &str, field: AprsIsAddressField) -> Result<Self, AprsIsLineError> {
        let invalid = |reason| AprsIsLineError::InvalidIdentity {
            field,
            value: value.to_owned(),
            reason,
        };

        if value.len() > 9 {
            return Err(invalid("identity exceeds 9 ASCII characters"));
        }
        let (base, suffix) = value
            .split_once('-')
            .map_or((value, None), |(base, suffix)| (base, Some(suffix)));
        let minimum = if field == AprsIsAddressField::Source {
            3
        } else {
            1
        };
        if base.len() < minimum {
            return Err(invalid(if field == AprsIsAddressField::Source {
                "source base must contain at least 3 alphanumeric characters"
            } else {
                "identity base must contain at least 1 alphanumeric character"
            }));
        }
        if !base.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err(invalid(
                "base must contain only ASCII alphanumeric characters",
            ));
        }
        if value.matches('-').count() > 1 {
            return Err(invalid("identity may contain only one SSID separator"));
        }
        if let Some(suffix) = suffix {
            if !(1..=2).contains(&suffix.len()) {
                return Err(invalid("SSID must contain 1 or 2 characters"));
            }
            if !suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
                return Err(invalid(
                    "SSID must contain only ASCII alphanumeric characters",
                ));
            }
            if suffix == "0" {
                return Err(invalid("SSID zero must be omitted"));
            }
        }

        Ok(Self(value.into()))
    }

    /// Return the name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Return the name without its SSID.
    #[must_use]
    pub fn base(&self) -> &str {
        self.0
            .split_once('-')
            .map_or(self.as_str(), |(base, _)| base)
    }
}

impl fmt::Display for AprsIsIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl AsRef<str> for AprsIsIdentity {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// Return whether a name in a packet is `TCPIP` or `TCPXX`, the marks of a
/// packet from the internet. An SSID, an asterisk and the case of the letters
/// do not matter.
///
/// For a gateway, a station is on the internet when its packet on APRS-IS has
/// such a mark ([`AprsIsLine::is_from_internet`]), and also when it transmits a
/// packet inside another one with such a name in the path.
///
/// ```
/// use aprs_is::is_internet_marker;
///
/// assert!(is_internet_marker("TCPIP*"));
/// assert!(!is_internet_marker("WIDE1-1"));
/// ```
#[must_use]
pub fn is_internet_marker(name: &str) -> bool {
    let base = name.split(['-', '*']).next().unwrap_or_default();
    base.eq_ignore_ascii_case("TCPIP") || base.eq_ignore_ascii_case("TCPXX")
}

/// A name in the path of a packet, with its asterisk if it has one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AprsIsRouteEntry {
    identity: AprsIsIdentity,
    has_repeated: bool,
}

impl AprsIsRouteEntry {
    /// Return the name without its asterisk.
    #[must_use]
    pub const fn identity(&self) -> &AprsIsIdentity {
        &self.identity
    }

    /// Return whether an asterisk stands behind the name.
    #[must_use]
    pub const fn has_repeated(&self) -> bool {
        self.has_repeated
    }
}

impl fmt::Display for AprsIsRouteEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.identity.fmt(formatter)?;
        if self.has_repeated {
            formatter.write_char('*')?;
        }
        Ok(())
    }
}

/// One part of the path of a packet.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AprsIsPathElement {
    /// A station, a server or a mark such as `TCPIP*`.
    Route(AprsIsRouteEntry),
    /// How the packet came to APRS-IS.
    QConstruct(QConstruct),
}

impl fmt::Display for AprsIsPathElement {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Route(route) => route.fmt(formatter),
            Self::QConstruct(construct) => construct.fmt(formatter),
        }
    }
}

/// A packet from a server, `SOURCE>DESTINATION,PATH:INFORMATION`.
///
/// ```
/// use aprs_is::{AprsIsLine, QConstruct};
///
/// let line = AprsIsLine::parse("W1AW-3>APZ001,WIDE1-1*,qAR,N0CALL-10:>On the radio")?;
/// assert_eq!(line.source().as_str(), "W1AW-3");
/// assert_eq!(line.qconstruct(), Some(QConstruct::QAR));
/// assert_eq!(line.information(), b">On the radio");
/// # Ok::<(), aprs_is::AprsIsLineError>(())
/// ```
///
/// The information is bytes, which need not be UTF-8. The crate
/// [`aprs`](https://github.com/swiftraccoon/kenwood/tree/main/crates/aprs)
/// reads it.
///
/// An asterisk marks only the name in front of it. In the text of a packet from
/// the radio it also marks all digipeaters before that
/// ([`Ax25Packet::from_text`](ax25_codec::Ax25Packet::from_text)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AprsIsLine {
    source: AprsIsIdentity,
    destination: AprsIsIdentity,
    path: Vec<AprsIsPathElement>,
    information: Box<[u8]>,
}

impl AprsIsLine {
    /// Read a line, with or without its line end: `LF`, or `CR` and `LF`.
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsLineError`] with what is wrong.
    pub fn parse(bytes: impl AsRef<[u8]>) -> Result<Self, AprsIsLineError> {
        let supplied = bytes.as_ref();
        let body = supplied
            .strip_suffix(b"\r\n")
            .or_else(|| supplied.strip_suffix(b"\n"))
            .unwrap_or(supplied);

        if body.is_empty() {
            return Err(AprsIsLineError::Empty);
        }
        if body.first() == Some(&b'#') {
            return Err(AprsIsLineError::Comment);
        }
        if let Some((index, &byte)) = body
            .iter()
            .enumerate()
            .find(|(_, byte)| matches!(byte, b'\r' | b'\n'))
        {
            return Err(AprsIsLineError::EmbeddedNewline { index, byte });
        }

        let text = PacketText::parse(body)?;
        let source = AprsIsIdentity::new(text.source(), AprsIsAddressField::Source)?;
        let destination = AprsIsIdentity::new(text.destination(), AprsIsAddressField::Destination)?;
        let mut path = Vec::new();
        let mut qconstruct = None;
        for element in text.path() {
            if let Some(construct) = QConstruct::from_path_element(element) {
                if element != construct.as_str() {
                    return Err(AprsIsLineError::RepeatedQConstruct {
                        value: element.to_owned(),
                    });
                }
                if qconstruct.replace(construct).is_some() {
                    return Err(AprsIsLineError::MultipleQConstructs);
                }
                path.push(AprsIsPathElement::QConstruct(construct));
                continue;
            }
            let (name, has_repeated) = element
                .strip_suffix('*')
                .map_or((element, false), |name| (name, true));
            path.push(AprsIsPathElement::Route(AprsIsRouteEntry {
                identity: AprsIsIdentity::new(name, AprsIsAddressField::Path)?,
                has_repeated,
            }));
        }

        Ok(Self {
            source,
            destination,
            path,
            information: text.information().into(),
        })
    }

    /// Return the name of the sender.
    #[must_use]
    pub const fn source(&self) -> &AprsIsIdentity {
        &self.source
    }

    /// Return the destination.
    #[must_use]
    pub const fn destination(&self) -> &AprsIsIdentity {
        &self.destination
    }

    /// Return the path.
    #[must_use]
    pub fn path(&self) -> &[AprsIsPathElement] {
        &self.path
    }

    /// Return the information, every byte behind the first `:`.
    #[must_use]
    pub fn information(&self) -> &[u8] {
        &self.information
    }

    /// Return the Q-construct of the path, if it has one.
    #[must_use]
    pub fn qconstruct(&self) -> Option<QConstruct> {
        self.path.iter().find_map(|element| match element {
            AprsIsPathElement::QConstruct(construct) => Some(*construct),
            AprsIsPathElement::Route(_) => None,
        })
    }

    /// Return whether `TCPIP*` or `TCPXX*` in the path marks a packet that its
    /// sender gave to APRS-IS itself. A Q-construct alone does not say so.
    #[must_use]
    pub fn is_from_internet(&self) -> bool {
        self.path.iter().any(|element| match element {
            AprsIsPathElement::Route(route) => {
                route.has_repeated && is_internet_marker(route.identity.as_str())
            }
            AprsIsPathElement::QConstruct(_) => false,
        })
    }

    /// Return whether a gateway must not transmit this packet: it is a query to
    /// all stations, whose information begins with `?`, or its path has
    /// `NOGATE`, `RFONLY`, `TCPXX`, `qAX` or `qAZ`. An SSID, an asterisk and the
    /// case of the letters do not matter.
    ///
    /// `TCPIP` is no reason, since every packet that a program sends to APRS-IS
    /// has it.
    #[must_use]
    pub fn blocks_gating_to_rf(&self) -> bool {
        self.information.starts_with(b"?")
            || self.path.iter().any(|element| match element {
                AprsIsPathElement::QConstruct(QConstruct::QAX | QConstruct::QAZ) => true,
                AprsIsPathElement::QConstruct(_) => false,
                AprsIsPathElement::Route(route) => matches_base_ignore_ascii_case(
                    route.identity(),
                    &["NOGATE", "RFONLY", "TCPXX", "qAX", "qAZ"],
                ),
            })
    }

    /// Write the names as they stand in front of the information.
    pub(crate) fn names(&self) -> String {
        let mut names = format!("{}>{}", self.source, self.destination);
        for element in &self.path {
            names.push(',');
            names.push_str(&element.to_string());
        }
        names
    }
}

fn matches_base_ignore_ascii_case(identity: &AprsIsIdentity, candidates: &[&str]) -> bool {
    candidates
        .iter()
        .any(|candidate| identity.base().eq_ignore_ascii_case(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_line_is_read_into_its_names_and_the_bytes_of_its_information() -> TestResult {
        let wire = b"N0CALL-7>APK005,WIDE1-1*,qAR,W1AW:`\xC1\x82\r\n";
        let parsed = AprsIsLine::parse(wire)?;

        assert_eq!(parsed.source().to_string(), "N0CALL-7");
        assert_eq!(parsed.destination().to_string(), "APK005");
        assert_eq!(parsed.path().len(), 3);
        assert_eq!(
            parsed.path().first().map(ToString::to_string).as_deref(),
            Some("WIDE1-1*")
        );
        assert_eq!(
            parsed.path().get(1),
            Some(&AprsIsPathElement::QConstruct(QConstruct::QAR))
        );
        assert_eq!(
            parsed.path().get(2).map(ToString::to_string).as_deref(),
            Some("W1AW")
        );
        assert_eq!(parsed.information(), b"`\xC1\x82");
        assert_eq!(parsed.qconstruct(), Some(QConstruct::QAR));
        Ok(())
    }

    #[test]
    fn the_path_and_the_information_can_be_empty() -> TestResult {
        let parsed = AprsIsLine::parse("N0CALL>APK005:")?;
        assert_eq!(parsed.path(), []);
        assert_eq!(parsed.information(), b"");
        assert_eq!(parsed.qconstruct(), None);
        Ok(())
    }

    #[test]
    fn a_line_without_a_separator_or_with_an_empty_name_is_refused() {
        assert_eq!(
            AprsIsLine::parse("no header separator"),
            Err(PacketTextError::MissingSeparator(':').into()),
            "a line without `:`"
        );
        assert_eq!(
            AprsIsLine::parse("ONLYDEST:no source separator"),
            Err(PacketTextError::MissingSeparator('>').into()),
            "a line without `>`"
        );
        assert!(
            matches!(
                AprsIsLine::parse("N0CALL>APK005,:data"),
                Err(AprsIsLineError::InvalidIdentity {
                    field: AprsIsAddressField::Path,
                    value,
                    ..
                }) if value.is_empty()
            ),
            "an empty name in the path"
        );
    }

    #[test]
    fn an_asterisk_marks_only_its_own_name() -> TestResult {
        let parsed = AprsIsLine::parse("N0CALL>APRS,WIDE1-1,WIDE2*,WIDE3-1:data")?;
        let marks: Vec<_> = parsed
            .path()
            .iter()
            .map(|element| {
                matches!(element, AprsIsPathElement::Route(route) if route.has_repeated())
            })
            .collect();
        assert_eq!(marks, [false, true, false], "{parsed:?}");
        Ok(())
    }

    #[test]
    fn only_the_line_end_is_left_out() {
        for (line, body) in [
            (b"a b \r\n".as_slice(), b"a b ".as_slice()),
            (b"a\r\nb\n\r\r", b"a\r\nb"),
            (b"a", b"a"),
            (b"\r\n", b""),
            (b"", b""),
        ] {
            assert_eq!(without_line_end(line), body, "{}", line.escape_ascii());
        }
    }

    #[test]
    fn a_line_end_inside_the_line_is_refused() {
        for line in [
            b"N0CALL>APK005:hello\r\nEVIL>APRS:forged\r\n".as_slice(),
            b"N0CALL>APK005:hello\rworld".as_slice(),
            b"N0CALL>APK005:hello\nworld".as_slice(),
        ] {
            assert!(
                matches!(
                    AprsIsLine::parse(line),
                    Err(AprsIsLineError::EmbeddedNewline { .. })
                ),
                "accepted {}",
                line.escape_ascii()
            );
        }
    }

    #[test]
    fn a_name_with_a_control_character_or_without_ascii_is_refused() {
        for invalid in [
            "NØCALL>APK005:data",
            "N0CALL>AP\u{0001}005:data",
            "N0CALL>APK005,WIDE\u{007f}:data",
            "N0CALL>APK005,WIDÉ:data",
        ] {
            assert!(AprsIsLine::parse(invalid).is_err(), "accepted {invalid:?}");
        }
    }

    #[test]
    fn a_name_that_breaks_a_rule_is_refused() {
        for invalid in [
            "N0CALL-0>APK005:data",
            "NO>APK005:data",
            "N0CALL>APK005,WIDE1-ABC:data",
            "N0CALL>APK005,WIDE1-1**:data",
            "N0CALL>APK005,qAR*:data",
            "N0CALL>APK005,qAR,qAC:data",
        ] {
            assert!(AprsIsLine::parse(invalid).is_err(), "accepted {invalid:?}");
        }
    }

    #[test]
    fn a_name_can_have_letters_in_its_ssid_and_keeps_its_case() -> TestResult {
        let parsed = AprsIsLine::parse("N0CALL-TS>aprs,TCPIP*,qAC,N0CALL-JS:data")?;
        assert_eq!(
            parsed.source().as_str(),
            "N0CALL-TS",
            "source with two letters for the SSID"
        );
        assert_eq!(
            parsed.destination().as_str(),
            "aprs",
            "the letters keep their case"
        );
        let path: Vec<_> = parsed.path().iter().map(ToString::to_string).collect();
        assert_eq!(path, ["TCPIP*", "qAC", "N0CALL-JS"], "names in the path");
        Ok(())
    }

    #[test]
    fn a_packet_from_the_internet_has_its_mark_with_an_asterisk() -> TestResult {
        for path in [
            "TCPIP*",
            "tcpip*,qAC,T2TEST",
            "tcpxx-1*,qAX,T2TEST",
            "WIDE1-1,TCPIP*,qAC,T2TEST",
        ] {
            let line = AprsIsLine::parse(format!("W1AW>APRS,{path}:>text"))?;
            assert!(line.is_from_internet(), "{path}");
        }
        for path in ["TCPIP", "TCPIPX*", "WIDE1-1*,qAR,N0CALL", "TCPIP,WIDE1*"] {
            let line = AprsIsLine::parse(format!("W1AW>APRS,{path}:>text"))?;
            assert!(!line.is_from_internet(), "{path}");
        }
        let others = AprsIsLine::parse("TCPIP>TCPXX,qAC,T2TEST:>text")?;
        assert!(
            !others.is_from_internet(),
            "only a name in the path is a mark"
        );
        Ok(())
    }

    #[test]
    fn a_marked_packet_must_not_be_transmitted() -> TestResult {
        for marker in [
            "NOGATE",
            "nogate-1*",
            "RFONLY-AA",
            "TCPXX*",
            "TCPXX-15*",
            "qAX",
            "qAX-1*",
            "qAZ",
        ] {
            let parsed = AprsIsLine::parse(format!("SRC>B,{marker}:data"))?;
            assert!(parsed.blocks_gating_to_rf(), "{marker} forbids it");
        }
        for allowed in ["WIDE1-1", "TCPIP", "TCPIP*", "TCPIP-1*", "qAC"] {
            let parsed = AprsIsLine::parse(format!("SRC>B,{allowed}:data"))?;
            assert!(
                !parsed.blocks_gating_to_rf(),
                "{allowed} does not forbid it"
            );
        }
        Ok(())
    }

    #[test]
    fn a_query_to_all_stations_must_not_be_transmitted() -> TestResult {
        let to_all = AprsIsLine::parse("W1AW>APRS,TCPIP*,qAC,T2TEST:?APRS?")?;
        assert!(to_all.blocks_gating_to_rf(), "{to_all:?}");
        let to_one = AprsIsLine::parse("W1AW>APRS,TCPIP*,qAC,T2TEST::N0CALL   :?APRSP")?;
        assert!(
            !to_one.blocks_gating_to_rf(),
            "a query to one station is a message: {to_one:?}"
        );
        Ok(())
    }
}
