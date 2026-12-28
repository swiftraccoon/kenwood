//! Writes pages to the radio: the way of every `mcp` command that writes.
//!
//! 1. The journal gets the new pages and the pages as they were in the backup.
//! 2. The radio must have the identity of the backup, and over native Bluetooth
//!    DV Gateway Mode Off.
//! 3. In programming mode every page of the plan is compared with the backup.
//!    If one has neither its old nor its new bytes, nothing is written.
//! 4. Each page that changes is recorded in the journal, written and read back.
//!    A page that has its new bytes already is skipped.
//! 5. After programming mode, the radio must answer over a new connection as
//!    [`Afterwards`] says, with the same identity.
//!
//! Ctrl-C ends a run before its first write; after that the run goes on to its
//! end. A failure is not undone: the journal tells which pages may be new, and
//! the same command with the same backup finishes the change. Whether the
//! values are still there after the radio was turned off is not checked.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cli_console::{aeprintln, aprintln};
use kenwood_tmd750::error::McpError;
use kenwood_tmd750::radio::Progress;
use kenwood_tmd750::radio::menu::{MenuUpdateError, MenuUpdatePlan};
use kenwood_tmd750::radio::programming::{PageReplacement, SessionExit};
use kenwood_tmd750::transport::{DEFAULT_BAUD, SerialCandidate, TMD750_MAIN_PID, TMD750_PANEL_PID};
use kenwood_tmd750::types::{DvGatewayMode, Page};
use kenwood_tmd750::{Error, Identity, Radio, Setting};
use kenwood_transport::Transport;
use serde::Serialize;
use serde_json::{Map, Value};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::Mutex;

use super::link::{Opening, Refusal, ReportEndpoint, UsbLink, WriteLink};
use super::reconnect::{PostExit, SkipReason, SystemBackend};
use super::{
    ExitDisposition, Failure, IdentityEvidence, close_transport, finish_on_interrupt,
    print_in_background,
};
use crate::capture::{
    Artifacts, CaptureKind, Recorder, TranscriptSummary, save_report, synchronize_in_background,
};
use crate::native::opening::History;
use crate::{AppResult, CommandError};

#[cfg(test)]
mod tests;

/// A command that writes pages, with its words in messages and reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlanKind {
    /// `mcp menu apply`.
    Menu,
    /// `mcp repeater set`.
    Repeater,
    /// `mcp channel-names apply`.
    ChannelNames,
    /// `mcp callsign-list apply`.
    CallsignList,
    /// `mcp gateway-destination apply`.
    GatewayDestination,
    /// `mcp call-channel set`.
    CallChannel,
    /// `mcp mic-e apply`.
    MicE,
    /// `mcp vfo set`.
    Vfo,
    /// `mcp dtmf apply`.
    Dtmf,
    /// `mcp group-names apply`.
    GroupNames,
    /// `mcp channel-groups apply`.
    ChannelGroups,
    /// `mcp channels apply`.
    MemoryChannels,
    /// `mcp wifi apply`.
    Wifi,
    /// `mcp position apply`.
    PositionMemory,
    /// `mcp restore apply`.
    Restore,
    /// `mcp settings apply`.
    Settings,
    /// `mcp startup-picture apply`.
    StartupPicture,
}

