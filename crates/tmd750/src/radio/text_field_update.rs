//! Changing one text of the memory, and checking it again in a second session.
//!
//! A [`TextFieldUpdate`] changes the name of PM1, the callsign MY1 of the DV
//! Gateway in PM Off, or the name of a channel.
//! [`Radio::set_text_field_session_until_exit`] runs one of its two programming
//! sessions: the first writes the page that holds the text, and the second one
//! reads that page after the radio has started again.
//!
//! [`UsbRadio::change_settings`](crate::UsbRadio::change_settings) also changes
//! names and callsigns, in one session and after saving a backup.

use std::num::NonZeroU64;

use super::pm1_page::FixedTextTarget;
use super::{Identity, Radio};
use crate::error::Error;
use crate::memory::{
    GuardKind, GuardPolicy, NoGuards, PmOffGatewayFresh, PmOffGatewayGuards, TextField,
    TextFieldUpdate, TextFieldUpdateError, TextFieldUpdateEvent, TextFieldUpdateSession,
    TextFieldUpdateStatus, TextValue,
};
use crate::radio::probe::McpProbeSegment;
use crate::radio::session::SessionExit;
use crate::types::{Address, DvGatewayMode, PAGE_SIZE, Page};
use kenwood_transport::Transport;

/// The steps of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFieldUpdateSessionStage {
    /// Choosing between the session that writes and the one that only reads.
    Preparation,
    /// Asking which radio it is.
    Identity,
    /// Reading DV Gateway Mode, for the callsign MY1.
    GatewayGuard,
    /// Entering programming mode.
    Entry,
    /// Reading a page.
    Read {
        /// The page.
        page: Page,
    },
    /// Comparing the pages with those that the update was prepared from.
    FreshComparison,
    /// Calling `before_write`.
    IntentJournal,
    /// Writing the page.
    Write,
    /// Reading it back.
    ImmediateReadback,
    /// Leaving programming mode.
    Exit,
}

