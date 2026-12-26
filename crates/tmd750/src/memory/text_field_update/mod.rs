//! One name or callsign, written in one programming session and checked in a
//! second one.

use std::fmt;
use std::num::NonZeroU64;
use std::range::Range;

pub use channel::ChannelNameText;
pub use my1::{ControlPage, My1Callsign, PmOffGatewayFinal, PmOffGatewayFresh, PmOffGatewayGuards};
pub use pm1::Pm1Name;

use crate::radio::Identity;
use crate::types::{DvGatewayMode, PAGE_SIZE, Page, PhysicalChannel};
use TextFieldUpdateSession as Session;

mod channel;
mod my1;
mod pm1;

/// The text that a [`TextFieldUpdate`] changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextField {
    /// The name of PM1.
    Pm1Name,
    /// The first own callsign for DV Gateway in PM Off. It is changed only
    /// while PM Off is in use, DV Gateway is off and this callsign is the
    /// selected one.
    PmOffMy1Callsign,
    /// The name of a channel.
    ChannelName(PhysicalChannel),
}

impl TextField {
    /// Its name in the registry, or `memory.ChannelName` for the name of a
    /// channel, which the registry does not have.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pm1Name => pm1::FIELD_NAME,
            Self::PmOffMy1Callsign => my1::FIELD_NAME,
            Self::ChannelName(_) => channel::FIELD_NAME,
        }
    }
}

mod sealed {
    pub trait Sealed {}
}

/// The new text of a [`TextField`]: a [`Pm1Name`], a [`My1Callsign`] or a
/// [`ChannelNameText`]. Other types cannot implement this trait.
pub trait TextValue: sealed::Sealed + Clone + PartialEq + Eq + fmt::Debug + Send + Sync {
    /// The text, with its spaces.
    fn as_str(&self) -> &str;
}

/// What is read in a session besides the identity, the format of the memory and
/// the page of the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardKind {
    /// Nothing.
    None,
    /// Whether DV Gateway is off, before programming mode and again on the
    /// connection after it, and the page with the profile in use.
    PmOffGateway,
}

/// What has to hold in both sessions besides the identity, the format of the
/// memory and the page of the field.
///
/// That is nothing for [`NoGuards`]. For [`PmOffGatewayGuards`], PM Off has to
/// be in use and DV Gateway off. Other types cannot implement this trait.
pub trait GuardPolicy: sealed::Sealed + fmt::Debug + Send + Sync {
    /// What [`TextFieldUpdateEvent::FreshSession`] reports about it.
    type Fresh<'a>: fmt::Debug + Send + Sync;
    /// What [`TextFieldUpdateEvent::SessionFinalized`] reports about it.
    type Final<'a>: fmt::Debug + Send + Sync;
    /// What the update keeps from its preparation to compare with.
    type Stored: fmt::Debug + Send + Sync;
    /// What is read for it in a session.
    const KIND: GuardKind;

    /// Check what was read before programming mode.
    ///
    /// # Errors
    ///
    /// Returns an error for a state in which the text is not changed.
    fn check_fresh_state(fresh: &Self::Fresh<'_>) -> Result<(), TextFieldUpdateError>;

    /// Compare what was read in programming mode with what was there when the
    /// update was prepared.
    ///
    /// # Errors
    ///
    /// Returns an error for a page that differs.
    fn check_fresh_pages(
        stored: &Self::Stored,
        fresh: &Self::Fresh<'_>,
    ) -> Result<(), TextFieldUpdateError>;

    /// Check what was read on the connection after the session.
    ///
    /// # Errors
    ///
    /// Returns an error for another radio and for a state in which the text is
    /// not changed.
    fn check_final(
        identity: &Identity,
        facts: &Self::Final<'_>,
    ) -> Result<(), TextFieldUpdateError>;
}

/// The [`GuardPolicy`] for the name of PM1 and of a channel: nothing else has
/// to hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoGuards;

impl sealed::Sealed for NoGuards {}

impl GuardPolicy for NoGuards {
    type Fresh<'a> = ();
    type Final<'a> = ();
    type Stored = ();
    const KIND: GuardKind = GuardKind::None;

