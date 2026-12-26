#![doc = include_str!("../README.md")]
#![no_std]

extern crate alloc;

pub use address::{Ax25Address, Callsign, RouteEntry, Ssid};
pub use control::{
    Ax25Control, Ax25SequenceNumber, CommandResponse, PollFinal, SupervisoryKind,
    UnknownUnnumberedKind, UnnumberedKind,
};
pub use error::Ax25Error;
pub use frame::{Ax25Header, Ax25Packet, MAX_INFORMATION_LEN, frame_check_sequence};
pub use path::{DigipeaterPath, DigipeaterPathError, MAX_DIGIPEATERS};
pub use pid::{Ax25Pid, UnknownPid};
pub use text::{PacketText, PacketTextError};

mod address;
mod control;
mod error;
mod frame;
mod path;
mod pid;
mod text;
