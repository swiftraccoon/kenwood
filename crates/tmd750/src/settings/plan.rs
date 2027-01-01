//! Working out what a list of changes does, before anything is written.

use std::collections::BTreeSet;
use std::fmt;

use kenwood_schema::DecodedFieldValue;

use super::Setting;
use super::change::{Change, Effect, InvalidValue};
use super::ports::{deciding_with, effect_of_moving};
use super::rules::{BAND_ROLES, broken, related};
use super::value::Value;
use super::view::{Difference, MEMORY_FORMAT, Settings, SettingsError, places, priority_flag};
use crate::error::{SchemaError, debug_is_message};
use crate::memory::{Configuration, PatchPlanner, PatchSet};
use crate::protocol::mcp::regions::pages_holding;
use crate::radio::programming::PageReplacement;
use crate::types::{Page, Profile, Region};

#[cfg(test)]
mod tests;

/// What a list of changes does to a radio's settings.
///
/// [`Settings::plan`] makes it without a radio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    changed: Vec<Difference>,
    undo: Vec<Change>,
    after: Settings,
    replacements: Vec<PageReplacement>,
    guarded: Vec<PageReplacement>,
}

impl Plan {
    /// The settings that get another value. A change to the value a setting
    /// already holds is left out.
    #[must_use]
    pub fn changed(&self) -> &[Difference] {
        &self.changed
    }

    /// The changes that put the old values back.
    ///
    /// They name their profile, and an old value that
    /// [needs a permission](crate::settings#values-that-need-a-permission) needs it
    /// here too. An old value that is [not recognized](Value::is_recognized) is
    /// left out: only a backup holds it. An old PTT band that the display hides by
    /// then [is not used](crate::settings#settings-that-exclude-one-another).
    #[must_use]
    pub fn undo(&self) -> Vec<Change> {
        self.undo.clone()
    }

    /// The settings as they are after the changes.
    #[must_use]
    pub const fn after(&self) -> &Settings {
        &self.after
    }

    /// The pages of memory to write, for [`McpSession::compare_exchange_pages`].
    ///
    /// [`McpSession::compare_exchange_pages`]: crate::radio::programming::McpSession::compare_exchange_pages
    #[must_use]
    pub fn replacements(&self) -> &[PageReplacement] {
        &self.replacements
    }

    /// The pages of [`Self::replacements`] together with those that the plan
    /// relies on, which stay as they are.
    ///
    /// These are for settings that were read some time ago.
    /// [`McpSession::compare_exchange_pages`] compares every page with the radio
    /// before it writes the first, so it refuses the plan when one of these was
    /// changed at the radio since: the profile in use, a setting to change, or a
    /// setting it has to fit together with.
    ///
    /// [`McpSession::compare_exchange_pages`]: crate::radio::programming::McpSession::compare_exchange_pages
    #[must_use]
    pub fn guarded_replacements(&self) -> &[PageReplacement] {
        &self.guarded
    }

    /// The parts of the plan that a report keeps: the differences and the
    /// changes that undo them.
    pub(crate) fn into_report(self) -> (Vec<Difference>, Vec<Change>) {
        (self.changed, self.undo)
    }
}

impl Settings {
    /// Work out what `changes` do to these settings, all of them together or
    /// none.
    ///
    /// ```no_run
    /// use kenwood_tmd750::settings::{Setting, Settings};
    ///
    /// let settings = Settings::from_d750(&std::fs::read("radio.d750")?)?;
    /// let plan = settings.plan([
    ///     Setting::BeepVolume.to("Level 3")?,
    ///     Setting::AprsMyCallsign.to("N0CALL-9")?,
    /// ])?;
    /// for difference in plan.changed() {
    ///     println!("{difference}");
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the first [`PlanError`] that applies to `changes`.
    pub fn plan(&self, changes: impl IntoIterator<Item = Change>) -> Result<Plan, PlanError> {
        let mut changes: Vec<Change> = changes.into_iter().collect();
        let active = self.active_profile();
        check(&changes)?;
        for profile in Profile::ALL {
            if self.shows_one_band(profile) {
                let held = BAND_ROLES.map(|role| self.stored(role, profile));
                let is_here = |change: &Change| change.scope(active) == Some(profile);
                follow_display(&mut changes, held, is_here);
            }
        }
        let mut seen = BTreeSet::new();
        let mut touched = Vec::new();
        let mut planner = PatchPlanner::new();
        for change in &changes {
            let setting = change.setting();
            let scope = change.scope(active);
            if !seen.insert((setting, scope)) {
                return Err(PlanError::Repeated { setting });
            }
            let profile = scope.unwrap_or(active);
            if change.stored == self.stored(setting, profile) {
                continue;
            }
            for (field, value) in setting.spec().kind.fields().iter().zip(&change.stored) {
                let _planner = planner.set(field, Some(profile), value.as_field_value())?;
            }
            touched.push((change, scope));
        }
        let after = self.patched(&planner.finish()?);
        for change in &changes {
            after.check_units(change, active)?;
        }
        self.check_outcome(&after, &touched)?;
        Ok(Plan {
            changed: touched
                .iter()
                .map(|(change, scope)| Difference::between(self, &after, change.setting(), *scope))
                .collect(),
            undo: touched
                .iter()
                .filter_map(|(change, scope)| {
                    let setting = change.setting();
                    let profile = scope.unwrap_or(active);
                    Change::restoring(setting, *scope, self.stored(setting, profile))
                })
                .collect(),
            replacements: self.replacements(&after, Vec::new()),
            guarded: self.replacements(&after, self.relied_on(&changes, &after)),
            after,
        })
    }

