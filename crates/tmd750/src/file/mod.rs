//! Files of the radio's microSD card.
//!
//! | File | Read and written with |
//! |---|---|
//! | the configuration (Menus 800 and 810) | [`D750File`] |
//! | the hosts of reflectors (Menu 664) and of repeaters (Menu 681) | [`ReflectorHosts`], [`RepeaterHosts`] |
//! | the lists of repeaters, callsigns and hotspots | [`memory::card`](crate::memory::card) |
//! | the log of QSOs, packets, screenshots, voice recordings | the crate `kenwood-card` |
//! | the track of the GPS receiver (Menu 410) | the crate `nmea-codec` |

pub use d750::{D750File, D750Header, D750Layout, UnreadFill};
pub use dv_host::{
    HostAddress, HostFile, HostFileError, HostKey, ReflectorHosts, ReflectorName, RepeaterHosts,
    SkipReason, SkippedLine,
};

mod d750;
mod dv_host;
