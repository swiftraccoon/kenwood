//! What the settings make of the ports of the radio.

use super::Setting;
use super::change::{Change, Effect};
use super::plan::{Plan, PlanError};
use super::view::{Difference, Settings};
use crate::transport::Interface;
use crate::types::Profile;

/// The modes in which a port takes no commands: a setting, its value then, and
/// the menu that names the port.
const MODES: [(Setting, &str, Setting); 3] = [
    (
        Setting::DvGatewayMode,
        "Terminal Mode",
        Setting::DvGatewayInterface,
    ),
    (Setting::DvDataMode, "On", Setting::DvInterface),
    (Setting::TncMode, "KISS", Setting::KissInterface),
];

/// Menus 982 to 986.
const INTERFACES: [Setting; 5] = [
    Setting::GpsOutputInterface,
    Setting::AprsOutputInterface,
    Setting::KissInterface,
    Setting::DvInterface,
    Setting::DvGatewayInterface,
];

/// The settings that decide together with `setting` whether a port takes
/// commands, itself among them: a mode, the menu that names its port, and for
/// Terminal Mode the control band, which can hide band A.
pub(super) fn deciding_with(setting: Setting) -> &'static [Setting] {
    const TOGETHER: [&[Setting]; 3] = [
        &[
            Setting::DvGatewayMode,
            Setting::DvGatewayInterface,
            Setting::ControlBand,
        ],
        &[Setting::DvDataMode, Setting::DvInterface],
        &[Setting::TncMode, Setting::KissInterface],
    ];
    let mut together = TOGETHER.into_iter();
    together
        .find(|settings| settings.contains(&setting))
        .unwrap_or_default()
}

/// What naming another port in `interface` does that a change has to allow: the
/// effect of its mode, when that is on both before and after. A mode that is
/// only turned on has the effect by itself.
pub(super) fn effect_of_moving(
    interface: Setting,
    before: (&Settings, Profile),
    after: (&Settings, Profile),
) -> Option<Effect> {
    let (mode, value, _) = MODES
        .into_iter()
        .find(|(.., named_by)| *named_by == interface)?;
    let [before, after] = [before, after].map(|(settings, profile)| {
        let is_on = settings.get_in(mode, profile) == value;
        settings.effect_of(mode, profile).filter(|_| is_on)
    });
    before.and(after)
}

/// Whether one of the changes allows the radio to end the connection.
fn allow_disconnect(changes: &[Change]) -> bool {
    changes
        .iter()
        .any(|change| change.allows(Effect::Disconnects))
}

/// The setting that ends commands at `interface`, and the value with which it
/// does.
const fn switch_of(interface: Interface) -> (Setting, &'static str) {
    match interface {
        Interface::MainUnitUsb | Interface::PanelUsb => (Setting::UsbFunction, "Mass Storage"),
        Interface::Bluetooth => (Setting::Bluetooth, "Off"),
    }
}

impl Settings {
    /// The setting because of which the radio takes no commands at `interface`, as
    /// it is set in the profile in use. `None` when it takes them there.
    ///
    /// | Setting | Where it takes no commands |
    /// |---|---|
    /// | [`Setting::UsbFunction`] is `Mass Storage` | at both USB ports: the radio is a drive |
    /// | [`Setting::Bluetooth`] is `Off` | over Bluetooth |
    /// | [`Setting::DvGatewayMode`] is `Terminal Mode` | where [`Setting::DvGatewayInterface`] says: it is a modem there, unless it starts with band B alone on the display |
    /// | [`Setting::DvDataMode`] is on | where [`Setting::DvInterface`] says, while a band is in DV or DR mode: the radio transmits what a computer writes there |
    /// | [`Setting::TncMode`] is `KISS` | where [`Setting::KissInterface`] says: a program has the packets of the radio there |
    ///
    /// ```no_run
    /// use kenwood_tmd750::Settings;
    /// use kenwood_tmd750::transport::Interface;
    ///
    /// let settings = Settings::from_d750(&std::fs::read("radio.d750")?)?;
    /// for interface in Interface::ALL {
    ///     if let Some(setting) = settings.port_taken_by(interface) {
    ///         let value = settings.get(setting);
    ///         println!("{interface} takes no commands, because of {setting}: {value}");
    ///     }
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// [`TmD750`](crate::TmD750) ends [KISS mode](crate::radio::kiss) when it
    /// connects to such a port. With the other settings the connection fails.
    #[must_use]
    pub fn port_taken_by(&self, interface: Interface) -> Option<Setting> {
        let (switch, no_commands) = switch_of(interface);
        if self.get(switch) == no_commands {
            return Some(switch);
        }
        let can_be_a_modem = self.shows_band_a(self.active_profile());
        MODES
            .into_iter()
            .filter(|(mode, ..)| can_be_a_modem || *mode != Setting::DvGatewayMode)
            .find(|(mode, value, named_by)| {
                self.get(*mode) == *value && self.get(*named_by) == interface.menu_value()
            })
            .map(|(mode, ..)| mode)
    }

