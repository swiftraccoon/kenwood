#![doc = include_str!("../README.md")]

pub use diagnostic::{AuthHostSkipReason, Diagnostic, DiagnosticSink, NullSink};
pub use header::{
    DstarHeader, ENCODED_LEN, HeaderFlag, HeaderFlags, RelayRouting, RepeaterControl,
};
pub use hosts::{HostDirectory, HostEndpoint, HostEntry, HostSource};
pub use session::client::{
    Authenticated, ClientProtocol, ClientState, ClientStateKind, Closed, Configured, Connected,
    Connecting, DExtra, DPlus, Dcs, DisconnectReason, Disconnecting, Event, Failed, Missing,
    NoAuthRequired, Protocol, Session, SessionBuilder, SessionConfig, SessionCore, StateError,
    StateOperation, VoiceEndReason,
};
pub use session::server::{RejectReason, ServerEvent, ServerSessionCore, UnlinkReason};
pub use session::{Driver, Transmit, is_datagram_error};
pub use slowdata::{
    GpsLine, GpsLineError, SlowData, SlowDataBlock, SlowDataBlockKind, SlowDataCollector,
    SlowDataError, SlowDataTextMessage, descramble, scramble,
};
pub use types::{
    Callsign, DcsReflector, FrameArrival, FrameOrder, FrameSequence, Module, ProtocolKind,
    ReflectorCallsign, RepeaterIdentity, RoutingCallsign, StreamId, Suffix, TextFieldError,
    TypeError, UrCallAction, WireTextError,
};
pub use voice::{AMBE_SILENCE, DSTAR_SYNC_BYTES, VoiceFrame};

// The library test target shares integration-only dev-dependencies.
#[cfg(test)]
use proptest as _;

#[cfg(test)]
use trybuild as _;

pub mod codec;
pub mod header;
pub mod hosts;
pub mod session;
pub mod slowdata;
pub mod types;
pub mod voice;

mod bytes;
mod diagnostic;
