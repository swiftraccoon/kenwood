//! The clock of the operation panel, which can undo a change in the memory.

use std::time::Duration;

use super::{McpSession, PageReplacement};
use crate::error::Error;
use crate::memory::{Configuration, MenuFieldId};
use crate::types::{Profile, Region};
use kenwood_transport::Transport;

/// How long after the beginning of a session the operation panel can still
/// [store Menus 950 and 951](super#what-the-panel-stores-by-itself) by itself.
///
/// This is more than twice the longest time that was seen on a radio.
pub const CLOCK_SETUP_TIME: Duration = Duration::from_secs(25);

/// What the panel stores then: Menus 950 and 951.
const CLOCK: [MenuFieldId; 2] = [
    MenuFieldId::RADIO_TIME_ZONE,
    MenuFieldId::RADIO_AUTO_CORRECTION,
];

impl<T: Transport> McpSession<'_, T> {
    /// How long the operation panel can still
    /// [undo](super#what-the-panel-stores-by-itself) one of `replacements`: the
    /// rest of [`CLOCK_SETUP_TIME`], or zero when it undoes none of them.
    ///
    /// [`Self::compare_exchange_pages`] waits for that long by itself. A program
    /// that shows the wait, or that can be told to stop, does it before that:
    ///
    /// ```no_run
    /// use kenwood_tmd750::Error;
    /// use kenwood_tmd750::radio::programming::{McpSession, PageReplacement};
    /// use kenwood_transport::Transport;
    ///
    /// /// Returns `false` when the program was told to stop.
    /// async fn wait<T: Transport>(
    ///     session: &mut McpSession<'_, T>,
    ///     pages: &[PageReplacement],
    ///     should_stop: impl Fn() -> bool,
    /// ) -> Result<bool, Error> {
    ///     let left = session.clock_setup_left(pages).await?;
    ///     if !left.is_zero() {
    ///         println!("The panel sets up its clock for {} seconds.", left.as_secs());
    ///     }
    ///     session.wait_unless(left, should_stop).await
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::read_page`]. It reads pages only when
    /// `replacements` have another time zone, NTP Auto Correction or profile in
    /// use.
    pub async fn clock_setup_left(
        &mut self,
        replacements: &[PageReplacement],
    ) -> Result<Duration, Error> {
        let places = places();
        let is_changed = |place: &Region| replacements.iter().any(|page| page.changes(*place));
        if self.radio.time_in_mcp() >= CLOCK_SETUP_TIME || !places.iter().any(is_changed) {
            return Ok(Duration::ZERO);
        }
        let before = self.read_regions(&places, |_progress| async {}).await?;
        // The panel stores it in the profile that is in use then. That is the one from
        // before until the page with its number is written.
        let selects = |page: &PageReplacement| page.changes(profile_in_use());
        let selection = replacements.iter().position(selects).unwrap_or_default();
        let (before_selection, _) = replacements.split_at(selection);
        let held = clock(&before);
        let keep = |pages: &[PageReplacement]| clock(&before.with_pages(pages)) == held;
        Ok(match held {
            Some([_, 0]) => Duration::ZERO,
            Some(_) if keep(before_selection) && keep(replacements) => Duration::ZERO,
            _ => CLOCK_SETUP_TIME.saturating_sub(self.radio.time_in_mcp()),
        })
    }
}

/// The bytes that hold the number of the profile in use and [`CLOCK`] in every
/// profile.
fn places() -> Vec<Region> {
    let clocks = Profile::ALL
        .into_iter()
        .flat_map(|profile| CLOCK.map(|field| place(field, profile)));
    std::iter::once(profile_in_use()).chain(clocks).collect()
}

/// The byte that holds the number of the profile in use.
fn profile_in_use() -> Region {
    place(MenuFieldId::PM_PM_SELECT, Profile::PmOff)
}

/// The byte that holds `field` in `profile`.
fn place(field: MenuFieldId, profile: Profile) -> Region {
    let region = field.field().descriptor.region(Some(profile));
    region.unwrap_or_else(|_| unreachable!("the registry holds fields of the memory"))
}

/// [`CLOCK`] in the profile in use, unless that is none of the six.
fn clock(memory: &Configuration) -> Option<[u8; 2]> {
    let profile = memory.active_profile().ok()?;
    let [zone, ntp] = CLOCK.map(|field| memory.array(place(field, profile)).ok());
    let ([zone], [ntp]) = (zone?, ntp?);
    Some([zone, ntp])
}
