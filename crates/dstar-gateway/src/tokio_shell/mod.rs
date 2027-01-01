//! Links to reflectors with tokio.
//!
//! [`Connector`] takes all steps, from the name of a reflector to the running
//! [`AsyncSession`]. A program that opens the UDP socket itself takes the last
//! ones by hand:
//!
//! 1. A [`Session`](dstar_gateway_core::Session) prepares the request. For
//!    `DPlus` it needs the answer of the login server, which
//!    [`AuthClient`](crate::auth::AuthClient) gets.
//! 2. [`drive_connecting`] sends the request and waits for the reflector.
//! 3. [`AsyncSession::spawn`] starts the task that keeps the link.

pub(crate) use command::{Command, Reply};
#[cfg(feature = "blocking")]
pub(crate) use connect::finish;
pub use connect::{ConnectError, drive_connecting};
pub use error::ShellError;
pub(crate) use error::disconnect_result;
pub use handle::AsyncSession;
pub use link::{Connector, Link, LinkError, LinkFailure, LinkTarget};
pub(crate) use session_loop::SessionLoop;
pub use stream_id::fresh_stream_id;

mod command;
mod connect;
mod error;
mod handle;
mod link;
mod session_loop;
mod stream_id;

/// The present time for a session. It is that of tokio's clock, which also ends
/// the waits here and which a test can pause.
fn now() -> std::time::Instant {
    tokio::time::Instant::now().into_std()
}