    fn check_fresh_state((): &Self::Fresh<'_>) -> Result<(), TextFieldUpdateError> {
        Ok(())
    }

    fn check_fresh_pages(
        (): &Self::Stored,
        (): &Self::Fresh<'_>,
    ) -> Result<(), TextFieldUpdateError> {
        Ok(())
    }

    fn check_final(_identity: &Identity, (): &Self::Final<'_>) -> Result<(), TextFieldUpdateError> {
        Ok(())
    }
}

/// Whether the radio has the new text, as far as the events say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFieldUpdateStatus {
    /// Nothing was written.
    NotWritten,
    /// The page was written, or may have been, and the second session has not
    /// confirmed it.
    PossiblyChanged,
    /// The new page was read back after the write and again in the second
    /// session.
    VerifiedAcrossSessions,
}

/// The two sessions of a [`TextFieldUpdate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFieldUpdateSession {
    /// Compare the page, write it once and read it back.
    Apply,
    /// Read the page again and compare it.
    Verify,
}

/// What was done for a [`TextFieldUpdate`], in the order in which it is done.
///
/// The second session has a [`Self::FreshSession`] and a
/// [`Self::SessionFinalized`] only.
#[derive(Debug)]
pub enum TextFieldUpdateEvent<'a, G: GuardPolicy> {
    /// A session began, and this was read.
    FreshSession {
        /// A number for the session that no earlier one had.
        id: NonZeroU64,
        /// What the radio said it is, before programming mode.
        identity: &'a Identity,
        /// The byte at address 10, the format of the memory. Only 0 is known.
        memory_format: u8,
        /// The bytes of [`TextFieldUpdate::page`].
        whole_page: &'a [u8],
        /// What the policy asks for besides.
        guards: G::Fresh<'a>,
    },
    /// A record with the identity and the old and the new page was written and
    /// synchronized to disk, and the page is written next.
    ///
    /// From here on the status is [`TextFieldUpdateStatus::PossiblyChanged`],
    /// even if the write is never sent.
    IntentJournaled {
        /// A number for the record.
        id: NonZeroU64,
    },
    /// The page was written and read back.
    ImmediateReadback {
        /// What was read.
        whole_page: &'a [u8],
    },
    /// The session is over: the radio left programming mode, the connection was
    /// closed, and the same radio answered on a new one.
    SessionFinalized {
        /// The number of the session.
        id: NonZeroU64,
        /// What the policy asks for on the new connection.
        guards: G::Final<'a>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Fresh(Session),
    Intent,
    Readback,
    Finalize(Session),
    Complete,
    Halted,
}

/// A new text for one field, written in one programming session and checked in
/// a second one, over any connection.
///
/// [`UsbRadio::change_memory`] writes any number of names and lists in one
/// call, but only over USB. This type is for a program that opens the
/// connections itself and keeps its own record of each write:
///
/// 1. Read the page that `required_page` names, and prepare the update with it.
/// 2. Run the first session with [`Radio::set_text_field_session_until_exit`],
///    close the connection, and ask the radio for its identity on a new one.
///    Then [record](Self::record) [`TextFieldUpdateEvent::SessionFinalized`].
/// 3. Do the same again. The second session writes nothing.
///
/// ```
/// use kenwood_tmd750::memory::{ChannelNameText, ChannelNameUpdate, Configuration};
/// use kenwood_tmd750::types::MemoryChannelAddress;
///
/// /// Prepare a name for channel 40, which has none.
/// fn prepare(memory: &Configuration) -> Result<ChannelNameUpdate, Box<dyn std::error::Error>> {
///     let channel = MemoryChannelAddress::regular(40)?.into();
///     let page = memory.bytes(ChannelNameUpdate::required_page(channel)?.region())?;
///     let name = ChannelNameText::new("Simplex")?;
///     let update =
///         ChannelNameUpdate::prepare(memory.identity(), page, channel, None, Some(&name))?;
///     Ok(update)
/// }
/// ```
///
/// The page has 256 bytes, and those outside the field stay as they are. The
/// update checks the order of the events and compares the whole page with each
/// that is read; it does not talk to the radio, and believes what the events
/// say. After an error it accepts no further event and keeps its
/// [status](Self::status). Nothing writes the old page back.
///
/// [`UsbRadio::change_memory`]: crate::UsbRadio::change_memory
/// [`Radio::set_text_field_session_until_exit`]: crate::Radio::set_text_field_session_until_exit
#[derive(Debug)]
pub struct TextFieldUpdate<V: TextValue, G: GuardPolicy> {
    field: TextField,
    identity: Identity,
    page: Page,
    original: [u8; PAGE_SIZE],
    desired: [u8; PAGE_SIZE],
    current: Option<V>,
    requested: Option<V>,
    guards: G::Stored,
    status: TextFieldUpdateStatus,
    phase: Phase,
    sessions: Vec<NonZeroU64>,
    intent: Option<NonZeroU64>,
}

