//! Q-constructs, and the way of a packet from the radio to APRS-IS.

use std::fmt;

use ax25_codec::{Ax25Address, Ax25Packet};

use crate::line::{AprsIsLine, AprsIsLineError, is_internet_marker, without_line_end};
use crate::uplink::{AprsIsUplinkLine, AprsIsUplinkLineError};

/// How a packet came to APRS-IS ([rules](https://www.aprs-is.net/q.aspx)).
///
/// It stands in the path, in front of the name of a gateway or server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QConstruct {
    /// `qAC`: a server received it from its sender, whose login is verified.
    QAC,
    /// `qAX`: a server received it from its sender, whose login is not
    /// verified. It is deprecated.
    QAX,
    /// `qAU`: a server received it by UDP.
    QAU,
    /// `qAo`: a gateway passed it on through a client-only port of a server.
    QAo,
    /// `qAO`: a gateway that transmits no messages passed it on, or it came
    /// through a client-only port and not from its sender.
    QAO,
    /// `qAS`: a server made it, or received it from another server without a
    /// Q-construct.
    QAS,
    /// `qAr`: a gateway passed it on with the old mark `,I` in the path, and it
    /// came through another server.
    QAr,
    /// `qAR`: a gateway with a verified login passed it on from the radio.
    QAR,
    /// `qAZ`: a command between a server and a client, which nobody passes on.
    QAZ,
    /// `qAI`: a packet that shows its way. Each server adds its name to the
    /// path.
    QAI,
}

impl QConstruct {
    /// Return the three characters in the path.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::QAC => "qAC",
            Self::QAX => "qAX",
            Self::QAU => "qAU",
            Self::QAo => "qAo",
            Self::QAO => "qAO",
            Self::QAS => "qAS",
            Self::QAr => "qAr",
            Self::QAR => "qAR",
            Self::QAZ => "qAZ",
            Self::QAI => "qAI",
        }
    }

    /// Read a name of a path, with or without an asterisk behind it. The case of
    /// the letters matters. Return `None` for a name that is no Q-construct.
    #[must_use]
    pub fn from_path_element(s: &str) -> Option<Self> {
        let s = s.strip_suffix('*').unwrap_or(s);
        match s {
            "qAC" => Some(Self::QAC),
            "qAX" => Some(Self::QAX),
            "qAU" => Some(Self::QAU),
            "qAo" => Some(Self::QAo),
            "qAO" => Some(Self::QAO),
            "qAS" => Some(Self::QAS),
            "qAr" => Some(Self::QAr),
            "qAR" => Some(Self::QAR),
            "qAZ" => Some(Self::QAZ),
            "qAI" => Some(Self::QAI),
            _ => None,
        }
    }
}

