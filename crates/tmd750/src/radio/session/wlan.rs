//! WLAN during a long session.
//!
//! The main unit tells the operation panel whether WLAN (Menu 710) is on when
//! programming mode begins, and not again before the radio starts again. When
//! it is on, the panel [can crash](crate::radio::programming#with-wlan-on) some
//! seconds later. So a session that would take longer turns WLAN off, ends, and
//! leaves its work to the next one. That one turns WLAN on again before
//! anything else, so the work finds the memory as it was, and nothing that
//! fails later leaves WLAN off.

use std::future::ready;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use kenwood_schema::{DecodedFieldValue, FieldValue};
use kenwood_transport::Transport;

use super::{Access, Attendant, Finished, Request, SessionStep, Work, show};
use crate::error::Error;
use crate::memory::{Configuration, FieldDescriptor, MenuFieldId};
use crate::radio::programming::{McpSession, PageReplacement};
use crate::settings::{Setting, SettingsError, check_layout, pages_of};
use crate::transport::Interface;
use crate::types::{Page, Profile};

/// How many pages a session may exchange with WLAN on. The earliest crash that
/// was seen came about 3 seconds after programming mode was asked for. The
/// radio needs 0.9 seconds to begin it, and up to 50 ms for a page at the
/// panel's port while the panel connects to the network. In 11 sessions over
/// Bluetooth, 12 pages were over within 2 seconds after the request; their
/// slowest parts add up to 2.4 seconds.
const SHORT: usize = 12;

/// Where WLAN is stored.
const WLAN: &FieldDescriptor = &MenuFieldId::IPNET_WIRELESS_LAN.field().descriptor;

/// The pages that say whether WLAN is on in the profile in use, and in the
/// others.
static PAGES: LazyLock<Vec<Page>> =
    LazyLock::new(|| pages_of(&[Setting::Wlan, Setting::ActiveProfile]));

/// The profiles in which a session has turned WLAN off, and no later one has
/// turned it on again yet.
///
/// A [`TmD750`](crate::TmD750) shares this with the task of its session. So it
/// knows them also after a call was dropped.
#[derive(Debug, Clone, Default)]
pub(crate) struct WlanPause(Arc<Mutex<Vec<Profile>>>);

impl WlanPause {
    fn lock(&self) -> MutexGuard<'_, Vec<Profile>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn profiles(&self) -> Vec<Profile> {
        self.lock().clone()
    }

    /// Whether WLAN is still off for a session in any profile.
    pub(crate) fn keeps_it_off(&self) -> bool {
        !self.lock().is_empty()
    }

    fn begin(&self, profile: Profile) {
        let mut profiles = self.lock();
        if !profiles.contains(&profile) {
            profiles.push(profile);
        }
    }

    fn end(&self, profile: Profile) {
        self.lock().retain(|paused| *paused != profile);
    }
}

/// Whether a crash of the panel does harm in a session for `request` at
/// `interface`.
///
/// At its own port, the main unit goes on without the panel for long enough to
/// send all that it has. That does not include the start-up pictures, for which
/// it asks the panel. Nothing limits the time of a session that writes. One
/// that turns WLAN off is exempt, however many pages it has: that cannot be
/// protected by turning WLAN off.
pub(crate) fn is_exposed(request: &Request, interface: Option<Interface>) -> bool {
    match request.access {
        Access::Read => interface != Some(Interface::MainUnitUsb) || request.reads_a_picture(),
        Access::Write => true,
        Access::WlanOff => false,
    }
}

impl<T: Transport> McpSession<'_, T> {
    /// The profile in use, if WLAN (Menu 710) is on in it.
    ///
    /// The operation panel of such a radio [can
    /// crash](crate::radio::programming#with-wlan-on) some seconds after
    /// programming mode has begun. So call this before anything else in a session
    /// that writes or reads many pages. When it returns a profile, end the session
    /// with [`Self::exit`], and turn WLAN off with
    /// [`TmD750::turn_wlan_off`](crate::TmD750::turn_wlan_off) or at the radio.
    ///
    /// This reads eight pages. In a memory with a layout that this library does not
    /// know it does not find WLAN, and returns `None`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::read_page`].
    pub async fn profile_with_wlan_on(&mut self) -> Result<Option<Profile>, Error> {
        let memory = read_wlan(self).await?;
        let in_use = profile_in_use(&memory).ok();
        Ok(in_use.filter(|profile| is_on(&memory, *profile)))
    }
}