impl PlanKind {
    /// Its name at the start of a sentence.
    const fn label(self) -> &'static str {
        match self {
            Self::Menu => "Menu update",
            Self::Repeater => "Repeater update",
            Self::ChannelNames => "Channel name update",
            Self::CallsignList => "Callsign list update",
            Self::GatewayDestination => "Gateway destination update",
            Self::CallChannel => "CALL channel update",
            Self::MicE => "Mic-E type code update",
            Self::Vfo => "VFO memory update",
            Self::Dtmf => "DTMF memory update",
            Self::GroupNames => "Group name update",
            Self::ChannelGroups => "Channel group update",
            Self::MemoryChannels => "Memory channel update",
            Self::Wifi => "Wi-Fi update",
            Self::PositionMemory => "Position memory update",
            Self::Restore => "Configuration restore",
            Self::Settings => "Settings update",
            Self::StartupPicture => "Start-up picture update",
        }
    }

    /// Its name inside a sentence.
    const fn noun(self) -> &'static str {
        match self {
            Self::Menu => "menu update",
            Self::Repeater => "repeater update",
            Self::ChannelNames => "channel name update",
            Self::CallsignList => "callsign list update",
            Self::GatewayDestination => "gateway destination update",
            Self::CallChannel => "CALL channel update",
            Self::MicE => "Mic-E type code update",
            Self::Vfo => "VFO memory update",
            Self::Dtmf => "DTMF memory update",
            Self::GroupNames => "group name update",
            Self::ChannelGroups => "channel group update",
            Self::MemoryChannels => "memory channel update",
            Self::Wifi => "Wi-Fi update",
            Self::PositionMemory => "position memory update",
            Self::Restore => "configuration restore",
            Self::Settings => "settings update",
            Self::StartupPicture => "start-up picture update",
        }
    }

    /// The name of its report at the start of a sentence.
    const fn report_label(self) -> &'static str {
        match self {
            Self::Menu => "Menu report",
            Self::Repeater => "Repeater report",
            Self::ChannelNames => "Channel name report",
            Self::CallsignList => "Callsign list report",
            Self::GatewayDestination => "Gateway destination report",
            Self::CallChannel => "CALL channel report",
            Self::MicE => "Mic-E type code report",
            Self::Vfo => "VFO memory report",
            Self::Dtmf => "DTMF memory report",
            Self::GroupNames => "Group name report",
            Self::ChannelGroups => "Channel group report",
            Self::MemoryChannels => "Memory channel report",
            Self::Wifi => "Wi-Fi report",
            Self::PositionMemory => "Position memory report",
            Self::Restore => "Configuration restore report",
            Self::Settings => "Settings report",
            Self::StartupPicture => "Start-up picture report",
        }
    }

    /// The name of its report inside a sentence.
    const fn report_noun(self) -> &'static str {
        match self {
            Self::Menu => "menu report",
            Self::Repeater => "repeater report",
            Self::ChannelNames => "channel name report",
            Self::CallsignList => "callsign list report",
            Self::GatewayDestination => "gateway destination report",
            Self::CallChannel => "CALL channel report",
            Self::MicE => "Mic-E type code report",
            Self::Vfo => "VFO memory report",
            Self::Dtmf => "DTMF memory report",
            Self::GroupNames => "group name report",
            Self::ChannelGroups => "channel group report",
            Self::MemoryChannels => "memory channel report",
            Self::Wifi => "Wi-Fi report",
            Self::PositionMemory => "position memory report",
            Self::Restore => "configuration restore report",
            Self::Settings => "settings report",
            Self::StartupPicture => "start-up picture report",
        }
    }

    /// The `operation` of its report.
    const fn operation(self) -> &'static str {
        match self {
            Self::Menu => "menu_update",
            Self::Repeater => "repeater_update",
            Self::ChannelNames => "channel_names_update",
            Self::CallsignList => "callsign_list_update",
            Self::GatewayDestination => "gateway_destination_update",
            Self::CallChannel => "call_channel_update",
            Self::MicE => "mic_e_update",
            Self::Vfo => "vfo_update",
            Self::Dtmf => "dtmf_memory_update",
            Self::GroupNames => "group_names_update",
            Self::ChannelGroups => "channel_groups_update",
            Self::MemoryChannels => "memory_channels_update",
            Self::Wifi => "wifi_update",
            Self::PositionMemory => "position_memory_update",
            Self::Restore => "configuration_restore",
            Self::Settings => "settings_update",
            Self::StartupPicture => "startup_picture_update",
        }
    }

    /// The file name of its journal.
    pub(super) const fn journal(self) -> &'static str {
        match self {
            Self::Menu => "menu-journal.jsonl",
            Self::Repeater => "repeater-journal.jsonl",
            Self::ChannelNames => "channel-names-journal.jsonl",
            Self::CallsignList => "callsign-list-journal.jsonl",
            Self::GatewayDestination => "gateway-destination-journal.jsonl",
            Self::CallChannel => "call-channel-journal.jsonl",
            Self::MicE => "mic-e-journal.jsonl",
            Self::Vfo => "vfo-journal.jsonl",
            Self::Dtmf => "dtmf-journal.jsonl",
            Self::GroupNames => "group-names-journal.jsonl",
            Self::ChannelGroups => "channel-groups-journal.jsonl",
            Self::MemoryChannels => "memory-channels-journal.jsonl",
            Self::Wifi => "wifi-journal.jsonl",
            Self::PositionMemory => "position-memory-journal.jsonl",
            Self::Restore => "restore-journal.jsonl",
            Self::Settings => "settings-journal.jsonl",
            Self::StartupPicture => "startup-picture-journal.jsonl",
        }
    }

    /// The `format_version` of its report, over native Bluetooth or USB.
    const fn format_version(self, native: bool) -> u8 {
        match (self, native) {
            (Self::Menu, false) | (Self::MemoryChannels, _) => 4,
            (Self::Menu, true)
            | (
                Self::ChannelNames
                | Self::GroupNames
                | Self::Vfo
                | Self::PositionMemory
                | Self::Repeater,
                _,
            ) => 3,
            (
                Self::CallsignList
                | Self::CallChannel
                | Self::MicE
                | Self::Dtmf
                | Self::ChannelGroups
                | Self::Wifi
                | Self::Restore
                | Self::Settings
                | Self::StartupPicture,
                _,
            ) => 2,
            (Self::GatewayDestination, _) => 1,
        }
    }
}

