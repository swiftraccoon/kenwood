//! Settings that a normal command reads and changes.

use kenwood_schema::DecodedFieldValue;
use kenwood_transport::Transport;

use super::Setting;
use super::change::{Change, Effect};
use super::plan::{PlanError, check, follow_display};
use super::report::ChangeReport;
use super::rules::{BAND_ROLES, HIDDEN_PTT_BAND, NO_GPS_SENTENCE};
use super::value::Value;
use super::view::Difference;
use crate::error::{Error, ProtocolError, debug_is_message};
use crate::radio::{Radio, ToPutBack};
use crate::types::{
    AmHighCut, AprsCallsign, Band, BandControl, BandDisplay, BeaconMethod, DstarCallsignEntry,
    DstarCallsignText, DstarSlot, DvGatewayMode, GpsSettings, MyPositionSelection, NmeaSentences,
    PacketDataRate, SelectableVoxMode, VoxDelay, VoxGain,
};

#[cfg(test)]
mod tests;

/// A command that carries one setting or a few.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    BandControl,
    AmHighCut,
    Vox,
    VoxGain,
    VoxDelay,
    Gps,
    MyPosition,
    GpsSentences,
    AprsCallsign,
    AprsDataSpeed,
    BeaconMethod,
    Bluetooth,
    ExternalDataBand,
    ExternalDataSpeed,
    CallsignSelection,
    /// One of the callsigns 1 to 6.
    Callsign(u8),
}

impl Command {
    const ALL: [Self; 21] = [
        Self::BandControl,
        Self::AmHighCut,
        Self::Vox,
        Self::VoxGain,
        Self::VoxDelay,
        Self::Gps,
        Self::MyPosition,
        Self::GpsSentences,
        Self::AprsCallsign,
        Self::AprsDataSpeed,
        Self::BeaconMethod,
        Self::Bluetooth,
        Self::ExternalDataBand,
        Self::ExternalDataSpeed,
        Self::CallsignSelection,
        Self::Callsign(1),
        Self::Callsign(2),
        Self::Callsign(3),
        Self::Callsign(4),
        Self::Callsign(5),
        Self::Callsign(6),
    ];

    /// The settings it carries, in the order of its values.
    const fn settings(self) -> &'static [Setting] {
        match self {
            Self::BandControl => &[Setting::ControlBand, Setting::PttBand],
            Self::AmHighCut => &[Setting::AmHighCut],
            Self::Vox => &[Setting::Vox],
            Self::VoxGain => &[Setting::VoxGain],
            Self::VoxDelay => &[Setting::VoxDelay],
            Self::Gps => &[Setting::BuiltInGps, Setting::GpsPcOutput],
            Self::MyPosition => &[Setting::MyPosition],
            Self::GpsSentences => &[
                Setting::GpsSentenceGga,
                Setting::GpsSentenceGll,
                Setting::GpsSentenceGsa,
                Setting::GpsSentenceGsv,
                Setting::GpsSentenceRmc,
                Setting::GpsSentenceVtg,
            ],
            Self::AprsCallsign => &[Setting::AprsMyCallsign],
            Self::AprsDataSpeed => &[Setting::AprsDataSpeed],
            Self::BeaconMethod => &[Setting::AprsBeaconMethod],
            Self::Bluetooth => &[Setting::Bluetooth],
            Self::ExternalDataBand => &[Setting::ExternalDataBand],
            Self::ExternalDataSpeed => &[Setting::ExternalDataSpeed],
            Self::CallsignSelection => &[Setting::DvMyCallsign],
            Self::Callsign(1) => &[Setting::DvMyCallsign1, Setting::DvMyCallsign1Memo],
            Self::Callsign(2) => &[Setting::DvMyCallsign2, Setting::DvMyCallsign2Memo],
            Self::Callsign(3) => &[Setting::DvMyCallsign3, Setting::DvMyCallsign3Memo],
            Self::Callsign(4) => &[Setting::DvMyCallsign4, Setting::DvMyCallsign4Memo],
            Self::Callsign(5) => &[Setting::DvMyCallsign5, Setting::DvMyCallsign5Memo],
            Self::Callsign(_) => &[Setting::DvMyCallsign6, Setting::DvMyCallsign6Memo],
        }
    }

    /// The command that carries `setting`, and its place among the values.
    fn of(setting: Setting) -> Option<(Self, usize)> {
        Self::ALL.into_iter().find_map(|command| {
            let place = command
                .settings()
                .iter()
                .position(|carried| *carried == setting)?;
            Some((command, place))
        })
    }
}

