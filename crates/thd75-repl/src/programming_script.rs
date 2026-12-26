//! Scripted MCP sessions shared by the channel and profile editors.

use std::sync::Arc;

use kenwood_thd75::protocol::programming::{self, ACK, PAGE_SIZE};
use kenwood_thd75::{MemoryImage, Radio, WritableMcpPage};
use kenwood_transport::{MockTransport, Transport, TransportError};
use tokio::sync::Mutex;

use crate::AppResult;

#[derive(Clone, Debug)]
pub(super) struct Script(Arc<Mutex<MockTransport>>);

impl Transport for Script {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.0.lock().await.write(data).await
    }

    async fn read(&mut self, data: &mut [u8]) -> Result<usize, TransportError> {
        self.0.lock().await.read(data).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.0.lock().await.close().await
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        self.0.lock().await.reopen().await
    }
}

impl Script {
    pub(super) fn radio(mock: MockTransport) -> (Self, Radio<Self>) {
        let script = Self(Arc::new(Mutex::new(mock)));
        let radio = Radio::new(script.clone());
        (script, radio)
    }

    pub(super) async fn complete(&self) {
        let mock = self.0.lock().await;
        mock.assert_complete();
        mock.assert_reopen_script_complete();
    }

    pub(super) async fn writes(&self) -> usize {
        self.0.lock().await.writes().len()
    }
}

pub(super) fn write_command(image: &MemoryImage, page: WritableMcpPage) -> AppResult<Vec<u8>> {
    let offset = usize::from(page.page().as_raw()) * PAGE_SIZE;
    let bytes = image
        .read_region(offset, PAGE_SIZE)
        .ok_or("missing test page")?;
    Ok(programming::build_write_command(page, bytes.try_into()?))
}

pub(super) fn read(
    mock: &mut MockTransport,
    image: &MemoryImage,
    page: WritableMcpPage,
) -> AppResult<()> {
    mock.expect(
        &programming::build_read_command(page.page()),
        write_command(image, page)?,
    );
    mock.expect(&[ACK], &[ACK]);
    Ok(())
}

pub(super) const AE: &[u8] = b"AE SYN00001,K01\r";

pub(super) fn identify(mock: &mut MockTransport, serial: &[u8]) {
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03.AZM\r");
    mock.expect(b"AE\r", serial);
}

pub(super) fn begin(
    mock: &mut MockTransport,
    image: &MemoryImage,
    pages: &[WritableMcpPage],
) -> AppResult<()> {
    identify(mock, AE);
    mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
    for &page in pages {
        read(mock, image, page)?;
    }
    Ok(())
}

pub(super) fn write(
    mock: &mut MockTransport,
    image: &MemoryImage,
    pages: &[WritableMcpPage],
) -> AppResult<()> {
    for &page in pages {
        mock.expect(write_command(image, page)?, &[ACK]);
        read(mock, image, page)?;
    }
    Ok(())
}

pub(super) fn exit(mock: &mut MockTransport) {
    mock.expect(&[programming::EXIT], &[ACK]);
    mock.expect_reopen(Ok(()));
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"AE\r", AE);
}
