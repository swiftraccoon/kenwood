//! What the settings make of the ports of the radio.

use super::Setting;
use super::change::{Change, Effect};
use super::plan::{Plan, PlanError};
use super::view::Settings;
use crate::transport::UsbRole;
use crate::types::Profile;

/// The modes in which a port takes no commands, each with the menu that names
/// the port. The mode is on while its value has an [`Effect`].
const MODES: [(Setting, Setting); 2] = [
    (Setting::DvGatewayMode, Setting::DvGatewayInterface),
    (Setting::DvDataMode, Setting::DvInterface),
];

/// Menus 982 to 986.
const INTERFACES: [Setting; 5] = [
    Setting::GpsOutputInterface,
    Setting::AprsOutputInterface,
    Setting::KissInterface,
    Setting::DvInterface,
    Setting::DvGatewayInterface,
];

/// The mode that takes the port which `interface` names, for a menu that names
/// the port of such a mode.
pub(super) fn mode_at(interface: Setting) -> Option<Setting> {
    MODES
        .into_iter()
        .find(|(_, named_by)| *named_by == interface)
        .map(|(mode, _)| mode)
}

/// What naming another port in `interface` does that a change has to allow: the
/// effect of its mode, when that is on both before and after. A mode that is
/// only turned on has the effect by itself.
pub(super) fn effect_of_moving(
    interface: Setting,
    before: (&Settings, Profile),
    after: (&Settings, Profile),
) -> Option<Effect> {
    let mode = mode_at(interface)?;
    let [before, after] =
        [before, after].map(|(settings, profile)| settings.effect_of(mode, profile));
    before.and(after)
}

/// How Menus 982 to 986 call the port. They never name a drive.
const fn interface(role: UsbRole) -> Option<&'static str> {
    match role {
        UsbRole::MainUnit => Some("USB (Main Unit)"),
        UsbRole::OperationPanel => Some("USB (Panel)"),
        UsbRole::MassStorage => None,
    }
}