/// A [`TextFieldUpdate`] of the name of PM1.
pub type Pm1NameUpdate = TextFieldUpdate<Pm1Name, NoGuards>;
/// A [`TextFieldUpdate`] of the first own callsign for DV Gateway in PM Off.
pub type My1CallsignUpdate = TextFieldUpdate<My1Callsign, PmOffGatewayGuards>;
/// A [`TextFieldUpdate`] of the name of a channel.
pub type ChannelNameUpdate = TextFieldUpdate<ChannelNameText, NoGuards>;

/// Refuse a radio that is not in
/// [`WRITE_TARGETS`](crate::radio::WRITE_TARGETS).
fn check_identity(identity: &Identity) -> Result<(), TextFieldUpdateError> {
    if identity.is_write_target() {
        Ok(())
    } else {
        Err(TextFieldUpdateError::IdentityMismatch)
    }
}

/// Refuse anything but a whole page.
fn complete_page(bytes: &[u8]) -> Result<[u8; PAGE_SIZE], TextFieldUpdateError> {
    bytes
        .try_into()
        .map_err(|_| TextFieldUpdateError::PageLength {
            actual: bytes.len(),
        })
}

/// `original` with `desired` in `range`, which has to hold `expected` before.
fn replace_field(
    original: &[u8; PAGE_SIZE],
    range: Range<usize>,
    expected: &[u8],
    desired: &[u8],
    unchanged: bool,
) -> Result<[u8; PAGE_SIZE], TextFieldUpdateError> {
    if original.get(range) != Some(expected) {
        return Err(TextFieldUpdateError::CurrentValueMismatch);
    }
    if unchanged {
        return Err(TextFieldUpdateError::NoChange);
    }
    let mut page = *original;
    page.get_mut(range)
        .filter(|slice| slice.len() == desired.len())
        .ok_or(TextFieldUpdateError::UnsupportedDescriptor)?
        .copy_from_slice(desired);
    Ok(page)
}