/// How the radio is after the restart that follows the write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Afterwards {
    /// It reports the same DV Gateway Mode as before.
    SameMode,
    /// It reports this DV Gateway Mode.
    Mode(DvGatewayMode),
    /// It takes no commands at the port in use, because of this setting.
    PortTaken(Setting),
}

impl Afterwards {
    /// The last line of a run that succeeded.
    fn closing(self) -> String {
        const NEXT: &str = "Compare a new backup to check the stored values.";
        match self {
            Self::SameMode => format!("The radio answers again. {NEXT}"),
            Self::Mode(mode) => {
                format!("The radio answers again, in DV Gateway Mode {mode}. {NEXT}")
            }
            Self::PortTaken(setting) => format!(
                "This port takes no commands now, because of {setting}. Set it back at the radio, or over a port that takes commands."
            ),
        }
    }
}

/// The pages to compare and to write, worked out from a backup.
pub(super) struct PagePlan<'a> {
    pub(super) kind: PlanKind,
    identity: &'a Identity,
    pub(super) replacements: &'a [PageReplacement],
    /// What the change is, for the first record of the journal.
    description: Map<String, Value>,
    /// The plan of `mcp menu apply`, which has its own method of the library.
    menu: Option<&'a MenuUpdatePlan>,
    pub(super) afterwards: Afterwards,
}

impl<'a> PagePlan<'a> {
    /// The pages of `mcp menu apply`.
    pub(super) fn menu(plan: &'a MenuUpdatePlan, description: Map<String, Value>) -> Self {
        Self {
            kind: PlanKind::Menu,
            identity: plan.identity(),
            replacements: plan.replacements(),
            description,
            menu: Some(plan),
            afterwards: Afterwards::SameMode,
        }
    }

    /// The pages of any other command.
    pub(super) const fn pages(
        kind: PlanKind,
        identity: &'a Identity,
        replacements: &'a [PageReplacement],
        description: Map<String, Value>,
    ) -> Self {
        Self {
            kind,
            identity,
            replacements,
            description,
            menu: None,
            afterwards: Afterwards::SameMode,
        }
    }

    /// The same pages, for a change of what the radio does afterwards.
    pub(super) const fn with_afterwards(mut self, afterwards: Afterwards) -> Self {
        self.afterwards = afterwards;
        self
    }
}

pub(super) struct Captures {
    pub(super) original: Recorder<File>,
    pub(super) post_exit: Recorder<File>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(super) struct PageEvidence {
    address: u32,
    length: usize,
}

impl From<Page> for PageEvidence {
    fn from(page: Page) -> Self {
        Self {
            address: page.address().as_u32(),
            length: page.len(),
        }
    }
}

/// How a run went, for the report.
#[derive(Debug, Serialize)]
pub(super) struct WorkflowResult {
    pub(super) identity: Option<IdentityEvidence>,
    pub(super) gateway_mode: Option<u8>,
    pub(super) exit: ExitDisposition,
    /// The pages that were compared, if the whole run succeeded. The transcript has
    /// them in any case.
    pub(super) compared_pages: Vec<PageEvidence>,
    /// Those of them that had their new bytes already, because an earlier run that
    /// was interrupted had written them.
    pub(super) already_written_pages: Vec<PageEvidence>,
    /// The pages that may have been sent to the radio, read back or not.
    pub(super) possible_pages: Vec<PageEvidence>,
    /// The pages that were read back as they were sent.
    pub(super) verified_pages: Vec<PageEvidence>,
    /// Whether a page differs from the backup, so that nothing was written.
    #[serde(skip)]
    pub(super) outdated_backup: bool,
    /// Whether a request was damaged on its way, so that a page may have changed
    /// that is not in the lists above.
    #[serde(skip)]
    pub(super) damaged_request: bool,
    /// The attempts to open; nothing over USB.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) opening: Option<History>,
    pub(super) open_error: Option<Failure>,
    pub(super) operation_error: Option<Failure>,
    pub(super) cleanup_error: Option<Failure>,
    /// Why the time for which the connection stayed open was not recorded; nothing
    /// over USB.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) hold_error: Option<Failure>,
    pub(super) close_error: Option<Failure>,
    pub(super) capture_error: Option<Failure>,
    pub(super) journal_error: Option<Failure>,
    pub(super) transcript: TranscriptSummary,
    pub(super) post_exit: PostExit,
}

impl WorkflowResult {
    fn new(captures: &Captures, link: &impl WriteLink) -> Self {
        Self {
            identity: None,
            gateway_mode: None,
            exit: ExitDisposition::NotEntered,
            compared_pages: Vec::new(),
            already_written_pages: Vec::new(),
            possible_pages: Vec::new(),
            verified_pages: Vec::new(),
            outdated_backup: false,
            damaged_request: false,
            opening: None,
            open_error: None,
            operation_error: None,
            cleanup_error: None,
            hold_error: None,
            close_error: None,
            capture_error: None,
            journal_error: None,
            transcript: captures.original.summary(),
            post_exit: link.skipped(
                SkipReason::OriginalUpdateIncomplete,
                captures.post_exit.summary(),
            ),
        }
    }