/// Why a session failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TextFieldUpdateSessionError {
    /// An exchange with the radio failed.
    #[error(transparent)]
    Io(#[from] Error),
    /// The radio or its memory is not as the update expects, or the update has no
    /// further session.
    #[error(transparent)]
    Rejected(#[from] TextFieldUpdateError),
    /// `before_write` returned an error, so nothing was written.
    #[error("text field update journal record failed: {0}")]
    IntentJournal(#[source] std::io::Error),
}

/// Whether a session has written the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFieldUpdateWriteDisposition {
    /// No.
    NotAttempted,
    /// Perhaps: writing began, and the radio did not acknowledge it.
    PossiblyDispatched,
    /// Yes.
    Acknowledged,
}

/// How a session ended.
#[derive(Debug)]
pub enum TextFieldUpdateSessionOutcome {
    /// Every step succeeded, and the radio starts again. What comes next stands at
    /// [`Radio::set_text_field_session_until_exit`].
    AwaitingCatVerification,
    /// The caller stopped it before anything was written. If programming mode had
    /// been entered, it was left properly.
    Cancelled,
    /// A step failed.
    Failed {
        /// The step.
        stage: TextFieldUpdateSessionStage,
        /// Why.
        error: TextFieldUpdateSessionError,
    },
}

/// What a session has done.
#[derive(Debug)]
pub struct TextFieldUpdateSessionReport {
    /// The text that the update changes.
    pub field: TextField,
    /// Whether it was the session that writes or the one that only reads.
    pub session: Option<TextFieldUpdateSession>,
    /// The radio that answered, also when it was not the expected one.
    pub identity: Option<Identity>,
    /// DV Gateway Mode, if the update needs it, also when it was not off.
    pub gateway_mode: Option<DvGatewayMode>,
    /// What the radio answered when it entered programming mode, without the
    /// carriage return.
    pub entry_reply: Option<Vec<u8>>,
    /// The pages that were read, in order.
    pub segments: Vec<McpProbeSegment>,
    /// How programming mode ended.
    pub exit: SessionExit,
    /// Whether the page was written.
    pub write: TextFieldUpdateWriteDisposition,
    /// The state of the update after this session.
    pub status: TextFieldUpdateStatus,
    /// How the session ended.
    pub outcome: TextFieldUpdateSessionOutcome,
    /// Why programming mode was not left properly, when something else had failed
    /// before.
    pub cleanup_error: Option<Error>,
}

impl TextFieldUpdateSessionReport {
    const fn pending(field: TextField, status: TextFieldUpdateStatus) -> Self {
        Self {
            field,
            session: None,
            identity: None,
            gateway_mode: None,
            entry_reply: None,
            segments: Vec::new(),
            exit: SessionExit::NotEntered,
            write: TextFieldUpdateWriteDisposition::NotAttempted,
            status,
            outcome: TextFieldUpdateSessionOutcome::AwaitingCatVerification,
            cleanup_error: None,
        }
    }

    /// 1 for the session that writes, and 2 for the one that only reads.
    #[must_use]
    pub const fn session_id(&self) -> Option<NonZeroU64> {
        match self.session {
            Some(session) => Some(session_id(session)),
            None => None,
        }
    }

    fn fail(&mut self, failure: Failure) {
        self.outcome = TextFieldUpdateSessionOutcome::Failed {
            stage: failure.stage,
            error: failure.error,
        };
    }
}

use TextFieldUpdateSessionOutcome as Outcome;
use TextFieldUpdateSessionStage as Stage;

struct Failure {
    stage: Stage,
    error: TextFieldUpdateSessionError,
}

fn failure(stage: Stage, error: impl Into<TextFieldUpdateSessionError>) -> Failure {
    Failure {
        stage,
        error: error.into(),
    }
}

const fn session_id(session: TextFieldUpdateSession) -> NonZeroU64 {
    match session {
        TextFieldUpdateSession::Apply => NonZeroU64::MIN,
        TextFieldUpdateSession::Verify => NonZeroU64::MIN.saturating_add(1),
    }
}

/// Whether the caller stops the session. After the page may have been written,
/// it is not asked any more.
fn cancelled<V: TextValue, G: GuardPolicy>(
    update: &TextFieldUpdate<V, G>,
    should_cancel: &mut impl FnMut() -> bool,
) -> bool {
    update.status() == TextFieldUpdateStatus::NotWritten && should_cancel()
}

/// Which of the writable pages `field` is in.
fn frame_target(field: TextField, page: Page) -> Result<FixedTextTarget, TextFieldUpdateError> {
    match field {
        TextField::Pm1Name => Ok(FixedTextTarget::Pm1),
        TextField::PmOffMy1Callsign => Ok(FixedTextTarget::My1),
        TextField::ChannelName(_) => {
            FixedTextTarget::channel_names(page).ok_or(TextFieldUpdateError::UnsupportedPage)
        }
    }
}

/// The page that holds `field`, worked out again and not taken from the update.
fn required_page(field: TextField) -> Result<Page, TextFieldUpdateError> {
    match field {
        TextField::Pm1Name => TextFieldUpdate::<crate::memory::Pm1Name, NoGuards>::required_page(),
        TextField::PmOffMy1Callsign => {
            TextFieldUpdate::<crate::memory::My1Callsign, PmOffGatewayGuards>::required_page()
        }
        TextField::ChannelName(channel) => {
            TextFieldUpdate::<crate::memory::ChannelNameText, NoGuards>::required_page(channel)
        }
    }
}

/// What a session checks besides the page that it changes.
///
/// [`NoGuards`] and [`PmOffGatewayGuards`] have it, and no other type can.
pub trait SessionGuards: GuardPolicy + Sized {
    /// Another page to read, and the bytes that it must hold.
    fn control_page<V: TextValue>(
        update: &TextFieldUpdate<V, Self>,
    ) -> Option<(Page, &[u8; PAGE_SIZE])>;

    /// What the session has read, for the update to check.
    ///
    /// # Errors
    ///
    /// Returns [`TextFieldUpdateError::UnsupportedDescriptor`] when something was
    /// not read.
    fn fresh<'a>(
        report: &TextFieldUpdateSessionReport,
        control: Option<&'a [u8]>,
    ) -> Result<Self::Fresh<'a>, TextFieldUpdateError>;
}

