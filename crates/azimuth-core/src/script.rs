//! A borrowed [`MockTransport`], so that a test can look at it afterwards.

use kenwood_transport::{MockTransport, Transport, TransportError};

pub(crate) struct Script<'a>(pub(crate) &'a mut MockTransport);

impl Transport for Script<'_> {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.0.write(data).await
    }

    async fn read(&mut self, data: &mut [u8]) -> Result<usize, TransportError> {
        self.0.read(data).await
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        self.0.reopen().await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.0.close().await
    }
}
