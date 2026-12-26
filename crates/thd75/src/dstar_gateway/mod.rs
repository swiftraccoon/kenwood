//! Uses the radio as a D-STAR modem.
//!
//! The radio must be in Reflector Terminal mode, which
//! [`Radio::enter_reflector_terminal_mode`](crate::Radio::enter_reflector_terminal_mode)
//! or Menu 650 sets. This example expects that, listens for a while, and gives
//! the radio back:
//!
//! ```rust,no_run
//! use kenwood_thd75::{DstarGateway, LinkDiagnosis, Radio, SerialTransport};
//! use mmdvm::dstar::DstarModemConfig;
//!
//! async fn listen(
//!     mut radio: Radio<SerialTransport>,
//! ) -> Result<Radio<SerialTransport>, Box<dyn std::error::Error>> {
//!     if radio.probe_silent_link().await != LinkDiagnosis::MmdvmMode {
//!         return Err("set Menu 650 to Reflector TERM Mode".into());
//!     }
//!     let config = DstarModemConfig::new("N0CALL")?;
//!     let mut gateway =
//!         DstarGateway::start_gateway_mode(radio, config).await.map_err(|failure| failure.1)?;
//!     for _ in 0..100 {
//!         if let Some(event) = gateway.next_event().await? {
//!             println!("{event:?}");
//!         }
//!     }
//!     Ok(gateway.stop().await?.into_radio())
//! }
//! ```
//!
//! The configuration, the events and the errors are in [`mmdvm::dstar`]; the
//! headers, the voice frames and the callsigns are in [`dstar_gateway_core`].
//! The crate `dstar-gateway` connects to reflectors.

pub use crate::radio::mmdvm_session::{PersistentMmdvm, TransientMmdvm};
pub use gateway::DstarGateway;

pub mod gateway;
