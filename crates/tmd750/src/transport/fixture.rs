//! A connection for tests.

use kenwood_transport::{MockTransport, Transport, TransportError};

/// A scripted connection over Bluetooth.
#[derive(Debug)]
pub(crate) struct Rfcomm(pub(crate) MockTransport);

impl Transport for Rfcomm {
    fn uses_bluetooth(&self) -> bool {
        true
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.0.write(data).await
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        self.0.read(buffer).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.0.close().await
    }
}