    /// Those of Menus 982 to 986 that name `interface` in the profile in use: what
    /// the radio uses it for besides commands.
    ///
    /// Such a menu says where the data goes, not whether any is sent:
    /// [`Setting::GpsPcOutput`] and [`Setting::AprsPcOutput`], for example, turn
    /// the output of the first two on.
    pub fn port_use(&self, interface: Interface) -> impl Iterator<Item = Setting> {
        INTERFACES
            .into_iter()
            .filter(move |menu| self.get(*menu) == interface.menu_value())
    }

    /// [`Self::plan`] for a computer that is connected to `interface`. The changes
    /// also have to allow it when they end commands there.
    pub(crate) fn plan_at(
        &self,
        interface: Option<Interface>,
        changes: Vec<Change>,
    ) -> Result<Plan, PlanError> {
        let is_allowed = allow_disconnect(&changes);
        let plan = self.plan(changes)?;
        if !is_allowed {
            self.check_port(interface, plan.after())?;
        }
        Ok(plan)
    }

    /// [`Self::check_changed`] for a computer that is connected to `interface`.
    /// [`Configuration::change_settings`](crate::memory::Configuration::change_settings)
    /// has to have been allowed it when the settings `after` end commands there.
    pub(crate) fn check_changed_at(
        &self,
        interface: Option<Interface>,
        after: &Self,
    ) -> Result<Vec<Difference>, PlanError> {
        let differences = self.check_changed(after)?;
        if !allow_disconnect(&after.configuration().permitted()) {
            self.check_port(interface, after)?;
        }
        Ok(differences)
    }

