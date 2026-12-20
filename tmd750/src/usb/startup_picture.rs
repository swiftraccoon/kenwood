//! The picture for the start-up screen, in one call.

use std::fmt;
use std::path::{Path, PathBuf};

use super::{Failure, UsbRadio, UsbRadioError, captured};
use crate::memory::StartupPicture;
use crate::protocol::mcp::regions;
use crate::radio::readiness::ControlHost;
use crate::radio::session::{Access, BackupFile, Finished, Further, Writes};
use crate::settings::{Change, Difference, Setting, Settings};
use crate::types::Profile;

/// What storing a start-up picture changed, and the way back.
///
/// Its `Display` says so in a few lines:
///
/// ```text
/// The start-up picture was changed.
/// Custom Start-up Screen: Off -> On
/// The picture from before is in old-picture.bmp.
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupPictureReport {
    turned_on: Vec<Difference>,
    undo: Vec<Change>,
    backup: Option<PathBuf>,
}

impl StartupPictureReport {
    /// Whether the radio held another picture before.
    #[must_use]
    pub const fn picture_changed(&self) -> bool {
        self.backup.is_some()
    }

    /// The BMP file that holds the picture from before, which
    /// [`UsbRadio::change_startup_picture`] puts back.
    ///
    /// `None` when the radio held the new picture already.
    #[must_use]
    pub fn backup_file(&self) -> Option<&Path> {
        self.backup.as_deref()
    }

    /// The change that turns [`Setting::CustomStartupScreen`] off again, for
    /// [`UsbRadio::change_settings`]. Empty when it was on before.
    #[must_use]
    pub fn undo(&self) -> &[Change] {
        &self.undo
    }
}

impl fmt::Display for StartupPictureReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.picture_changed() && self.turned_on.is_empty() {
            return formatter.write_str("Nothing to change: the radio shows this picture already.");
        }
        formatter.write_str(if self.picture_changed() {
            "The start-up picture was changed."
        } else {
            "The radio held this start-up picture already."
        })?;
        for difference in &self.turned_on {
            write!(formatter, "\n{difference}")?;
        }
        self.backup.as_ref().map_or(Ok(()), |file| {
            write!(
                formatter,
                "\nThe picture from before is in {}.",
                file.display()
            )
        })
    }
}

