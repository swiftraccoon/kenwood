//! Lines for a server.

use std::borrow::Cow;

use ax25_codec::Ax25Packet;

use crate::line::AprsIsLine;

/// The most bytes that a line for a server can have, with its line end
/// ([rule](https://www.aprs-is.net/Connecting.aspx)).
pub const MAX_IS_LINE_BYTES: usize = 512;

/// What is wrong with a line for a server.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AprsIsUplinkLineError {
    /// The frame is no APRS packet ([`Ax25Packet::is_ui_without_layer_3`]).
    #[error("only a UI frame without layer 3 can be an APRS-IS packet")]
    NotAprs,

    /// A name in the packet cannot be one on APRS-IS.
    #[error("invalid APRS-IS packet: {0}")]
    InvalidPacket(#[from] crate::AprsIsLineError),

    /// The bytes do not end in `CR` and `LF`.
    #[error("APRS-IS uplink bytes must end with CRLF")]
    MissingCrlf,

    /// A `CR` or `LF` stands inside the line and would make two of it.
    #[error("APRS-IS uplink body contains framing byte 0x{byte:02X} at byte offset {offset}")]
    EmbeddedNewline {
        /// Where the byte is, counted from 0.
        offset: usize,
        /// The byte.
        byte: u8,
    },

    /// The line is longer than [`MAX_IS_LINE_BYTES`].
    #[error("APRS-IS uplink line is {actual} bytes; the maximum is {max}")]
    TooLong {
        /// The bytes that the line has, with its line end.
        actual: usize,
        /// The bytes that it can have.
        max: usize,
    },
}

/// A line for a server: at most [`MAX_IS_LINE_BYTES`] bytes, with a `CR` and
/// `LF` at the end and none inside. It need not be UTF-8.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AprsIsUplinkLine(Vec<u8>);

impl AprsIsUplinkLine {
    /// Make the line of a packet of this station.
    ///
    /// Give such a packet the path `TCPIP*`. A packet that was heard on the
    /// radio needs [`Self::gated_from_rf`].
    ///
    /// ```
    /// use aprs_is::AprsIsUplinkLine;
    /// use ax25_codec::Ax25Packet;
    ///
    /// let packet = Ax25Packet::from_text(b"N0CALL-7>APZ001,TCPIP*:>On the internet")?;
    /// let line = AprsIsUplinkLine::from_packet(&packet)?;
    /// assert_eq!(line.as_bytes(), b"N0CALL-7>APZ001,TCPIP*:>On the internet\r\n");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsUplinkLineError::NotAprs`] for a frame that is no APRS
    /// packet, [`AprsIsUplinkLineError::InvalidPacket`] for a source with less
    /// than three characters, and the errors of [`Self::from_body_bytes`].
    pub fn from_packet(packet: &Ax25Packet) -> Result<Self, AprsIsUplinkLineError> {
        Self::packet(packet.to_text().ok_or(AprsIsUplinkLineError::NotAprs)?)
    }

    /// Make a line of the bytes of a packet.
    pub(crate) fn packet(body: Vec<u8>) -> Result<Self, AprsIsUplinkLineError> {
        let line = Self::from_body_bytes(body)?;
        let _packet = AprsIsLine::parse(line.body_bytes())?;
        Ok(line)
    }

    /// Make a line of the bytes in front of its line end.
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsUplinkLineError::EmbeddedNewline`] for a `CR` or `LF` in
    /// `body`, and [`AprsIsUplinkLineError::TooLong`] for more than 510 bytes.
    pub fn from_body_bytes<'bytes, B: Into<Cow<'bytes, [u8]>>>(
        body: B,
    ) -> Result<Self, AprsIsUplinkLineError> {
        let body = body.into();
        let wire_len = body
            .len()
            .checked_add(2)
            .ok_or(AprsIsUplinkLineError::TooLong {
                actual: usize::MAX,
                max: MAX_IS_LINE_BYTES,
            })?;
        if wire_len > MAX_IS_LINE_BYTES {
            return Err(AprsIsUplinkLineError::TooLong {
                actual: wire_len,
                max: MAX_IS_LINE_BYTES,
            });
        }
        validate_body(&body)?;
        let mut wire = body.into_owned();
        wire.reserve(2);
        wire.extend_from_slice(b"\r\n");
        Ok(Self(wire))
    }

    /// Make a line of all its bytes, with the line end.
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsUplinkLineError::MissingCrlf`] without a `CR` and `LF` at
    /// the end, [`AprsIsUplinkLineError::EmbeddedNewline`] for another one in
    /// front of them, and [`AprsIsUplinkLineError::TooLong`] for more than
    /// [`MAX_IS_LINE_BYTES`].
    pub fn from_wire_bytes<'bytes, B: Into<Cow<'bytes, [u8]>>>(
        wire: B,
    ) -> Result<Self, AprsIsUplinkLineError> {
        let wire = wire.into();
        if wire.len() > MAX_IS_LINE_BYTES {
            return Err(AprsIsUplinkLineError::TooLong {
                actual: wire.len(),
                max: MAX_IS_LINE_BYTES,
            });
        }
        let Some(body) = wire.strip_suffix(b"\r\n") else {
            return Err(AprsIsUplinkLineError::MissingCrlf);
        };
        validate_body(body)?;
        Ok(Self(wire.into_owned()))
    }

    /// Return the bytes with the line end.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Return the bytes without the line end.
    #[must_use]
    pub fn body_bytes(&self) -> &[u8] {
        self.0
            .strip_suffix(b"\r\n")
            .unwrap_or_else(|| unreachable!("AprsIsUplinkLine always stores CRLF framing"))
    }

    /// Return the bytes with the line end, without copying them.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

