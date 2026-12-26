//! The three texts that `mcp text set` writes, as one trait for its sessions.

use std::future::Future;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, Ordering};

use kenwood_tmd750::memory::{
    ChannelNameUpdate, My1CallsignUpdate, NoGuards, Pm1NameUpdate, PmOffGatewayFinal,
    PmOffGatewayGuards, TextField, TextFieldUpdate, TextFieldUpdateEvent, TextValue,
};
use kenwood_tmd750::types::{PAGE_SIZE, PhysicalChannel};
use kenwood_tmd750::{Identity, Page, Radio, SessionGuards, TextFieldUpdateSessionReport};
use kenwood_transport::Transport;
use serde::Serialize;

use super::UpdateStatus;
use super::journal::UpdateJournal;
use super::workflow::{CaptureSynchronization, PostExit};
use crate::AppResult;

/// The write of one text.
#[derive(Debug)]
pub(super) enum PreparedUpdate {
    Pm1(Box<Pm1NameUpdate>),
    My1(Box<My1CallsignUpdate>),
    ChannelName(Box<ChannelNameUpdate>),
}

/// Which text is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum UpdateKind {
    /// The name of PM1.
    Pm1Name,
    /// The first DV Gateway callsign of PM Off.
    PmOffMy1,
    /// The name of a memory channel.
    ChannelName,
}

impl From<TextField> for UpdateKind {
    fn from(field: TextField) -> Self {
        match field {
            TextField::Pm1Name => Self::Pm1Name,
            TextField::PmOffMy1Callsign => Self::PmOffMy1,
            TextField::ChannelName(_) => Self::ChannelName,
        }
    }
}

impl UpdateKind {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Pm1Name => "PM1",
            Self::PmOffMy1 => "PM Off MY1",
            Self::ChannelName => "Channel name",
        }
    }

    pub(super) const fn format_version(self) -> u8 {
        match self {
            Self::Pm1Name => 13,
            Self::PmOffMy1 => 14,
            Self::ChannelName => 15,
        }
    }

    pub(super) const fn operation(self) -> &'static str {
        match self {
            Self::Pm1Name => "pm1_name_update",
            Self::PmOffMy1 => "my1_callsign_update",
            Self::ChannelName => "channel_name_update",
        }
    }

    pub(super) const fn scope(self) -> &'static str {
        match self {
            Self::Pm1Name => {
                "global PM1 only; full-page comparison and readback, acknowledged MCP exit, fresh identity, and one second MCP verification"
            }
            Self::PmOffMy1 => {
                "MY1 in PM Off with Gateway Off only; full-page comparison and readback, acknowledged MCP exit, fresh identity and Gateway Off, and one second MCP verification"
            }
            Self::ChannelName => {
                "one channel's sixteen name bytes on its complete name-table page; full-page comparison and readback, acknowledged MCP exit, fresh identity, and one second MCP verification"
            }
        }
    }

    pub(super) const fn qualification(self) -> &'static str {
        match self {
            Self::Pm1Name => "PM1 name only; TM-D750 firmware 1.02 and type K,2,1",
            Self::PmOffMy1 => {
                "MY1 in PM Off with Gateway Off; TM-D750 firmware 1.02 and type K,2,1"
            }
            Self::ChannelName => {
                "one channel name on its name-table page; TM-D750 firmware 1.02 and type K,2,1"
            }
        }
    }

    pub(super) fn verification_succeeded(self, evidence: &PostExit) -> bool {
        match self {
            Self::Pm1Name | Self::ChannelName => evidence.succeeded(),
            Self::PmOffMy1 => evidence.gateway_off_evidence().is_some(),
        }
    }
}

/// What the check after a session must have read before the library counts the
/// session as done.
///
/// With [`NoGuards`] that is the identity, with [`PmOffGatewayGuards`] also DV
/// Gateway Mode Off.
pub(super) trait FinalGuards: SessionGuards {
    fn final_facts(kind: UpdateKind, evidence: &PostExit) -> AppResult<Self::Final<'_>>;
}