    const fn ineligible(&self) -> Option<SkipReason> {
        if self.journal_error.is_some() {
            Some(SkipReason::OriginalUpdateJournalIncomplete)
        } else if self.open_error.is_some() {
            Some(SkipReason::OriginalOpenFailed)
        } else if self.capture_error.is_some() || !self.transcript.complete {
            Some(SkipReason::OriginalCaptureIncomplete)
        } else if self.close_error.is_some() {
            Some(SkipReason::OriginalCloseFailed)
        } else if self.operation_error.is_some()
            || self.cleanup_error.is_some()
            || !matches!(self.exit, ExitDisposition::Acknowledged)
        {
            Some(SkipReason::OriginalUpdateIncomplete)
        } else if self.hold_error.is_some() {
            Some(SkipReason::PostExitHoldFailed)
        } else {
            None
        }
    }

    pub(super) const fn succeeded(&self) -> bool {
        self.ineligible().is_none()
            && (self.post_exit.succeeded() || self.post_exit.is_port_taken())
    }

    /// The last line of a run that failed: what it may have changed, and what to
    /// do.
    pub(super) fn closing(&self, kind: PlanKind, captures: &Path) -> String {
        let (noun, captures) = (kind.noun(), captures.display());
        if self.damaged_request {
            let first = if matches!(self.exit, ExitDisposition::Acknowledged) {
                ""
            } else {
                "The radio may still be in programming mode: turn it off and on. "
            };
            return format!(
                "{noun} incomplete. The radio may have changed its memory in the wrong place. {first}Make a new backup, and put the old one back with mcp restore apply. Inspect {captures}"
            );
        }
        if !self.possible_pages.is_empty() {
            let pages = match self.possible_pages.as_slice() {
                [one] => format!("Page {:#07X}", one.address),
                many => format!("{} pages", many.len()),
            };
            let next = if matches!(
                self.exit,
                ExitDisposition::RecoveryRequired | ExitDisposition::NotAcknowledged
            ) {
                "The radio may still be in programming mode: turn it off and on. Then the same command with the same backup finishes the change."
            } else {
                "The same command with the same backup finishes the change."
            };
            return format!(
                "{noun} incomplete. {pages} possibly written. {next} Inspect {captures}"
            );
        }
        match self.exit {
            ExitDisposition::RecoveryRequired | ExitDisposition::NotAcknowledged => format!(
                "{noun} incomplete; nothing was written, but the radio may still be in programming mode: turn it off and on before the next command. Inspect {captures}"
            ),
            ExitDisposition::Acknowledged if self.outdated_backup => format!(
                "{noun} stopped; the radio no longer matches the backup and nothing was written. Take a new backup and repeat the command. Captures are in {captures}"
            ),
            ExitDisposition::NotEntered | ExitDisposition::Acknowledged => {
                format!("{noun} incomplete; nothing was written. Inspect {captures}")
            }
        }
    }