impl SessionGuards for NoGuards {
    fn control_page<V: TextValue>(
        _update: &TextFieldUpdate<V, Self>,
    ) -> Option<(Page, &[u8; PAGE_SIZE])> {
        None
    }

    fn fresh<'a>(
        _report: &TextFieldUpdateSessionReport,
        _control: Option<&'a [u8]>,
    ) -> Result<Self::Fresh<'a>, TextFieldUpdateError> {
        Ok(())
    }
}

impl SessionGuards for PmOffGatewayGuards {
    fn control_page<V: TextValue>(
        update: &TextFieldUpdate<V, Self>,
    ) -> Option<(Page, &[u8; PAGE_SIZE])> {
        Some((update.guards().spec(), update.guards().bytes()))
    }

    fn fresh<'a>(
        report: &TextFieldUpdateSessionReport,
        control: Option<&'a [u8]>,
    ) -> Result<Self::Fresh<'a>, TextFieldUpdateError> {
        Ok(PmOffGatewayFresh {
            gateway_mode: report
                .gateway_mode
                .ok_or(TextFieldUpdateError::UnsupportedDescriptor)?,
            control_page: control.ok_or(TextFieldUpdateError::UnsupportedDescriptor)?,
        })
    }
}

impl<T: Transport> Radio<T> {
    /// Run the next session of `update`.
    ///
    /// The first one writes the page, and the second one only reads it. Both first
    /// check that the radio is the one that the update was prepared for, that its
    /// memory has the known format, and that the page holds what is expected there:
    /// the old bytes in the first session, the new ones in the second. For the
    /// callsign MY1, DV Gateway Mode has to be off, and the page with the settings
    /// around it unchanged.
    ///
    /// `before_write` is called before the page is written. Write the old and the
    /// new page to a file there and synchronize it, well within
    /// [`SESSION_IDLE_LIMIT`](crate::radio::SESSION_IDLE_LIMIT). When it returns an
    /// error, nothing is written. After writing, the page is read back at once.
    ///
    /// `should_cancel` is asked between the steps until the page is written; after
    /// that, this runs to its end. Do not drop its future: the radio would have to
    /// be turned off and on.
    ///
    /// # Between the sessions
    ///
    /// This connection has ended afterwards. Close it, open a new one when [the
    /// radio is ready](crate::radio::readiness), and check that the same radio
    /// answers, for MY1 with DV Gateway Mode still off. Close that one too, and
    /// pass [`TextFieldUpdateEvent::SessionFinalized`] to
    /// [`TextFieldUpdate::record`]. Then the second session can begin. After that
    /// one do the same; [`TextFieldUpdate::status`] then says that the text was
    /// verified.
    ///
    /// After a failure or a stop, the update has no further session. Nothing is
    /// tried again, and what was written is not taken back.
    pub async fn set_text_field_session_until_exit<V: TextValue, G: SessionGuards>(
        &mut self,
        update: &mut TextFieldUpdate<V, G>,
        mut should_cancel: impl FnMut() -> bool,
        mut before_write: impl FnMut(&TextFieldUpdate<V, G>) -> Result<(), std::io::Error>,
    ) -> TextFieldUpdateSessionReport {
        let mut report = TextFieldUpdateSessionReport::pending(update.field(), update.status());
        if let Err(error) = self
            .run_text_field_session(update, &mut should_cancel, &mut before_write, &mut report)
            .await
        {
            update.halt();
            report.fail(error);
        }
        if matches!(report.outcome, Outcome::Cancelled) {
            update.halt();
        }
        if report.entry_reply.is_some() && self.mcp_ready() {
            self.finish_text_field_session(&mut report).await;
        }
        if matches!(report.outcome, Outcome::Failed { .. }) {
            update.halt();
        }
        report.status = update.status();
        report
    }