impl fmt::Display for QConstruct {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a gateway must not pass a packet from the radio on to APRS-IS
/// ([rules](https://www.aprs-is.net/IGating.aspx)).
///
/// Each rule holds for the packet that was heard, and for the packet inside of
/// a third-party packet.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum IGateError {
    /// The frame is no APRS packet ([`Ax25Packet::is_ui_without_layer_3`]).
    #[error("frame is no APRS packet (UI frame without layer 3)")]
    NotAprs,
    /// The source is `TCPIP` or `TCPXX`: the packet came from APRS-IS.
    #[error("source callsign is TCPIP/TCPXX (packet came from APRS-IS)")]
    SourceIsInternet,
    /// `NOGATE` is in the path: the sender does not want it on APRS-IS.
    #[error("path contains NOGATE marker")]
    PathBlocksGating,
    /// `RFONLY` is in the path: the sender wants it on the radio only.
    #[error("path contains RFONLY marker")]
    PathIsRfOnly,
    /// `TCPIP`, `TCPXX` or a Q-construct is in the path: the packet came from
    /// APRS-IS.
    #[error("path contains TCPIP, TCPXX or a Q-construct (packet came from APRS-IS)")]
    PathAlreadyGated,
    /// The gateway itself is in the path.
    #[error("IGate's callsign is in the path (loop)")]
    LoopDetected,
    /// The information begins with `?`: a query to all stations that hear it.
    /// One to a single station is a message, and is passed on.
    #[error("info field begins with '?' (query to all stations)")]
    GenericQuery,
    /// The information begins with `}`, and the text behind it is no packet.
    #[error("no packet inside the third-party packet: {0}")]
    InvalidThirdPartyPacket(#[source] AprsIsLineError),
    /// The packet inside of a third-party packet has one more inside.
    #[error("third-party packet inside a third-party packet")]
    NestedThirdPartyPacket,
}

/// Why a gateway has no line for a packet from the radio.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum IGateFormatError {
    /// It must not pass the packet on.
    #[error("RF packet is not eligible for APRS-IS gating: {0}")]
    GatingRefused(#[from] IGateError),

    /// The packet is too long for a line, has a line end inside, or has a
    /// source with less than three characters.
    #[error("RF packet cannot form a safe APRS-IS uplink line: {0}")]
    InvalidUplinkLine(#[from] AprsIsUplinkLineError),

    /// The gateway has no address that could go into the path.
    #[error("IGate has no station identity to embed in the q-construct path")]
    MissingIdentity,
}

/// Whether a gateway can transmit a message to the station that it heard.
///
/// It needs a verified login in both cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IGateMessaging {
    /// It can: `qAR`.
    Bidirectional,
    /// It cannot, because it does not transmit or the station is out of its
    /// reach: `qAO`.
    ReceiveOnly,
}

impl IGateMessaging {
    /// Return the Q-construct that says so.
    #[must_use]
    pub const fn qconstruct(self) -> QConstruct {
        match self {
            Self::Bidirectional => QConstruct::QAR,
            Self::ReceiveOnly => QConstruct::QAO,
        }
    }
}

impl AprsIsUplinkLine {
    /// Make the line with which the gateway `igate` passes a packet from the
    /// radio on to APRS-IS.
    ///
    /// ```
    /// use aprs_is::{AprsIsUplinkLine, IGateMessaging};
    /// use ax25_codec::Ax25Packet;
    ///
    /// let heard = Ax25Packet::from_text(b"W1AW-3>APZ001,WIDE1-1*:>On the radio")?;
    /// let gateway = "N0CALL-10".parse()?;
    /// let line = AprsIsUplinkLine::gated_from_rf(&heard, &gateway, IGateMessaging::ReceiveOnly)?;
    /// assert_eq!(
    ///     line.as_bytes(),
    ///     b"W1AW-3>APZ001,WIDE1-1*,qAO,N0CALL-10:>On the radio\r\n",
    /// );
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// The Q-construct of `messaging` and the address of the gateway go to the
    /// end of the path. All else stays as it is: every digipeater, used or not,
    /// and every byte of the information, except a line end behind it, which
    /// some TNCs send.
    ///
    /// Another gateway can transmit a packet from its network inside one of its
    /// own, a third-party packet, whose information begins with `}` (APRS 1.2,
    /// chapter 17). Only the packet inside is passed on, without the addresses
    /// of the one around it:
    ///
    /// ```
    /// # use aprs_is::{AprsIsUplinkLine, IGateMessaging};
    /// # use ax25_codec::Ax25Packet;
    /// let heard = Ax25Packet::from_text(
    ///     b"N0CALL-3>APZ001,WIDE1-1*:}W1AW-3>APZ001,HF,N0CALL-3*:>On another band",
    /// )?;
    /// let gateway = "N0CALL-10".parse()?;
    /// let line = AprsIsUplinkLine::gated_from_rf(&heard, &gateway, IGateMessaging::ReceiveOnly)?;
    /// assert_eq!(
    ///     line.as_bytes(),
    ///     b"W1AW-3>APZ001,HF,N0CALL-3*,qAO,N0CALL-10:>On another band\r\n",
    /// );
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`IGateFormatError::GatingRefused`] with the rule that forbids
    /// it, and [`IGateFormatError::InvalidUplinkLine`] if a `CR` or `LF` stands
    /// inside the information, the source has less than three characters or the
    /// line is longer than [`MAX_IS_LINE_BYTES`](crate::MAX_IS_LINE_BYTES).
    pub fn gated_from_rf(
        packet: &Ax25Packet,
        igate: &Ax25Address,
        messaging: IGateMessaging,
    ) -> Result<Self, IGateFormatError> {
        if !packet.is_ui_without_layer_3() {
            return Err(IGateError::NotAprs.into());
        }
        let header = &packet.header;
        check_names(&header.source, &header.digipeaters, igate)?;
        let mut names = header.to_string();
        let mut information = without_line_end(packet.information());

        let inside;
        if let Some(text) = information.strip_prefix(b"}") {
            inside = AprsIsLine::parse(text).map_err(IGateError::InvalidThirdPartyPacket)?;
            check_names(inside.source(), inside.path(), igate)?;
            names = inside.names();
            information = inside.information();
        }
        match information.first() {
            Some(b'?') => return Err(IGateError::GenericQuery.into()),
            Some(b'}') => return Err(IGateError::NestedThirdPartyPacket.into()),
            _ => {}
        }

        let mut line = format!("{names},{},{igate}:", messaging.qconstruct()).into_bytes();
        line.extend_from_slice(information);
        Ok(Self::packet(line)?)
    }
}

