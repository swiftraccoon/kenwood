// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The MMDVM frames that the radio sends and gets.
//!
//! In Reflector Terminal Mode (Menu 650) the TH-D75 exchanges MMDVM frames over
//! USB or Bluetooth instead of CAT lines. To find out, send
//! [`mmdvm_get_version_probe`] and read the answer. The radio is in this mode
//! only if a [`RadioFrame::Version`] comes. A first byte `0xE0` alone says
//! nothing.
//!
//! ```
//! use lodestar_core::{RadioFrame, RadioFrameReader, mmdvm_get_version_probe};
//!
//! assert_eq!(mmdvm_get_version_probe(), [0xE0, 0x03, 0x00]);
//!
//! // The answer of a modem.
//! let reader = RadioFrameReader::new();
//! let frames = reader.push(b"\xE0\x0E\x00\x01MMDVM 2018".to_vec());
//! assert_eq!(
//!     frames,
//!     [RadioFrame::Version {
//!         protocol: 1,
//!         description: "MMDVM 2018".to_owned(),
//!     }]
//! );
//! ```
//!
//! For what a reflector sends, the radio gets the frames of
//! [`mmdvm_header_frame`], [`mmdvm_voice_frame`] and [`mmdvm_end_frame`].
//!
//! [`mmdvm_core`] reads and writes the frames.

use std::sync::{Arc, Mutex, PoisonError};

use dstar_gateway_core::DstarHeader;
use mmdvm_core::{Command, FrameReader, MmdvmFrame, VersionResponse};

use crate::session::{ReflectorError, header_of, voice_of};

/// A frame from the radio.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RadioFrame {
    /// The radio begins a transmission. The callsigns are written as in
    /// `VoiceStart`.
    Header {
        /// MY: callsign of the speaker.
        mycall: String,
        /// The four characters behind MY.
        suffix: String,
        /// YOUR: whom the transmission is for, `CQCQCQ` for everyone.
        urcall: String,
        /// The whole header, 41 bytes, for `send_header`. Its checksum is not
        /// checked.
        header_bytes: Vec<u8>,
    },
    /// One voice frame, 20 ms of the transmission.
    Voice {
        /// 9 bytes of AMBE voice and 3 bytes of slow data, for `send_voice`.
        voice_bytes: Vec<u8>,
    },
    /// The transmission ended.
    End,
    /// The transmission broke off, without an `End`.
    Lost,
    /// The answer to `mmdvm_get_version_probe`. With it, the radio is in Reflector
    /// Terminal Mode.
    Version {
        /// Version of the MMDVM protocol, 1 or 2.
        protocol: u8,
        /// Name of the modem, never empty. The TH-D75 sends `TH-D75 RTM1.00`.
        description: String,
    },
    /// Any other frame, or one of these whose content does not fit.
    Other {
        /// Command and length of the frame, for a developer.
        detail: String,
    },
}

impl From<MmdvmFrame> for RadioFrame {
    fn from(frame: MmdvmFrame) -> Self {
        let payload = frame.payload();
        let known = match frame.command() {
            Command::DSTAR_HEADER => payload.as_array().map(read_header),
            Command::DSTAR_DATA => payload.as_array().map(|voice: &[u8; 12]| Self::Voice {
                voice_bytes: voice.to_vec(),
            }),
            Command::DSTAR_EOT => Some(Self::End),
            Command::DSTAR_LOST => Some(Self::Lost),
            Command::GET_VERSION => read_version(payload),
            _ => None,
        };
        known.unwrap_or_else(|| Self::Other {
            detail: format!(
                "command 0x{:02X} with {} bytes",
                frame.command(),
                payload.len()
            ),
        })
    }
}

fn read_header(bytes: &[u8; 41]) -> RadioFrame {
    let header = DstarHeader::decode(bytes);
    RadioFrame::Header {
        mycall: header.my_call.to_string(),
        suffix: header.my_suffix.to_string(),
        urcall: header.ur_call.to_string(),
        header_bytes: bytes.to_vec(),
    }
}

