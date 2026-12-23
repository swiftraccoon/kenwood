//! The session of a station with a reflector.

pub use builder::{Missing, SessionBuilder};
pub use config::{ClientProtocol, SessionConfig};
pub use core::SessionCore;
pub use error::{StateError, StateOperation};
pub use event::{DisconnectReason, Event, VoiceEndReason};
pub use failed::Failed;
pub use protocol::{DExtra, DPlus, Dcs, NoAuthRequired, Protocol};
pub use session::Session;
pub use state::{
    Authenticated, ClientState, ClientStateKind, Closed, Configured, Connected, Connecting,
    Disconnecting,
};

mod builder;
mod config;
mod core;
mod error;
mod event;
mod failed;
mod protocol;
mod session;
mod state;
#[cfg(test)]
mod tests;
