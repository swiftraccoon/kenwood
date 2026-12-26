//! Writing one of the pages that hold the name of PM1, the callsign MY1 of PM
//! Off, or the names of channels.

use super::{Radio, programming};
use crate::error::{AckStage, Error, McpError, ProtocolError, TimeoutOperation};
use crate::memory::channels::name_region;
use crate::protocol::mcp::{ACK, Header};
use crate::types::{Address, PAGE_SIZE, PAGE_SIZE_U32, PHYSICAL_CHANNEL_COUNT, Page};
use kenwood_transport::Transport;

/// The pages that can be written here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FixedTextTarget {
    Pm1,
    My1,
    /// A page of the table with the names of the channels. [`Self::channel_names`]
    /// checks that it is one.
    ChannelNames(Page),
}

impl FixedTextTarget {
    /// `page`, if it is one of the pages of 256 bytes that hold the names of the
    /// channels.
    pub(super) fn channel_names(page: Page) -> Option<Self> {
        let start = page.address().as_u32();
        let names = name_region(0).start()..name_region(PHYSICAL_CHANNEL_COUNT - 1).end();
        let on_grid = names.contains(&start) && start.is_multiple_of(PAGE_SIZE_U32);
        (on_grid && page.len() == PAGE_SIZE).then_some(Self::ChannelNames(page))
    }

    pub(super) fn page(self) -> Result<Page, Error> {
        let address = match self {
            Self::Pm1 => 323_584,
            Self::My1 => 331_776,
            Self::ChannelNames(page) => return Ok(page),
        };
        Ok(Page::new(Address::new(address)?, PAGE_SIZE)?)
    }
}

impl<T: Transport> Radio<T> {
    /// Write a page. The caller has checked the radio and the old bytes, and has
    /// kept a record.
    ///
    /// When writing is interrupted or not acknowledged, the connection takes
    /// nothing more.
    pub(super) async fn write_fixed_text_frame(
        &mut self,
        target: FixedTextTarget,
        after: &[u8; PAGE_SIZE],
    ) -> Result<(), Error> {
        self.require_mcp_ready()?;
        let page = target.page()?;
        let mut frame = Header::write_request(page).to_vec();
        frame.extend_from_slice(after);
        self.mark_mcp_uncertain();
        self.write_all(&frame).await?;
        let stage = AckStage::TextFieldWrite;
        let byte = self.acknowledgement(stage).await?;
        if byte != ACK {
            return Err(Error::Protocol(ProtocolError::MissingAck { stage, byte }));
        }
        self.mark_mcp_ready();
        Ok(())
    }

    /// Read one byte.
    async fn acknowledgement(&mut self, stage: AckStage) -> Result<u8, Error> {
        let timeout = self.timeout();
        tokio::time::timeout(timeout, async {
            loop {
                if let Some(byte) = self.receive_buffer.pop_front() {
                    return Ok(byte);
                }
                self.receive_more().await?;
            }
        })
        .await
        .map_err(|_| {
            let silence = self.silence;
            if programming::may_have_expired(silence) {
                return McpError::SessionExpired { silence }.into();
            }
            let operation = TimeoutOperation::Acknowledgement(stage);
            Error::Timeout { operation, timeout }
        })?
    }
}