    fn print_failures(&self, kind: PlanKind) {
        for (stage, error) in [
            ("open", &self.open_error),
            ("operation", &self.operation_error),
            ("MCP exit", &self.cleanup_error),
            ("post-exit hold", &self.hold_error),
            ("close", &self.close_error),
            ("capture", &self.capture_error),
            ("journal", &self.journal_error),
        ] {
            if let Some(error) = error {
                aeprintln!("{} {stage} failed: {error}", kind.label());
            }
        }
        if !self.post_exit.succeeded() && !self.post_exit.is_port_taken() {
            aeprintln!("Fresh verification: {}.", self.post_exit.outcome());
        }
    }
}

#[derive(Serialize)]
struct IntendedPage<'a> {
    address: u32,
    length: usize,
    expected: &'a [u8],
    replacement: &'a [u8],
}

impl<'a> From<&'a PageReplacement> for IntendedPage<'a> {
    fn from(replacement: &'a PageReplacement) -> Self {
        Self {
            address: replacement.page().address().as_u32(),
            length: replacement.page().len(),
            expected: replacement.expected(),
            replacement: replacement.replacement(),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum JournalEvent<'a> {
    Prepared {
        identity: IdentityEvidence,
        #[serde(flatten)]
        description: &'a Map<String, Value>,
        pages: Vec<IntendedPage<'a>>,
    },
    BeforeWrite {
        page: IntendedPage<'a>,
    },
    OriginalFinished {
        evidence: &'a WorkflowResult,
    },
    Finished {
        evidence: &'a WorkflowResult,
    },
}

fn record_journal(journal: &mut Recorder<File>, event: JournalEvent<'_>) -> io::Result<()> {
    journal.record(event);
    journal.synchronize()
}

fn prepare_journal(journal: &mut Recorder<File>, plan: &PagePlan<'_>) -> io::Result<()> {
    record_journal(
        journal,
        JournalEvent::Prepared {
            identity: IdentityEvidence::from(plan.identity),
            description: &plan.description,
            pages: plan.replacements.iter().map(IntendedPage::from).collect(),
        },
    )
}

/// The transcript file once more, to sync it before a write is journaled.
///
/// After a failure every later sync fails, too.
struct RawSynchronization {
    file: File,
    error: Option<Failure>,
    #[cfg(test)]
    fail_next: bool,
}

/// What happens before a page is written: the transcript and then the intent to
/// write the page reach the disk.
struct Intents<'a> {
    kind: PlanKind,
    journal: &'a mut Recorder<File>,
    raw: &'a mut RawSynchronization,
    cancelled: &'a AtomicBool,
    /// Whether the journal has an intent. A cancellation has no effect after that.
    recorded: bool,
}

impl Intents<'_> {
    async fn save(&mut self, page: &PageReplacement) -> io::Result<()> {
        self.raw.synchronize().await?;
        if !self.recorded {
            check_cancellation(self.kind, self.cancelled)?;
        }
        self.journal
            .record(JournalEvent::BeforeWrite { page: page.into() });
        self.journal.synchronize_in_background().await?;
        self.recorded = true;
        Ok(())
    }
}

impl RawSynchronization {
    const fn new(file: File) -> Self {
        Self {
            file,
            error: None,
            #[cfg(test)]
            fail_next: false,
        }
    }

    async fn synchronize(&mut self) -> io::Result<()> {
        if let Some(error) = &self.error {
            return Err(io::Error::other(error.to_string()));
        }
        let result = match self.handle() {
            Ok(file) => synchronize_in_background(file).await,
            Err(error) => Err(error),
        };
        if let Err(error) = &result {
            self.error = Some(Failure::from_error(error));
        }
        result
    }

    #[cfg(test)]
    fn handle(&mut self) -> io::Result<File> {
        if std::mem::take(&mut self.fail_next) {
            return Err(io::Error::other(
                "injected pre-write capture synchronization failure",
            ));
        }
        self.file.try_clone()
    }

    #[cfg(not(test))]
    fn handle(&self) -> io::Result<File> {
        self.file.try_clone()
    }
}

fn cancellation(kind: PlanKind) -> io::Error {
    io::Error::new(
        io::ErrorKind::Interrupted,
        format!("{} cancelled before write intent", kind.noun()),
    )
}

fn check_cancellation(kind: PlanKind, cancelled: &AtomicBool) -> io::Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        Err(cancellation(kind))
    } else {
        Ok(())
    }
}

