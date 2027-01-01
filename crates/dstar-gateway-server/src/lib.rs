#![doc = include_str!("../README.md")]

pub use client_pool::{ClientSnapshot, FrameRate, FrameRateError};
pub use reflector::{
    AccessPolicy, AllowAllAuthorizer, ClientAuthorizer, ConfigDuration, ConfigError,
    DenyAllAuthorizer, LinkAttempt, ReadOnlyAuthorizer, Reflector, ReflectorConfig,
    ReflectorConfigBuilder, ShutdownHandle,
};
pub use tokio_shell::{
    EndpointOutcome, ProtocolEndpoint, ReflectorError, ReflectorEvent, VoiceRoute,
};

#[cfg(test)]
use tracing_subscriber as _;
#[cfg(test)]
use trybuild as _;

mod client_pool;
mod reflector;
mod tokio_shell;