    async fn run_text_field_session<V: TextValue, G: SessionGuards>(
        &mut self,
        update: &mut TextFieldUpdate<V, G>,
        should_cancel: &mut impl FnMut() -> bool,
        before_write: &mut impl FnMut(&TextFieldUpdate<V, G>) -> Result<(), std::io::Error>,
        report: &mut TextFieldUpdateSessionReport,
    ) -> Result<(), Failure> {
        let phase = update
            .next_session()
            .map_err(|error| failure(Stage::Preparation, error))?;
        report.session = Some(phase);
        if cancelled(update, should_cancel) {
            report.outcome = Outcome::Cancelled;
            return Ok(());
        }
        let identity = self
            .identify()
            .await
            .map_err(|error| failure(Stage::Identity, error))?;
        report.identity = Some(identity.clone());
        if &identity != update.identity() {
            return Err(failure(
                Stage::Identity,
                TextFieldUpdateError::IdentityMismatch,
            ));
        }
        if cancelled(update, should_cancel) {
            report.outcome = Outcome::Cancelled;
            return Ok(());
        }
        if G::KIND == GuardKind::PmOffGateway {
            let gateway_mode = self
                .get_dv_gateway_mode()
                .await
                .map_err(|error| failure(Stage::GatewayGuard, error))?;
            report.gateway_mode = Some(gateway_mode);
            if gateway_mode != DvGatewayMode::Off {
                return Err(failure(
                    Stage::GatewayGuard,
                    TextFieldUpdateError::GatewayMode {
                        actual: gateway_mode,
                    },
                ));
            }
            if cancelled(update, should_cancel) {
                report.outcome = Outcome::Cancelled;
                return Ok(());
            }
        }
        report.exit = SessionExit::RecoveryRequired;
        let session = self
            .enter_mcp()
            .await
            .map_err(|error| failure(Stage::Entry, error))?;
        report.entry_reply = Some(session.entry_reply().to_vec());
        self.compare_text_field_session(update, phase, &identity, should_cancel, report)
            .await?;
        if matches!(report.outcome, Outcome::Cancelled) {
            return Ok(());
        }
        if phase == TextFieldUpdateSession::Apply {
            before_write(update).map_err(|error| {
                failure(
                    Stage::IntentJournal,
                    TextFieldUpdateSessionError::IntentJournal(error),
                )
            })?;
            update
                .record(TextFieldUpdateEvent::IntentJournaled {
                    id: NonZeroU64::MIN,
                })
                .map_err(|error| failure(Stage::IntentJournal, error))?;
            self.write_text_field(update, report)
                .await
                .map_err(|error| failure(Stage::Write, error))?;
            let data = self
                .read_text_field_segment(update.page(), Stage::ImmediateReadback, report)
                .await?;
            update
                .record(TextFieldUpdateEvent::ImmediateReadback { whole_page: &data })
                .map_err(|error| failure(Stage::ImmediateReadback, error))?;
        }
        Ok(())
    }