    /// Check the settings that have another value in `after` like a list of
    /// changes, and return them. They are allowed what
    /// [`Configuration::change_settings`] was. Other parts of the memory may differ
    /// too.
    pub(super) fn check_changed(&self, after: &Self) -> Result<Vec<Difference>, PlanError> {
        let active = self.active_profile();
        let differences = self.differences(after);
        let permitted = after.configuration().permitted();
        let changes = differences
            .iter()
            .map(|difference| Ok(difference.change()?.permitted_by(&permitted, active)))
            .collect::<Result<Vec<_>, InvalidValue>>()?;
        check(&changes)?;
        let touched: Vec<_> = changes
            .iter()
            .map(|change| (change, change.scope(active)))
            .collect();
        self.check_outcome(after, &touched)?;
        // The channel is no setting, but Priority Scan depends on it.
        if self.has_priority_channel() && !after.has_priority_channel() {
            for profile in Profile::ALL {
                after.check_rules(Setting::PriorityScan, Some(profile))?;
            }
        }
        // Nor is the display, on which the PTT band depends.
        for profile in self.other_displays(after) {
            after.check_rules(Setting::PttBand, Some(profile))?;
        }
        Ok(differences)
    }

    /// Check that the settings of `after` fit together where these were
    /// `touched`, each in its profile, and that the changes allow what they do
    /// together.
    fn check_outcome(
        &self,
        after: &Self,
        touched: &[(&Change, Option<Profile>)],
    ) -> Result<(), PlanError> {
        let active = self.active_profile();
        for (change, scope) in touched {
            let setting = change.setting();
            after.check_rules(setting, *scope)?;
            let profile = scope.unwrap_or(active);
            if let Some(effect) = effect_of_moving(setting, (self, profile), (after, profile))
                && !change.allows(effect)
            {
                return Err(PlanError::NotAllowed {
                    setting,
                    value: change.value().clone(),
                    effect,
                });
            }
        }
        touched
            .iter()
            .find(|(change, _)| change.setting() == Setting::ActiveProfile)
            .map_or(Ok(()), |(change, _)| self.check_recall(after, change))
    }

    /// Check what `setting` demands of others, or they of it. The scope is
    /// `None` for a setting that holds one value for the whole radio.
    fn check_rules(&self, setting: Setting, scope: Option<Profile>) -> Result<(), PlanError> {
        let active = self.active_profile();
        broken(self, setting, scope.unwrap_or(active)).map_or(Ok(()), |rule| {
            Err(PlanError::Rule {
                setting,
                profile: scope.filter(|profile| *profile != active),
                condition: rule.condition,
            })
        })
    }

    /// The same settings with `patches` applied.
    fn patched(&self, patches: &PatchSet) -> Self {
        let mut configuration = self.configuration().clone();
        patches
            .apply(&mut configuration)
            .unwrap_or_else(|_| unreachable!("the pages of all settings were read"));
        Self::new(configuration).unwrap_or_else(|_| {
            unreachable!("a patch keeps the pages, the layout and a known profile")
        })
    }

