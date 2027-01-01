//! WLAN, turned off and on in programming sessions that are over before the
//! operation panel can crash.

use super::backup::captured;
use super::run::Shielded;
use super::session::Planned;
use super::{TmD750, TmD750Error};
use crate::radio::readiness::ControlHost;
use crate::radio::session::wlan::{is_on, switched};
use crate::radio::session::{Access, Request, Writes};
use crate::settings::{Change, Difference, Setting, check_layout, pages_of};
use crate::types::Profile;

impl<H: ControlHost> TmD750<H> {
    /// Turn WLAN (Menu 710) off in all six profiles, and return those in which it
    /// was on.
    ///
    /// With WLAN on, a call that uses programming mode for long
    /// [turns WLAN off for itself](super#wlan) and on again, and takes about 20
    /// seconds more for that. Before several such calls, this saves them the time:
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// let profiles = radio.turn_wlan_off().await?;
    /// let saved = radio.back_up("saved.d750").await;
    /// let _changed = radio.turn_wlan_on(&profiles).await?;
    /// println!("Saved from {}", saved?.identity());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// This uses programming mode itself: the radio stops receiving and starts
    /// again. It exchanges 11 pages at most while WLAN is on in the profile in use,
    /// which is over before the earliest crash that was seen. So when WLAN is on in
    /// other profiles, too, a second session follows for those, and the radio
    /// starts again twice. This saves no backup, because reading one takes longer:
    /// [`Self::turn_wlan_on`] with the returned profiles takes the change back.
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. [`TmD750Error::written`] tells whether anything was
    /// changed, and [`TmD750Error::undo`] has the changes that take it back.
    pub async fn turn_wlan_off(&mut self) -> Result<Vec<Profile>, TmD750Error> {
        let _call = self.begin_call();
        let (mut changed, left) = self.switch_wlan(false, &Profile::ALL, true).await?;
        if !left.is_empty() {
            // What has begun to write finishes.
            let observer = self.observer.keeping_panics();
            let shielded = Shielded::from_all(self, &observer);
            let others = shielded.radio.switch_wlan(false, &left, false).await;
            drop(shielded);
            let (others, _none) = others.map_err(|error| error.with_wlan_off(changed.clone()))?;
            self.observer.let_go_on(&observer);
            changed.extend(others);
            changed.sort_unstable();
        }
        Ok(changed)
    }

    /// Turn WLAN (Menu 710) on in `profiles`, and return those in which it was off.
    ///
    /// This is the way back from [`Self::turn_wlan_off`], and it saves no backup
    /// either. When WLAN is on already in the profile in use, this turns it
    /// [off for itself](super#wlan) and on again, as every long call does. For no
    /// profile it does nothing, and the radio goes on receiving.
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. [`TmD750Error::written`] tells whether anything was
    /// changed, and [`TmD750Error::undo`] has the changes that take it back.
    pub async fn turn_wlan_on(
        &mut self,
        profiles: &[Profile],
    ) -> Result<Vec<Profile>, TmD750Error> {
        if profiles.is_empty() {
            return Ok(Vec::new());
        }
        let (changed, _none) = self.switch_wlan(true, profiles, false).await?;
        Ok(changed)
    }

    /// Turn WLAN on or off in `profiles`. Return those that this changed, and those
    /// that are still to be changed: when the profile in use has to be, and
    /// `in_use_alone` says so, this changes only that one.
    async fn switch_wlan(
        &mut self,
        on: bool,
        profiles: &[Profile],
        in_use_alone: bool,
    ) -> Result<(Vec<Profile>, Vec<Profile>), TmD750Error> {
        let mut changed = Profile::ALL.to_vec();
        changed.retain(|profile| profiles.contains(profile));
        let access = if on { Access::Write } else { Access::WlanOff };
        let request = Request::new(access, pages_of(&[Setting::Wlan, Setting::ActiveProfile]));
        let (switched, _no_backup) = self
            .session(request, move |identity, pages| {
                let before = captured(identity, pages);
                check_layout(&before)?;
                changed.retain(|profile| is_on(&before, *profile) != on);
                let mut left = Vec::new();
                let alone = before.active_profile().ok().filter(|_| in_use_alone);
                if let Some(in_use) = alone.filter(|in_use| changed.contains(in_use)) {
                    left = changed;
                    left.retain(|profile| *profile != in_use);
                    changed = vec![in_use];
                }
                let mut replacements = Vec::new();
                let mut differences = Vec::new();
                for profile in &changed {
                    for page in switched(&before, *profile, on) {
                        differences.push((page.page(), difference(*profile, on)));
                        replacements.push(page);
                    }
                }
                let writes = Writes {
                    backup: None,
                    replacements,
                };
                let undo = changed.iter().map(|profile| to(*profile, !on));
                let planned = Planned {
                    before: None,
                    differences,
                    undo: undo.collect(),
                    is_part: !left.is_empty(),
                    value: (changed, left),
                };
                Ok((writes, planned))
            })
            .await?;
        Ok(switched)
    }
}

/// The change that turns WLAN on or off in `profile`.
pub(super) fn to(profile: Profile, on: bool) -> Change {
    Setting::Wlan
        .to(if on { "On" } else { "Off" })
        .unwrap_or_else(|_| unreachable!("the setting is a switch"))
        .in_profile(profile)
}

/// That WLAN is turned on or off in `profile`.
pub(super) fn difference(profile: Profile, on: bool) -> Difference {
    let value = |on| to(profile, on).value().clone();
    Difference::in_profile(profile, Setting::Wlan, value(!on), value(on))
}
