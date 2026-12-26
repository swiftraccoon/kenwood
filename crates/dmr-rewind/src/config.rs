//! DMR IDs and kinds of calls for the settings, and why a setting is refused.

use std::time::Duration;

use checked_newtype::{checked_integer_traits, forward_formats};
use dmr_rewind_core::{DmrId, SessionType, WireDmrId};

/// Why a setting was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// The port of the server is zero.
    #[error("server port must be greater than zero")]
    ZeroServerPort,
    /// The DMR ID of the user does not have seven digits.
    #[error("dmr_id must be a seven-digit RadioID allocation; received {value}")]
    SubscriberId {
        /// Rejected ID.
        value: u32,
    },
    /// A destination is zero or above 16,777,215.
    #[error("subscription destination {value} is outside the nonzero 24-bit DMR ID range")]
    DestinationId {
        /// Rejected ID.
        value: u32,
    },
    /// A session type is neither group nor private voice.
    #[error("subscription session type {raw} must be group or private voice")]
    SubscriptionKind {
        /// Rejected code.
        raw: u32,
    },
    /// The password is empty.
    #[error("hotspot-security password must not be empty")]
    EmptyPassword,
    /// The name of the client is empty.
    #[error("client description must not be empty")]
    EmptyDescription,
    /// The name of the client does not fit into a packet.
    #[error("client description is {actual} bytes; maximum is {maximum}")]
    DescriptionTooLong {
        /// Length of the name in bytes.
        actual: usize,
        /// The limit in bytes.
        maximum: usize,
    },
    /// The keepalive interval is zero, or the timeout is not longer than it.
    #[error("timeout {timeout:?} must exceed the positive keepalive interval {keepalive:?}")]
    TimerRelationship {
        /// The timeout.
        timeout: Duration,
        /// The keepalive interval.
        keepalive: Duration,
    },
    /// The longest time for a step of the socket is zero.
    #[error("send timeout must be greater than zero")]
    ZeroSendTimeout,
    /// A time is too long for the clock.
    #[error("duration {duration:?} is too large for the runtime clock")]
    ClockRange {
        /// Rejected time.
        duration: Duration,
    },
    /// A subscription is there twice.
    #[error("duplicate {kind:?} subscription for {destination}")]
    DuplicateSubscription {
        /// Its kind.
        kind: SubscriptionKind,
        /// Its destination.
        destination: DestinationId,
    },
    /// One of the local address and the address of the server is IPv4, the other
    /// one IPv6.
    #[error("local bind and server must use the same IP family")]
    AddressFamily,
}

/// The DMR ID of the user, 1,000,000 to 9,999,999.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SubscriberId(u32);

impl SubscriberId {
    /// Accept an ID of seven digits.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::SubscriberId`] for any other number.
    pub const fn new(value: u32) -> Result<Self, ConfigError> {
        if value >= 1_000_000 && value <= 9_999_999 {
            Ok(Self(value))
        } else {
            Err(ConfigError::SubscriberId { value })
        }
    }

    /// Return the ID.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

checked_integer_traits!(SubscriberId, u32, get, ConfigError);
forward_formats!(SubscriberId, get: Display);

impl From<SubscriberId> for WireDmrId {
    fn from(value: SubscriberId) -> Self {
        Self::new(value.get())
    }
}

/// A talkgroup, or the DMR ID of a called station, 1 to 16,777,215.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DestinationId(DmrId);

impl DestinationId {
    /// Accept an ID of up to 24 bits.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::DestinationId`] for zero and above 16,777,215.
    pub const fn new(value: u32) -> Result<Self, ConfigError> {
        if value == 0 {
            return Err(ConfigError::DestinationId { value });
        }
        match DmrId::new(value) {
            Ok(value) => Ok(Self(value)),
            Err(_) => Err(ConfigError::DestinationId { value }),
        }
    }

