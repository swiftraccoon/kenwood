//! Uses the connection to a radio for bytes of your own.
//!
//! [`Radio::into_raw_protocol_session`] gives up CAT and returns a
//! [`RawProtocolSession`], which is a [`Transport`].
//! [`RawProtocolSession::restore_cat`] leads back to a new [`Radio`].

use std::io;

use crate::error::{Error, ProtocolError};
use kenwood_transport::{Transport, TransportError};

use super::{McpPhase, Radio, ReopenPolicy};

/// The connection to a radio, for a protocol that this library does not have.
///
/// It exists instead of the [`Radio`], so that no CAT command can take a reply
/// of the other protocol.
pub struct RawProtocolSession<T: Transport> {
    transport: T,
}

impl<T: Transport> std::fmt::Debug for RawProtocolSession<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RawProtocolSession")
            .finish_non_exhaustive()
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
    /// Returns the radio with the reason if an earlier exchange was not completed
    /// or a part of a line has arrived.
    pub fn into_raw_protocol_session(self) -> Result<RawProtocolSession<T>, Box<(Self, Error)>> {
        if let Err(error) = self.require_cat_ready() {
            return Err(Box::new((self, error)));
        }
        if self.mcp_phase != McpPhase::Inactive {
            return Err(Box::new((self, Error::McpInterrupted)));
        }
        if self.desynced {
            return Err(Box::new((
                self,
                unclean_cat_boundary("a synchronized CAT stream", b"stream is desynchronized"),
            )));
        }
        if !self.codec.is_empty() {
            return Err(Box::new((
                self,
                unclean_cat_boundary("an empty CAT codec", b"codec contains buffered bytes"),
            )));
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
    /// Returns this session with the error, so that you can try again or
    /// [`disconnect`](Self::disconnect).
    pub async fn restore_cat(mut self) -> Result<Radio<T>, Box<(Self, Error)>> {
        if let Err(error) = self.transport.close().await {
            tracing::debug!(%error, "close before raw-protocol recovery failed");
        }
        if let Err(error) = self.transport.reopen().await {
            return Err(Box::new((self, Error::Transport(error))));
        }

        let mut radio = Radio::from_transport(self.transport);
        match radio
            .prove_reopened_thd75_identity(ReopenPolicy::SingleAttempt)
            .await
        {
            Ok(()) => Ok(radio),
            Err(error) => Err(Box::new((Self::from_failed_radio(radio), error))),
        }
    }

    fn from_failed_radio(radio: Radio<T>) -> Self {
        Self {
            transport: radio.transport,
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
        let count = self.transport.read(buffer).await?;
        if count <= buffer.len() {
            Ok(count)
        } else {
            Err(TransportError::Read(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "transport reported {count} raw bytes for a {}-byte buffer",
                    buffer.len()
                ),
            )))
        }
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.transport.close().await
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        self.transport.reopen().await
    }
}

fn unclean_cat_boundary(expected: &str, actual: &[u8]) -> Error {
    Error::Protocol(ProtocolError::UnexpectedResponse {
        expected: expected.to_owned(),
        actual: actual.to_vec(),
    })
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
        let mut raw = radio
            .into_raw_protocol_session()
            .map_err(|failure| failure.1)?;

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
        let raw = radio
            .into_raw_protocol_session()
            .map_err(|failure| failure.1)?;

        let mut radio = raw.restore_cat().await.map_err(|failure| failure.1)?;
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
        transport.expect(b"ID\r", b"ID OTHER\r");
        transport.expect(b"ID\r", b"ID TH-D75\r");
        let radio = Radio::new(transport);
        let raw = radio
            .into_raw_protocol_session()
            .map_err(|failure| failure.1)?;

        let Err(failure) = raw.restore_cat().await else {
            return Err("wrong identity unexpectedly restored CAT capability".into());
        };
        let (raw, error) = *failure;
        assert!(
            matches!(error, Error::Protocol(_)),
            "wrong identity must surface as a protocol error: {error:?}"
        );
        let radio = raw.restore_cat().await.map_err(|failure| failure.1)?;
        radio.transport.assert_complete();
        Ok(())
    }

    #[tokio::test]
    async fn entry_refuses_desynchronized_or_buffered_cat_state() -> TestResult {
        let mut desynchronized = Radio::new(MockTransport::new());
        desynchronized.desynced = true;
        let Err(failure) = desynchronized.into_raw_protocol_session() else {
            return Err("desynchronized CAT unexpectedly entered a raw session".into());
        };
        let (_radio, error) = *failure;
        assert!(
            matches!(error, Error::Protocol(_)),
            "desynchronized CAT rejection must be precise: {error:?}"
        );

        let mut buffered = Radio::new(MockTransport::new());
        buffered.codec.feed(b"partial")?;
        let Err(failure) = buffered.into_raw_protocol_session() else {
            return Err("buffered CAT unexpectedly entered a raw session".into());
        };
        let (_radio, error) = *failure;
        assert!(
            matches!(error, Error::Protocol(_)),
            "buffered CAT rejection must be precise: {error:?}"
        );
        Ok(())
    }
}