/// Read where WLAN is on, and which profile is in use.
async fn read_wlan<T: Transport>(mcp: &mut McpSession<'_, T>) -> Result<Configuration, Error> {
    let identity = mcp.identity()?.clone();
    let mut read = Vec::with_capacity(PAGES.len());
    for page in PAGES.iter().copied() {
        read.push((page, mcp.read_page(page).await?));
    }
    let memory = Configuration::from_pages(identity, read);
    Ok(memory.unwrap_or_else(|_| unreachable!("each page was read once, and whole")))
}

/// The profile in use, if this library knows the layout of `memory`.
fn profile_in_use(memory: &Configuration) -> Result<Profile, SettingsError> {
    check_layout(memory)?;
    memory.active_profile()
}

/// Whether a session for `request` can take so long that the panel crashes in
/// it.
fn is_long(request: &Request) -> bool {
    let further = request.further.as_ref().map_or(0, |further| further.count);
    let pages = request.pages.len() + further;
    let exchanged = match request.access {
        Access::Read => pages,
        // One that changes is also compared, written and read back.
        Access::Write | Access::WlanOff => 4 * pages,
    };
    exchanged > SHORT
}

/// Turn WLAN on again where an earlier session has turned it off, and return
/// the work of this one. Before a long one, turn WLAN off instead, and leave
/// the work in [`Finished::postponed`].
///
/// A stop counts only before WLAN is turned off. In a memory with an unknown
/// layout WLAN cannot be turned on again, and [`Finished::refusal`] then says
/// so.
pub(super) async fn see_to_wlan<T: Transport, R, E: From<SettingsError>>(
    mcp: &mut McpSession<'_, T>,
    work: Work<R, E>,
    pause: &WlanPause,
    attendant: &mut Attendant<'_>,
    finished: &mut Finished<R, E>,
) -> Result<Option<Work<R, E>>, Error> {
    let can_write = finished.report.identity.is_write_target();
    let can_crash = work.is_exposed && can_write && is_long(&work.request);
    if !can_crash && !pause.keeps_it_off() {
        return Ok(Some(work));
    }
    let memory = read_wlan(mcp).await?;
    let in_use = match profile_in_use(&memory) {
        Ok(in_use) => in_use,
        // Nobody knows where WLAN is in such a memory.
        Err(error) if pause.keeps_it_off() => {
            finished.refusal = Some(error.into());
            return Ok(None);
        }
        Err(_) => return Ok(Some(work)),
    };
    let was_on = is_on(&memory, in_use);
    attendant.can_wait = !was_on;
    if can_crash && was_on {
        show(mcp, attendant, SessionStep::TurningWlanOff).await?;
        if !finished.stops(attendant) {
            pause.begin(in_use);
            let switched = switch(mcp, &memory, in_use, false, finished).await;
            if switched.is_err() && mcp.journal().possibly_written.is_empty() {
                pause.end(in_use);
            }
            switched?;
            finished.postponed = Some(work);
            return Ok(None);
        }
    }
    for profile in pause.profiles() {
        if !is_on(&memory, profile) {
            switch(mcp, &memory, profile, true, finished).await?;
        }
        pause.end(profile);
    }
    Ok((!finished.stopped).then_some(work))
}

/// Turn WLAN on or off in `profile` of a radio that holds `memory`. The journal
/// of the session is then empty again, for its work.
async fn switch<T: Transport, R, E>(
    mcp: &mut McpSession<'_, T>,
    memory: &Configuration,
    profile: Profile,
    on: bool,
    finished: &mut Finished<R, E>,
) -> Result<(), Error> {
    let pages = switched(memory, profile, on);
    finished.wlan_in_doubt = Some((profile, on));
    let _written = mcp
        .compare_exchange_pages(&pages, |_page| ready(Ok(())), |_done| ready(()))
        .await?;
    finished.wlan_in_doubt = None;
    mcp.clear_journal();
    Ok(())
}

/// Whether WLAN is on in `profile`.
pub(crate) fn is_on(memory: &Configuration, profile: Profile) -> bool {
    let stored = memory.field(WLAN, Some(profile));
    let stored = stored.unwrap_or_else(|_| unreachable!("the session read this setting"));
    stored == DecodedFieldValue::Bool(true)
}

/// The pages to write that turn WLAN on or off in `profile`.
pub(crate) fn switched(memory: &Configuration, profile: Profile, on: bool) -> Vec<PageReplacement> {
    let mut after = memory.clone();
    after
        .set_field(WLAN, Some(profile), FieldValue::Bool(on))
        .unwrap_or_else(|_| unreachable!("the session read this setting"));
    memory
        .replacements(&after)
        .unwrap_or_else(|_| unreachable!("a setting lies in whole pages"))
}