    /// The pages that hold what `changes` rely on: the layout of the memory, the
    /// profile in use, the settings to change, those that have to fit together
    /// with them and those that decide with them whether a port takes commands.
    fn relied_on(&self, changes: &[Change], after: &Self) -> Vec<Page> {
        let active = self.active_profile();
        let mut settings = vec![(Setting::ActiveProfile, active)];
        for change in changes {
            let setting = change.setting();
            let profile = change.profile().unwrap_or(active);
            settings.push((setting, profile));
            settings.extend(related(setting).map(|related| (related, profile)));
            let deciding = deciding_with(setting).iter();
            settings.extend(deciding.map(|deciding| (*deciding, profile)));
            if change.units.is_some() {
                settings.push((Setting::SpeedDistanceUnits, profile));
            }
            if setting == Setting::ActiveProfile {
                let compared = Setting::ALL.iter().copied().filter(|setting| {
                    setting.spec().gate.is_some() || !deciding_with(*setting).is_empty()
                });
                settings.extend(compared.flat_map(|setting| {
                    [active, after.active_profile()].map(|profile| (setting, profile))
                }));
                // The byte for the display lies in the same page as the control band.
                settings.extend(BAND_ROLES.map(|role| (role, after.active_profile())));
            }
        }
        let priority = changes
            .iter()
            .any(|change| change.setting() == Setting::PriorityScan);
        let regions: Vec<Region> = settings
            .into_iter()
            .flat_map(|(setting, profile)| places(setting, profile))
            .map(|(region, _)| region)
            .chain([MEMORY_FORMAT])
            .chain(priority.then(priority_flag))
            .collect();
        pages_holding(&regions)
    }

    /// The pages that differ in `after`, together with those `relied_on`.
    fn replacements(&self, after: &Self, relied_on: Vec<Page>) -> Vec<PageReplacement> {
        self.configuration()
            .guarded_replacements(after.configuration(), relied_on)
            .unwrap_or_else(|_| unreachable!("settings lie in pages that were read"))
    }

    /// Check that the unit typed for `change` is the one that Menu 970 selects
    /// here.
    fn check_units(&self, change: &Change, active: Profile) -> Result<(), PlanError> {
        let profile = change.profile().unwrap_or(active);
        if change.units.is_none() || change.units == self.units(profile) {
            return Ok(());
        }
        Err(PlanError::Units {
            setting: change.setting(),
            value: change.value().clone(),
            units: self.get_in(Setting::SpeedDistanceUnits, profile),
        })
    }

    /// Check what the profile that `change` recalls brings into effect.
    fn check_recall(&self, after: &Self, change: &Change) -> Result<(), PlanError> {
        let (active, recalled) = (self.active_profile(), after.active_profile());
        if !change.is_undo()
            && let Some(rule) = broken(after, Setting::PttBand, recalled)
        {
            return Err(PlanError::Rule {
                setting: Setting::PttBand,
                profile: Some(recalled),
                condition: rule.condition,
            });
        }
        for setting in Setting::ALL.iter().copied() {
            let value = after.get(setting);
            if !setting.is_per_profile() || value == self.get(setting) {
                continue;
            }
            let effect = after
                .effect_of(setting, recalled)
                .or_else(|| effect_of_moving(setting, (self, active), (after, recalled)));
            if let Some(effect) = effect
                && !change.allows(effect)
            {
                return Err(PlanError::Recall {
                    profile: recalled,
                    setting,
                    value,
                    effect,
                });
            }
        }
        Ok(())
    }
}

