//! D-PRS: APRS packets in the slow data of a D-STAR transmission.
//!
//! A D-PRS sentence is one APRS packet as a line of text behind a checksum:
//!
//! ```text
//! $$CRCDE32,W1AW>APDPRS,DSTAR*:!4030.00N/06015.00W>Test
//! ```
//!
//! | Part | In this sentence | Type |
//! |---|---|---|
//! | checksum | `DE32` | [`ChecksumPolicy`] says whether it has to match |
//! | source | `W1AW` | [`DprsSource`], which need not be an AX.25 address |
//! | route | `APDPRS,DSTAR*` | text |
//! | information | everything behind the `:` | [`AprsData`](crate::AprsData) |
//!
//! [`DprsPacket`] writes and reads such a sentence:
//!
//! ```
//! use aprs::dprs::{DprsPacket, DprsSource};
//! use aprs::{AprsData, AprsSymbol, PositionReport};
//! use nmea_codec::Position;
//!
//! let packet = DprsPacket::position_report(
//!     DprsSource::new("W1AW")?,
//!     &PositionReport {
//!         position: Position::new(40.5, -60.25)?,
//!         symbol: AprsSymbol::CAR,
//!         comment: "Test".parse()?,
//!     },
//! );
//! let sentence = packet.to_sentence();
//! assert_eq!(
//!     sentence,
//!     "$$CRCDE32,W1AW>APDPRS,DSTAR*:!4030.00N/06015.00W>Test\r",
//! );
//!
//! let received: DprsPacket = sentence.parse()?;
//! assert_eq!(received.source().as_str(), "W1AW");
//! let AprsData::Position(report) = received.data()? else {
//!     return Err("a position was expected".into());
//! };
//! assert_eq!(report.position().to_string(), "40.500000, -60.250000");
//! assert_eq!(report.comment(), "Test");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! The slow data carries a sentence in pieces of five bytes.
//! [`dstar-gateway-core`](https://github.com/swiftraccoon/kenwood/tree/main/crates/dstar-gateway-core)
//! takes it apart and puts it together.
//!
//! The checksum is [`ax25_codec::frame_check_sequence`] over everything behind
//! the comma, with the carriage return that ends the sentence. That, the limit
//! of [`MAX_SENTENCE_BYTES`] and the form of a source follow the
//! [collector of `ircDDBGateway`](https://github.com/g4klx/ircDDBGateway/blob/f5ab9f7c93c6f28147b84a8f9667f6cc4c027eaa/Common/APRSCollector.cpp).

pub use error::{DprsError, DprsSourceError};
pub use packet::{ChecksumPolicy, DprsPacket, MAX_SENTENCE_BYTES};
pub use source::DprsSource;

mod error;
mod packet;
mod source;
