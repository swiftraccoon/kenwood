//! TH-D75 ownership and mode restoration around a shared D-STAR modem.
//!
//! [`DstarGateway::start_gateway_mode`] takes over a connection with
//! persistent binary-mode proof. Stopping the gateway preserves that proof
//! without sending an ASCII command. Transient CAT startup is unsupported.
//! Voice operations delegate to [`mmdvm::dstar`]; `DstarGateway::modem` borrows
//! the runtime read-only, so it cannot be swapped away from the CAT state
//! needed to restore the radio. Call `stop` to release the radio. Shared
//! configuration, events, headers and slow-data types come directly from
//! `mmdvm::dstar` and `dstar_gateway_core`.

pub use crate::radio::mmdvm_session::{PersistentMmdvm, TransientMmdvm};
pub use gateway::DstarGateway;

pub mod gateway;
