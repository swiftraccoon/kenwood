#![doc = include_str!("../README.md")]

pub use client_pool::{
    ClientSnapshot, DEFAULT_TX_BUDGET_MAX_TOKENS, DEFAULT_TX_BUDGET_REFILL_PER_SEC, FrameRate,
    FrameRateError, TokenBucket,
};
pub use reflector::{
    AccessPolicy, AllowAllAuthorizer, ClientAuthorizer, ConfigDuration, ConfigError,
    DenyAllAuthorizer, LinkAttempt, ReadOnlyAuthorizer, Reflector, ReflectorConfig,
    ReflectorConfigBuilder, ShutdownHandle,
};
pub use tokio_shell::{EndpointOutcome, ProtocolEndpoint, ReflectorError, VoiceRoute};

// Only the program `polaris` uses it.
use cli_console as _;
#[cfg(test)]
use tracing_subscriber as _;
#[cfg(test)]
use trybuild as _;

mod client_pool;
mod reflector;
mod tokio_shell;