/// Steps 2 to 4, over an open connection.
///
/// `required_gateway` is the DV Gateway Mode in which the connection writes, or
/// `None` for any. A cancellation takes effect between two exchanges, and not
/// after the first write is in the journal.
async fn operate(
    radio: &mut Radio<impl Transport>,
    required_gateway: Option<DvGatewayMode>,
    plan: &PagePlan<'_>,
    journal: &mut Recorder<File>,
    raw: &mut RawSynchronization,
    cancelled: &AtomicBool,
    result: &mut WorkflowResult,
) -> AppResult<()> {
    let kind = plan.kind;
    check_cancellation(kind, cancelled)?;
    let identity = radio.identify().await?;
    result.identity = Some(IdentityEvidence::from(&identity));
    if &identity != plan.identity {
        return Err(CommandError(
            "current radio identity does not match the source backup".to_owned(),
        )
        .into());
    }
    check_cancellation(kind, cancelled)?;
    let gateway = radio.get_dv_gateway_mode().await?;
    result.gateway_mode = Some(gateway.into());
    if let Some(required) = required_gateway
        && gateway != required
    {
        return Err(CommandError(format!(
            "a write over this connection needs DV Gateway Mode {required} (Menu 650); the radio reports {gateway}"
        ))
        .into());
    }
    check_cancellation(kind, cancelled)?;
    result.exit = ExitDisposition::RecoveryRequired;
    let mut session = radio
        .enter_mcp()
        .await
        .inspect_err(|error| result.exit = SessionExit::after_failed_entry(error).into())?;
    let intents = Mutex::new(Intents {
        kind,
        journal,
        raw,
        cancelled,
        recorded: false,
    });
    let before_write = |page: &PageReplacement| {
        let (intents, page) = (&intents, page.clone());
        async move { intents.lock().await.save(&page).await }
    };
    let outcome = match plan.menu {
        Some(menu) => {
            session
                .compare_exchange_menu_update(menu, before_write, print_progress)
                .await
        }
        None => session
            .compare_exchange_pages(plan.replacements, before_write, print_progress)
            .await
            .map_err(MenuUpdateError::from),
    };
    let cause = outcome.as_ref().err().and_then(cause_of);
    result.outdated_backup = matches!(cause, Some(McpError::CompareMismatch { .. }));
    result.damaged_request = matches!(cause, Some(McpError::DamagedRequest { .. }));
    result.possible_pages = evidence(&session.journal().possibly_written);
    result.verified_pages = evidence(&session.journal().verified);
    if session.is_ready() {
        result.exit = ExitDisposition::NotAcknowledged;
        match session.exit().await {
            Ok(()) => result.exit = ExitDisposition::Acknowledged,
            Err(error) => result.cleanup_error = Some(Failure::from_error(&error)),
        }
    }
    let report = outcome?;
    result.compared_pages =
        evidence(&[report.compared_pages, report.already_written_pages.clone()].concat());
    result.already_written_pages = evidence(&report.already_written_pages);
    Ok(())
}

fn evidence(pages: &[Page]) -> Vec<PageEvidence> {
    pages.iter().copied().map(PageEvidence::from).collect()
}

/// Print how many pages are done, when there are more than 64. The counting
/// starts after the comparison.
async fn print_progress(progress: Progress) {
    const STEP: usize = 64;
    let Progress { done, total } = progress;
    if total > STEP && (done.is_multiple_of(STEP) || done == total) {
        print_in_background(format!("Pages done: {done}/{total}.")).await;
    }
}

/// What ended the comparison or the writing of the pages, if it is an error of
/// programming mode.
fn cause_of(error: &MenuUpdateError) -> Option<&McpError> {
    let MenuUpdateError::Operation(Error::Mcp(McpError::Interrupted { source, .. })) = error else {
        return None;
    };
    match &**source {
        Error::Mcp(cause) => Some(cause),
        _ => None,
    }
}

