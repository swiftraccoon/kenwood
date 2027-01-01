//! Settings, read and changed in one call.

use std::path::Path;

use super::backup::{captured, pages_with, writes};
use super::error::Details;
use super::session::Planned;
use super::{Failure, TmD750, TmD750Error, Written};
use crate::radio::readiness::{ControlHost, ControlStage};
use crate::radio::session::{Access, Request};
use crate::settings::{
    Change, ChangeReport, CommandError, Setting, Settings, Value, check_bluetooth, check_changes,
};

impl<H: ControlHost> TmD750<H> {
    /// Read every setting of the radio, in all six profiles.
    ///
    /// This uses programming mode: the radio stops receiving and starts again.
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing, but [WLAN](super#wlan)
    /// can stay off.
    pub async fn read_settings(&mut self) -> Result<Settings, TmD750Error> {
        let pages = Settings::pages().to_vec();
        let configuration = self.read(Access::Read, pages, None).await?;
        Ok(Settings::new(configuration).map_err(Failure::Settings)?)
    }

    /// Read one setting of the profile in use: with a command where the setting
    /// [has one](Setting::has_command), and otherwise like
    /// [`Self::read_settings`].
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing, but without a command
    /// [WLAN](super#wlan) can stay off.
    pub async fn read_setting(&mut self, setting: Setting) -> Result<Value, TmD750Error> {
        if !setting.has_command() {
            return Ok(self.read_settings().await?.get(setting));
        }
        let (mut radio, _identity) = self.open(ControlStage::Commands).await?;
        let value = radio.get_setting(setting).await;
        let closed = self.close(radio.into_transport()).await;
        let value = value.map_err(Failure::of_command)?;
        closed?;
        Ok(value)
    }

    /// Change any number of settings together.
    ///
    /// When every change [has a command](Setting::has_command) and names no
    /// profile, the commands make it: the radio stays in operation, and `backup`
    /// is not written, because nothing but these settings changes and
    /// [`ChangeReport::undo`] holds their old values. The control band is an
    /// exception in Direct Mode and Terminal Mode while the display shows one band:
    /// the radio could refuse the command that takes the change back.
    ///
    /// Otherwise one programming session does it all. It reads the radio, checks
    /// the changes against what it holds, saves everything it read in the new file
    /// `backup`, like [`Self::back_up`], and then writes the changes. A change that
    /// is refused, or that the radio holds already, writes neither the radio nor
    /// the file. Another time zone, NTP Auto Correction or profile in use can take
    /// some seconds longer, because soon after the start of the radio the operation
    /// panel
    /// [stores the first two by itself](crate::radio::programming#what-the-panel-stores-by-itself).
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Setting, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// let report = radio
    ///     .change_settings("before.d750", [Setting::Beep.to("Off")?])
    ///     .await?;
    /// println!("{report}");
    ///
    /// // Put the old value back.
    /// let _report = radio
    ///     .change_settings("between.d750", report.undo())
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A change that takes the connection in use away from commands
    /// ([`Settings::port_taken_by`]) needs [`Change::allow_disconnect`]. The call
    /// then returns when the change is written, while the radio starts again. Give
    /// it half a minute before you connect to another of its ports. Over Bluetooth,
    /// turning Bluetooth off uses programming mode, because the radio confirms it
    /// there before the connection ends.
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. [`TmD750Error::written`] tells whether anything
    /// was changed.
    pub async fn change_settings(
        &mut self,
        backup: impl AsRef<Path>,
        changes: impl IntoIterator<Item = Change>,
    ) -> Result<ChangeReport, TmD750Error> {
        let changes: Vec<Change> = changes.into_iter().collect();
        check_changes(&changes).map_err(Failure::Refused)?;
        let is_bluetooth = self.endpoint.uses_bluetooth();
        if is_bluetooth {
            check_bluetooth(&changes).map_err(Failure::Refused)?;
        }
        if changes.is_empty() {
            return Ok(ChangeReport::new(Vec::new(), Vec::new(), None));
        }
        let _call = self.begin_call();
        // The answer to a command would come after the end of the connection.
        let ends_connection = |change: &Change| {
            is_bluetooth && change.setting() == Setting::Bluetooth && change.value().is_off()
        };
        let have_commands = changes.iter().all(|change| {
            change.setting().has_command() && change.profile().is_none() && !ends_connection(change)
        });
        if have_commands && let Some(report) = self.change_by_command(changes.clone()).await? {
            return Ok(report);
        }
        let (report, _settings) = self.change_by_session(backup.as_ref(), changes).await?;
        Ok(report)
    }

    /// Change settings in one programming session. Return what was changed, and all
    /// settings as they are then.
    pub(super) async fn change_by_session(
        &mut self,
        backup: &Path,
        changes: Vec<Change>,
    ) -> Result<(ChangeReport, Settings), TmD750Error> {
        durable_file::check_new(backup).map_err(Failure::from)?;
        let path = backup.to_owned();
        let request = Request::new(Access::Write, pages_with(&[]));
        let interface = self.endpoint.interface();
        let (((differences, undo), after), backup) = self
            .session(request, move |identity, pages| {
                let settings = Settings::new(captured(identity, pages))?;
                let plan = settings.plan_at(interface, changes)?;
                let writes = writes(path, settings.configuration(), plan.replacements())?;
                let undo = plan.undo();
                let after = plan.after().clone();
                let value = (plan.into_report(), after);
                Ok((writes, Planned::writing(undo, value, settings)))
            })
            .await?;
        Ok((ChangeReport::new(differences, undo, backup), after))
    }

    /// Change settings with their commands. `None` is returned when they need
    /// programming mode now, and nothing is changed then.
    async fn change_by_command(
        &mut self,
        changes: Vec<Change>,
    ) -> Result<Option<ChangeReport>, TmD750Error> {
        let (mut radio, _identity) = self.open(ControlStage::Commands).await?;
        let work = Box::pin(async move {
            let outcome = match radio.show_the_other_band_of_the_gateway(&changes).await {
                Ok(false) => radio.set_settings(changes).await.map(Some),
                Ok(true) => Ok(None),
                Err(error) => Err(error.into()),
            };
            (radio, outcome)
        });
        let done = self.work_to_its_end(work).await;
        let (radio, outcome) =
            done.map_err(|failure| TmD750Error::new(failure, Written::Partly))?;
        let left = radio.left_over();
        let closed = self.close(radio.into_transport()).await;
        let finished = self.finish_left(left).await;
        let ended = closed.and_then(|()| finished.map_err(TmD750Error::into_failure));
        match (outcome, ended) {
            (Ok(report), Ok(())) => Ok(report),
            (Ok(None), Err(failure)) => Err(failure.into()),
            (Ok(Some(report)), Err(failure)) => Err(TmD750Error::after(&report, failure)),
            (
                Err(CommandError::Interrupted {
                    source,
                    uncertain,
                    undo,
                }),
                _,
            ) => Err(Details {
                uncertain,
                undo,
                ..Details::new(Failure::Radio(*source), Written::Partly)
            }
            .into()),
            (Err(error), _) => Err(Failure::of_command(error).into()),
        }
    }
}