impl Settings {
    /// The setting because of which this USB port takes no commands, as the
    /// radio is set in the profile in use. `None` for a port that takes them.
    ///
    /// | Setting | Which port takes no commands |
    /// |---|---|
    /// | [`Setting::UsbFunction`] is `Mass Storage` | both, and [`UsbRole::MassStorage`] in any case: the radio is a drive |
    /// | [`Setting::DvGatewayMode`] is `Terminal Mode` | the one that [`Setting::DvGatewayInterface`] names: it is a modem |
    /// | [`Setting::DvDataMode`] is on | the one that [`Setting::DvInterface`] names, while a band is in DV or DR mode: the radio transmits what a computer writes there |
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Settings, UsbRole};
    ///
    /// let settings = Settings::from_d750(&std::fs::read("radio.d750")?)?;
    /// if let Some(setting) = settings.port_taken_by(UsbRole::OperationPanel) {
    ///     let value = settings.get(setting);
    ///     println!("the panel takes no commands, because of {setting}: {value}");
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// A port that carries packets in [KISS mode](crate::radio::kiss) takes no
    /// commands either, but that mode is no setting.
    #[must_use]
    pub fn port_taken_by(&self, role: UsbRole) -> Option<Setting> {
        let Some(name) = interface(role) else {
            return Some(Setting::UsbFunction);
        };
        if self.get(Setting::UsbFunction) == "Mass Storage" {
            return Some(Setting::UsbFunction);
        }
        MODES
            .into_iter()
            .find(|(mode, named_by)| {
                self.effect_of(*mode, self.active_profile()).is_some()
                    && self.get(*named_by) == name
            })
            .map(|(mode, _)| mode)
    }

    /// Those of Menus 982 to 986 that name this USB port in the profile in use:
    /// what the radio uses it for besides commands.
    ///
    /// Such a menu says where the data goes, not whether any is sent:
    /// [`Setting::GpsPcOutput`] and [`Setting::AprsPcOutput`], for example, turn
    /// the output of the first two on.
    pub fn port_use(&self, role: UsbRole) -> impl Iterator<Item = Setting> {
        let name = interface(role);
        INTERFACES
            .into_iter()
            .filter(move |menu| name.is_some_and(|name| self.get(*menu) == name))
    }

    /// [`Self::plan`] for a computer that is connected to the USB port `role`. The
    /// changes also have to allow it when they take this port away from commands.
    pub(crate) fn plan_at(
        &self,
        role: Option<UsbRole>,
        changes: Vec<Change>,
    ) -> Result<Plan, PlanError> {
        let effect = Effect::Disconnects;
        let is_allowed = changes.iter().any(|change| change.allows(effect));
        let plan = self.plan(changes)?;
        let taken = |settings: &Self| settings.port_taken_by(role?);
        if !is_allowed
            && taken(self).is_none()
            && let Some(setting) = taken(plan.after())
        {
            return Err(PlanError::NotAllowed {
                setting,
                value: plan.after().get(setting),
                effect,
            });
        }
        Ok(plan)
    }

    /// What the radio does with the value of `setting` in `profile` that a
    /// change has to allow.
    pub(super) fn effect_of(&self, setting: Setting, profile: Profile) -> Option<Effect> {
        setting.spec().effect(&self.get_in(setting, profile))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MenuWritePolicy, menu_field};
    use crate::settings::fixture::{factory, stored};

    type TestError = Box<dyn std::error::Error>;
    type TestResult = Result<(), TestError>;

    /// A new radio with these changes.
    fn set_to(changes: &[Change]) -> Result<Settings, TestError> {
        Ok(Settings::new(stored(factory()?.configuration(), changes)?)?)
    }

    /// What takes the port of the main unit and the one of the panel.
    fn taken(changes: &[Change]) -> Result<[Option<Setting>; 2], TestError> {
        let settings = set_to(changes)?;
        assert_eq!(
            settings.port_taken_by(UsbRole::MassStorage),
            Some(Setting::UsbFunction),
            "a drive takes no commands"
        );
        Ok([UsbRole::MainUnit, UsbRole::OperationPanel].map(|role| settings.port_taken_by(role)))
    }

    #[test]
    fn a_mode_takes_the_port_that_its_menu_names() -> TestResult {
        let gateway = |mode: &str| Setting::DvGatewayMode.to(mode);
        let modem_at = |port: &str| Setting::DvGatewayInterface.to(port);
        let data_at = |port: &str| Setting::DvInterface.to(port);
        let data = Setting::DvDataMode.to("On")?;
        let (terminal, by_gateway) = (gateway("Terminal Mode")?, Some(Setting::DvGatewayMode));
        let by_data = Some(Setting::DvDataMode);
        assert_eq!(taken(&[])?, [None, None], "a new radio takes commands");
        for (changes, expected) in [
            (vec![terminal.clone()], [None, by_gateway]),
            (
                vec![terminal.clone(), modem_at("USB (Main Unit)")?],
                [by_gateway, None],
            ),
            (vec![terminal.clone(), modem_at("Bluetooth")?], [None, None]),
            (vec![gateway("Direct Mode")?], [None, None]),
            (vec![data.clone()], [by_data, None]),
            (vec![data.clone(), data_at("USB (Panel)")?], [None, by_data]),
            (vec![data.clone(), data_at("Bluetooth")?], [None, None]),
            (vec![data, terminal.clone()], [by_data, by_gateway]),
            (
                vec![Setting::UsbFunction.to("Mass Storage")?, terminal],
                [Some(Setting::UsbFunction); 2],
            ),
        ] {
            assert_eq!(taken(&changes)?, expected, "{changes:?}");
        }
        Ok(())
    }

    #[test]
    fn only_the_profile_in_use_counts() -> TestResult {
        let terminal = Setting::DvGatewayMode
            .to("Terminal Mode")?
            .in_profile(Profile::Pm1);
        assert_eq!(taken(std::slice::from_ref(&terminal))?, [None, None]);
        let recalled = [terminal, Setting::ActiveProfile.to("PM1")?];
        assert_eq!(taken(&recalled)?, [None, Some(Setting::DvGatewayMode)]);
        Ok(())
    }

    #[test]
    fn a_change_that_takes_the_port_in_use_has_to_be_allowed() -> TestResult {
        let data_mode = || Ok::<_, TestError>(Setting::DvDataMode.to("On")?.allow_transmit());
        let at_panel = Setting::DvInterface.to("USB (Panel)")?;
        let settings = factory()?;
        // Menu 985 of a new radio names the port of the main unit.
        for (role, changes, is_taken) in [
            (UsbRole::MainUnit, vec![data_mode()?], true),
            (UsbRole::OperationPanel, vec![data_mode()?], false),
            (
                UsbRole::MainUnit,
                vec![data_mode()?, at_panel.clone()],
                false,
            ),
            (UsbRole::OperationPanel, vec![at_panel, data_mode()?], true),
        ] {
            let planned = settings.plan_at(Some(role), changes.clone());
            assert_eq!(
                planned.is_err(),
                is_taken,
                "{role:?}, {changes:?}: {planned:?}"
            );
            if let Err(refused) = planned {
                assert_eq!(
                    refused,
                    PlanError::NotAllowed {
                        setting: Setting::DvDataMode,
                        value: data_mode()?.value().clone(),
                        effect: Effect::Disconnects,
                    }
                );
            }
            let allowed = changes.into_iter().map(Change::allow_disconnect).collect();
            let _plan = settings.plan_at(Some(role), allowed)?;
        }
        let _unknown_port = settings.plan_at(None, vec![data_mode()?])?;

        // A port that takes no commands already has nothing to lose.
        let taken = set_to(&[data_mode()?])?;
        let louder = Setting::BeepVolume.to("Level 7")?;
        let _plan = taken.plan_at(Some(UsbRole::MainUnit), vec![louder])?;
        Ok(())
    }

    /// A restore cannot ask for permission, so it must not move a mode that is on.
    #[test]
    fn a_restore_leaves_the_port_of_a_mode_alone() -> TestResult {
        for (_, named_by) in MODES {
            for field in named_by.spec().kind.fields() {
                let policy = menu_field(field.name).ok_or(field.name)?.write_policy();
                assert_eq!(policy, MenuWritePolicy::OperatingMode, "{named_by}");
            }
        }
        Ok(())
    }

    #[test]
    fn the_menus_say_what_a_port_is_used_for() -> TestResult {
        let uses = |settings: &Settings, role| settings.port_use(role).collect::<Vec<_>>();
        let settings = factory()?;
        assert_eq!(
            uses(&settings, UsbRole::MainUnit),
            [
                Setting::GpsOutputInterface,
                Setting::AprsOutputInterface,
                Setting::KissInterface,
                Setting::DvInterface
            ],
            "a new radio uses the port of the main unit for all but Terminal Mode"
        );
        assert_eq!(
            uses(&settings, UsbRole::OperationPanel),
            [Setting::DvGatewayInterface]
        );
        assert_eq!(uses(&settings, UsbRole::MassStorage), []);
        let settings = set_to(&[Setting::KissInterface.to("USB (Panel)")?])?;
        assert_eq!(
            uses(&settings, UsbRole::OperationPanel),
            [Setting::KissInterface, Setting::DvGatewayInterface]
        );
        Ok(())
    }
}
