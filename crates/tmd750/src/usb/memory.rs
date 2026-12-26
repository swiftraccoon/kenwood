//! Parts of the radio's memory, read or changed in one call.

use std::any::Any;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};

use super::{Failure, UsbRadio, UsbRadioError, backup_of, captured, standard_pages};
use crate::memory::{AccessPointList, Configuration};
use crate::protocol::mcp::regions::{menu_regions, pages_holding};
use crate::radio::programming::require_readable;
use crate::radio::readiness::ControlHost;
use crate::radio::session::{Access, Further, Writes};
use crate::settings::{Difference, Settings};
use crate::types::{Page, Region};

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

impl<H: ControlHost> UsbRadio<H> {
    /// Read parts of the radio's memory: the pages that hold `regions`.
    ///
    /// Each list of [`memory`](crate::memory) names the regions that it needs,
    /// and is read from the result:
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Channels, UsbRadio};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let memory = UsbRadio::find()?.read_memory(&Channels::regions()).await?;
    /// for channel in Channels::read(&memory)?.programmed() {
    ///     println!("{}", channel?);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Firmware 1.02 gives everything that a standard backup reads, the
    /// [position memory](crate::memory::position), the
    /// [start-up pictures](crate::memory::startup_picture), the
    /// [paired devices](crate::memory::bluetooth), the
    /// [Wi-Fi networks](crate::memory::access_point) and the
    /// [history of D-STAR calls](crate::memory::rx_history). A radio that
    /// refuses a page answers nothing after that, and has to be turned off and
    /// on ([`UsbRadioError::needs_power_cycle`]).
    ///
    /// This uses programming mode: the radio stops receiving and starts again.
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]; reading changes nothing. The radio is not even
    /// asked for a region that it
    /// [is known to refuse](crate::protocol::mcp::regions::REFUSED).
    pub async fn read_memory(
        &mut self,
        regions: &[Region],
    ) -> Result<Configuration, UsbRadioError> {
        let pages = pages_holding(regions);
        for page in &pages {
            require_readable(*page).map_err(|error| Failure::Radio(error.into()))?;
        }
        self.read(&pages, None).await
    }

    /// Read the settings and the Wi-Fi networks of the radio.
    ///
    /// One programming session reads the pages of a standard backup and the
    /// [access point list](crate::memory::AccessPointList). The settings are
    /// read as by [`Self::read_settings`], and the networks as by
    /// [`AccessPointList::read`].
    ///
    /// This uses programming mode: the radio stops receiving and starts again.
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]; reading changes nothing.
    /// [`Failure::Settings`] holds a settings error and
    /// [`Failure::AccessPoints`] an error of the access point list.
    pub async fn read_settings_and_access_points(
        &mut self,
    ) -> Result<(Settings, AccessPointList), UsbRadioError> {
        let pages = settings_and_access_point_pages();
        let configuration = self.read(&pages, None).await?;
        let networks = AccessPointList::read(&configuration).map_err(Failure::AccessPoints)?;
        let settings = Settings::new(configuration).map_err(Failure::Settings)?;
        Ok((settings, networks))
    }

    /// Change the radio's channels, lists and settings.
    ///
    /// The function `change` gets what a standard backup reads, and changes it:
    ///
    /// ```no_run
    /// use kenwood_tmd750::memory::ChannelNameText;
    /// use kenwood_tmd750::types::MemoryChannelAddress;
    /// use kenwood_tmd750::{Channels, Setting, UsbRadio};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let channel = MemoryChannelAddress::regular(40)?;
    /// let name = ChannelNameText::new("Simplex")?;
    /// let quiet = Setting::Beep.to("Off")?;
    /// let mut radio = UsbRadio::find()?;
    /// let report = radio
    ///     .change_memory("before.d750", move |memory| {
    ///         let mut channels = Channels::read(memory)?;
    ///         channels.set_name(channel, &name);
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
    /// channel Pri is emptied. A value with which the radio transmits by itself
    /// or loses the computer is refused; only [`Self::change_settings`] can allow
    /// one.
    ///
    /// What a standard backup leaves out, as [`Self::back_up`] says, `change`
    /// cannot read or change either: it gets [`NotRead`](crate::memory::NotRead).
    /// For the Wi-Fi networks, use [`Self::change_memory_with_access_points`],
    /// which reads and writes them in the same session. To change anything else
    /// that a standard backup leaves out, read it with [`Self::read_memory`], and
    /// write what [`Configuration::replacements`] returns in a programming
    /// session of your own: [`Self::connect`], [`Radio::enter_mcp`] and
    /// [`McpSession::compare_exchange_pages`].
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]. [`UsbRadioError::written`] tells whether
    /// anything was changed. [`Failure::Change`] holds the error of `change`.
    ///
    /// # Panics
    ///
    /// Panics when `change` does, once the session has ended.
    ///
    /// [`Radio::enter_mcp`]: crate::Radio::enter_mcp
    /// [`McpSession::compare_exchange_pages`]: crate::radio::McpSession::compare_exchange_pages
    pub async fn change_memory<T: Send + 'static>(
        &mut self,
        backup: impl AsRef<Path>,
        change: impl FnOnce(&mut Configuration) -> Result<T, Box<dyn std::error::Error + Send + Sync>>
        + Send
        + 'static,
    ) -> Result<MemoryReport<T>, UsbRadioError> {
        let pages = standard_pages();
        self.change_memory_pages(backup, &pages, change).await
    }

    /// Change the radio's channels, lists, settings and Wi-Fi networks.
    ///
    /// Like [`Self::change_memory`], but the function `change` also gets the
    /// [access point list](crate::memory::AccessPointList), which it can read
    /// and store with [`AccessPointList::read`] and [`AccessPointList::store`].
    /// One programming session reads the pages of a standard backup and of the
    /// access point list, saves all of them in `backup`, and writes what
    /// `change` has changed.
    ///
    /// ```no_run
    /// use kenwood_tmd750::memory::{
    ///     AccessPoint, AccessPointList, AccessPointSecurity,
    /// };
    /// use kenwood_tmd750::{Setting, UsbRadio};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = UsbRadio::find()?;
    /// let report = radio
    ///     .change_memory_with_access_points("before.d750", |memory| {
    ///         let mut networks = AccessPointList::read(memory)?;
    ///         let network = AccessPoint::new(
    ///             "Home",
    ///             AccessPointSecurity::Wpa2Psk,
    ///             "a password",
    ///             true,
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
    /// The backup is a `.d750` file that holds the access points too. Use
    /// [`Self::restore_with_access_points`] to restore even an empty list.
    /// Everything else is as [`Self::change_memory`] says.
    ///
    /// # Errors
    ///
    /// Returns [`UsbRadioError`]. [`UsbRadioError::written`] tells whether
    /// anything was changed. [`Failure::Change`] holds the error of `change`.
    ///
    /// # Panics
    ///
    /// Panics when `change` does, once the session has ended.
    pub async fn change_memory_with_access_points<T: Send + 'static>(
        &mut self,
        backup: impl AsRef<Path>,
        change: impl FnOnce(&mut Configuration) -> Result<T, Box<dyn std::error::Error + Send + Sync>>
        + Send
        + 'static,
    ) -> Result<MemoryReport<T>, UsbRadioError> {
        let pages = settings_and_access_point_pages();
        self.change_memory_pages(backup, &pages, change).await
    }

    /// Change the memory of `pages` in one programming session.
    async fn change_memory_pages<T: Send + 'static>(
        &mut self,
        backup: impl AsRef<Path>,
        pages: &[Page],
        change: impl FnOnce(&mut Configuration) -> Result<T, Box<dyn std::error::Error + Send + Sync>>
        + Send
        + 'static,
    ) -> Result<MemoryReport<T>, UsbRadioError> {
        let backup = backup.as_ref().to_owned();
        durable_file::check_new(&backup).map_err(Failure::from)?;
        let finished = self
            .session(
                Access::Write,
                pages,
                Further::NONE,
                move |identity, pages| {
                    let settings = Settings::new(captured(identity, pages))?;
                    changed_by(change, &settings, backup)
                },
            )
            .await;
        let (planned, concluded) = self.conclude(finished);
        let report = planned
            .transpose()
            .unwrap_or_else(|panic| resume_unwind(panic));
        let backup = concluded?;
        let report =
            report.unwrap_or_else(|| unreachable!("a session that succeeds has called `change`"));
        Ok(MemoryReport { backup, ..report })
    }
}

