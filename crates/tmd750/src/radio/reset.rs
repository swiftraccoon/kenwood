//! Resetting the radio.

use crate::error::{CommandName, Error, TimeoutOperation};
use crate::protocol::cat::Command;
use crate::types::ResetKind;
use kenwood_transport::{Transport, TransportError};

use super::{Radio, value_in};

#[cfg(test)]
mod tests;

/// How often a reset is sent to a radio that answers and ignores it.
const TRIES: usize = 3;

impl<T: Transport> Radio<T> {
    /// Put the radio back to its defaults (`SR`). It starts again.
    ///
    /// [`ResetKind`] says what each kind of reset erases. The radio keeps no copy,
    /// so save a [backup](super::backup) first.
    /// [`TmD750::reset`](crate::TmD750::reset) does so, and waits for the radio
    /// afterwards.
    ///
    /// The radio gives no reply. Both USB ports go away within two seconds and come
    /// back while the radio starts, and `Ok` means that this connection has ended
    /// that way.
    ///
    /// When it has not, this sends an `ID`. A radio that answers it has ignored the
    /// reset, and gets it again. At the USB port of its main unit it ignores one in
    /// the first half second after a start. A computer can take many seconds to
    /// notice that a radio has left a Bluetooth connection, so there no answer to
    /// the `ID` means that it has.
    ///
    /// Close the connection, open a new one when the radio is back, and call
    /// [`Self::identify`] to see that it has started. A partial and a full reset
    /// make the radio forget the devices that are paired with it.
    ///
    /// Only [`ResetKind::Vfo`] was tried on a radio, over USB and over Bluetooth.
    ///
    /// # Errors
    ///
    /// After [`ProtocolError::Rejected`], [`ProtocolError::NotAvailable`] or
    /// [`Error::ResetIgnored`] nothing was reset. After an [`Error::Timeout`] the
    /// radio answers nothing on a connection that is still open, and it may have
    /// been reset. See also the [errors of every command](Self#errors).
    ///
    /// [`ProtocolError::Rejected`]: crate::error::ProtocolError::Rejected
    /// [`ProtocolError::NotAvailable`]: crate::error::ProtocolError::NotAvailable
    pub async fn reset(&mut self, kind: ResetKind) -> Result<(), Error> {
        self.require_write_target().await?;
        self.ready().await?;
        for _ in 0..TRIES {
            if self.send_reset(kind).await? {
                self.mark_retired();
                return Ok(());
            }
            tracing::debug!("the radio has ignored the reset");
        }
        Err(Error::ResetIgnored)
    }

    /// Send the reset once. Returns whether the radio has left the connection.
    async fn send_reset(&mut self, kind: ResetKind) -> Result<bool, Error> {
        let error = match self.exchange(&Command::Reset { kind }).await {
            // The only replies are the two refusals.
            Ok(reply) => return value_in(&reply, CommandName::Sr, |_| None),
            Err(error) => error,
        };
        match error {
            Error::Transport(TransportError::Read(_) | TransportError::Disconnected(_)) => Ok(true),
            Error::Timeout {
                operation: TimeoutOperation::Command(_),
                ..
            } => match self.read_model().await {
                Ok(_model) => Ok(false),
                Err(Error::Transport(_)) => Ok(true),
                Err(Error::Timeout { .. }) if self.is_over_bluetooth() => Ok(true),
                Err(_) => Err(error),
            },
            _ => Err(error),
        }
    }
}
