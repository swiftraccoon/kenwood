//! Files of the radio's microSD card.
//!
//! | File | Read and written with |
//! |---|---|
//! | the configuration (Menus 800 and 810) | [`D750File`] |
//! | the hosts of reflectors and repeaters | [`parse_dv_host`], [`write_dv_host`] |
//! | the lists of repeaters, callsigns and hotspots | [`memory::card`](crate::memory::card) |
//! | the log of QSOs, packets, screenshots | the crate `kenwood-card` |

pub use d750::{D750File, D750Header, D750Layout, UnreadFill};
pub use dv_host::{
    DvHostEntry, DvHostError, ReflectorHostEntry, RepeaterHostEntry, parse_dv_host, write_dv_host,
};

pub mod d750;
pub mod dv_host;