/// The pages of a standard backup and of the Wi-Fi networks.
pub(super) fn settings_and_access_point_pages() -> Vec<Page> {
    let mut regions = menu_regions();
    regions.extend(AccessPointList::regions());
    pages_holding(&regions)
}

/// What `change` returned and did, or the value it panicked with.
type Changed<T> = Result<MemoryReport<T>, Box<dyn Any + Send>>;

/// Call `change` with the memory of `before`, check what it did, and work out
/// what to write.
fn changed_by<T>(
    change: impl FnOnce(&mut Configuration) -> Result<T, Box<dyn std::error::Error + Send + Sync>>,
    before: &Settings,
    backup: PathBuf,
) -> Result<(Writes, Changed<T>), Failure> {
    let held = before.configuration();
    let mut memory = held.clone();
    // A panic that went on from here would leave the radio in programming mode.
    let value = match catch_unwind(AssertUnwindSafe(|| change(&mut memory))) {
        Ok(value) => value.map_err(Failure::Change)?,
        Err(panic) => {
            let nothing = Writes {
                backup: None,
                replacements: Vec::new(),
                returns: true,
            };
            return Ok((nothing, Err(panic)));
        }
    };
    let replacements = held
        .replacements(&memory)
        .map_err(|error| Failure::Change(error.into()))?;
    let after = Settings::new(memory)?;
    let report = MemoryReport {
        value,
        changed: before.check_changed(&after)?,
        memory: before.differs_beyond_settings(&after),
        backup: None,
    };
    let writes = Writes {
        backup: (!replacements.is_empty())
            .then(|| backup_of(backup, held))
            .transpose()?,
        replacements,
        returns: true,
    };
    Ok((writes, Ok(report)))
}
