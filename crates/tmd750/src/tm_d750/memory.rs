//! Parts of the radio's memory, read or changed in one call.

use std::fmt;
use std::path::{Path, PathBuf};

use super::backup::{captured, pages_with, writes};
use super::session::Planned;
use super::{Failure, TmD750, TmD750Error};
use crate::memory::{AccessPointList, Configuration, MemoryPart};
use crate::protocol::mcp::regions::pages_holding;
use crate::radio::programming::require_readable;
use crate::radio::readiness::ControlHost;
use crate::radio::session::{Access, Request, Writes};
use crate::settings::{Difference, Settings};
use crate::transport::Interface;
use crate::types::Region;

/// What a change of the memory did, and what the function that made it
/// returned.
///
/// Its `Display` writes a line for each setting that got another value, one if
/// anything else changed, and where the backup is:
///
/// ```text
/// Memory channels, lists or band states were changed.
/// What the radio held before is in before.d750.
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryReport<T = ()> {
    value: T,
    changed: Vec<Difference>,
    memory: bool,
    backup: Option<PathBuf>,
}

impl<T> MemoryReport<T> {
    /// What the function returned.
    #[must_use]
    pub const fn value(&self) -> &T {
        &self.value
    }

    /// What the function returned, without the report.
    #[must_use]
    pub fn into_value(self) -> T {
        self.value
    }

    /// The settings that got another value.
    #[must_use]
    pub fn changed(&self) -> &[Difference] {
        &self.changed
    }

    /// Whether anything besides settings changed: memory channels, lists or the
    /// state of the bands.
    #[must_use]
    pub const fn memory_changed(&self) -> bool {
        self.memory
    }

    /// The file that holds the radio's settings and memory from before. `None`
    /// when nothing changed.
    #[must_use]
    pub fn backup_file(&self) -> Option<&Path> {
        self.backup.as_deref()
    }
}

impl<T> fmt::Display for MemoryReport<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some(backup) = self.backup_file() else {
            return formatter.write_str("Nothing to change: the radio holds this already.");
        };
        for difference in &self.changed {
            writeln!(formatter, "{difference}")?;
        }
        if self.memory {
            formatter.write_str("Memory channels, lists or band states were changed.\n")?;
        }
        write!(
            formatter,
            "What the radio held before is in {}.",
            backup.display()
        )
    }
}

