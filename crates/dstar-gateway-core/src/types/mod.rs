//! The values in D-STAR packets: callsigns, modules, streams, frame numbers.
//!
//! Each type holds only values that fit into a packet, so whoever takes one has
//! nothing left to check. Only a received [`Callsign`] or [`Suffix`] can hold
//! bytes that are no text.
//!
//! | Made from | With | And back |
//! |---|---|---|
//! | text | [`str::parse`] | `Display`; `text` where the bytes can be no text |
//! | the bytes of a packet | `from_wire_bytes`, [`RoutingCallsign::from_padded_bytes`] | `as_bytes` |
//! | a number | [`StreamId::new`], [`FrameSequence::new`] | `get` |
//! | another of these values | `From`, `TryFrom` | the same, for some |

pub use callsign::Callsign;
pub use dcs_reflector::DcsReflector;
pub use frame_order::{FrameArrival, FrameOrder};
pub use frame_sequence::FrameSequence;
pub use module::Module;
pub use protocol_kind::ProtocolKind;
pub use reflector_callsign::ReflectorCallsign;
pub use repeater_identity::RepeaterIdentity;
pub use routing_callsign::RoutingCallsign;
pub use stream_id::StreamId;
pub use suffix::Suffix;
pub use type_error::{TextFieldError, TypeError};
pub use ur_call_action::UrCallAction;
pub use wire_text::WireTextError;

mod callsign;
mod dcs_reflector;
mod frame_order;
mod frame_sequence;
mod module;
mod protocol_kind;
mod reflector_callsign;
mod repeater_identity;
mod routing_callsign;
mod stream_id;
mod suffix;
mod type_error;
mod ur_call_action;
pub(crate) mod wire_text;