impl Configuration {
    /// Give settings other values, all of them together or none.
    ///
    /// This is how [`TmD750::change_memory`](crate::TmD750::change_memory)
    /// changes settings together with channels and lists:
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Profile, Setting, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let quiet = [
    ///     Setting::Beep.to("Off")?,
    ///     Setting::Beep.to("Off")?.in_profile(Profile::Pm1),
    /// ];
    /// let _report = TmD750::find()?
    ///     .change_memory("before.d750", move |memory| {
    ///         memory.change_settings(quiet)?;
    ///         Ok(())
    ///     })
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A value that
    /// [needs a permission](crate::settings#values-that-need-a-permission) has to
    /// have it here. [`TmD750::change_memory`](crate::TmD750::change_memory) then
    /// writes this value, however it got there: a change to a value that the
    /// configuration holds already, from a copied profile for example, allows it as
    /// well.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Settings::plan`], and [`PlanError::Memory`] when
    /// this does not hold all settings. The configuration then stays as it was.
    pub fn change_settings(
        &mut self,
        changes: impl IntoIterator<Item = Change>,
    ) -> Result<(), PlanError> {
        let changes: Vec<Change> = changes.into_iter().collect();
        let before = Settings::new(self.clone())?;
        let active = before.active_profile();
        let plan = before.plan(changes.iter().cloned())?;
        *self = plan.after().configuration().clone();
        let permitted = changes.into_iter().filter(Change::has_permission);
        self.permit(permitted.map(|change| match change.scope(active) {
            Some(profile) => change.in_profile(profile),
            None => change,
        }));
        Ok(())
    }
}

/// Let the PTT band follow the control band in `changes` that take others back,
/// for a display that shows one band by now.
///
/// The radio holds `held` as control band and PTT band, in their stored form,
/// and `is_here` picks the changes for the profile of that display.
pub(super) fn follow_display(
    changes: &mut Vec<Change>,
    held: [Vec<DecodedFieldValue>; 2],
    is_here: impl Fn(&Change) -> bool,
) {
    let of_role = |role| {
        let mut here = changes.iter().filter(|change| is_here(change));
        here.find(|change| change.setting() == role)
    };
    let roles = BAND_ROLES.map(of_role);
    let Some(scope) = roles.iter().flatten().map(|change| change.profile()).next() else {
        return;
    };
    if !roles.iter().flatten().all(|change| change.is_undo()) {
        return;
    }
    let [control, ptt] = held;
    let [new_control, new_ptt] = roles.map(|role| role.map(|change| change.stored.clone()));
    let control = new_control.unwrap_or(control);
    if new_ptt.unwrap_or(ptt) != control {
        changes.retain(|change| change.setting() != Setting::PttBand || !is_here(change));
        changes.extend(Change::restoring(Setting::PttBand, scope, control));
    }
}

/// Refuse what can be refused without knowing what the radio holds.
pub(crate) fn check(changes: &[Change]) -> Result<(), PlanError> {
    let mut seen = BTreeSet::new();
    for change in changes {
        let setting = change.setting();
        if change.profile().is_some() && !setting.is_per_profile() {
            return Err(PlanError::WholeRadio { setting });
        }
        if !seen.insert((setting, change.profile())) {
            return Err(PlanError::Repeated { setting });
        }
        if let Some(effect) = change.effect()
            && !change.allows(effect)
        {
            return Err(PlanError::NotAllowed {
                setting,
                value: change.value().clone(),
                effect,
            });
        }
    }
    Ok(())
}

debug_is_message!(PlanError);

/// Why a list of changes is refused. Nothing was written.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PlanError {
    /// The value is none that the setting accepts. Only
    /// [`TmD750::change_memory`](crate::TmD750::change_memory) can bring this,
    /// because [`Setting::to`] refuses such a value.
    #[error(transparent)]
    Value(#[from] InvalidValue),
    /// The value has an effect that the change does not allow.
    #[error("{setting}: with {} {effect}", value.quoted())]
    NotAllowed {
        /// The setting.
        setting: Setting,
        /// The value asked for.
        value: Value,
        /// The effect to allow.
        effect: Effect,
    },
    /// The profile to recall holds a value with an effect that the change of
    /// [`Setting::ActiveProfile`] does not allow.
    #[error("{profile} sets {setting} to {}: then {effect}", value.quoted())]
    Recall {
        /// The profile to recall.
        profile: Profile,
        /// The setting that has the effect.
        setting: Setting,
        /// The value it holds in that profile.
        value: Value,
        /// The effect to allow.
        effect: Effect,
    },
    /// The settings would not fit together.
    #[error("{}{condition}", Prefix(*profile))]
    Rule {
        /// The changed setting that the condition is about.
        setting: Setting,
        /// The profile, when it is not the one in use.
        profile: Option<Profile>,
        /// The condition that has to hold.
        condition: &'static str,
    },
    /// The value was given in another unit than the radio uses.
    #[error("{setting}: {value} is not in the unit that Menu 970 selects, {units}")]
    Units {
        /// The setting.
        setting: Setting,
        /// The value asked for.
        value: Value,
        /// What Menu 970 selects.
        units: Value,
    },
    /// The setting is listed twice for the same profile.
    #[error("{setting} is listed twice")]
    Repeated {
        /// The setting.
        setting: Setting,
    },
    /// A profile is named for a setting that has none.
    #[error("{setting} holds one value for the whole radio; name no profile for it")]
    WholeRadio {
        /// The setting.
        setting: Setting,
    },
    /// The settings cannot be read from the memory that was to be changed. Only
    /// [`Configuration::change_settings`] returns this.
    #[error(transparent)]
    Memory(#[from] SettingsError),
    /// The storage of a setting refused the value.
    #[error(transparent)]
    Schema(#[from] SchemaError),
}

/// `PM1: `, or nothing without a profile.
struct Prefix(Option<Profile>);

impl fmt::Display for Prefix {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0
            .map_or(Ok(()), |profile| write!(formatter, "{profile}: "))
    }
}
