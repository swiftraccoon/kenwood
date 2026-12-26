//! The modem task and its handle [`AsyncModem`].

pub(crate) use command::{Reply, Request};
pub use configuration::{
    ConfigurationError, ConfigurationProfile, DstarConfiguration, SignalLevel, SignalLevels,
    TxDelay,
};
pub use event::Event;
pub use handle::AsyncModem;
pub(crate) use modem_loop::ModemLoop;
pub(crate) use shutdown::TaskCompletion;
pub use shutdown::{ModemShutdown, ShutdownFailure, ShutdownSummary};
pub(crate) use tx_queue::{QueuedFrame, TxQueue};

mod command;
mod configuration;
mod event;
mod handle;
mod modem_loop;
mod shutdown;
mod tx_queue;