/// Open the connection, run the plan, close the connection and give the
/// transcript back.
async fn original(
    link: &mut impl WriteLink,
    plan: &PagePlan<'_>,
    recorder: Recorder<File>,
    post_exit: &mut Recorder<File>,
    journal: &mut Recorder<File>,
    cancelled: &AtomicBool,
    result: &mut WorkflowResult,
) -> Recorder<File> {
    let synchronization = match recorder.synchronization_handle() {
        Ok(file) => file,
        Err(error) => {
            result.capture_error = Some(Failure::from_error(&error));
            return recorder;
        }
    };
    let opened = link.open_session(recorder, cancelled).await;
    result.opening = link.take_opening_history();
    let mut transport = match opened {
        Opening::Opened(transport) => transport,
        Opening::Refused { recorder, refusal } => {
            match refusal {
                Refusal::Capture(failure) => result.capture_error = Some(failure),
                Refusal::Cancelled => {
                    result.operation_error = Some(Failure::from_error(&cancellation(plan.kind)));
                }
                Refusal::Open(failure) => result.open_error = Some(failure),
            }
            return recorder;
        }
    };
    let opening = transport.synchronize();
    let mut radio = Radio::new(transport);
    let mut raw = RawSynchronization::new(synchronization);
    let required = link.required_gateway();
    match opening {
        Ok(()) => {
            let done = operate(
                &mut radio, required, plan, journal, &mut raw, cancelled, result,
            );
            if let Err(error) = done.await {
                result.operation_error = Some(Failure::from_error(error.as_ref()));
            }
        }
        Err(error) => result.capture_error = Some(Failure::from_error(&error)),
    }
    if let Some(error) = raw.error {
        result.capture_error = Some(error);
    }
    if matches!(result.exit, ExitDisposition::Acknowledged) {
        // Once a page may have been written, Ctrl-C no longer stops anything.
        let finish = AtomicBool::new(false);
        let continuing = if result.possible_pages.is_empty() {
            cancelled
        } else {
            &finish
        };
        if let Err(error) = link.hold_after_exit(post_exit, continuing).await
            && error.kind() != io::ErrorKind::Interrupted
        {
            result.hold_error = Some(Failure::from_error(&error));
        }
    }
    let mut transport = radio.into_transport();
    result.close_error = close_transport(&mut transport).await;
    transport.into_recorder()
}

pub(super) async fn run_workflow(
    link: &mut impl WriteLink,
    plan: &PagePlan<'_>,
    captures: Captures,
    journal: &mut Recorder<File>,
    cancelled: &AtomicBool,
) -> WorkflowResult {
    let mut result = WorkflowResult::new(&captures, &*link);
    let Captures {
        mut original,
        mut post_exit,
    } = captures;
    match prepare_journal(journal, plan) {
        Err(error) => result.journal_error = Some(Failure::from_error(&error)),
        Ok(()) => match check_cancellation(plan.kind, cancelled) {
            Err(error) => result.operation_error = Some(Failure::from_error(&error)),
            Ok(()) => {
                original = self::original(
                    link,
                    plan,
                    original,
                    &mut post_exit,
                    journal,
                    cancelled,
                    &mut result,
                )
                .await;
            }
        },
    }
    if let Err(error) = original.synchronize() {
        let _first = result
            .capture_error
            .get_or_insert_with(|| Failure::from_error(&error));
    }
    result.transcript = original.summary();
    drop(original);
    if let Err(error) = record_journal(
        journal,
        JournalEvent::OriginalFinished { evidence: &result },
    ) {
        let _first = result
            .journal_error
            .get_or_insert_with(|| Failure::from_error(&error));
    }
    let skip = result.ineligible().or_else(|| {
        if result.possible_pages.is_empty() && cancelled.load(Ordering::Relaxed) {
            Some(SkipReason::Cancelled)
        } else if matches!(plan.afterwards, Afterwards::PortTaken(_)) {
            Some(SkipReason::PortTaken)
        } else {
            None
        }
    });
    result.post_exit = if let Some(reason) = skip {
        if let Err(error) = post_exit.synchronize() {
            let _first = result
                .capture_error
                .get_or_insert_with(|| Failure::from_error(&error));
        }
        link.skipped(reason, post_exit.summary())
    } else {
        // Once a page may have been written, Ctrl-C no longer stops the check.
        let finish_required = AtomicBool::new(false);
        let cancellation = if result.possible_pages.is_empty() {
            cancelled
        } else {
            &finish_required
        };
        let gateway = match plan.afterwards {
            Afterwards::Mode(mode) => Some(mode),
            Afterwards::SameMode | Afterwards::PortTaken(_) => {
                result.gateway_mode.map(DvGatewayMode::from)
            }
        };
        link.verify_post_exit(plan.identity, gateway, post_exit, cancellation)
            .await
    };
    if let Err(error) = record_journal(journal, JournalEvent::Finished { evidence: &result }) {
        let _first = result
            .journal_error
            .get_or_insert_with(|| Failure::from_error(&error));
    }
    result
}

#[derive(Serialize)]
struct Report {
    format_version: u8,
    operation: &'static str,
    /// `native_bluetooth`, or nothing over USB.
    #[serde(skip_serializing_if = "Option::is_none")]
    transport: Option<&'static str>,
    verification_scope: &'static str,
    software_version: &'static str,
    started_at_utc: String,
    finished_at_utc: String,
    endpoint: ReportEndpoint,
    source_backup: PathBuf,
    workflow: WorkflowResult,
    signal_error: Option<Failure>,
}