impl<V: TextValue, G: GuardPolicy> TextFieldUpdate<V, G> {
    #[expect(
        clippy::too_many_arguments,
        reason = "each constructor gives all of them"
    )]
    const fn new(
        field: TextField,
        identity: Identity,
        page: Page,
        original: [u8; PAGE_SIZE],
        desired: [u8; PAGE_SIZE],
        current: Option<V>,
        requested: Option<V>,
        guards: G::Stored,
    ) -> Self {
        Self {
            field,
            identity,
            page,
            original,
            desired,
            current,
            requested,
            guards,
            status: TextFieldUpdateStatus::NotWritten,
            phase: Phase::Fresh(Session::Apply),
            sessions: Vec::new(),
            intent: None,
        }
    }

    /// Which text it changes.
    #[must_use]
    pub const fn field(&self) -> TextField {
        self.field
    }

    /// The page that holds the text.
    #[must_use]
    pub const fn page(&self) -> Page {
        self.page
    }

    /// The radio that the page was read from.
    #[must_use]
    pub const fn identity(&self) -> &Identity {
        &self.identity
    }

    /// The bytes of the page before the change.
    #[must_use]
    pub const fn original_page(&self) -> &[u8; PAGE_SIZE] {
        &self.original
    }

    /// The bytes of the page after the change.
    #[must_use]
    pub const fn desired_page(&self) -> &[u8; PAGE_SIZE] {
        &self.desired
    }

    /// The text before the change, or `None` if there is none.
    #[must_use]
    pub const fn current(&self) -> Option<&V> {
        self.current.as_ref()
    }

    /// The text after the change, or `None` if it is cleared.
    #[must_use]
    pub const fn requested(&self) -> Option<&V> {
        self.requested.as_ref()
    }

    /// What the policy compares with.
    #[must_use]
    pub const fn guards(&self) -> &G::Stored {
        &self.guards
    }

    /// Whether the radio has the new text, as far as the events say.
    #[must_use]
    pub const fn status(&self) -> TextFieldUpdateStatus {
        self.status
    }

    /// The session that comes next.
    ///
    /// # Errors
    ///
    /// Returns [`TextFieldUpdateError::UnexpectedEvent`] in the middle of a
    /// session, and [`TextFieldUpdateError::TerminalState`] when the update is
    /// complete or has failed.
    pub const fn next_session(&self) -> Result<TextFieldUpdateSession, TextFieldUpdateError> {
        match self.phase {
            Phase::Fresh(session) => Ok(session),
            Phase::Complete | Phase::Halted => Err(TextFieldUpdateError::TerminalState),
            _ => Err(TextFieldUpdateError::UnexpectedEvent),
        }
    }

    /// Take the next event.
    ///
    /// # Errors
    ///
    /// Returns an error for an event out of order, the number of an earlier
    /// session, another radio, a page that differs, and a state in which the
    /// text is not changed. The update then accepts no further event.
    pub fn record(
        &mut self,
        event: TextFieldUpdateEvent<'_, G>,
    ) -> Result<(), TextFieldUpdateError> {
        let result = self.record_inner(event);
        if result.is_err() && self.phase != Phase::Complete {
            self.phase = Phase::Halted;
        }
        result
    }

    /// Give the update up: it accepts no further event and keeps its
    /// [status](Self::status).
    pub const fn halt(&mut self) {
        if !matches!(self.phase, Phase::Complete) {
            self.phase = Phase::Halted;
        }
    }

    fn record_inner(
        &mut self,
        event: TextFieldUpdateEvent<'_, G>,
    ) -> Result<(), TextFieldUpdateError> {
        match (self.phase, event) {
            (Phase::Complete | Phase::Halted, _) => Err(TextFieldUpdateError::TerminalState),
            (
                Phase::Fresh(session),
                TextFieldUpdateEvent::FreshSession {
                    id,
                    identity,
                    memory_format,
                    whole_page,
                    guards,
                },
            ) => self.fresh_session(session, id, identity, memory_format, whole_page, &guards),
            (Phase::Intent, TextFieldUpdateEvent::IntentJournaled { id }) => {
                if self.intent.is_some() {
                    return Err(TextFieldUpdateError::UnexpectedEvent);
                }
                self.intent = Some(id);
                self.status = TextFieldUpdateStatus::PossiblyChanged;
                self.phase = Phase::Readback;
                Ok(())
            }
            (Phase::Readback, TextFieldUpdateEvent::ImmediateReadback { whole_page }) => {
                self.compare_page(whole_page, true)?;
                self.phase = Phase::Finalize(Session::Apply);
                Ok(())
            }
            (Phase::Finalize(session), TextFieldUpdateEvent::SessionFinalized { id, guards }) => {
                if self.sessions.last() != Some(&id) {
                    return Err(TextFieldUpdateError::SessionMismatch);
                }
                G::check_final(&self.identity, &guards)?;
                self.phase = match session {
                    Session::Apply => Phase::Fresh(Session::Verify),
                    Session::Verify => {
                        self.status = TextFieldUpdateStatus::VerifiedAcrossSessions;
                        Phase::Complete
                    }
                };
                Ok(())
            }
            _ => Err(TextFieldUpdateError::UnexpectedEvent),
        }
    }

    fn fresh_session(
        &mut self,
        session: Session,
        id: NonZeroU64,
        identity: &Identity,
        memory_format: u8,
        whole_page: &[u8],
        guards: &G::Fresh<'_>,
    ) -> Result<(), TextFieldUpdateError> {
        if self.sessions.contains(&id) {
            return Err(TextFieldUpdateError::ReusedSession);
        }
        if identity != &self.identity {
            return Err(TextFieldUpdateError::IdentityMismatch);
        }
        G::check_fresh_state(guards)?;
        if memory_format != 0 {
            return Err(TextFieldUpdateError::MemoryFormat {
                actual: memory_format,
            });
        }
        G::check_fresh_pages(&self.guards, guards)?;
        self.compare_page(whole_page, session == Session::Verify)?;
        self.sessions.push(id);
        self.phase = match session {
            Session::Apply => Phase::Intent,
            Session::Verify => Phase::Finalize(session),
        };
        Ok(())
    }

    fn compare_page(&self, bytes: &[u8], desired: bool) -> Result<(), TextFieldUpdateError> {
        if bytes.len() != PAGE_SIZE {
            return Err(TextFieldUpdateError::PageLength {
                actual: bytes.len(),
            });
        }
        let expected = if desired {
            &self.desired
        } else {
            &self.original
        };
        if bytes != expected {
            return Err(TextFieldUpdateError::PageMismatch);
        }
        Ok(())
    }
}