    /// Return the ID.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

checked_integer_traits!(DestinationId, u32, get, ConfigError);
forward_formats!(DestinationId, get: Display);

impl From<DestinationId> for WireDmrId {
    fn from(value: DestinationId) -> Self {
        Self::new(value.get())
    }
}

impl From<DestinationId> for DmrId {
    fn from(value: DestinationId) -> Self {
        value.0
    }
}

/// The kind of calls that a [`Subscription`](crate::Subscription) is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubscriptionKind {
    /// Calls to a talkgroup.
    Group,
    /// Private calls to a DMR ID.
    Private,
}

impl From<SubscriptionKind> for SessionType {
    fn from(value: SubscriptionKind) -> Self {
        match value {
            SubscriptionKind::Group => Self::GroupVoice,
            SubscriptionKind::Private => Self::PrivateVoice,
        }
    }
}

impl TryFrom<SessionType> for SubscriptionKind {
    type Error = ConfigError;
    /// Accept group and private voice.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::SubscriptionKind`] for any other code.
    fn try_from(value: SessionType) -> Result<Self, Self::Error> {
        match value {
            SessionType::GroupVoice => Ok(Self::Group),
            SessionType::PrivateVoice => Ok(Self::Private),
            SessionType::Unknown(value) => Err(ConfigError::SubscriptionKind { raw: value.get() }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClientConfig, Subscription};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn configuration() -> Result<ClientConfig, ConfigError> {
        ClientConfig::new(
            std::net::SocketAddr::from(([127, 0, 0, 1], 54006)),
            SubscriberId::new(1_234_567)?,
            "fixture-password".to_owned(),
        )
    }

    #[test]
    fn subscriber_and_destination_domains_reject_invalid_construction() -> TestResult {
        for value in [1_000_000, 9_999_999] {
            assert_eq!(SubscriberId::new(value)?.get(), value);
        }
        for value in [0, 999_999, 10_000_000, u32::MAX] {
            assert!(
                matches!(SubscriberId::new(value), Err(ConfigError::SubscriberId { value: rejected }) if rejected == value)
            );
        }
        for value in [1, 0x00ff_ffff] {
            assert_eq!(DestinationId::new(value)?.get(), value);
        }
        for value in [0, 0x0100_0000, u32::MAX] {
            assert!(
                matches!(DestinationId::new(value), Err(ConfigError::DestinationId { value: rejected }) if rejected == value)
            );
        }
        assert_eq!(
            SubscriptionKind::try_from(SessionType::GroupVoice)?,
            SubscriptionKind::Group
        );
        assert!(matches!(
            SubscriptionKind::try_from(SessionType::from_raw(0xffff_ffff)),
            Err(ConfigError::SubscriptionKind { raw: u32::MAX })
        ));
        Ok(())
    }

    #[test]
    fn every_configuration_boundary_preserves_complete_validation() -> TestResult {
        let base = configuration()?;
        assert!(matches!(
            base.clone().with_description(String::new()),
            Err(ConfigError::EmptyDescription)
        ));
        assert!(matches!(
            base.clone()
                .with_description("x".repeat(dmr_rewind_core::MAX_PAYLOAD_LEN)),
            Err(ConfigError::DescriptionTooLong { .. })
        ));
        assert!(matches!(
            base.clone().with_timeout(Duration::from_secs(5)),
            Err(ConfigError::TimerRelationship { .. })
        ));
        assert!(matches!(
            base.clone().with_keepalive_interval(Duration::ZERO),
            Err(ConfigError::TimerRelationship { .. })
        ));
        assert!(matches!(
            base.clone().with_timeout(Duration::MAX),
            Err(ConfigError::ClockRange { .. })
        ));
        assert!(matches!(
            base.clone().with_send_timeout(Duration::ZERO),
            Err(ConfigError::ZeroSendTimeout)
        ));
        assert!(matches!(
            base.clone().with_send_timeout(Duration::MAX),
            Err(ConfigError::ClockRange { .. })
        ));
        assert!(matches!(
            base.clone()
                .with_bind(std::net::SocketAddr::from(([0_u16; 8], 0))),
            Err(ConfigError::AddressFamily)
        ));
        let group = Subscription::group(DestinationId::new(91)?);
        assert!(matches!(
            base.clone().with_subscriptions(vec![group, group]),
            Err(ConfigError::DuplicateSubscription { .. })
        ));
        let subscriptions = vec![group, Subscription::private(DestinationId::new(91)?)];
        let configured = base.with_subscriptions(subscriptions.clone())?;
        assert_eq!(configured.subscriptions(), subscriptions);
        assert_eq!(configured.dmr_id().get(), 1_234_567);
        Ok(())
    }

    #[test]
    fn invalid_initial_configuration_never_becomes_usable() -> TestResult {
        let id = SubscriberId::new(1_234_567)?;
        let endpoint = std::net::SocketAddr::from(([127, 0, 0, 1], 54006));
        assert!(matches!(
            ClientConfig::new(endpoint, id, String::new()),
            Err(ConfigError::EmptyPassword)
        ));
        assert!(matches!(
            ClientConfig::new(
                std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                id,
                "fixture-password".to_owned()
            ),
            Err(ConfigError::ZeroServerPort)
        ));
        Ok(())
    }
}
