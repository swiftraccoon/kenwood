//! Packets between stations and reflectors.
//!
//! [`Packet::decode`] reads a datagram of any protocol, whether a station or a
//! reflector sent it. The functions that write packets return arrays: those of
//! one protocol are in [`dplus`], [`dextra`] and [`dcs`], while
//! [`encode_link_ack`] and [`encode_link_nak`] serve `DExtra` and `DCS`.
//! [`Poll::encode`] and [`StreamEncoder`] write the polls and the voice of all
//! three.
//!
//! The packets, who sends them, and their length in bytes:
//!
//! | Packet | Sender | `DPlus` | `DExtra` | `DCS` |
//! |--------|--------|--------:|---------:|------:|
//! | [`Packet::Link1`] | both | 5 | | |
//! | [`Packet::Link2`] | both | 28 | | |
//! | [`Packet::Link2Reply`] | reflector | 8 | | |
//! | [`Packet::Link`] | station | | 11 | 519 |
//! | [`Packet::LinkAck`], [`Packet::LinkNak`] | reflector | | 14 | 14 |
//! | [`Packet::Unlink`] | both | 5 | 11 | 19 |
//! | [`Packet::Unlinked`] | reflector | | 12 | |
//! | [`Packet::Poll`] | both | 3 | 9 | 17 |
//! | [`Packet::Poll`] | reflector | | | 22 |
//! | [`VoicePacket::Header`] | both | 58 | 56 | |
//! | [`VoicePacket::Frame`] | both | 29 | 27 | 100 |
//! | [`VoicePacket::End`] | both | 32 | 27 | 100 |

pub use error::DecodeError;
pub use link::{encode_link_ack, encode_link_nak};
pub use packet::{Link2Result, Packet, Poll};
pub use voice::{HEADER_COPIES, StreamEncoder, VoicePacket};

pub mod dcs;
pub mod dextra;
pub mod dplus;

mod dsvt;
mod error;
mod link;
mod packet;
mod reader;
mod voice;