impl AsRef<[u8]> for AprsIsUplinkLine {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl From<AprsIsUplinkLine> for Vec<u8> {
    fn from(line: AprsIsUplinkLine) -> Self {
        line.into_bytes()
    }
}

fn validate_body(body: &[u8]) -> Result<(), AprsIsUplinkLineError> {
    if let Some((offset, &byte)) = body
        .iter()
        .enumerate()
        .find(|(_, byte)| matches!(byte, b'\r' | b'\n'))
    {
        return Err(AprsIsUplinkLineError::EmbeddedNewline { offset, byte });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn owned_wire_and_body_inputs_keep_their_allocations() -> TestResult {
        let wire = b"N0CALL>APRS:exact\r\n".to_vec();
        let pointer = wire.as_ptr();
        let line = AprsIsUplinkLine::from_wire_bytes(wire)?;
        assert_eq!(line.as_bytes().as_ptr(), pointer);
        let mut body = Vec::with_capacity(64);
        body.extend_from_slice(b"N0CALL>APRS:exact");
        let pointer = body.as_ptr();
        let line = AprsIsUplinkLine::from_body_bytes(body)?;
        assert_eq!(line.as_bytes().as_ptr(), pointer);
        assert_eq!(line.as_bytes(), b"N0CALL>APRS:exact\r\n");
        Ok(())
    }

    #[test]
    fn a_packet_is_sent_as_its_text() -> TestResult {
        let packet = Ax25Packet::from_text(b"N0CALL-7>APRS,TCPIP*:`\xC1\x82")?;
        assert_eq!(
            AprsIsUplinkLine::from_packet(&packet)?.as_bytes(),
            b"N0CALL-7>APRS,TCPIP*:`\xC1\x82\r\n",
            "the information keeps its bytes"
        );
        Ok(())
    }

    #[test]
    fn a_packet_that_aprs_is_does_not_accept_is_no_line() -> TestResult {
        let short_source = Ax25Packet::from_text(b"N0>APRS:data")?;
        let result = AprsIsUplinkLine::from_packet(&short_source);
        assert!(
            matches!(result, Err(AprsIsUplinkLineError::InvalidPacket(_))),
            "{result:?}"
        );

        let two_lines = Ax25Packet::from_text(b"N0CALL>APRS:data\r\nFORGED>X:x")?;
        let result = AprsIsUplinkLine::from_packet(&two_lines);
        assert!(
            matches!(result, Err(AprsIsUplinkLineError::EmbeddedNewline { .. })),
            "{result:?}"
        );

        let connect = Ax25Packet::new(
            short_source.header,
            ax25_codec::Ax25Control::from(0x3F),
            None,
            Vec::new(),
        )?;
        assert_eq!(
            AprsIsUplinkLine::from_packet(&connect),
            Err(AprsIsUplinkLineError::NotAprs),
            "a connect frame is no APRS packet"
        );
        Ok(())
    }

    #[test]
    fn body_constructor_preserves_non_utf8_bytes_and_adds_crlf() -> TestResult {
        let body = [
            b'N', b'0', b'C', b'A', b'L', b'L', b'>', b'A', b':', 0xC1, 0x82,
        ];
        let line = AprsIsUplinkLine::from_body_bytes(&body)?;

        let mut expected = body.to_vec();
        expected.extend_from_slice(b"\r\n");
        assert_eq!(line.body_bytes(), body);
        assert_eq!(line.as_bytes(), expected);
        Ok(())
    }

    #[test]
    fn a_line_to_send_ends_with_crlf() {
        for invalid in [
            b"N0CALL>APRS:test".as_slice(),
            b"N0CALL>APRS:test\n".as_slice(),
            b"N0CALL>APRS:test\r".as_slice(),
        ] {
            assert_eq!(
                AprsIsUplinkLine::from_wire_bytes(invalid),
                Err(AprsIsUplinkLineError::MissingCrlf)
            );
        }
    }

    #[test]
    fn embedded_framing_bytes_are_rejected_with_their_offset() {
        assert_eq!(
            AprsIsUplinkLine::from_body_bytes(b"good\r\nEVIL>X:forged"),
            Err(AprsIsUplinkLineError::EmbeddedNewline {
                offset: 4,
                byte: b'\r',
            })
        );
        assert_eq!(
            AprsIsUplinkLine::from_wire_bytes(b"good\r\n\r\n"),
            Err(AprsIsUplinkLineError::EmbeddedNewline {
                offset: 4,
                byte: b'\r',
            })
        );
    }

    #[test]
    fn length_limit_includes_crlf() -> TestResult {
        let maximum_body = vec![b'A'; MAX_IS_LINE_BYTES - 2];
        let maximum = AprsIsUplinkLine::from_body_bytes(&maximum_body)?;
        assert_eq!(maximum.as_bytes().len(), MAX_IS_LINE_BYTES);

        let oversized_body = vec![b'A'; MAX_IS_LINE_BYTES - 1];
        assert_eq!(
            AprsIsUplinkLine::from_body_bytes(&oversized_body),
            Err(AprsIsUplinkLineError::TooLong {
                actual: MAX_IS_LINE_BYTES + 1,
                max: MAX_IS_LINE_BYTES,
            })
        );
        Ok(())
    }
}