/// The version of a modem. An echo of the question has none.
fn read_version(payload: &[u8]) -> Option<RadioFrame> {
    let version = VersionResponse::parse(payload).ok()?;
    (!version.description().is_empty()).then(|| RadioFrame::Version {
        protocol: version.protocol().get(),
        description: version.into_description(),
    })
}

/// Finds the frames in the bytes that the radio sends.
///
/// Make one for each connection to the radio, and push the bytes as they
/// arrive, in pieces of any size.
#[derive(Debug, Default, uniffi::Object)]
pub struct RadioFrameReader {
    received: Mutex<FrameReader>,
}

#[uniffi::export]
impl RadioFrameReader {
    /// Make a reader that has no bytes yet.
    #[uniffi::constructor]
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// Take bytes from the radio and return the frames that they complete.
    ///
    /// The rest waits for more bytes. Bytes that belong to no frame are dropped,
    /// and the log says so.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "UniFFI passes bytes as an owned vector"
    )]
    #[must_use]
    pub fn push(&self, bytes: Vec<u8>) -> Vec<RadioFrame> {
        let mut received = self.received.lock().unwrap_or_else(PoisonError::into_inner);
        received.push(&bytes);
        let mut frames = Vec::new();
        while let Some(result) = received.next_frame() {
            match result {
                Ok(frame) => frames.push(frame.into()),
                Err(error) => {
                    tracing::warn!(%error, "dropped bytes from the radio that are no frame");
                }
            }
        }
        frames
    }
}

/// Return the frame that asks the radio for its version, `E0 03 00`.
#[must_use]
#[uniffi::export]
pub fn mmdvm_get_version_probe() -> Vec<u8> {
    MmdvmFrame::new(Command::GET_VERSION).to_bytes()
}

/// Return the frame that begins a transmission on the radio.
///
/// `header_bytes` are those of `VoiceStart`.
///
/// # Errors
///
/// `BadHeaderLength`: the header does not have 41 bytes.
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI passes bytes as an owned vector"
)]
#[uniffi::export]
pub fn mmdvm_header_frame(header_bytes: Vec<u8>) -> Result<Vec<u8>, ReflectorError> {
    header_of(&header_bytes).map(|header| frame_with(Command::DSTAR_HEADER, header))
}

/// Return the frame with one voice frame for the radio.
///
/// `voice_bytes` are those of `VoiceFrame`.
///
/// # Errors
///
/// `BadVoiceLength`: the frame does not have 12 bytes.
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI passes bytes as an owned vector"
)]
#[uniffi::export]
pub fn mmdvm_voice_frame(voice_bytes: Vec<u8>) -> Result<Vec<u8>, ReflectorError> {
    voice_of(&voice_bytes).map(|voice| frame_with(Command::DSTAR_DATA, voice))
}

/// Return the frame that ends a transmission on the radio, `E0 03 13`.
#[must_use]
#[uniffi::export]
pub fn mmdvm_end_frame() -> Vec<u8> {
    MmdvmFrame::new(Command::DSTAR_EOT).to_bytes()
}

