//! Resetting the radio.

use crate::error::{CommandName, Error, ProtocolError};
use crate::protocol::cat::{Command, Response};
use crate::types::ResetKind;
use kenwood_transport::{Transport, TransportError};

use super::{Radio, unexpected};

impl<T: Transport> Radio<T> {
    /// Put the radio back to its defaults (`SR`). It starts again.
    ///
    /// [`ResetKind`] says what each kind of reset erases. The radio keeps no copy,
    /// so save a [backup](super::backup) first.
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
    pub async fn reset(&mut self, kind: ResetKind) -> Result<(), Error> {
        self.require_write_target().await?;
        self.require_cat()?;
        let command = Command::Reset { kind };
        let timeout = self.send(&command).await?;
        match self.await_reply(&command, timeout).await {
            Err(Error::Transport(TransportError::Read(_) | TransportError::Disconnected(_))) => {
                self.mark_retired();
                Ok(())
            }
            Ok(Response::Rejected) => Err(ProtocolError::Rejected {
                command: CommandName::Sr,
            }
            .into()),
            Ok(Response::NotAvailable) => Err(ProtocolError::NotAvailable {
                command: CommandName::Sr,
            }
            .into()),
            Ok(other) => Err(unexpected(CommandName::Sr, &other)),
            Err(error) => Err(error),
        }
    }
}
