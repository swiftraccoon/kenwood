//! The endpoint of a protocol, and how it forwards voice.

pub use endpoint::{EndpointOutcome, ProtocolEndpoint, ReflectorError, VoiceRoute};
pub use report::ReflectorEvent;
pub(crate) use transcode::CrossProtocolEvent;

mod endpoint;
mod fanout;
mod report;
mod streams;
mod transcode;
mod wire;