/// Why a text is refused, or why a [`TextFieldUpdate`] cannot be prepared or go
/// on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TextFieldUpdateError {
    /// The field does not take the text.
    #[error("{field} text must be {rule}")]
    InvalidText {
        /// The field.
        field: &'static str,
        /// What it takes.
        rule: &'static str,
    },
    /// The registry does not have the field in the form that is expected.
    #[error("generated descriptor is outside the bounded text-update scope")]
    UnsupportedDescriptor,
    /// The name of the channel is not in a page that is written.
    #[error("channel name address is outside the bounded name-table page scope")]
    UnsupportedPage,
    /// This crate does not write to the radio, or another radio answered than
    /// the one that the page was read from.
    #[error("text field update requires the exact target and baseline identity")]
    IdentityMismatch,
    /// The bytes that were given are no page of 256 bytes.
    #[error("text field update requires a complete 256-byte page, got {actual} bytes")]
    PageLength {
        /// How many there are.
        actual: usize,
    },
    /// The bytes that were given are no [`ControlPage`].
    #[error("text field update requires a complete 256-byte control page, got {actual} bytes")]
    ControlPageLength {
        /// How many there are.
        actual: usize,
    },
    /// The page holds another text than the expected one.
    #[error("expected text does not match the captured field")]
    CurrentValueMismatch,
    /// The old and the new text are the same.
    #[error("the field already holds the requested text; no change is needed")]
    NoChange,
    /// A profile is in use, not PM Off.
    #[error("MY1 update requires PM Off, got stored selector {actual}")]
    PmSelection {
        /// Its stored number.
        actual: u8,
    },
    /// DV Gateway is on.
    #[error("MY1 update requires Gateway Off, got {actual}")]
    GatewayMode {
        /// Its mode.
        actual: DvGatewayMode,
    },
    /// Another own callsign for DV Gateway is selected than the first.
    #[error("MY1 update requires stored MY selector zero, got {actual}")]
    MySelection {
        /// Its stored number, counted from 0.
        actual: u8,
    },
    /// The memory has a format that this crate does not know.
    #[error("text field update requires memory-format byte zero, got {actual}")]
    MemoryFormat {
        /// The format.
        actual: u8,
    },
    /// The page differs from the one that is expected at this step.
    #[error("whole-page comparison failed")]
    PageMismatch,
    /// The [`ControlPage`] was changed since the update was prepared.
    #[error("immutable control-page comparison failed")]
    ControlPageMismatch,
    /// Another event comes next.
    #[error("text field update events are out of order")]
    UnexpectedEvent,
    /// The number of the session was used before.
    #[error("text field update session ID was reused")]
    ReusedSession,
    /// The event ends another session than the one that began last.
    #[error("text field update finalization does not match the current session")]
    SessionMismatch,
    /// The update is complete, or has failed before.
    #[error("text field update is terminal and accepts no further events")]
    TerminalState,
}