/// The bytes of a frame with a header or a voice frame.
fn frame_with(command: Command, payload: &[u8]) -> Vec<u8> {
    MmdvmFrame::with_payload(command, payload.to_vec())
        .unwrap_or_else(|error| unreachable!("41 bytes fit into a frame: {error}"))
        .to_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Flags, RPT2, RPT1, YOUR, MY with its suffix, and a checksum.
    const HEADER: &[u8; 41] = b"\0\0\0DIRECT  DIRECT  CQCQCQ  N0CALL  D75 \x12\x34";
    const VOICE: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 0x55, 0x2D, 0x16];

    /// Reads the bytes of one frame, in a single piece.
    fn read(bytes: &[u8]) -> Vec<RadioFrame> {
        RadioFrameReader::new().push(bytes.to_vec())
    }

    /// The bytes of a frame, written out by hand.
    fn wire(command: u8, payload: &[u8]) -> Vec<u8> {
        let length = u8::try_from(payload.len() + 3).unwrap_or(0);
        [&[0xE0, length, command], payload].concat()
    }

    fn other(detail: &str) -> RadioFrame {
        RadioFrame::Other {
            detail: detail.to_owned(),
        }
    }

    #[test]
    fn a_transmission_of_the_radio_is_read() {
        let mut stream = wire(0x10, HEADER);
        stream.extend(wire(0x11, &VOICE));
        stream.extend([0xE0, 3, 0x13, 0xE0, 3, 0x12]);
        let expected = [
            RadioFrame::Header {
                mycall: "N0CALL".to_owned(),
                suffix: "D75".to_owned(),
                urcall: "CQCQCQ".to_owned(),
                header_bytes: HEADER.to_vec(),
            },
            RadioFrame::Voice {
                voice_bytes: VOICE.to_vec(),
            },
            RadioFrame::End,
            RadioFrame::Lost,
        ];
        assert_eq!(read(&stream), expected, "in one piece");

        let reader = RadioFrameReader::new();
        let frames: Vec<_> = stream
            .iter()
            .flat_map(|&byte| reader.push(vec![byte]))
            .collect();
        assert_eq!(frames, expected, "byte by byte");
    }

    #[test]
    fn damage_costs_no_frame_behind_it() {
        // Noise, a start byte with a length that no frame has, and a frame.
        assert_eq!(
            read(&[0x55, 0xE0, 2, 0xE0, 3, 0x13]),
            [RadioFrame::End],
            "the end of the transmission"
        );
    }

    #[test]
    fn a_frame_with_the_wrong_length_is_something_else() {
        assert_eq!(
            read(&wire(0x10, &[0; 40])),
            [other("command 0x10 with 40 bytes")],
            "a header has 41 bytes"
        );
        assert_eq!(
            read(&wire(0x11, &[0; 13])),
            [other("command 0x11 with 13 bytes")],
            "a voice frame has 12 bytes"
        );
        assert_eq!(
            read(&wire(0x70, &[2])),
            [other("command 0x70 with 1 bytes")],
            "an acknowledgement"
        );
    }

    #[test]
    fn only_an_answer_with_a_name_is_a_version() {
        assert_eq!(
            read(&wire(0x00, b"\x01TH-D75 RTM1.00")),
            [RadioFrame::Version {
                protocol: 1,
                description: "TH-D75 RTM1.00".to_owned(),
            }],
            "the answer of a TH-D75"
        );
        for (payload, detail) in [
            (&b""[..], "command 0x00 with 0 bytes"),
            (b"\x01", "command 0x00 with 1 bytes"),
            (b"\x03MMDVM", "command 0x00 with 6 bytes"),
        ] {
            assert_eq!(read(&wire(0x00, payload)), [other(detail)], "{payload:?}");
        }
    }

    #[test]
    fn the_radio_gets_whole_frames() {
        assert_eq!(
            mmdvm_get_version_probe(),
            [0xE0, 3, 0x00],
            "the question for the version"
        );
        assert_eq!(
            mmdvm_header_frame(HEADER.to_vec()),
            Ok(wire(0x10, HEADER)),
            "the header"
        );
        assert_eq!(
            mmdvm_voice_frame(VOICE.to_vec()),
            Ok(wire(0x11, &VOICE)),
            "a voice frame"
        );
        assert_eq!(mmdvm_end_frame(), [0xE0, 3, 0x13], "the end");
    }

    #[test]
    fn a_header_or_voice_frame_with_the_wrong_length_is_refused() {
        assert_eq!(
            mmdvm_header_frame(vec![0; 40]),
            Err(ReflectorError::BadHeaderLength {
                expected: 41,
                got: 40
            }),
            "header"
        );
        assert_eq!(
            mmdvm_voice_frame(vec![0; 13]),
            Err(ReflectorError::BadVoiceLength { got: 13 }),
            "voice frame"
        );
    }
}