    /// Check that the radio still takes commands at `interface` with the settings
    /// `after`, if it does with these.
    fn check_port(&self, interface: Option<Interface>, after: &Self) -> Result<(), PlanError> {
        let taken = |settings: &Self| settings.port_taken_by(interface?);
        match taken(after) {
            Some(setting) if taken(self).is_none() => Err(PlanError::NotAllowed {
                setting,
                value: after.get(setting),
                effect: Effect::Disconnects,
            }),
            _ => Ok(()),
        }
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
    use crate::memory::restore::{OperatingModes, RestorePlan};
    use crate::settings::RestoreReport;
    use crate::settings::fixture::{factory, stored, with_every_bit, with_one_band};

    type TestError = Box<dyn std::error::Error>;
    type TestResult = Result<(), TestError>;

    /// A new radio with these changes.
    fn set_to(changes: &[Change]) -> Result<Settings, TestError> {
        Ok(Settings::new(stored(factory()?.configuration(), changes)?)?)
    }

    /// What takes each port, in the order of [`Interface::ALL`].
    fn taken(changes: &[Change]) -> Result<[Option<Setting>; 3], TestError> {
        let settings = set_to(changes)?;
        Ok(Interface::ALL.map(|interface| settings.port_taken_by(interface)))
    }

    #[test]
    fn a_mode_takes_the_port_that_its_menu_names() -> TestResult {
        let gateway = |mode: &str| Setting::DvGatewayMode.to(mode);
        let modem_at = |port: Interface| Setting::DvGatewayInterface.to(port.menu_value());
        let data_at = |port: Interface| Setting::DvInterface.to(port.menu_value());
        let packets_at = |port: Interface| Setting::KissInterface.to(port.menu_value());
        let data = Setting::DvDataMode.to("On")?;
        let kiss = Setting::TncMode.to("KISS")?;
        let (terminal, by_gateway) = (gateway("Terminal Mode")?, Some(Setting::DvGatewayMode));
        let by_data = Some(Setting::DvDataMode);
        let by_kiss = Some(Setting::TncMode);
        let by_switch = Some(Setting::Bluetooth);
        assert_eq!(
            taken(&[])?,
            [None, None, by_switch],
            "a new radio takes commands on USB"
        );
        let bluetooth = Setting::Bluetooth.to("On")?;
        for (changes, expected) in [
            (vec![], [None, None, None]),
            (vec![terminal.clone()], [None, by_gateway, None]),
            (
                vec![terminal.clone(), modem_at(Interface::MainUnitUsb)?],
                [by_gateway, None, None],
            ),
            (
                vec![terminal.clone(), modem_at(Interface::Bluetooth)?],
                [None, None, by_gateway],
            ),
            (vec![gateway("Direct Mode")?], [None, None, None]),
            (vec![data.clone()], [by_data, None, None]),
            (
                vec![data.clone(), data_at(Interface::PanelUsb)?],
                [None, by_data, None],
            ),
            (
                vec![data.clone(), data_at(Interface::Bluetooth)?],
                [None, None, by_data],
            ),
            (vec![data, terminal.clone()], [by_data, by_gateway, None]),
            (vec![Setting::TncMode.to("APRS")?], [None, None, None]),
            (vec![kiss.clone()], [by_kiss, None, None]),
            (
                vec![kiss.clone(), packets_at(Interface::PanelUsb)?],
                [None, by_kiss, None],
            ),
            (
                vec![kiss, packets_at(Interface::Bluetooth)?],
                [None, None, by_kiss],
            ),
            (
                vec![Setting::UsbFunction.to("Mass Storage")?, terminal],
                [Some(Setting::UsbFunction), Some(Setting::UsbFunction), None],
            ),
        ] {
            let changes = [vec![bluetooth.clone()], changes].concat();
            assert_eq!(taken(&changes)?, expected, "{changes:?}");
        }
        Ok(())
    }

    #[test]
    fn only_the_profile_in_use_counts() -> TestResult {
        let on = [
            Setting::Bluetooth.to("On")?.in_profile(Profile::PmOff),
            Setting::Bluetooth.to("Off")?.in_profile(Profile::Pm1),
            Setting::DvGatewayMode
                .to("Terminal Mode")?
                .in_profile(Profile::Pm1),
        ];
        assert_eq!(taken(&on)?, [None; 3]);
        let recalled = [on.to_vec(), vec![Setting::ActiveProfile.to("PM1")?]].concat();
        assert_eq!(
            taken(&recalled)?,
            [None, Some(Setting::DvGatewayMode), Some(Setting::Bluetooth)]
        );
        Ok(())
    }

    /// A radio that starts with band B alone on the display does not become a
    /// modem, until something shows band A.
    #[test]
    fn terminal_mode_takes_no_port_while_band_a_is_hidden() -> TestResult {
        let terminal = Setting::DvGatewayMode.to("Terminal Mode")?;
        let on_band_b = Setting::ControlBand.to("B Band")?;
        let both_shown = set_to(&[terminal, on_band_b])?;
        let (port, by_gateway) = (Interface::PanelUsb, Some(Setting::DvGatewayMode));
        assert_eq!(both_shown.port_taken_by(port), by_gateway);
        let hidden = with_one_band(&both_shown)?;
        assert_eq!(hidden.port_taken_by(port), None);

        let on_band_a = Setting::ControlBand.to("A Band")?;
        let refused = hidden.plan_at(Some(port), vec![on_band_a.clone()]);
        assert!(
            matches!(
                &refused,
                Err(PlanError::NotAllowed {
                    setting: Setting::DvGatewayMode,
                    effect: Effect::Disconnects,
                    ..
                })
            ),
            "{refused:?}"
        );
        let plan = hidden.plan_at(Some(port), vec![on_band_a.allow_disconnect()])?;
        assert_eq!(plan.after().port_taken_by(port), by_gateway);
        Ok(())
    }

    #[test]
    fn a_change_that_takes_the_port_in_use_has_to_be_allowed() -> TestResult {
        let data_mode = || Ok::<_, TestError>(Setting::DvDataMode.to("On")?.allow_transmit());
        let kiss = Setting::TncMode.to("KISS")?.allow_transmit();
        let at_panel = Setting::DvInterface.to("USB (Panel)")?;
        let bluetooth_off = Setting::Bluetooth.to("Off")?;
        let settings = set_to(&[Setting::Bluetooth.to("On")?])?;
        // Menus 984 and 985 of a new radio name the port of the main unit.
        for (interface, changes, taken_by) in [
            (
                Interface::MainUnitUsb,
                vec![kiss.clone()],
                Some(Setting::TncMode),
            ),
            (Interface::PanelUsb, vec![kiss], None),
            (
                Interface::MainUnitUsb,
                vec![data_mode()?],
                Some(Setting::DvDataMode),
            ),
            (Interface::PanelUsb, vec![data_mode()?], None),
            (Interface::Bluetooth, vec![data_mode()?], None),
            (
                Interface::MainUnitUsb,
                vec![data_mode()?, at_panel.clone()],
                None,
            ),
            (
                Interface::PanelUsb,
                vec![at_panel, data_mode()?],
                Some(Setting::DvDataMode),
            ),
            (
                Interface::Bluetooth,
                vec![bluetooth_off.clone()],
                Some(Setting::Bluetooth),
            ),
            (Interface::PanelUsb, vec![bluetooth_off], None),
        ] {
            let planned = settings.plan_at(Some(interface), changes.clone());
            let refused = taken_by.map(|setting| PlanError::NotAllowed {
                setting,
                value: changes
                    .iter()
                    .find(|change| change.setting() == setting)
                    .map_or_else(|| settings.get(setting), |change| change.value().clone()),
                effect: Effect::Disconnects,
            });
            assert_eq!(planned.err(), refused, "{interface}, {changes:?}");
            let allowed = changes.into_iter().map(Change::allow_disconnect).collect();
            let _plan = settings.plan_at(Some(interface), allowed)?;
        }
        let _unknown_port = settings.plan_at(None, vec![data_mode()?])?;

        // A port that takes no commands already has nothing to lose.
        let taken = set_to(&[data_mode()?])?;
        let louder = Setting::BeepVolume.to("Level 7")?;
        for interface in [Interface::MainUnitUsb, Interface::Bluetooth] {
            let _plan = taken.plan_at(Some(interface), vec![louder.clone()])?;
        }
        Ok(())
    }

    /// Recalling a profile in which Bluetooth is off ends commands over Bluetooth.
    #[test]
    fn a_recall_that_takes_the_port_in_use_has_to_be_allowed() -> TestResult {
        let settings = set_to(&[Setting::Bluetooth.to("On")?.in_profile(Profile::PmOff)])?;
        let recall = Setting::ActiveProfile.to("PM1")?;
        let _plan = settings.plan_at(Some(Interface::PanelUsb), vec![recall.clone()])?;
        let refused = settings.plan_at(Some(Interface::Bluetooth), vec![recall.clone()]);
        assert!(
            matches!(
                &refused,
                Err(PlanError::NotAllowed {
                    setting: Setting::Bluetooth,
                    ..
                })
            ),
            "{refused:?}"
        );
        let allowed = vec![recall.allow_disconnect()];
        let _plan = settings.plan_at(Some(Interface::Bluetooth), allowed)?;
        Ok(())
    }

    /// A restore cannot ask for permission, so it takes no port away.
    #[test]
    fn a_restore_takes_no_port_away() -> TestResult {
        let bluetooth = Setting::Bluetooth.to("On")?;
        let terminal = Setting::DvGatewayMode.to("Terminal Mode")?;
        let data = [Setting::DvDataMode.to("On")?, terminal.clone()];
        let kiss = [Setting::TncMode.to("KISS")?, terminal];
        let away = [
            Setting::Bluetooth.to("Off")?,
            Setting::UsbFunction.to("Mass Storage")?,
        ];
        let elsewhere = [
            Setting::DvInterface.to("Bluetooth")?,
            Setting::KissInterface.to("Bluetooth")?,
            Setting::DvGatewayInterface.to("Bluetooth")?,
        ];
        let radio_with = |modes: &[Change]| [modes, std::slice::from_ref(&bluetooth)].concat();
        for (radio, file) in [
            (radio_with(&[]), [&data[..], &kiss[..1], &away].concat()),
            (radio_with(&data), [&data[..], &elsewhere].concat()),
            (radio_with(&kiss), [&kiss[..], &elsewhere].concat()),
        ] {
            let (radio, file) = (set_to(&radio)?, set_to(&file)?);
            let plan = RestorePlan::new(&radio, &file, &[], OperatingModes::Keep)?;
            let after = radio.with_pages(plan.replacements());
            for interface in Interface::ALL {
                assert_eq!(
                    after.port_taken_by(interface),
                    radio.port_taken_by(interface),
                    "{interface}"
                );
                assert_ne!(
                    file.port_taken_by(interface),
                    radio.port_taken_by(interface),
                    "{interface} in the file"
                );
            }
        }
        Ok(())
    }

    /// The radio is a modem only when it starts with band A on the display. So a
    /// restore neither shows nor hides that band while Terminal Mode stays on, as
    /// it always does when the file has no value for the mode.
    #[test]
    fn a_restore_leaves_the_bands_of_terminal_mode() -> TestResult {
        let terminal = Setting::DvGatewayMode.to("Terminal Mode")?;
        let on_band_b = [
            Setting::ControlBand.to("B Band")?,
            Setting::PttBand.to("B Band")?,
        ];
        let modem = set_to(std::slice::from_ref(&terminal))?;
        let no_modem = [&on_band_b[..], &[terminal]].concat();
        let no_modem = with_one_band(&set_to(&no_modem)?)?;
        for (radio, file) in [(&modem, &no_modem), (&no_modem, &modem)] {
            let damaged = with_every_bit(file, &[Setting::DvGatewayMode])?;
            for (file, modes) in [
                (file, OperatingModes::Keep),
                (&damaged, OperatingModes::Keep),
                (&damaged, OperatingModes::Restore),
            ] {
                let plan = RestorePlan::new(radio, file, &[], modes)?;
                assert_eq!(plan.replacements(), [], "the bands stay with the mode");
                let mut kept = plan.kept().iter().map(Difference::setting);
                assert_eq!(kept.next(), Some(Setting::ControlBand));
                assert_eq!(kept.next(), Some(Setting::PttBand));
                assert_eq!(plan.kept_displays(), [Profile::PmOff]);
            }
            let asked = RestorePlan::new(radio, file, &[], OperatingModes::Restore)?;
            assert_eq!(radio.with_pages(asked.replacements()), *file);
        }
        let plan = RestorePlan::new(&modem, &with_one_band(&modem)?, &[], OperatingModes::Keep)?;
        assert_eq!(
            RestoreReport::new(&modem, &plan).to_string(),
            "Nothing to restore: the radio holds this already.\n\
             Kept the number of bands on the display in PM Off (the file has another)"
        );
        let off = set_to(&[])?;
        let plan = RestorePlan::new(&off, &no_modem, &[], OperatingModes::Keep)?;
        let after = off.with_pages(plan.replacements());
        assert_eq!(after.get(Setting::ControlBand), "B Band");
        assert!(!after.shows_band_a(Profile::PmOff));
        Ok(())
    }

    #[test]
    fn the_menus_say_what_a_port_is_used_for() -> TestResult {
        let uses =
            |settings: &Settings, interface| settings.port_use(interface).collect::<Vec<_>>();
        let settings = factory()?;
        assert_eq!(
            uses(&settings, Interface::MainUnitUsb),
            [
                Setting::GpsOutputInterface,
                Setting::AprsOutputInterface,
                Setting::KissInterface,
                Setting::DvInterface
            ],
            "a new radio uses the port of the main unit for all but Terminal Mode"
        );
        assert_eq!(
            uses(&settings, Interface::PanelUsb),
            [Setting::DvGatewayInterface]
        );
        assert_eq!(uses(&settings, Interface::Bluetooth), []);
        let settings = set_to(&[
            Setting::KissInterface.to("USB (Panel)")?,
            Setting::AprsOutputInterface.to("Bluetooth")?,
        ])?;
        assert_eq!(
            uses(&settings, Interface::PanelUsb),
            [Setting::KissInterface, Setting::DvGatewayInterface]
        );
        assert_eq!(
            uses(&settings, Interface::Bluetooth),
            [Setting::AprsOutputInterface]
        );
        Ok(())
    }
}