impl<H: ControlHost> TmD750<H> {
    /// Read parts of the radio's memory: the pages that hold `regions`.
    ///
    /// Each list of [`memory`](crate::memory) names the regions that it needs,
    /// and is read from the result:
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Channels, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let memory = TmD750::find()?.read_memory(&Channels::regions()).await?;
    /// for channel in Channels::read(&memory)?.programmed() {
    ///     println!("{}", channel?);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Firmware 1.02 and 1.03 give everything that a standard backup reads and
    /// every [`MemoryPart`].
    ///
    /// This uses programming mode: the radio stops receiving and starts again.
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]; reading changes nothing. The radio is not even
    /// asked for a region that it
    /// [is known to refuse](crate::protocol::mcp::regions::REFUSED). If it refuses
    /// another one, this is [`McpError::Refused`](crate::error::McpError::Refused).
    pub async fn read_memory(&mut self, regions: &[Region]) -> Result<Configuration, TmD750Error> {
        let pages = pages_holding(regions);
        for page in &pages {
            require_readable(*page).map_err(|error| Failure::Radio(error.into()))?;
        }
        self.read(Access::Read, pages, None).await
    }

    /// Change the radio's channels, lists and settings.
    ///
    /// The function `change` gets what a standard backup reads, and changes it:
    ///
    /// ```no_run
    /// use kenwood_tmd750::types::MemoryChannelAddress;
    /// use kenwood_tmd750::{Channels, Setting, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let channel = MemoryChannelAddress::regular(40)?;
    /// let quiet = Setting::Beep.to("Off")?;
    /// let mut radio = TmD750::find()?;
    /// let report = radio
    ///     .change_memory("before.d750", move |memory| {
    ///         let mut channels = Channels::read(memory)?;
    ///         channels.set_name(channel, "Simplex".parse()?);
    ///         channels.store(memory)?;
    ///         memory.change_settings([quiet])?;
    ///         Ok(())
    ///     })
    ///     .await?;
    /// println!("{report}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// One programming session does it all. It reads the radio, calls `change`,
    /// saves everything it read in the new file `backup`, like
    /// [`Self::back_up`], and writes the parts that `change` has changed. When
    /// `change` fails or changes nothing, neither the radio nor the file is
    /// written. [`Self::restore`] puts the backup back.
    ///
    /// The radio waits in programming mode until `change` returns. What it
    /// returns is in [`MemoryReport::value`].
    ///
    /// The settings that `change` gives another value, with
    /// [`Configuration::change_settings`] or by other means, are checked as by
    /// [`Self::change_settings`], and so is Priority Scan (Menu 134) when the
    /// channel Pri is emptied. A value that
    /// [needs a permission](crate::settings#values-that-need-a-permission) gets it
    /// from [`Configuration::change_settings`].
    ///
    /// What a standard backup leaves out, `change` cannot read or change either:
    /// it gets [`NotRead`](crate::memory::NotRead). For the Wi-Fi networks, the
    /// stored positions and every other [`MemoryPart`] use
    /// [`Self::change_memory_with`].
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. [`TmD750Error::written`] tells whether anything
    /// was changed. [`Failure::Change`] holds the error of `change`, which
    /// [`TmD750Error::into_failure`] gives back.
    ///
    /// # Panics
    ///
    /// Panics when `change` does, once the session has ended.
    pub async fn change_memory<T: Send + 'static>(
        &mut self,
        backup: impl AsRef<Path>,
        change: impl FnOnce(&mut Configuration) -> Result<T, Box<dyn std::error::Error + Send + Sync>>
        + Send
        + 'static,
    ) -> Result<MemoryReport<T>, TmD750Error> {
        self.change_memory_with(backup, &[], change).await
    }

    /// [`Self::change_memory`] with more `parts` of the memory, which `change`
    /// can read and change too, and which the new file `backup` holds as well.
    ///
    /// ```no_run
    /// use kenwood_tmd750::memory::{
    ///     AccessPoint, AccessPointList, AccessPointSecurity, MemoryPart,
    /// };
    /// use kenwood_tmd750::{Setting, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// let report = radio
    ///     .change_memory_with("before.d750", &[MemoryPart::AccessPoints], |memory| {
    ///         let mut networks = AccessPointList::read(memory)?;
    ///         let network = AccessPoint::new(
    ///             "Home",
    ///             AccessPointSecurity::Wpa2Psk,
    ///             "a password",
    ///         )?;
    ///         let _slot = networks.upsert(network)?;
    ///         networks.store(memory)?;
    ///         memory.change_settings([Setting::BeepVolume.to("Level 3")?])?;
    ///         Ok(())
    ///     })
    ///     .await?;
    /// println!("{report}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [`Self::restore_with`] and the same parts put the backup back.
    ///
    /// # Errors
    ///
    /// Returns [`TmD750Error`]. [`TmD750Error::written`] tells whether anything
    /// was changed. [`Failure::Change`] holds the error of `change`, which
    /// [`TmD750Error::into_failure`] gives back.
    ///
    /// # Panics
    ///
    /// Panics when `change` does, once the session has ended.
    pub async fn change_memory_with<T: Send + 'static>(
        &mut self,
        backup: impl AsRef<Path>,
        parts: &[MemoryPart],
        change: impl FnOnce(&mut Configuration) -> Result<T, Box<dyn std::error::Error + Send + Sync>>
        + Send
        + 'static,
    ) -> Result<MemoryReport<T>, TmD750Error> {
        let path = backup.as_ref().to_owned();
        durable_file::check_new(&path).map_err(Failure::from)?;
        let request = Request::new(Access::Write, pages_with(parts));
        let interface = self.endpoint.interface();
        let (report, backup) = self
            .session(request, move |identity, pages| {
                let settings = Settings::new(captured(identity, pages))?;
                changed_by(change, settings, interface, path)
            })
            .await?;
        Ok(MemoryReport { backup, ..report })
    }
}

/// Call `change` with the memory of `before`, check what it did for a computer
/// that is connected to `interface`, and work out what to write after saving a
/// backup at `path`.
fn changed_by<T>(
    change: impl FnOnce(&mut Configuration) -> Result<T, Box<dyn std::error::Error + Send + Sync>>,
    before: Settings,
    interface: Option<Interface>,
    path: PathBuf,
) -> Result<(Writes, Planned<MemoryReport<T>>), Failure> {
    let held = before.configuration();
    let mut memory = held.clone();
    let value = change(&mut memory).map_err(Failure::Change)?;
    AccessPointList::check_new_passwords(held, &memory)
        .map_err(|error| Failure::Change(error.into()))?;
    let replacements = held
        .replacements(&memory)
        .map_err(|error| Failure::Change(error.into()))?;
    let after = Settings::new(memory)?;
    let changed = before.check_changed_at(interface, &after)?;
    let report = MemoryReport {
        value,
        changed,
        memory: before.differs_beyond_settings(&after),
        backup: None,
    };
    let writes = writes(path, held, &replacements)?;
    let planned = Planned {
        before: Some(before),
        undo: Vec::new(),
        value: report,
    };
    Ok((writes, planned))
}