/// Check that this is a Unix system and that `endpoint` is a USB port of a
/// TM-D750 at 9600 baud.
pub(super) fn admit_usb(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    kind: PlanKind,
) -> AppResult<()> {
    if !cfg!(unix) {
        return Err(CommandError(format!(
            "{}s require Unix private files and directory synchronization",
            kind.noun()
        ))
        .into());
    }
    if !endpoint.is_tmd750()
        || !matches!(endpoint.pid, Some(TMD750_MAIN_PID | TMD750_PANEL_PID))
        || baud != DEFAULT_BAUD
    {
        return Err(CommandError(format!(
            "{}s require a TM-D750 main-unit or operation-panel USB endpoint at 9600 baud",
            kind.noun()
        ))
        .into());
    }
    Ok(())
}

/// Write `plan` over a port that [`admit_usb`] has accepted.
pub(super) async fn run_usb(
    endpoint: &SerialCandidate,
    baud: std::num::NonZeroU32,
    plan: &PagePlan<'_>,
    output: Option<&Path>,
    source_backup: &Path,
) -> AppResult<()> {
    let mut backend = SystemBackend::new(endpoint);
    run_prepared(
        plan,
        &mut UsbLink::new(&mut backend, endpoint, baud),
        output,
        source_backup,
    )
    .await
}

/// Write `plan` over `link` and save the report.
///
/// The transcripts and the journal are on the disk before the radio is opened.
pub(super) async fn run_prepared(
    plan: &PagePlan<'_>,
    link: &mut impl WriteLink,
    output: Option<&Path>,
    source_backup: &Path,
) -> AppResult<()> {
    let kind = plan.kind;
    let cancelled = Arc::new(AtomicBool::new(false));
    let artifacts = Artifacts::create(CaptureKind::Mcp, output, Arc::clone(&cancelled))?;
    let post_exit = artifacts.reserve_post_exit(Arc::clone(&cancelled))?;
    let mut journal =
        Recorder::create(&artifacts.directory, kind.journal(), Arc::clone(&cancelled))?;
    let Artifacts {
        directory,
        transcript,
    } = artifacts;
    aprintln!(
        "{} capture: {}. No pages written yet. Completed writes are not rolled back.",
        kind.label(),
        directory.display()
    );
    aprintln!(
        "Ctrl-C cancels before the write is journaled. After that the batch and its verification finish unless a protocol or capture failure stops them."
    );
    let started_at_utc = OffsetDateTime::now_utc().format(&Rfc3339)?;
    let (workflow, signal_error) = finish_on_interrupt(
        Box::pin(run_workflow(
            link,
            plan,
            Captures {
                original: transcript,
                post_exit,
            },
            &mut journal,
            &cancelled,
        )),
        crate::end_signal::received(),
        &cancelled,
    )
    .await;
    workflow.print_failures(kind);
    let succeeded = workflow.succeeded() && signal_error.is_none();
    let report = Report {
        format_version: kind.format_version(link.native()),
        operation: kind.operation(),
        transport: link.native().then_some("native_bluetooth"),
        verification_scope: "immediate_complete_page_readback_and_fresh_cat_identity_and_gateway_mode",
        software_version: env!("CARGO_PKG_VERSION"),
        started_at_utc,
        finished_at_utc: OffsetDateTime::now_utc().format(&Rfc3339)?,
        endpoint: link.report_endpoint(),
        source_backup: source_backup.to_owned(),
        workflow,
        signal_error,
    };
    let report_path = directory.join("report.json");
    save_report(&report_path, &report).map_err(|error| CommandError(format!("{} could not be finalized: {error}; retain {}. Writes may have occurred; do not retry or restore blindly", kind.report_noun(), directory.display())))?;
    aprintln!("{}: {}.", kind.report_label(), report_path.display());
    for (what, pages) in [
        ("Pages compared", &report.workflow.compared_pages),
        (
            "Pages already written before",
            &report.workflow.already_written_pages,
        ),
    ] {
        if !pages.is_empty() {
            aprintln!("{what}: {}.", pages.len());
        }
    }
    aprintln!(
        "Pages verified by immediate readback: {}.",
        report.workflow.verified_pages.len()
    );
    if succeeded {
        aprintln!("{}", plan.afterwards.closing());
        Ok(())
    } else {
        Err(CommandError(report.workflow.closing(kind, &directory)).into())
    }
}
