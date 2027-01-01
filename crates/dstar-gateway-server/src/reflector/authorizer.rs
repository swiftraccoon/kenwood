//! Who may link to a reflector, and who may talk there.

use std::net::SocketAddr;

use dstar_gateway_core::RejectReason;
use dstar_gateway_core::types::{Callsign, Module, ProtocolKind};

/// Decides who may link to a reflector, and who may talk there.
///
/// This one lets everybody listen and one station talk:
///
/// ```
/// use dstar_gateway_core::{Callsign, Module, ProtocolKind, RejectReason};
/// use dstar_gateway_server::{AccessPolicy, ClientAuthorizer, LinkAttempt};
///
/// struct OneTalker(Callsign);
///
/// impl ClientAuthorizer for OneTalker {
///     fn authorize(&self, request: &LinkAttempt) -> Result<AccessPolicy, RejectReason> {
///         Ok(if request.callsign == self.0 {
///             AccessPolicy::ReadWrite
///         } else {
///             AccessPolicy::ReadOnly
///         })
///     }
/// }
///
/// let request = LinkAttempt {
///     protocol: ProtocolKind::DExtra,
///     callsign: "N0CALL".parse()?,
///     peer: "192.0.2.1:30001".parse()?,
///     module: Module::C,
/// };
/// let access = OneTalker("W1AW".parse()?).authorize(&request);
/// assert_eq!(access, Ok(AccessPolicy::ReadOnly));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub trait ClientAuthorizer: Send + Sync + 'static {
    /// Returns what a station that asks for a link may do.
    ///
    /// The reflector asks for every request for one of its modules, also when a
    /// station repeats its own, and before it checks its limits: a station that
    /// is accepted here can still be refused because the module is full.
    ///
    /// Nobody of the same protocol is served until the call returns, so it must
    /// not wait for a file or for another server. Load lists before the start.
    ///
    /// # Errors
    ///
    /// Why the station may not link. The reason goes to the log and into
    /// [`ServerEvent::ClientRejected`]. The station gets the refusal of its
    /// protocol, which has no room for a reason.
    ///
    /// [`ServerEvent::ClientRejected`]: dstar_gateway_core::ServerEvent::ClientRejected
    fn authorize(&self, request: &LinkAttempt) -> Result<AccessPolicy, RejectReason>;
}

/// A request for a link, for a [`ClientAuthorizer`].
///
/// A program makes one to test its own authorizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LinkAttempt {
    /// Protocol of the station.
    pub protocol: ProtocolKind,
    /// Callsign that the station gives, without its module. Nothing proves that
    /// it is its own.
    pub callsign: Callsign,
    /// Address of the station.
    pub peer: SocketAddr,
    /// Module of the reflector. A `DPlus` request names none and is for the
    /// [default](crate::ReflectorConfig::default_module).
    pub module: Module,
}

/// What a linked station may do.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccessPolicy {
    /// Listen and talk.
    ReadWrite,
    /// Listen. Its voice is dropped, and it does not learn that.
    ReadOnly,
}

/// Lets every station link and talk.
#[derive(Debug, Default, Clone, Copy)]
pub struct AllowAllAuthorizer;

impl ClientAuthorizer for AllowAllAuthorizer {
    fn authorize(&self, _request: &LinkAttempt) -> Result<AccessPolicy, RejectReason> {
        Ok(AccessPolicy::ReadWrite)
    }
}

/// Refuses every station with [`RejectReason::Banned`].
#[derive(Debug, Default, Clone, Copy)]
pub struct DenyAllAuthorizer;

impl ClientAuthorizer for DenyAllAuthorizer {
    fn authorize(&self, _request: &LinkAttempt) -> Result<AccessPolicy, RejectReason> {
        Err(RejectReason::Banned {
            reason: "the reflector takes no links".to_owned(),
        })
    }
}

/// Lets every station link and listen, but not talk.
#[derive(Debug, Default, Clone, Copy)]
pub struct ReadOnlyAuthorizer;

impl ClientAuthorizer for ReadOnlyAuthorizer {
    fn authorize(&self, _request: &LinkAttempt) -> Result<AccessPolicy, RejectReason> {
        Ok(AccessPolicy::ReadOnly)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    const PEER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 30001);

    fn sample_request() -> LinkAttempt {
        LinkAttempt {
            protocol: ProtocolKind::DExtra,
            callsign: Callsign::from_wire_bytes(*b"W1AW    "),
            peer: PEER,
            module: Module::C,
        }
    }

    #[test]
    fn the_simple_authorizers_decide_as_their_names_say() {
        let request = sample_request();
        assert_eq!(
            AllowAllAuthorizer.authorize(&request),
            Ok(AccessPolicy::ReadWrite),
            "everybody may talk"
        );
        assert_eq!(
            ReadOnlyAuthorizer.authorize(&request),
            Ok(AccessPolicy::ReadOnly),
            "everybody may listen"
        );
        let refused = DenyAllAuthorizer.authorize(&request);
        assert!(
            matches!(refused, Err(RejectReason::Banned { .. })),
            "{refused:?}"
        );
    }
}