    async fn compare_text_field_session<V: TextValue, G: SessionGuards>(
        &mut self,
        update: &mut TextFieldUpdate<V, G>,
        phase: TextFieldUpdateSession,
        identity: &Identity,
        should_cancel: &mut impl FnMut() -> bool,
        report: &mut TextFieldUpdateSessionReport,
    ) -> Result<(), Failure> {
        if cancelled(update, should_cancel) {
            report.outcome = Outcome::Cancelled;
            return Ok(());
        }
        let format_page = Address::new(8)
            .and_then(|address| Page::new(address, 40))
            .map_err(|error| failure(Stage::Preparation, Error::from(error)))?;
        let format = self
            .read_text_field_segment(format_page, Stage::Read { page: format_page }, report)
            .await?;
        if cancelled(update, should_cancel) {
            report.outcome = Outcome::Cancelled;
            return Ok(());
        }
        let control = match G::control_page(update) {
            Some((control_spec, _)) => {
                let control = self
                    .read_text_field_segment(
                        control_spec,
                        Stage::Read { page: control_spec },
                        report,
                    )
                    .await?;
                if cancelled(update, should_cancel) {
                    report.outcome = Outcome::Cancelled;
                    return Ok(());
                }
                Some(control)
            }
            None => None,
        };
        let page = update.page();
        let data = self
            .read_text_field_segment(page, Stage::Read { page }, report)
            .await?;
        let invalid = || {
            failure(
                Stage::FreshComparison,
                TextFieldUpdateError::UnsupportedDescriptor,
            )
        };
        let guards = G::fresh(report, control.as_deref())
            .map_err(|error| failure(Stage::FreshComparison, error))?;
        update
            .record(TextFieldUpdateEvent::FreshSession {
                id: session_id(phase),
                identity,
                memory_format: format.get(2).copied().ok_or_else(invalid)?,
                whole_page: &data,
                guards,
            })
            .map_err(|error| failure(Stage::FreshComparison, error))?;
        if cancelled(update, should_cancel) {
            report.outcome = Outcome::Cancelled;
        }
        Ok(())
    }

    async fn read_text_field_segment(
        &mut self,
        page: Page,
        stage: Stage,
        report: &mut TextFieldUpdateSessionReport,
    ) -> Result<Vec<u8>, Failure> {
        let mut session = self.mcp_session().map_err(|error| failure(stage, error))?;
        let data = session
            .read_page(page)
            .await
            .map_err(|error| failure(stage, error))?;
        report.segments.push(McpProbeSegment {
            page,
            data: data.clone(),
        });
        Ok(data)
    }

    async fn write_text_field<V: TextValue, G: SessionGuards>(
        &mut self,
        update: &TextFieldUpdate<V, G>,
        report: &mut TextFieldUpdateSessionReport,
    ) -> Result<(), TextFieldUpdateSessionError> {
        self.require_mcp_ready()?;
        if self.identity() != Some(update.identity()) || !update.identity().is_write_target() {
            return Err(TextFieldUpdateError::IdentityMismatch.into());
        }
        if (G::KIND == GuardKind::PmOffGateway && report.gateway_mode != Some(DvGatewayMode::Off))
            || update.page() != required_page(update.field())?
            || update.status() != TextFieldUpdateStatus::PossiblyChanged
            || report.session != Some(TextFieldUpdateSession::Apply)
        {
            return Err(TextFieldUpdateError::UnsupportedDescriptor.into());
        }
        if !report.segments.last().is_some_and(|segment| {
            segment.page == update.page() && segment.data == update.original_page().as_slice()
        }) {
            return Err(TextFieldUpdateError::PageMismatch.into());
        }
        if let Some((control_spec, control_bytes)) = G::control_page(update) {
            let control_matches = report.segments.iter().any(|segment| {
                segment.page == control_spec && segment.data == control_bytes.as_slice()
            });
            if !control_matches {
                return Err(TextFieldUpdateError::ControlPageMismatch.into());
            }
        }
        let target = frame_target(update.field(), update.page())?;
        self.mcp_session()?.confirm_alive().await?;
        report.write = TextFieldUpdateWriteDisposition::PossiblyDispatched;
        self.write_fixed_text_frame(target, update.desired_page())
            .await?;
        report.write = TextFieldUpdateWriteDisposition::Acknowledged;
        Ok(())
    }

    async fn finish_text_field_session(&mut self, report: &mut TextFieldUpdateSessionReport) {
        let result = match self.mcp_session() {
            Ok(session) => session.exit().await,
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => report.exit = SessionExit::Acknowledged,
            Err(error) => {
                report.exit = SessionExit::NotAcknowledged;
                if matches!(report.outcome, Outcome::Failed { .. }) {
                    report.cleanup_error = Some(error);
                } else {
                    report.fail(failure(Stage::Exit, error));
                }
            }
        }
    }
}
