//! Resetting the radio.

use crate::error::{CommandName, Error};
use crate::protocol::cat::Command;
use crate::types::ResetKind;
use kenwood_transport::{Transport, TransportError};

use super::{Radio, value_in};

impl<T: Transport> Radio<T> {
    /// Put the radio back to its defaults (`SR`). It starts again.
    ///
    /// [`ResetKind`] says what each kind of reset erases. The radio keeps no copy,
    /// so save a [backup](super::backup) first.
    /// [`UsbRadio::reset`](crate::UsbRadio::reset) does so, and waits for the radio
    /// afterwards.
    ///
    /// The radio gives no reply. Both USB ports disappear at once and are back
    /// within seconds, and `Ok` means that this connection has ended that way.
    /// Close it, open a new one when the port is back, and call [`Self::identify`]
    /// to see that the radio has started.
    ///
    /// Only [`ResetKind::Vfo`] was tried on a radio, over USB.
    ///
    /// # Errors
    ///
    /// After [`ProtocolError::Rejected`] or [`ProtocolError::NotAvailable`] nothing
    /// was reset. After an [`Error::Timeout`], the connection stayed open without a
    /// reply, and the radio may have been reset. See also the [errors of every
    /// command](Self#errors).
    ///
    /// [`ProtocolError::Rejected`]: crate::ProtocolError::Rejected
    /// [`ProtocolError::NotAvailable`]: crate::ProtocolError::NotAvailable
    pub async fn reset(&mut self, kind: ResetKind) -> Result<(), Error> {
        self.require_write_target().await?;
        self.ready().await?;
        match self.exchange(&Command::Reset { kind }).await {
            Err(Error::Transport(TransportError::Read(_) | TransportError::Disconnected(_))) => {
                self.mark_retired();
                Ok(())
            }
            // The only replies are the two refusals.
            refused => value_in(&refused?, CommandName::Sr, |_| None),
        }
    }
}