impl FinalGuards for NoGuards {
    fn final_facts(kind: UpdateKind, evidence: &PostExit) -> AppResult<Self::Final<'_>> {
        if evidence.succeeded() {
            Ok(())
        } else {
            Err(format!(
                "{} finalization requires a complete fresh identity read",
                kind.label()
            )
            .into())
        }
    }
}

impl FinalGuards for PmOffGatewayGuards {
    fn final_facts(kind: UpdateKind, evidence: &PostExit) -> AppResult<Self::Final<'_>> {
        let (identity, gateway_mode) = evidence.gateway_off_evidence().ok_or_else(|| {
            format!(
                "{} finalization requires a complete fresh Gateway Off read",
                kind.label()
            )
        })?;
        Ok(PmOffGatewayFinal {
            identity,
            gateway_mode,
        })
    }
}

/// A [`TextFieldUpdate`] of the library, whatever its text is.
pub(super) trait Update: Send + Sync {
    fn kind(&self) -> UpdateKind;
    fn field(&self) -> &'static str;
    fn identity(&self) -> &Identity;
    fn page(&self) -> Page;
    /// The channel whose name changes, or `None` for another text.
    fn channel(&self) -> Option<PhysicalChannel>;
    fn original_page(&self) -> &[u8; PAGE_SIZE];
    fn desired_page(&self) -> &[u8; PAGE_SIZE];
    fn control_page(&self) -> Option<(Page, &[u8; PAGE_SIZE])>;
    fn current_text(&self) -> &str;
    fn desired_text(&self) -> &str;
    fn status(&self) -> UpdateStatus;
    fn halt(&mut self);
    fn finalize_session(&mut self, id: NonZeroU64, evidence: &PostExit) -> AppResult<()>;
    fn run_session<T: Transport>(
        &mut self,
        radio: &mut Radio<T>,
        cancelled: &AtomicBool,
        journal: &mut UpdateJournal,
        capture: &mut CaptureSynchronization,
    ) -> impl Future<Output = TextFieldUpdateSessionReport> + Send;
}

impl<V: TextValue, G: FinalGuards> Update for TextFieldUpdate<V, G> {
    fn kind(&self) -> UpdateKind {
        Self::field(self).into()
    }

    fn field(&self) -> &'static str {
        Self::field(self).name()
    }

    fn identity(&self) -> &Identity {
        self.identity()
    }

    fn page(&self) -> Page {
        self.page()
    }

    fn channel(&self) -> Option<PhysicalChannel> {
        match Self::field(self) {
            TextField::ChannelName(channel) => Some(channel),
            TextField::Pm1Name | TextField::PmOffMy1Callsign => None,
        }
    }

    fn original_page(&self) -> &[u8; PAGE_SIZE] {
        self.original_page()
    }

    fn desired_page(&self) -> &[u8; PAGE_SIZE] {
        self.desired_page()
    }

    fn control_page(&self) -> Option<(Page, &[u8; PAGE_SIZE])> {
        G::control_page(self)
    }

    fn current_text(&self) -> &str {
        self.current().map_or("", V::as_str)
    }

    fn desired_text(&self) -> &str {
        self.requested().map_or("", V::as_str)
    }

    fn status(&self) -> UpdateStatus {
        self.status().into()
    }

    fn halt(&mut self) {
        self.halt();
    }

    fn finalize_session(&mut self, id: NonZeroU64, evidence: &PostExit) -> AppResult<()> {
        let guards = G::final_facts(self.kind(), evidence)?;
        Ok(self.record(TextFieldUpdateEvent::SessionFinalized { id, guards })?)
    }

    async fn run_session<T: Transport>(
        &mut self,
        radio: &mut Radio<T>,
        cancelled: &AtomicBool,
        journal: &mut UpdateJournal,
        capture: &mut CaptureSynchronization,
    ) -> TextFieldUpdateSessionReport {
        radio
            .set_text_field_session_until_exit(
                self,
                || cancelled.load(Ordering::Relaxed),
                |update| {
                    capture.synchronize()?;
                    journal.intent(update)
                },
            )
            .await
    }
}
