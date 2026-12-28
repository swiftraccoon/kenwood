//! Resetting the radio.

use crate::error::{CommandName, Error, TimeoutOperation};
use crate::protocol::cat::Command;
use crate::types::ResetKind;
use kenwood_transport::{Transport, TransportError};

use super::{Radio, value_in};

#[cfg(test)]
mod tests;

impl<T: Transport> Radio<T> {
    /// Put the radio back to its defaults (`SR`). It starts again.
    ///
    /// [`ResetKind`] says what each kind of reset erases. The radio keeps no copy,
    /// so save a [backup](super::backup) first.
    /// [`TmD750::reset`](crate::TmD750::reset) does so, and waits for the radio
    /// afterwards.
    ///
    /// The radio gives no reply. Both USB ports disappear at once and are back
    /// within seconds, and `Ok` means that this connection has ended that way. A
    /// computer can take many seconds to notice that a radio has left a Bluetooth
    /// connection, so this sends an `ID` there when nothing has come. `Ok` then
    /// means that the radio did not answer that either.
    ///
    /// Close the connection, open a new one when the radio is back, and call
    /// [`Self::identify`] to see that it has started. A partial and a full reset
    /// make the radio forget the devices that are paired with it.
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
    /// [`ProtocolError::Rejected`]: crate::error::ProtocolError::Rejected
    /// [`ProtocolError::NotAvailable`]: crate::error::ProtocolError::NotAvailable
    pub async fn reset(&mut self, kind: ResetKind) -> Result<(), Error> {
        self.require_write_target().await?;
        self.ready().await?;
        let reply = self.exchange(&Command::Reset { kind }).await;
        let has_left = match &reply {
            Err(Error::Transport(TransportError::Read(_) | TransportError::Disconnected(_))) => {
                true
            }
            Err(Error::Timeout {
                operation: TimeoutOperation::Command(_),
                ..
            }) if self.is_over_bluetooth() => matches!(
                self.read_model().await,
                Err(Error::Timeout { .. } | Error::Transport(_))
            ),
            _ => false,
        };
        if has_left {
            self.mark_retired();
            return Ok(());
        }
        // The only replies are the two refusals.
        value_in(&reply?, CommandName::Sr, |_| None)
    }
}