impl<H: ControlHost> UsbRadio<H> {
    /// Read the picture that the radio holds for its start-up screen, in the
    /// profile in use.
    ///
    /// The radio shows it when it is turned on while [`Setting::CustomStartupScreen`]
    /// is on. The tested radio, on which none had been stored, held a black one.
    ///
    /// ```no_run
    /// use kenwood_tmd750::UsbRadio;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let picture = UsbRadio::find()?.read_startup_picture().await?;
    /// std::fs::write("start-up.bmp", picture.to_bmp())?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// This uses programming mode: the radio stops receiving and starts again.
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]; reading changes nothing.
    pub async fn read_startup_picture(&mut self) -> Result<StartupPicture, UsbRadioError> {
        self.startup_picture(None).await
    }

    /// Read the picture that the radio holds for its start-up screen in `profile`.
    ///
    /// See [`Self::read_startup_picture`].
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]; reading changes nothing.
    pub async fn read_startup_picture_in(
        &mut self,
        profile: Profile,
    ) -> Result<StartupPicture, UsbRadioError> {
        self.startup_picture(Some(profile)).await
    }

    /// Store `picture` in the profile in use, and show it when the radio is turned
    /// on.
    ///
    /// The picture that was there is saved first, in the new BMP file `backup`.
    /// [`Setting::CustomStartupScreen`] is turned on. When the radio shows this
    /// picture already, neither the radio nor the file is written.
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Setting, StartupPicture, UsbRadio};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = UsbRadio::find()?;
    /// let picture = StartupPicture::from_bmp(&std::fs::read("logo.bmp")?)?;
    /// let report = radio
    ///     .change_startup_picture("old-picture.bmp", &picture)
    ///     .await?;
    /// println!("{report}");
    ///
    /// // Go back to the built-in picture. The radio keeps the other one.
    /// let _report = radio
    ///     .change_settings("before.d750", [Setting::CustomStartupScreen.to("Off")?])
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// This uses programming mode: the radio stops receiving and starts again.
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]. [`UsbRadioError::written`] tells whether anything
    /// was changed.
    pub async fn change_startup_picture(
        &mut self,
        backup: impl AsRef<Path>,
        picture: &StartupPicture,
    ) -> Result<StartupPictureReport, UsbRadioError> {
        self.store_startup_picture(None, backup.as_ref(), picture)
            .await
    }

    /// Store `picture` in `profile`, and show it when the radio is turned on with
    /// that profile in use.
    ///
    /// See [`Self::change_startup_picture`].
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]. [`UsbRadioError::written`] tells whether anything
    /// was changed.
    pub async fn change_startup_picture_in(
        &mut self,
        profile: Profile,
        backup: impl AsRef<Path>,
        picture: &StartupPicture,
    ) -> Result<StartupPictureReport, UsbRadioError> {
        self.store_startup_picture(Some(profile), backup.as_ref(), picture)
            .await
    }

    /// Read the picture of `profile`, or of the profile in use.
    async fn startup_picture(
        &mut self,
        profile: Option<Profile>,
    ) -> Result<StartupPicture, UsbRadioError> {
        let finished = self
            .picture_session(Access::Read, profile, |held, _settings, _profile| {
                let nothing = Writes {
                    backup: None,
                    replacements: Vec::new(),
                    returns: true,
                };
                Ok((nothing, held))
            })
            .await;
        let (read, concluded) = self.conclude(finished);
        let _file = concluded?;
        Ok(read.unwrap_or_else(|| unreachable!("a session that succeeds has read the picture")))
    }

    /// Store `picture` in `profile`, or in the profile in use.
    async fn store_startup_picture(
        &mut self,
        profile: Option<Profile>,
        backup: &Path,
        picture: &StartupPicture,
    ) -> Result<StartupPictureReport, UsbRadioError> {
        durable_file::check_new(backup).map_err(Failure::from)?;
        let (picture, path) = (picture.clone(), backup.to_owned());
        let finished = self
            .picture_session(Access::Write, profile, move |held, settings, profile| {
                let before = settings.configuration();
                let mut after = before.clone();
                picture
                    .store(&mut after, profile)
                    .unwrap_or_else(|_| unreachable!("the session read this picture"));
                let mut replacements = before
                    .replacements(&after)
                    .unwrap_or_else(|_| unreachable!("the picture lies in whole pages"));
                let backup = (!replacements.is_empty()).then(|| BackupFile {
                    path,
                    contents: held.to_bmp(),
                });
                let show = Setting::CustomStartupScreen
                    .to("On")
                    .unwrap_or_else(|_| unreachable!("the setting is a switch"));
                let plan = settings.plan([show.in_profile(profile)])?;
                // The switch comes last: a transfer that breaks off leaves the
                // built-in picture on, not a part of the new one.
                replacements.extend_from_slice(plan.replacements());
                let writes = Writes {
                    backup,
                    replacements,
                    returns: true,
                };
                Ok((writes, plan.into_report()))
            })
            .await;
        let (planned, concluded) = self.conclude(finished);
        let (turned_on, undo) = planned.unwrap_or_default();
        match concluded {
            Ok(backup) => Ok(StartupPictureReport {
                turned_on,
                undo,
                backup,
            }),
            Err(error) => Err(error.with_undo(undo)),
        }
    }

    /// Run a programming session that reads the settings and the picture of
    /// `profile`, or of the profile in use, which `prepare` gets with them.
    async fn picture_session<R: Send + 'static>(
        &mut self,
        access: Access,
        profile: Option<Profile>,
        prepare: impl FnOnce(StartupPicture, &Settings, Profile) -> Result<(Writes, R), Failure>
        + Send
        + 'static,
    ) -> Finished<R, Failure> {
        let picture = |profile: Profile| regions::startup_picture(profile).pages();
        let further = Further {
            count: picture(Profile::PmOff).len(),
            pages: &|read| {
                // When the radio names no profile that there is, no picture is read,
                // and `Settings::new` says so below.
                let profile = profile.or_else(|| Settings::profile_in_use(read));
                profile.map(picture).unwrap_or_default()
            },
        };
        self.session(
            access,
            Settings::pages(),
            further,
            move |identity, pages| {
                let settings = Settings::new(captured(identity, pages))?;
                let profile = profile.unwrap_or_else(|| settings.active_profile());
                let held = StartupPicture::read(settings.configuration(), profile)
                    .unwrap_or_else(|_| unreachable!("the session read this picture"));
                prepare(held, &settings, profile)
            },
        )
        .await
    }
}