/// Check the rules for the names in front of the information.
fn check_names(
    source: &impl fmt::Display,
    path: impl IntoIterator<Item = impl fmt::Display>,
    igate: &Ax25Address,
) -> Result<(), IGateError> {
    if is_internet_marker(&source.to_string()) {
        return Err(IGateError::SourceIsInternet);
    }
    let igate = igate.to_string();
    for name in path {
        let name = name.to_string();
        let name = name.trim_end_matches('*');
        let callsign = name.split('-').next().unwrap_or_default();
        if callsign.eq_ignore_ascii_case("NOGATE") {
            return Err(IGateError::PathBlocksGating);
        }
        if callsign.eq_ignore_ascii_case("RFONLY") {
            return Err(IGateError::PathIsRfOnly);
        }
        if is_internet_marker(name) || QConstruct::from_path_element(name).is_some() {
            return Err(IGateError::PathAlreadyGated);
        }
        if name.eq_ignore_ascii_case(&igate) {
            return Err(IGateError::LoopDetected);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use ax25_codec::{Ax25Control, Ax25Pid};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The line with which `N0CALL-7` passes a packet on.
    fn gate(
        packet: &[u8],
        messaging: IGateMessaging,
    ) -> Result<Result<Vec<u8>, IGateFormatError>, Box<dyn std::error::Error>> {
        let packet = Ax25Packet::from_text(packet)?;
        let line = AprsIsUplinkLine::gated_from_rf(&packet, &"N0CALL-7".parse()?, messaging);
        Ok(line.map(AprsIsUplinkLine::into_bytes))
    }

    #[test]
    fn qconstruct_round_trip() {
        let all = [
            QConstruct::QAC,
            QConstruct::QAX,
            QConstruct::QAU,
            QConstruct::QAo,
            QConstruct::QAO,
            QConstruct::QAS,
            QConstruct::QAr,
            QConstruct::QAR,
            QConstruct::QAZ,
            QConstruct::QAI,
        ];
        for q in all {
            assert_eq!(
                QConstruct::from_path_element(q.as_str()),
                Some(q),
                "round-trip failed for {q:?}"
            );
        }
        assert_eq!(QConstruct::from_path_element("WIDE1-1"), None);
    }

    #[test]
    fn a_q_construct_is_read_with_an_asterisk_behind_it() {
        assert_eq!(QConstruct::from_path_element("qAR*"), Some(QConstruct::QAR));
    }

    #[test]
    fn a_gated_packet_has_the_q_construct_and_the_igate_behind_its_path() -> TestResult {
        for (packet, bidirectional, receive_only) in [
            (
                b"W1AW>APK005:!4903.50N/07201.75W-".as_slice(),
                b"W1AW>APK005,qAR,N0CALL-7:!4903.50N/07201.75W-\r\n".as_slice(),
                b"W1AW>APK005,qAO,N0CALL-7:!4903.50N/07201.75W-\r\n".as_slice(),
            ),
            // Used and unused digipeaters.
            (
                b"W1AW>APK005,WIDE1-1*,WIDE2-2*,WIDE3-3:!data",
                b"W1AW>APK005,WIDE1-1*,WIDE2-2*,WIDE3-3,qAR,N0CALL-7:!data\r\n",
                b"W1AW>APK005,WIDE1-1*,WIDE2-2*,WIDE3-3,qAO,N0CALL-7:!data\r\n",
            ),
            // Bytes that are not UTF-8.
            (
                b"W1AW>APK005:`\xC1\x82X",
                b"W1AW>APK005,qAR,N0CALL-7:`\xC1\x82X\r\n",
                b"W1AW>APK005,qAO,N0CALL-7:`\xC1\x82X\r\n",
            ),
            // A query to one station is a message.
            (
                b"W1AW>APK005::N0CALL-3 :?APRSP",
                b"W1AW>APK005,qAR,N0CALL-7::N0CALL-3 :?APRSP\r\n",
                b"W1AW>APK005,qAO,N0CALL-7::N0CALL-3 :?APRSP\r\n",
            ),
        ] {
            assert_eq!(
                gate(packet, IGateMessaging::Bidirectional)?.as_deref(),
                Ok(bidirectional),
                "{} with messages in both directions",
                packet.escape_ascii()
            );
            assert_eq!(
                gate(packet, IGateMessaging::ReceiveOnly)?.as_deref(),
                Ok(receive_only),
                "{} without a way back to the radio",
                packet.escape_ascii()
            );
        }
        Ok(())
    }

    #[test]
    fn a_packet_is_refused_by_every_rule_also_inside_another_one() -> TestResult {
        for (packet, reason) in [
            ("TCPIP>APK005:test", IGateError::SourceIsInternet),
            ("TCPXX-1>APK005:test", IGateError::SourceIsInternet),
            (
                "W1AW>APK005,WIDE1-1*,NOGATE:test",
                IGateError::PathBlocksGating,
            ),
            ("W1AW>APK005,RFONLY*:test", IGateError::PathIsRfOnly),
            ("W1AW>APK005,TCPIP*:test", IGateError::PathAlreadyGated),
            ("W1AW>APK005,TCPXX*:test", IGateError::PathAlreadyGated),
            ("W1AW>APK005,N0CALL-7*:test", IGateError::LoopDetected),
            ("W1AW>APK005:?APRS?", IGateError::GenericQuery),
        ] {
            let inside = format!("N0CALL-3>APK005,WIDE1-1*:}}{packet}");
            for heard in [packet, &inside] {
                assert_eq!(
                    gate(heard.as_bytes(), IGateMessaging::Bidirectional)?,
                    Err(reason.clone().into()),
                    "{heard}"
                );
            }
        }
        let other_ssid = gate(b"W1AW>APK005,N0CALL-8*:test", IGateMessaging::Bidirectional)?;
        assert!(
            other_ssid.is_ok(),
            "another station of the same operator is no loop: {other_ssid:?}"
        );
        Ok(())
    }

    #[test]
    fn of_a_third_party_packet_only_the_one_inside_is_passed_on() -> TestResult {
        for (inside, line) in [
            (
                b"W1AW>APK005,HF,N0CALL-3*:>text".as_slice(),
                b"W1AW>APK005,HF,N0CALL-3*,qAR,N0CALL-7:>text\r\n".as_slice(),
            ),
            // The names need not be AX.25 addresses.
            (
                b"W1AW-TS>apk005,Gate2:>text",
                b"W1AW-TS>apk005,Gate2,qAR,N0CALL-7:>text\r\n",
            ),
            // Separators and bytes that are not UTF-8 in the information.
            (
                b"W1AW>APK005:`\xC1\x82X>a:b,c}?",
                b"W1AW>APK005,qAR,N0CALL-7:`\xC1\x82X>a:b,c}?\r\n",
            ),
            (
                b"W1AW>APK005:>text\r\n",
                b"W1AW>APK005,qAR,N0CALL-7:>text\r\n",
            ),
        ] {
            let heard = [b"N0CALL-3>APK005,WIDE1-1*:}".as_slice(), inside].concat();
            assert_eq!(
                gate(&heard, IGateMessaging::Bidirectional)?.as_deref(),
                Ok(line),
                "{}",
                heard.escape_ascii()
            );
        }
        Ok(())
    }

    #[test]
    fn a_third_party_packet_is_refused_for_the_names_of_either_packet() -> TestResult {
        for (heard, reason) in [
            (
                "N0CALL-3>APK005,NOGATE:}W1AW>APK005:test",
                IGateError::PathBlocksGating,
            ),
            (
                "N0CALL-3>APK005,RFONLY:}W1AW>APK005:test",
                IGateError::PathIsRfOnly,
            ),
            (
                "N0CALL-3>APK005,TCPIP*:}W1AW>APK005:test",
                IGateError::PathAlreadyGated,
            ),
            (
                "N0CALL-3>APK005,N0CALL-7*:}W1AW>APK005:test",
                IGateError::LoopDetected,
            ),
            // Names that are no AX.25 addresses.
            (
                "N0CALL-3>APK005:}W1AW>APK005,nogate-x*:test",
                IGateError::PathBlocksGating,
            ),
            (
                "N0CALL-3>APK005:}W1AW>APK005,rfonly:test",
                IGateError::PathIsRfOnly,
            ),
            (
                "N0CALL-3>APK005:}W1AW>APK005,qAR,N0CALL-8:test",
                IGateError::PathAlreadyGated,
            ),
            (
                "N0CALL-3>APK005:}W1AW>APK005,n0call-7*:test",
                IGateError::LoopDetected,
            ),
        ] {
            assert_eq!(
                gate(heard.as_bytes(), IGateMessaging::Bidirectional)?,
                Err(reason.into()),
                "{heard}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_third_party_packet_inside_another_one_is_refused() -> TestResult {
        let heard = b"N0CALL-3>APK005:}N0CALL-4>APK005:}W1AW>APK005:test";
        assert_eq!(
            gate(heard, IGateMessaging::Bidirectional)?,
            Err(IGateError::NestedThirdPartyPacket.into()),
            "{}",
            heard.escape_ascii()
        );
        Ok(())
    }

    #[test]
    fn a_third_party_packet_with_no_packet_inside_is_refused() -> TestResult {
        for inside in [
            "",
            "text",
            "W1AW>APK005",
            "W1AW:test",
            "W1>APK005:test",
            "W1AW 1>APK005:test",
            "#W1AW>APK005:test",
            "W1AW>APK005,WIDE1-1,:test",
            "W1AW>APK005:two\rlines",
        ] {
            let heard = format!("N0CALL-3>APK005:}}{inside}");
            let line = gate(heard.as_bytes(), IGateMessaging::Bidirectional)?;
            assert!(
                matches!(
                    line,
                    Err(IGateFormatError::GatingRefused(
                        IGateError::InvalidThirdPartyPacket(_)
                    ))
                ),
                "{heard:?}: {line:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn only_aprs_frames_are_gated() -> TestResult {
        let igate = "N0CALL-7".parse()?;
        let header = Ax25Packet::from_text(b"W1AW>APK005:")?.header;
        for (control, protocol, gated) in [
            (0x03, Some(Ax25Pid::NoLayer3), true),
            (0x13, Some(Ax25Pid::NoLayer3), true),
            (0x03, Some(Ax25Pid::Ip), false),
            (0x00, Some(Ax25Pid::NoLayer3), false),
            (0x3F, None, false),
        ] {
            let packet = Ax25Packet::new(
                header.clone(),
                Ax25Control::from(control),
                protocol,
                Vec::new(),
            )?;
            let result =
                AprsIsUplinkLine::gated_from_rf(&packet, &igate, IGateMessaging::Bidirectional);
            if gated {
                assert!(result.is_ok(), "{packet}: {result:?}");
            } else {
                assert_eq!(result, Err(IGateError::NotAprs.into()), "{packet}");
            }
        }
        Ok(())
    }

    #[test]
    fn only_the_line_end_of_the_tnc_is_left_out() -> TestResult {
        for terminated in [
            b"W1AW>APK005:>status\r".as_slice(),
            b"W1AW>APK005:>status\n",
            b"W1AW>APK005:>status\r\n",
        ] {
            assert_eq!(
                gate(terminated, IGateMessaging::Bidirectional)?.as_deref(),
                Ok(b"W1AW>APK005,qAR,N0CALL-7:>status\r\n".as_slice()),
                "{}",
                terminated.escape_ascii()
            );
        }
        let injected = gate(
            b"W1AW>APK005:>status\r\nEVIL>APRS:forged\r",
            IGateMessaging::Bidirectional,
        )?;
        assert!(
            matches!(
                injected,
                Err(IGateFormatError::InvalidUplinkLine(
                    AprsIsUplinkLineError::EmbeddedNewline { .. }
                ))
            ),
            "{injected:?}"
        );
        Ok(())
    }

    #[test]
    fn a_gated_line_keeps_the_limit_of_aprs_is() -> TestResult {
        let added = b",qAR,N0CALL-7".len() + b"\r\n".len();
        let mut packet = b"W1AW>APK005:".to_vec();
        packet.resize(crate::MAX_IS_LINE_BYTES - added, b'A');
        let maximum = gate(&packet, IGateMessaging::Bidirectional)??;
        assert_eq!(maximum.len(), crate::MAX_IS_LINE_BYTES, "the longest line");

        packet.push(b'A');
        let oversized = gate(&packet, IGateMessaging::Bidirectional)?;
        assert!(
            matches!(
                oversized,
                Err(IGateFormatError::InvalidUplinkLine(
                    AprsIsUplinkLineError::TooLong { .. }
                ))
            ),
            "{oversized:?}"
        );
        Ok(())
    }
}
