//! A reflector, its settings, and the decision about who may link.

pub use authorizer::{
    AccessPolicy, AllowAllAuthorizer, ClientAuthorizer, DenyAllAuthorizer, LinkAttempt,
    ReadOnlyAuthorizer,
};
pub use config::{ConfigDuration, ConfigError, ReflectorConfig, ReflectorConfigBuilder};
pub use reflector::{Reflector, ShutdownHandle};

mod authorizer;
mod config;
#[expect(
    clippy::module_inception,
    reason = "the module is named after the type that it contains"
)]
mod reflector;