impl Setting {
    /// Whether a normal command reads and changes this setting, so that the
    /// radio stays in operation. The other settings need programming mode,
    /// after which the radio starts again.
    ///
    /// ```
    /// use kenwood_tmd750::settings::Setting;
    ///
    /// assert!(Setting::VoxGain.has_command());
    /// assert!(!Setting::BeepVolume.has_command());
    /// ```
    #[must_use]
    pub fn has_command(self) -> bool {
        Command::of(self).is_some()
    }
}

debug_is_message!(CommandError);

/// A setting that a command could not read or change.
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum CommandError {
    /// The setting has no command: [`Setting::has_command`] is false.
    #[error(
        "the radio has no command for {setting}; use TmD750::change_settings or \
         TmD750::read_settings, which use programming mode"
    )]
    NoCommand {
        /// The setting.
        setting: Setting,
    },
    /// The change names a profile, but a command reaches the one in use.
    #[error(
        "a command changes {setting} only in the profile in use; use TmD750::change_settings \
         for another one"
    )]
    NamedProfile {
        /// The setting.
        setting: Setting,
    },
    /// The changes are refused. Nothing was changed.
    #[error(transparent)]
    Plan(#[from] PlanError),
    /// The radio could not be read, it refused the first change, or this library
    /// does not write to it. Nothing was changed.
    #[error(transparent)]
    Radio(#[from] Error),
    /// A command failed after changes had begun.
    #[error("{source}; some of the settings may be changed")]
    Interrupted {
        /// The failure.
        source: Box<Error>,
        /// The settings of the command that failed. They hold their old or their new
        /// value. Empty when the radio refused the command, which changes nothing.
        uncertain: Vec<Difference>,
        /// The changes that put the old values back.
        undo: Vec<Change>,
    },
}

/// The values of one command, as they are and as they are to be.
struct Exchange {
    command: Command,
    before: Vec<DecodedFieldValue>,
    after: Vec<DecodedFieldValue>,
}

impl<T: Transport> Radio<T> {
    /// Read `setting` in the profile in use with its command.
    ///
    /// # Errors
    ///
    /// Returns [`CommandError::NoCommand`] for a setting without one, and the
    /// failure of the command as [`CommandError::Radio`].
    pub async fn get_setting(&mut self, setting: Setting) -> Result<Value, CommandError> {
        let (command, place) = Command::of(setting).ok_or(CommandError::NoCommand { setting })?;
        let values = self.read_command(command).await?;
        Ok(shown(setting, &values, place))
    }

    /// Change settings of the profile in use with their commands, each read back
    /// afterwards.
    ///
    /// It reads the old values first and sends only what changes. The radio
    /// stays in operation, and [`ChangeReport::undo`] puts the old values back.
    ///
    /// ```no_run
    /// use kenwood_tmd750::settings::{CommandError, Setting};
    /// use kenwood_tmd750::Radio;
    /// use kenwood_transport::Transport;
    ///
    /// async fn quiet<T: Transport>(
    ///     radio: &mut Radio<T>,
    /// ) -> Result<(), Box<dyn std::error::Error>> {
    ///     let report = radio
    ///         .set_settings([
    ///             Setting::VoxGain.to(2)?,
    ///             Setting::VoxDelay.to("750 ms")?,
    ///         ])
    ///         .await?;
    ///     println!("{report}");
    ///     Ok(())
    /// }
    /// ```
    ///
    /// Over Bluetooth, turning Bluetooth off ends the connection. It is refused
    /// there unless [`Change::allow_disconnect`] accepts it. It goes out last, and
    /// when the connection ends before the radio has confirmed it, the result is
    /// [`CommandError::Interrupted`]. [`Transport::uses_bluetooth`] says whether a
    /// connection is one over Bluetooth.
    ///
    /// While the display shows one band, that band has to keep both roles. So
    /// change [`Setting::ControlBand`] and [`Setting::PttBand`] together, and
    /// neither of them in Direct Mode and Terminal Mode: see
    /// [`Self::set_band_control`].
    ///
    /// The radio can name another PTT band than it has: see
    /// [`Self::get_band_control`]. So [`Setting::PttBand`] goes out also when it
    /// names that band already, and the report then shows no change. A change of
    /// [`Setting::ControlBand`] alone makes the band that it names the PTT band.
    ///
    /// # Errors
    ///
    /// Returns [`CommandError::NoCommand`], [`CommandError::NamedProfile`] or
    /// [`CommandError::Plan`] before anything is changed, and
    /// [`CommandError::Radio`] when the old values cannot be read, the radio
    /// refuses the first change or is none of
    /// [`WRITE_TARGETS`](crate::radio::WRITE_TARGETS). It returns
    /// [`CommandError::Interrupted`] when a change fails in another way or later;
    /// the changes before it stay made.
    pub async fn set_settings(
        &mut self,
        changes: impl IntoIterator<Item = Change>,
    ) -> Result<ChangeReport, CommandError> {
        let mut changes: Vec<Change> = changes.into_iter().collect();
        check(&changes)?;
        if self.is_over_bluetooth() {
            check_bluetooth(&changes)?;
        }
        for change in &changes {
            let setting = change.setting();
            if change.profile().is_some() {
                return Err(CommandError::NamedProfile { setting });
            }
            let _command = Command::of(setting).ok_or(CommandError::NoCommand { setting })?;
        }
        let takes_a_role_back =
            |change: &Change| change.is_undo() && BAND_ROLES.contains(&change.setting());
        if changes.iter().any(takes_a_role_back)
            && self.get_band_display().await? == BandDisplay::Single
        {
            let held = self.get_band_control().await?;
            let held = [held.control, held.ptt].map(|band| vec![stored_band(band)]);
            follow_display(&mut changes, held, |_change| true);
        }
        let mut exchanges: Vec<Exchange> = Vec::new();
        let mut differences = Vec::new();
        let mut undo = Vec::new();
        for change in &changes {
            let setting = change.setting();
            let Some((command, place)) = Command::of(setting) else {
                continue;
            };
            if !exchanges.iter().any(|known| known.command == command) {
                let before = self.read_command(command).await?;
                exchanges.push(Exchange {
                    command,
                    after: before.clone(),
                    before,
                });
            }
            let Some(exchange) = exchanges.iter_mut().find(|known| known.command == command) else {
                continue;
            };
            let old = shown(setting, &exchange.before, place);
            for (value, new) in exchange.after.iter_mut().skip(place).zip(&change.stored) {
                value.clone_from(new);
            }
            if exchange.after.get(place) != exchange.before.get(place) {
                differences.push(Difference::new(setting, old, change.value().clone()));
                undo.extend(
                    exchange
                        .before
                        .get(place)
                        .and_then(|stored| Change::restoring(setting, None, vec![stored.clone()])),
                );
            }
        }
        let sets_ptt_band = changes
            .iter()
            .any(|change| change.setting() == Setting::PttBand);
        exchanges.retain(|exchange| {
            exchange.after != exchange.before
                || (sets_ptt_band && exchange.command == Command::BandControl)
        });
        self.check_rules(&changes, &exchanges).await?;
        // Turning Bluetooth off can end the connection that carries the others.
        exchanges.sort_by_key(|exchange| exchange.command == Command::Bluetooth);
        if !exchanges.is_empty() {
            self.require_write_target().await?;
        }
        for (made, exchange) in exchanges.into_iter().enumerate() {
            if let Err(source) = self.write_command(exchange.command, &exchange.after).await {
                // A new PTT band can take several changes, and the radio can refuse the
                // later ones.
                let has_begun = exchange.command == Command::BandControl
                    && self.left_over() != ToPutBack::NOTHING;
                let is_refusal = !has_begun
                    && matches!(
                        source,
                        Error::BandHidden { .. }
                            | Error::Protocol(
                                ProtocolError::Rejected { .. } | ProtocolError::NotAvailable { .. }
                            )
                    );
                if is_refusal && made == 0 {
                    return Err(source.into());
                }
                let settings = exchange.command.settings();
                differences.retain(|change| !is_refusal && settings.contains(&change.setting()));
                return Err(CommandError::Interrupted {
                    source: Box::new(source),
                    uncertain: differences,
                    undo,
                });
            }
        }
        Ok(ChangeReport::new(differences, undo, None))
    }

    /// Refuse `exchanges` when their settings do not fit together afterwards.
    async fn check_rules(
        &mut self,
        changes: &[Change],
        exchanges: &[Exchange],
    ) -> Result<(), CommandError> {
        for exchange in exchanges {
            let condition = match (exchange.command, exchange.after.as_slice()) {
                (Command::GpsSentences, sentences)
                    if !sentences.contains(&DecodedFieldValue::Bool(true)) =>
                {
                    NO_GPS_SENTENCE
                }
                (Command::BandControl, [control, ptt])
                    if control != ptt && self.get_band_display().await? == BandDisplay::Single =>
                {
                    HIDDEN_PTT_BAND
                }
                _ => continue,
            };
            let carried = exchange.command.settings();
            let mut settings = changes.iter().map(Change::setting);
            if let Some(setting) = settings.find(|setting| carried.contains(setting)) {
                return Err(PlanError::Rule {
                    setting,
                    profile: None,
                    condition,
                }
                .into());
            }
        }
        Ok(())
    }

    /// Whether `changes` show the other band in place of the only one, while Direct
    /// Mode or Terminal Mode is on. The radio may refuse the command that takes
    /// this back, and becomes a modem or none at its next start.
    pub(crate) async fn show_the_other_band_of_the_gateway(
        &mut self,
        changes: &[Change],
    ) -> Result<bool, Error> {
        let is_control_band = |change: &&Change| change.setting() == Setting::ControlBand;
        let Some(change) = changes.iter().find(is_control_band) else {
            return Ok(false);
        };
        let wanted = Band::try_from(number(&change.stored))?;
        Ok(self.get_band_control().await?.control != wanted
            && self.get_band_display().await? == BandDisplay::Single
            && self.get_dv_gateway_mode().await? != DvGatewayMode::Off)
    }

    /// The stored form of the values that `command` reads.
    async fn read_command(&mut self, command: Command) -> Result<Vec<DecodedFieldValue>, Error> {
        let code = |code: u8| vec![DecodedFieldValue::Unsigned(u64::from(code))];
        Ok(match command {
            Command::BandControl => {
                let roles = self.get_band_control().await?;
                [roles.control, roles.ptt].map(stored_band).to_vec()
            }
            Command::AmHighCut => code(self.get_am_high_cut().await?.as_raw()),
            Command::Vox => code(self.get_vox().await?.into()),
            Command::VoxGain => code(self.get_vox_gain().await?.as_raw()),
            Command::VoxDelay => code(self.get_vox_delay().await?.as_raw()),
            Command::Gps => {
                let gps = self.get_gps_settings().await?;
                vec![
                    DecodedFieldValue::Bool(gps.gps_enabled),
                    DecodedFieldValue::Bool(gps.pc_output),
                ]
            }
            // The command counts GPS as 0 and the stored positions from 1; the
            // memory counts the positions from 0 and GPS as 5.
            Command::MyPosition => {
                let selection = self.get_my_position_selection().await?.as_raw();
                code(selection.checked_sub(1).unwrap_or(5))
            }
            Command::GpsSentences => {
                let flags = self.get_gps_sentences().await?.to_flags();
                flags.map(DecodedFieldValue::Bool).to_vec()
            }
            Command::AprsCallsign => {
                let callsign = self.get_aprs_callsign().await?;
                vec![DecodedFieldValue::Text(callsign.as_str().to_owned())]
            }
            Command::AprsDataSpeed => code(self.get_packet_data_rate().await?.as_raw()),
            Command::BeaconMethod => code(self.get_beacon_method().await?.as_raw()),
            Command::Bluetooth => vec![DecodedFieldValue::Bool(self.get_bluetooth().await?)],
            Command::ExternalDataBand => code(self.get_external_data_band().await?.into()),
            Command::ExternalDataSpeed => code(self.get_external_data_rate().await?.as_raw()),
            // The command counts from 1 and the memory from 0.
            Command::CallsignSelection => code(self.get_dstar_slot().await?.as_raw() - 1),
            Command::Callsign(number) => {
                let entry = self.get_dstar_callsign(DstarSlot::new(number)?).await?;
                vec![
                    DecodedFieldValue::Text(entry.callsign().to_owned()),
                    DecodedFieldValue::Text(entry.memo().to_owned()),
                ]
            }
        })
    }

    /// Send `values`, in the stored form, with `command`.
    async fn write_command(
        &mut self,
        command: Command,
        values: &[DecodedFieldValue],
    ) -> Result<(), Error> {
        match command {
            Command::BandControl => {
                let [control, ptt] = numbers(values);
                let roles = BandControl {
                    control: Band::try_from(control)?,
                    ptt: Band::try_from(ptt)?,
                };
                self.set_band_control(roles).await
            }
            Command::AmHighCut => {
                let cut = AmHighCut::try_from(number(values))?;
                self.set_am_high_cut(cut).await
            }
            Command::Vox => {
                let mode = match number(values) {
                    0 => SelectableVoxMode::Off,
                    1 => SelectableVoxMode::Audio,
                    _ => SelectableVoxMode::Data,
                };
                self.set_vox(mode).await
            }
            Command::VoxGain => self.set_vox_gain(VoxGain::new(number(values))?).await,
            Command::VoxDelay => self.set_vox_delay(VoxDelay::new(number(values))?).await,
            Command::Gps => {
                let [gps_enabled, pc_output] = flags(values);
                self.set_gps_settings(GpsSettings {
                    gps_enabled,
                    pc_output,
                })
                .await
            }
            Command::MyPosition => {
                let selection = match number(values) {
                    5 => 0,
                    position => position + 1,
                };
                self.set_my_position_selection(MyPositionSelection::new(selection)?)
                    .await
            }
            Command::GpsSentences => {
                self.set_gps_sentences(NmeaSentences::from_flags(flags(values)))
                    .await
            }
            Command::AprsCallsign => {
                let [callsign] = texts(values);
                self.set_aprs_callsign(&AprsCallsign::new(callsign)?).await
            }
            Command::AprsDataSpeed => {
                let rate = PacketDataRate::try_from(number(values))?;
                self.set_packet_data_rate(rate).await
            }
            Command::BeaconMethod => {
                let method = BeaconMethod::try_from(number(values))?;
                self.set_beacon_method(method).await
            }
            Command::Bluetooth => {
                let [enabled] = flags(values);
                self.set_bluetooth(enabled).await
            }
            Command::ExternalDataBand => {
                let band = Band::try_from(number(values))?;
                self.set_external_data_band(band).await
            }
            Command::ExternalDataSpeed => {
                let rate = PacketDataRate::try_from(number(values))?;
                self.set_external_data_rate(rate).await
            }
            Command::CallsignSelection => {
                let slot = DstarSlot::new(number(values) + 1)?;
                self.set_dstar_slot(slot).await
            }
            Command::Callsign(number) => {
                let slot = DstarSlot::new(number)?;
                let [callsign, memo] = texts(values);
                let text = DstarCallsignText {
                    callsign: callsign.into(),
                    memo: memo.into(),
                };
                self.set_dstar_callsign(&DstarCallsignEntry::new(slot, text)?)
                    .await
            }
        }
    }
}

/// Refuse to end the Bluetooth connection that carries `changes`, unless that
/// is allowed.
pub(crate) fn check_bluetooth(changes: &[Change]) -> Result<(), PlanError> {
    let effect = Effect::Disconnects;
    changes
        .iter()
        .find(|change| {
            change.setting() == Setting::Bluetooth
                && change.profile().is_none()
                && change.value().is_off()
                && !change.allows(effect)
        })
        .map_or(Ok(()), |change| {
            Err(PlanError::NotAllowed {
                setting: change.setting(),
                value: change.value().clone(),
                effect,
            })
        })
}

/// The value at `place`, the way the radio shows it.
fn shown(setting: Setting, values: &[DecodedFieldValue], place: usize) -> Value {
    let stored = values.get(place..=place).unwrap_or_default();
    setting.spec().kind.show(stored, None)
}

/// The stored form of a control band or PTT band.
fn stored_band(band: Band) -> DecodedFieldValue {
    DecodedFieldValue::Unsigned(u64::from(u8::from(band)))
}

/// The code of a command that carries one.
fn number(values: &[DecodedFieldValue]) -> u8 {
    let [code] = numbers(values);
    code
}

/// The codes of a command that carries `COUNT` of them.
fn numbers<const COUNT: usize>(values: &[DecodedFieldValue]) -> [u8; COUNT] {
    std::array::from_fn(|place| {
        match values.get(place) {
            Some(DecodedFieldValue::Unsigned(code)) => u8::try_from(*code).ok(),
            _ => None,
        }
        .unwrap_or_else(|| unreachable!("the command carries a code"))
    })
}

/// The flags of a command that carries `COUNT` of them.
fn flags<const COUNT: usize>(values: &[DecodedFieldValue]) -> [bool; COUNT] {
    std::array::from_fn(|place| values.get(place) == Some(&DecodedFieldValue::Bool(true)))
}

/// The texts of a command that carries `COUNT` of them.
fn texts<const COUNT: usize>(values: &[DecodedFieldValue]) -> [&str; COUNT] {
    std::array::from_fn(|place| match values.get(place) {
        Some(DecodedFieldValue::Text(text)) => text.as_str(),
        _ => unreachable!("the command carries text"),
    })
}
