#![doc = include_str!("../README.md")]

pub use error::KissLinkError;
pub use link::{KissLink, WRITE_TIMEOUT};
pub use port::PacketPort;
pub use received::{NoPacket, Received};
pub use settings::{
    DataRate, Duplex, KissSettings, KissTimeError, Persistence, SlotTime, TxDelay, TxTail,
};

mod error;
mod link;
mod port;
mod received;
mod settings;
