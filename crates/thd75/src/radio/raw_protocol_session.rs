//! Uses the connection to a radio for bytes of your own.
//!
//! [`Radio::into_raw_protocol_session`] gives up CAT and returns a
//! [`RawProtocolSession`], which is a [`Transport`].
//! [`RawProtocolSession::restore_cat`] leads back to a new [`Radio`].

use std::fmt;

use crate::error::Error;
use kenwood_transport::{Transport, TransportError};

use super::{Radio, ReopenPolicy};

/// The connection to a radio, for a protocol that this library does not have.
///
/// It exists instead of the [`Radio`], so that no CAT command can take a reply
/// of the other protocol.
pub struct RawProtocolSession<T: Transport> {
    transport: T,
}

impl<T: Transport> fmt::Debug for RawProtocolSession<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RawProtocolSession")
            .finish_non_exhaustive()
    }
}

/// A [`RawProtocolSession`] did not begin or did not end. Holds the error and
/// what has the connection: the [`Radio`] or the session.
///
/// Its text is that of the error. In a function that returns [`enum@Error`],
/// `?` keeps the error and drops the connection.
pub struct RawSessionError<C>(Box<(C, Error)>);

impl<C> RawSessionError<C> {
    fn new(connection: C, error: Error) -> Self {
        Self(Box::new((connection, error)))
    }

    /// Returns what went wrong.
    #[must_use]
    pub const fn error(&self) -> &Error {
        &self.0.1
    }

    /// Returns the radio or the session, to go on with it, and the error.
    #[must_use]
    pub fn into_parts(self) -> (C, Error) {
        *self.0
    }
}

impl<C> From<RawSessionError<C>> for Error {
    fn from(failed: RawSessionError<C>) -> Self {
        failed.into_parts().1
    }
}

/// Writes the message too, because a `main` function that returns the error
/// prints this form.
impl<C> fmt::Debug for RawSessionError<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("RawSessionError")
            .field(&self.to_string())
            .finish()
    }
}

impl<C> fmt::Display for RawSessionError<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error().fmt(formatter)
    }
}

impl<C> std::error::Error for RawSessionError<C> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.error().source()
    }
}

impl<T: Transport> Radio<T> {
    /// Gives up CAT and returns the connection. This sends nothing.
    ///
    /// Receivers from [`subscribe`](Self::subscribe) end. The new [`Radio`] after
    /// [`RawProtocolSession::restore_cat`] knows nothing of this one.
    ///
    /// # Errors
    ///
    /// Returns a [`RawSessionError`] with the radio if an earlier exchange was not
    /// completed or a part of a line has arrived.
    pub fn into_raw_protocol_session(self) -> Result<RawProtocolSession<T>, RawSessionError<Self>> {
        if let Err(error) = self.require_no_open_exchange() {
            return Err(RawSessionError::new(self, error));
        }

        tracing::info!("transferring radio transport to exclusive raw-protocol session");
        Ok(RawProtocolSession {
            transport: self.transport,
        })
    }
}

impl<T: Transport> RawProtocolSession<T> {
    /// Closes the connection.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Transport`] if the connection does not close.
    pub async fn disconnect(mut self) -> Result<(), Error> {
        self.transport.close().await.map_err(Error::Transport)
    }

    /// Closes the connection, opens it again, and returns a new [`Radio`].
    ///
    /// The radio must answer CAT commands again by then: this checks the model
    /// (`ID`), but sends nothing that ends another mode. If the connection does not
    /// close, this goes on, because it may be lost already.
    ///
    /// # Errors
    ///
    /// Returns a [`RawSessionError`] with this session, so that you can try again
    /// or [`disconnect`](Self::disconnect).
    pub async fn restore_cat(mut self) -> Result<Radio<T>, RawSessionError<Self>> {
        if let Err(error) = self.transport.close().await {
            tracing::debug!(%error, "close before raw-protocol recovery failed");
        }
        if let Err(error) = self.transport.reopen().await {
            return Err(RawSessionError::new(self, Error::Transport(error)));
        }

        let mut radio = Radio::from_transport(self.transport);
        match radio
            .prove_reopened_thd75_identity(ReopenPolicy::SingleAttempt)
            .await
        {
            Ok(()) => Ok(radio),
            Err(error) => {
                let transport = radio.transport;
                Err(RawSessionError::new(Self { transport }, error))
            }
        }
    }
}

