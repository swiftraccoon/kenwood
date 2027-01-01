//! A backup and its restore in one call, and what every session does with the
//! pages that it reads.

use std::path::{Path, PathBuf};

use super::session::Planned;
use super::{Failure, TmD750, TmD750Error};
use crate::error::FileError;
use crate::file::{D750File, D750Layout, UnreadFill};
use crate::memory::restore::{OperatingModes, RestoreError, RestorePlan};
use crate::memory::{AccessPointList, Configuration, MemoryPart};
use crate::protocol::mcp::regions::{card_import, menu_regions, pages_holding};
use crate::radio::Identity;
use crate::radio::programming::PageReplacement;
use crate::radio::readiness::ControlHost;
use crate::radio::session::{Access, BackupFile, Request, Writes};
use crate::settings::{RestoreReport, Settings};
use crate::types::Page;

impl<H: ControlHost> TmD750<H> {
    /// Save the radio's settings, channels and lists in the new file `file`.
    ///
    /// The file is laid out like one that the radio saves (Menu 800). It holds
    /// the settings of all six profiles, the memory channels, the repeater and
    /// callsign lists and the other lists of the menu. Everything else that the
    /// radio stores is a [`MemoryPart`], which [`Self::back_up_with`] adds. On
    /// Unix only the owner of the file can read it: it holds
    /// [`Setting::RemoteControlCode`].
    ///
    /// [`Self::restore`] puts the file back and leaves alone what is not in it;
    /// [`Settings::from_d750`] reads it. An import at the radio (Menu 810) erases
    /// what is not in it: for that, use [`Self::back_up_for_card`].
    ///
    /// This uses programming mode: the radio stops receiving and starts again.
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing, but [WLAN](super#wlan)
    /// can stay off.
    ///
    /// [`Setting::RemoteControlCode`]: crate::Setting::RemoteControlCode
    pub async fn back_up(&mut self, file: impl AsRef<Path>) -> Result<Configuration, TmD750Error> {
        self.back_up_with(file, &[]).await
    }

    /// [`Self::back_up`] with more `parts` of the memory in the file.
    ///
    /// With [`MemoryPart::AccessPoints`] the file holds the passwords of the
    /// Wi-Fi networks as plain text. With a start-up picture it is laid out like
    /// a file of the official program, which has room for the pictures. The file
    /// names its parts ([`D750Header::parts`](crate::file::D750Header::parts)).
    ///
    /// ```no_run
    /// use kenwood_tmd750::memory::MemoryPart;
    /// use kenwood_tmd750::TmD750;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// // Everything that can be saved, the Wi-Fi passwords included.
    /// let mut radio = TmD750::find()?;
    /// let _saved = radio.back_up_with("whole.d750", &MemoryPart::ALL).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing, but [WLAN](super#wlan)
    /// can stay off.
    pub async fn back_up_with(
        &mut self,
        file: impl AsRef<Path>,
        parts: &[MemoryPart],
    ) -> Result<Configuration, TmD750Error> {
        self.save(file.as_ref(), pages_with(parts)).await
    }

    /// [`Self::back_up`] with all that the radio takes from its memory card
    /// (Menu 810) in the file.
    ///
    /// Such an import replaces more than a standard backup has, among it the
    /// position memory, the paired Bluetooth devices and the Wi-Fi networks. This
    /// file has all of that. It holds the passwords of the networks as plain text.
    ///
    /// The lists of D-STAR calls are not in it, because every import empties them.
    /// [`D750File`] says how to keep them, and
    /// [how to import the file](D750File#what-an-import-at-the-radio-does).
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing, but [WLAN](super#wlan)
    /// can stay off.
    pub async fn back_up_for_card(
        &mut self,
        file: impl AsRef<Path>,
    ) -> Result<Configuration, TmD750Error> {
        let regions = [menu_regions(), card_import()].concat();
        self.save(file.as_ref(), pages_holding(&regions)).await
    }

    /// Put the settings, channels and lists of the `.d750` file `file` back into
    /// the radio that it came from, after saving what the radio holds now in the
    /// new file `backup`, like [`Self::back_up`]. When nothing in the radio has to
    /// change, neither the radio nor `backup` is written.
    ///
    /// Settings that decide what the radio transmits by itself, how it connects to
    /// other devices, when it turns itself off and which profile is in use
    /// [keep their value](crate::Setting::is_kept_by_restore);
    /// [`RestoreReport::kept`] lists those for which the file holds another one.
    /// [`memory::restore`](crate::memory::restore) says what else always stays as
    /// it is in the radio.
    ///
    /// A [`MemoryPart`] in the file is left out. [`Self::restore_with`] puts it
    /// back too.
    ///
    /// A `.d750` file has no checksum, so one that was damaged is restored like any
    /// other, but without the numbers that are no value of their setting. Restoring
    /// `backup` takes that back, except for a value that
    /// [needs a permission](crate::settings#values-that-need-a-permission):
    /// [`RestoreReport::kept`] lists it then.
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. [`TmD750Error::written`] tells whether anything
    /// was changed.
    pub async fn restore(
        &mut self,
        backup: impl AsRef<Path>,
        file: impl AsRef<Path>,
    ) -> Result<RestoreReport, TmD750Error> {
        self.restore_with(backup, file, &[]).await
    }

    /// [`Self::restore`] with more `parts` of the memory. The new file `backup`
    /// holds the same parts.
    ///
    /// The file has to hold them. One that [`Self::back_up_with`] made says so
    /// itself, and an empty list in it empties the list of the radio. Of a file
    /// that somebody else made, only a part with more than one value counts as
    /// held ([`Configuration::from_d750`]).
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. [`TmD750Error::written`] tells whether anything
    /// was changed. A part that the file does not hold is [`Failure::Contents`]
    /// with [`RestoreError::NotHeld`], and the radio is not opened then.
    pub async fn restore_with(
        &mut self,
        backup: impl AsRef<Path>,
        file: impl AsRef<Path>,
        parts: &[MemoryPart],
    ) -> Result<RestoreReport, TmD750Error> {
        let path = backup.as_ref().to_owned();
        let parts = parts.to_vec();
        let wanted = open_d750(file.as_ref(), &parts)?;
        durable_file::check_new(&path).map_err(Failure::from)?;
        let request = Request::new(Access::Write, pages_with(&parts));
        let (report, backup) = self
            .session(request, move |identity, pages| {
                let settings = Settings::new(captured(identity, pages))?;
                let plan = RestorePlan::new(&settings, &wanted, &parts, OperatingModes::Keep)?;
                let writes = writes(path, settings.configuration(), plan.replacements())?;
                let report = RestoreReport::new(&settings, &plan);
                Ok((writes, Planned::writing(Vec::new(), report, settings)))
            })
            .await?;
        Ok(report.with_backup(backup))
    }

    /// Read `pages` in one session, and save them in the new file `file`.
    async fn save(&mut self, file: &Path, pages: Vec<Page>) -> Result<Configuration, TmD750Error> {
        durable_file::check_new(file).map_err(Failure::from)?;
        self.read(Access::Read, pages, Some(file.to_owned())).await
    }

    /// Read `pages` in one session, and save them in `file` when it is given.
    pub(super) async fn read(
        &mut self,
        access: Access,
        pages: Vec<Page>,
        file: Option<PathBuf>,
    ) -> Result<Configuration, TmD750Error> {
        let request = Request::new(access, pages);
        let (configuration, _file) = self
            .session(request, move |identity, pages| {
                let configuration = captured(identity, pages);
                let backup = file.map(|file| backup_of(file, &configuration));
                let writes = Writes {
                    backup: backup.transpose()?,
                    replacements: Vec::new(),
                };
                Ok((writes, Planned::reading(configuration)))
            })
            .await?;
        Ok(configuration)
    }
}

/// The pages of a standard backup and of `parts`, in address order.
pub(super) fn pages_with(parts: &[MemoryPart]) -> Vec<Page> {
    let mut regions = menu_regions();
    regions.extend(parts.iter().flat_map(|part| part.regions()));
    pages_holding(&regions)
}

/// The pages that one session read.
pub(super) fn captured(identity: Identity, pages: Vec<(Page, Vec<u8>)>) -> Configuration {
    Configuration::from_pages(identity, pages)
        .unwrap_or_else(|_| unreachable!("a session reads each page once and whole"))
}

/// Read a file to restore, and check that it holds settings and `parts`.
fn open_d750(file: &Path, parts: &[MemoryPart]) -> Result<Settings, Failure> {
    let bytes = std::fs::read(file).map_err(|source| Failure::File {
        file: file.to_owned(),
        source,
    })?;
    settings_of(&bytes, parts).map_err(|source| Failure::Contents {
        file: file.to_owned(),
        source,
    })
}

/// The settings in the bytes of a `.d750` file that has to hold `parts`.
fn settings_of(
    bytes: &[u8],
    parts: &[MemoryPart],
) -> Result<Settings, Box<dyn std::error::Error + Send + Sync>> {
    let saved = Configuration::from_d750(&D750File::from_bytes(bytes)?)?;
    let held = saved.parts();
    if let Some(part) = parts.iter().copied().find(|part| !held.contains(part)) {
        return Err(RestoreError::NotHeld { part }.into());
    }
    if parts.contains(&MemoryPart::AccessPoints)
        && let Some(error) = AccessPointList::read(&saved)?.unreadable().next()
    {
        return Err(error.into());
    }
    Ok(Settings::new(saved)?)
}

/// To write `replacements` over `held`, which is saved at `path` first. When
/// there are none, no file is written either.
pub(super) fn writes(
    path: PathBuf,
    held: &Configuration,
    replacements: &[PageReplacement],
) -> Result<Writes, FileError> {
    let backup = (!replacements.is_empty()).then(|| backup_of(path, held));
    Ok(Writes {
        backup: backup.transpose()?,
        replacements: replacements.to_vec(),
    })
}

/// The backup of `configuration`, to be saved at `path`: a file like that of
/// the radio, unless only that of the program has room for it.
fn backup_of(path: PathBuf, configuration: &Configuration) -> Result<BackupFile, FileError> {
    let mut parts = configuration.parts().into_iter();
    let layout = if parts.all(|part| D750Layout::Radio.has_room_for(part)) {
        D750Layout::Radio
    } else {
        D750Layout::Program
    };
    let file = D750File::from_configuration(configuration, layout, UnreadFill::Erased)?;
    let contents = file.to_bytes();
    Ok(BackupFile { path, contents })
}
