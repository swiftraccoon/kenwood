//! A callsign together with its module.

use super::{Callsign, Module, RoutingCallsign};
use crate::bytes::joined;

/// A callsign with its module, such as module B of `W1AW`.
///
/// ```
/// use dstar_gateway_core::{Callsign, Module, RepeaterIdentity};
///
/// let station = RepeaterIdentity {
///     callsign: "W1AW".parse()?,
///     module: Module::B,
/// };
/// assert_eq!(Callsign::from(station).to_string(), "W1AW   B");
/// # Ok::<(), dstar_gateway_core::TypeError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RepeaterIdentity {
    /// The callsign without the module.
    pub callsign: RoutingCallsign,
    /// The module.
    pub module: Module,
}

/// The repeater field of a header, with the module in the eighth place.
impl From<RepeaterIdentity> for Callsign {
    fn from(identity: RepeaterIdentity) -> Self {
        Self::from_wire_bytes(joined(&[
            identity.callsign.as_bytes(),
            &[identity.module.as_byte()],
        ]))
    }
}