impl<T: Transport> Transport for RawProtocolSession<T> {
    fn uses_bluetooth(&self) -> bool {
        self.transport.uses_bluetooth()
    }

    fn uses_usb_serial(&self) -> bool {
        self.transport.uses_usb_serial()
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.transport.write(data).await
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        self.transport.read(buffer).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.transport.close().await
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        self.transport.reopen().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::RadioModel;
    use kenwood_transport::MockTransport;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[tokio::test]
    async fn raw_io_exists_only_after_consuming_radio() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect(b"probe", b"raw reply");
        let radio = Radio::new(transport);
        let mut raw = radio.into_raw_protocol_session()?;

        raw.write(b"probe").await?;
        let mut buffer = [0_u8; 16];
        let count = raw.read(&mut buffer).await?;
        assert_eq!(
            buffer.get(..count),
            Some(b"raw reply".as_slice()),
            "raw session must forward the exact transport response"
        );
        Ok(())
    }

    #[tokio::test]
    async fn recovery_reopens_and_requires_exact_identity() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect_reopen(Ok(()));
        transport.expect(b"ID\r", b"ID TH-D75\r");
        transport.expect(b"ID\r", b"ID TH-D75\r");
        let radio = Radio::new(transport);
        let raw = radio.into_raw_protocol_session()?;

        let mut radio = raw.restore_cat().await?;
        assert_eq!(
            radio.identify().await?.model,
            RadioModel::ThD75,
            "restored CAT controller must identify the exact TH-D75 model"
        );
        assert!(
            radio.cached_firmware_version().is_none(),
            "raw recovery must not retain the pre-session firmware cache"
        );
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn failed_identity_proof_preserves_transport_for_retry() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect_reopen(Ok(()));
        transport.expect_reopen(Ok(()));
        transport.expect(b"ID\r", b"ID TM-D750\r");
        transport.expect(b"ID\r", b"ID TH-D75\r");
        let radio = Radio::new(transport);
        let raw = radio.into_raw_protocol_session()?;

        let Err(failure) = raw.restore_cat().await else {
            return Err("wrong identity unexpectedly restored CAT capability".into());
        };
        assert_eq!(
            failure.to_string(),
            "the radio is a TM-D750, not a TH-D75",
            "its text is that of the error"
        );
        let (raw, error) = failure.into_parts();
        assert!(
            matches!(error, Error::OtherModel { .. }),
            "the error names the model: {error:?}"
        );
        let radio = raw.restore_cat().await?;
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn a_connection_that_does_not_open_again_is_told_with_the_cause() -> TestResult {
        let mut transport = MockTransport::new();
        transport.expect_reopen(Err(TransportError::Open {
            path: "radio".to_owned(),
            source: std::io::Error::other("no such port"),
        }));
        let raw = Radio::new(transport).into_raw_protocol_session()?;

        let Err(failure) = raw.restore_cat().await else {
            return Err("CAT was restored without a connection".into());
        };
        let cause = std::error::Error::source(&failure).map(ToString::to_string);
        assert_eq!(
            cause.as_deref(),
            Some("no such port"),
            "the cause is lost: {failure:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn entry_refuses_desynchronized_or_buffered_cat_state() -> TestResult {
        let mut desynchronized = Radio::new(MockTransport::new());
        desynchronized.desynced = true;
        let Err(failure) = desynchronized.into_raw_protocol_session() else {
            return Err("desynchronized CAT unexpectedly entered a raw session".into());
        };
        assert!(
            matches!(failure.error(), Error::Protocol(_)),
            "desynchronized CAT rejection must be precise: {failure:?}"
        );

        let mut buffered = Radio::new(MockTransport::new());
        buffered.codec.feed(b"partial")?;
        let Err(failure) = buffered.into_raw_protocol_session() else {
            return Err("buffered CAT unexpectedly entered a raw session".into());
        };
        assert!(
            matches!(failure.error(), Error::Protocol(_)),
            "buffered CAT rejection must be precise: {failure:?}"
        );
        Ok(())
    }
}
