//! What was read of a radio's memory, and the radio it belongs to.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;
use std::ops::Range;

use kenwood_schema::{DecodedFieldValue, FieldValue};

use super::aprs_messages::AprsMessages;
use super::aprs_stations::AprsStations;
use super::part::MemoryPart;
use super::rx_history::RxHistory;
use super::schema::FieldDescriptor;
use super::tx_history::{LinkHistory, TxHistory};
use crate::error::{SchemaError, ValidationError};
use crate::file::D750File;
use crate::protocol::mcp::regions::{
    card_import, menu_regions, pages_holding, profile_menu, writable_page_for,
};
use crate::radio::Identity;
use crate::radio::backup::McpBackupReport;
use crate::radio::programming::PageReplacement;
use crate::settings::{Change, Effect, Setting};
use crate::types::{Address, PROFILE_STRIDE, Page, Profile, RadioType, Region};

pub use diff::{ChangedByte, ChangedPage, ConfigurationDiff};

mod diff;
#[cfg(test)]
pub(crate) mod fixture;
mod new_profile;
mod order;
#[cfg(test)]
mod tests;

/// Where PM Off has the key lock.
const KEY_LOCK: u32 = 0x5_0000;
/// Where PM Off has its Power-on Message (Menu 902).
const POWER_ON_MESSAGE: u32 = 0x5_0570;
/// The place in PM Off of what is Auto PM Store (Menu 240) in PM 1 to PM 5. The
/// byte means nothing in PM Off.
const AUTO_PM_STORE: u32 = 0x5_1418;

/// The bytes that are never changed. After a change of the first one the radio
/// starts as a cross-band repeater or for wireless remote control, and does not
/// enter programming mode. The second one is a part of its answer to `TY`, by
/// which this crate knows whether it may write.
pub(super) const FIXED_BYTES: [Region; 2] = [
    Region::const_new(0x4_F002, 0x4_F003),
    Region::const_new(0x4_F0F0, 0x4_F0F1),
];

/// The bytes of `profile` for the `length` ones that PM Off has at `address`.
const fn bytes_of(address: u32, length: u32, profile: Profile) -> Region {
    let start = address + profile.offset();
    Region::const_new(start, start + length)
}

/// Where `profile` has the item of the menu that was selected last: its place
/// in the menu, counted from 0. With `0xFFFF` there in the profile in use, a
/// radio makes a partial reset when it starts (firmware 1.02 and 1.03, in an
/// emulator).
pub(super) const fn last_menu_item(profile: Profile) -> Region {
    bytes_of(0x5_018C, 2, profile)
}

/// The defaults of `profile` that a change alone needs a permission for, but do
/// nothing together with the others. That of TX Inhibit is none of them.
fn harmless_defaults(profile: Profile) -> impl Iterator<Item = Change> {
    Setting::ALL
        .iter()
        .filter(|setting| setting.is_per_profile() && **setting != Setting::TxInhibit)
        .filter_map(move |setting| setting.to(setting.factory_default_in(profile)?).ok())
        .filter(|default| default.effect() == Some(Effect::Transmits))
        .map(move |default| default.in_profile(profile).allow_transmit())
}

/// What was read of a TM-D750's memory, and the radio it belongs to.
///
/// The memory has 1,929,472 bytes, and hardly a program reads them all: a
/// configuration holds the pages that were read and knows which those are.
/// Every reader of this crate takes one, and says so when bytes that it needs
/// were not read.
///
/// `Debug` shows no byte, because the memory holds passwords.
#[derive(Clone)]
pub struct Configuration {
    identity: Identity,
    /// Whether it comes from a file. The firmware of the identity can then be
    /// the version of the official program.
    from_file: bool,
    pages: Vec<Page>,
    parts: Vec<Part>,
    /// The changes of [`Self::change_settings`] with a permission.
    permitted: Vec<Change>,
    /// The profiles that hold what [`Self::reset_profile`] gave them, also in a
    /// copy. Their [`harmless_defaults`] have a permission.
    reset: Vec<Profile>,
}

/// Two are equal when they hold the same bytes of the same radio. The
/// permissions given to [`Configuration::change_settings`] do not count.
impl PartialEq for Configuration {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            identity,
            from_file,
            pages,
            parts,
            permitted: _,
            reset: _,
        } = self;
        *identity == other.identity
            && *from_file == other.from_file
            && *pages == other.pages
            && *parts == other.parts
    }
}

impl Eq for Configuration {}

/// Bytes that follow one another without a gap.
#[derive(Clone, PartialEq, Eq)]
struct Part {
    region: Region,
    bytes: Vec<u8>,
}

impl Part {
    /// Where the bytes of `region` are, unless it begins before this part.
    fn place(&self, region: Region) -> Option<Range<usize>> {
        let start = region.start().checked_sub(self.region.start())? as usize;
        Some(start..start + region.len() as usize)
    }
}

impl Configuration {
    /// Put together the pages that were read from a radio, in any order.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigurationError::PageLength`] for bytes that do not fill
    /// their page and [`ConfigurationError::PageOverlap`] for a page that
    /// holds a byte of another one.
    pub fn from_pages(
        identity: Identity,
        pages: impl IntoIterator<Item = (Page, Vec<u8>)>,
    ) -> Result<Self, ConfigurationError> {
        let mut ordered: BTreeMap<u32, (Page, Vec<u8>)> = BTreeMap::new();
        for (page, bytes) in pages {
            if bytes.len() != page.len() {
                return Err(ConfigurationError::PageLength {
                    page,
                    actual: bytes.len(),
                });
            }
            let start = page.address().as_u32();
            let before = ordered.range(..page.end()).next_back();
            if before.is_some_and(|(_, (before, _))| before.end() > start) {
                return Err(ConfigurationError::PageOverlap { page });
            }
            let _none = ordered.insert(start, (page, bytes));
        }
        let mut parts: Vec<Part> = Vec::new();
        let mut read = Vec::with_capacity(ordered.len());
        for (page, bytes) in ordered.into_values() {
            read.push(page);
            match parts.last_mut() {
                Some(part) if part.region.end() == page.address().as_u32() => {
                    part.region = Region::const_new(part.region.start(), page.end());
                    part.bytes.extend_from_slice(&bytes);
                }
                _ => parts.push(Part {
                    region: page.region(),
                    bytes,
                }),
            }
        }
        Ok(Self {
            identity,
            from_file: false,
            pages: read,
            parts,
            permitted: Vec::new(),
            reset: Vec::new(),
        })
    }

    /// Take the pages of a backup, with the parts that it was asked for.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigurationError::NoIdentity`] for a backup that ended
    /// before the radio said what it is, and the errors of
    /// [`Self::from_pages`].
    pub fn from_backup(report: &McpBackupReport) -> Result<Self, ConfigurationError> {
        let identity = report
            .identity
            .clone()
            .ok_or(ConfigurationError::NoIdentity)?;
        Self::from_pages(
            identity,
            report
                .segments
                .iter()
                .chain(&report.parts)
                .map(|segment| (segment.page, segment.data.clone())),
        )
    }

    /// Take what a `.d750` file holds.
    ///
    /// The radio is the one that the header names ([`D750Header::identity`]).
    ///
    /// What a standard backup reads counts as read, and so does each
    /// [`MemoryPart`] that the header names ([`D750Header::parts`]). When it
    /// names none, as in a file of the radio or of the official program, a part
    /// counts as read if the file reaches that far and holds more than one value
    /// there: whoever writes a file fills what was not read with a single value.
    /// A list without a paired device or an empty list of access points can look
    /// like that, too. Of [`MemoryPart::ReceivedLists`], the APRS stations, the
    /// APRS messages and the D-STAR histories count separately then.
    ///
    /// The official program does not read the key lock ([`Setting::KeyLock`]). A
    /// file that has another value than 0 or 1 there counts as one without the
    /// lock.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigurationError::FileHeader`] when the header names no
    /// version or no type of a radio.
    ///
    /// [`D750Header::identity`]: crate::file::D750Header::identity
    /// [`D750Header::parts`]: crate::file::D750Header::parts
    pub fn from_d750(file: &D750File) -> Result<Self, ConfigurationError> {
        let identity = file.header().identity();
        let named = file.header().parts();
        let image = file.image_bytes();
        let stored = |region: Region| image.get(region.start() as usize..region.end() as usize);
        let mut regions = menu_regions();
        let is_named = named.is_some();
        let parts: Vec<Vec<Region>> = named.map_or_else(
            || {
                // A radio puts all histories into a file, or none.
                let histories = [
                    RxHistory::regions(),
                    TxHistory::regions(),
                    LinkHistory::regions(),
                ];
                let received = [
                    AprsStations::regions(),
                    AprsMessages::regions(),
                    histories.concat(),
                ];
                let others = MemoryPart::ALL
                    .into_iter()
                    .filter(|part| *part != MemoryPart::ReceivedLists);
                others.map(MemoryPart::regions).chain(received).collect()
            },
            |named| named.into_iter().map(MemoryPart::regions).collect(),
        );
        for places in parts {
            let bytes: Option<Vec<&[u8]>> = places.iter().map(|region| stored(*region)).collect();
            if bytes.is_some_and(|bytes| is_named || holds_more_than_a_fill(&bytes)) {
                regions.extend(places);
            }
        }
        let pages = pages_holding(&regions).into_iter().map(|page| {
            let bytes = stored(page.region())
                .unwrap_or_else(|| unreachable!("every file holds the standard regions"));
            (page, bytes.to_vec())
        });
        let mut read = Self::from_pages(identity.map_err(ConfigurationError::FileHeader)?, pages)?;
        read.from_file = true;
        for lock in read.unknown_key_locks() {
            read.bytes_mut(lock)?.fill(0);
        }
        Ok(read)
    }

    /// The key locks that are neither off nor on. A radio that finds such a byte
    /// in PM Off when it starts resets PM 1 to PM 5.
    fn unknown_key_locks(&self) -> Vec<Region> {
        Profile::ALL
            .into_iter()
            .map(|profile| bytes_of(KEY_LOCK, 1, profile))
            .filter(|lock| matches!(self.bytes(*lock), Ok([2..=u8::MAX])))
            .collect()
    }

    /// Put these bytes into a `.d750` file, as far as it reaches. What was not
    /// read stays as it is in the file.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigurationError::FileHeader`] and
    /// [`ConfigurationError::IdentityMismatch`] when the file names no radio
    /// or another one. Its version is not compared.
    pub fn store(&self, file: &mut D750File) -> Result<(), ConfigurationError> {
        let identity = file.header().identity();
        let identity = identity.map_err(ConfigurationError::FileHeader)?;
        self.check_same_radio(&identity, false)?;
        file.put(self);
        Ok(())
    }

    /// The radio that the bytes belong to.
    #[must_use]
    pub const fn identity(&self) -> &Identity {
        &self.identity
    }

    /// The pages that were read, in address order, each with its bytes.
    pub fn pages(&self) -> impl ExactSizeIterator<Item = (Page, &[u8])> {
        self.pages.iter().map(|page| {
            let bytes = self.bytes(page.region());
            let bytes = bytes.unwrap_or_else(|_| unreachable!("the page was read"));
            (*page, bytes)
        })
    }

    /// The regions that were read, in address order. Pages that follow one
    /// another are one region.
    pub fn regions(&self) -> impl ExactSizeIterator<Item = Region> {
        self.parts.iter().map(|part| part.region)
    }

    /// Whether every byte of `region` was read.
    #[must_use]
    pub fn covers(&self, region: Region) -> bool {
        self.bytes(region).is_ok()
    }

    /// Whether everything that a standard backup reads was read.
    #[must_use]
    pub fn is_standard(&self) -> bool {
        menu_regions().into_iter().all(|region| self.covers(region))
    }

    /// The parts of which every byte was read, in the order of
    /// [`MemoryPart::ALL`].
    #[must_use]
    pub fn parts(&self) -> Vec<MemoryPart> {
        let parts = MemoryPart::ALL.into_iter();
        parts
            .filter(|part| self.require(&part.regions()).is_ok())
            .collect()
    }

    /// What was not read of all that the radio takes when somebody imports a
    /// `.d750` file from the memory card (Menu 810), in address order.
    ///
    /// The import of a file with these bytes ([`D750File::from_configuration`])
    /// would put the fill of the file in place of what the radio holds there. Let
    /// nobody import one unless this is empty. A standard backup lacks the position
    /// memory, the paired devices, the access points and more. To have it all, read
    /// [`card_import`] too.
    #[must_use]
    pub fn missing_for_import(&self) -> Vec<Region> {
        let mut missing = Vec::new();
        for region in card_import() {
            let mut next = region.start();
            for part in self.regions().filter(|part| part.overlaps(region)) {
                if next < part.start() {
                    missing.push(Region::const_new(next, part.start()));
                }
                next = part.end();
            }
            if next < region.end() {
                missing.push(Region::const_new(next, region.end()));
            }
        }
        missing
    }

    /// The bytes of `region`.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] unless every byte of it was read.
    pub fn bytes(&self, region: Region) -> Result<&[u8], NotRead> {
        self.parts
            .iter()
            .find_map(|part| part.bytes.get(part.place(region)?))
            .ok_or(NotRead { region })
    }

    /// The bytes of `region`, to change them.
    ///
    /// Nothing checks what is put there: the lists and [`Self::set_field`]
    /// know what the radio accepts.
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] unless every byte of it was read.
    pub fn bytes_mut(&mut self, region: Region) -> Result<&mut [u8], NotRead> {
        self.parts
            .iter_mut()
            .find_map(|part| {
                let place = part.place(region)?;
                part.bytes.get_mut(place)
            })
            .ok_or(NotRead { region })
    }

    /// The `N` bytes of `region`.
    pub(crate) fn array<const N: usize>(&self, region: Region) -> Result<[u8; N], NotRead> {
        let bytes = self.bytes(region)?.try_into();
        Ok(bytes.unwrap_or_else(|_| unreachable!("the region has {N} bytes")))
    }

    /// Fail unless every byte of `regions` was read. A list that is stored in
    /// more than one place asks this first, so that nothing is stored if one
    /// is missing.
    pub(crate) fn require(&self, regions: &[Region]) -> Result<(), NotRead> {
        for region in regions {
            let _read = self.bytes(*region)?;
        }
        Ok(())
    }

    /// The value of a menu field. `profile` is `None` for a field that all
    /// profiles share, or any profile.
    ///
    /// A number that the menu does not offer is returned as it is. A boolean
    /// is true for every byte but zero, and a text ends at its first NUL.
    ///
    /// # Errors
    ///
    /// Returns [`SchemaError::ProfileRequired`] when a field with a value for
    /// each profile gets none, [`SchemaError::NotRead`] when it was not read,
    /// and [`SchemaError::NotText`] for a text field with other bytes than
    /// [`StoredText`](super::StoredText) has.
    pub fn field(
        &self,
        field: &FieldDescriptor,
        profile: Option<Profile>,
    ) -> Result<DecodedFieldValue, SchemaError> {
        let stored = self
            .bytes(field.region(profile)?)
            .map_err(|source| field.not_read(source))?;
        field.decode(stored)
    }

    /// Give a menu field another value.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`FieldDescriptor::encode`] for a value that the
    /// menu does not offer, [`SchemaError::ProfileRequired`] when a field with
    /// a value for each profile gets none, and [`SchemaError::NotRead`] when
    /// it was not read. The configuration then stays as it was.
    pub fn set_field(
        &mut self,
        field: &FieldDescriptor,
        profile: Option<Profile>,
        value: FieldValue<'_>,
    ) -> Result<(), SchemaError> {
        let changes = field.encode(value)?;
        let stored = self
            .bytes_mut(field.region(profile)?)
            .map_err(|source| field.not_read(source))?;
        for change in changes {
            if let Some(byte) = stored.get_mut(change.offset()) {
                *byte = change.apply(*byte);
            }
        }
        Ok(())
    }

    /// The changes that have a permission. Each setting of a profile names that.
    pub(crate) fn permitted(&self) -> Vec<Change> {
        let defaults = self.reset.iter().copied().flat_map(harmless_defaults);
        self.permitted.iter().cloned().chain(defaults).collect()
    }

    /// Keep the permissions of `changes`, each of which names its profile.
    pub(crate) fn permit(&mut self, changes: impl IntoIterator<Item = Change>) {
        self.permitted.extend(changes);
    }

    /// Run `change`, and then put back the bytes that were at `kept` before it.
    fn change_all_but(
        &mut self,
        kept: impl IntoIterator<Item = Region>,
        change: impl FnOnce(&mut Self) -> Result<(), NotRead>,
    ) -> Result<(), NotRead> {
        let kept = kept
            .into_iter()
            .map(|place| Ok((place, self.bytes(place)?.to_vec())))
            .collect::<Result<Vec<_>, NotRead>>()?;
        change(self)?;
        for (place, bytes) in kept {
            self.bytes_mut(place)?.copy_from_slice(&bytes);
        }
        Ok(())
    }

    /// Copy the profile `from` to `to`:
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    /// use kenwood_tmd750::types::Profile;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// let report = radio
    ///     .change_memory("before.d750", |memory| {
    ///         memory.copy_profile(Profile::PmOff, Profile::Pm3)?;
    ///         Ok(())
    ///     })
    ///     .await?;
    /// println!("{report}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// If `from` is in use ([`Self::active_profile`]), this is what `PM.IN` does at
    /// the radio: it stores the present settings as one of PM 1 to PM 5. In an
    /// emulator, firmware 1.02 and 1.03 stored the same bytes with it.
    ///
    /// The copy has all settings of which each profile has its own, the function
    /// keys, and what the bands use ([`VfoMemory`](super::vfo::VfoMemory),
    /// [`DrSelection`](super::dr::DrSelection)). It does not have
    ///
    /// - the name of the profile, such as [`Setting::Profile3Name`],
    /// - [`Setting::PowerOnMessage`],
    /// - the start-up picture, which [`StartupPicture`](crate::StartupPicture)
    ///   copies. [`Setting::CustomStartupScreen`] is copied, so with On there `to`
    ///   shows the picture that it has itself,
    /// - [`Setting::PmAutoStore`], if `from` or `to` is PM Off, which has no such
    ///   choice.
    ///
    /// These stay as they are in `to`. The channels and the lists belong to all
    /// profiles. The User Manual says the same of the microphone sensitivity (Menu
    /// 112) and of [`Setting::SqlcOutputLogic`], but the memory has both for each
    /// profile, so they are copied. In an emulator with firmware 1.02 and 1.03,
    /// Menu 112 changed the sensitivity of the profile in use alone. Profiles that
    /// differ in the SQLC logic were not tried on a radio.
    ///
    /// [`TmD750::change_memory`](crate::TmD750::change_memory) checks a copied
    /// setting like one that is changed alone. It refuses the copy when `from` has
    /// a value that
    /// [needs a permission](crate::settings#values-that-need-a-permission) and `to`
    /// another one: VOX on for example, or the TNC in APRS or KISS mode
    /// ([`Setting::TncMode`]). Allow the value in `to` in the same call:
    ///
    /// ```no_run
    /// use kenwood_tmd750::{Profile, Setting, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let vox = Setting::Vox.to("On (AF)")?.in_profile(Profile::Pm3);
    /// let report = TmD750::find()?
    ///     .change_memory("before.d750", move |memory| {
    ///         memory.copy_profile(Profile::PmOff, Profile::Pm3)?;
    ///         memory.change_settings([vox.allow_transmit()])?;
    ///         Ok(())
    ///     })
    ///     .await?;
    /// println!("{report}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`NotRead`] unless both profiles were read whole, as a standard
    /// backup does. Nothing is copied then.
    pub fn copy_profile(&mut self, from: Profile, to: Profile) -> Result<(), NotRead> {
        let (source, target) = (profile_menu(from), profile_menu(to));
        self.require(&source)?;
        self.require(&target)?;
        let mut own = vec![bytes_of(POWER_ON_MESSAGE, 16, to)];
        if [from, to].contains(&Profile::PmOff) {
            own.push(bytes_of(AUTO_PM_STORE, 1, to));
        }
        self.change_all_but(own, |memory| {
            for (source, target) in source.into_iter().zip(target) {
                let bytes = memory.bytes(source)?.to_vec();
                memory.bytes_mut(target)?.copy_from_slice(&bytes);
            }
            Ok(())
        })?;
        let was_reset = self.reset.contains(&from);
        self.reset.retain(|profile| *profile != to);
        self.reset.extend(was_reset.then_some(to));
        Ok(())
    }

    /// Put `profile` back to what it is in a new TM-D750A:
    ///
    /// ```no_run
    /// use kenwood_tmd750::TmD750;
    /// use kenwood_tmd750::types::Profile;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// let report = radio
    ///     .change_memory("before.d750", |memory| {
    ///         memory.reset_profile(Profile::Pm3)?;
    ///         Ok(())
    ///     })
    ///     .await?;
    /// println!("{report}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The radio itself resets PM 1 to PM 5 only together: its PM Reset (Menu 999),
    /// for which there is no command, is this call for each of them.
    ///
    /// The profile gets the [default](crate::Setting::factory_default_in) of every
    /// setting of which each profile has its own, with miles, feet, °F and a time
    /// zone of UTC-05:00. Band A is on 144 MHz and band B on 440 MHz, both in VFO
    /// mode. The name of the profile stays, and so do the picture of
    /// [`StartupPicture`](crate::StartupPicture), which is no longer shown, and
    /// what all profiles share: the channels, the lists, and which profile is in
    /// use.
    ///
    /// [`TmD750::change_memory`](crate::TmD750::change_memory) refuses this while a
    /// default of the profile
    /// [needs a permission](crate::settings#values-that-need-a-permission):
    ///
    /// - [`Setting::TxInhibit`] is On, and the default is Off.
    /// - [`Setting::DvDataMode`] is On, and [`Setting::DvInterface`] names another
    ///   port than the default, that of the main unit.
    ///
    /// Give the permission to a change of that setting to its default in the same
    /// call, as [`Self::copy_profile`] shows. The other defaults need none here:
    /// with them the radio transmits nothing by itself until somebody turns on
    /// APRS mode, or starts it as a repeater or for remote control.
    ///
    /// The default of [`Setting::Bluetooth`] is Off, so over Bluetooth a reset of
    /// the profile in use is refused as well. Turn it on again in the same call,
    /// with `memory.change_settings([Setting::Bluetooth.to("On")?])?`.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigurationError::UnknownDefaults`] unless the radio is of type
    /// `K,2,1`, and [`ConfigurationError::NotRead`] unless the profile was read
    /// whole, as a standard backup does. Nothing is changed then.
    pub fn reset_profile(&mut self, profile: Profile) -> Result<(), ConfigurationError> {
        if self.identity.radio_type.as_str() != new_profile::RADIO_TYPE {
            return Err(ConfigurationError::UnknownDefaults {
                radio_type: self.identity.radio_type.clone(),
            });
        }
        let regions = profile_menu(profile);
        self.require(&regions)?;
        let start = new_profile::START + profile.offset();
        let new = Part {
            region: Region::const_new(start, start + PROFILE_STRIDE),
            bytes: new_profile::bytes(profile),
        };
        let own = (profile == Profile::PmOff).then(|| bytes_of(AUTO_PM_STORE, 1, profile));
        self.change_all_but(own, |memory| {
            for region in regions {
                let bytes = new.place(region).and_then(|place| new.bytes.get(place));
                let bytes = bytes.unwrap_or_else(|| unreachable!("the profile has the region"));
                memory.bytes_mut(region)?.copy_from_slice(bytes);
            }
            Ok(())
        })?;
        self.reset.push(profile);
        Ok(())
    }

    /// Compare what a standard backup reads with a later configuration of the
    /// same radio, byte by byte.
    ///
    /// After a write that ended with an error, a new backup compared with the
    /// one from before tells what the radio took.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigurationError::IdentityMismatch`] for another radio, and
    /// for other firmware unless one of the two comes from a file. Returns
    /// [`ConfigurationError::NotRead`] unless both
    /// [are standard](Self::is_standard).
    pub fn diff(&self, later: &Self) -> Result<ConfigurationDiff, ConfigurationError> {
        self.check_same(later)?;
        ConfigurationDiff::between(self, later)
    }

    /// The pages to write, so that a radio that holds these bytes holds those of
    /// `changed`.
    ///
    /// Each has these bytes as [`PageReplacement::expected`], which
    /// [`McpSession::compare_exchange_pages`] compares with the radio before it
    /// writes.
    ///
    /// They are in the order in which they are written, so that an interrupted
    /// write leaves an empty channel and not one without a frequency: first the
    /// data of channels that are stored, and everything else; then the marks that
    /// say which channels are stored; at last the data of channels that are
    /// cleared. Each of the three is in address order. A page has the data of six
    /// channels. If one of them is stored and another one cleared, the page is
    /// among the first.
    ///
    /// [`McpSession::compare_exchange_pages`]: crate::radio::programming::McpSession::compare_exchange_pages
    ///
    /// # Errors
    ///
    /// Returns [`ConfigurationError::IdentityMismatch`] as [`Self::diff`] does,
    /// [`ConfigurationError::NotRead`] when one of the two holds bytes that the
    /// other does not hold, or not the whole page of a byte that differs, and
    /// [`ConfigurationError::NotWritable`] for a byte that differs and is never
    /// written.
    pub fn replacements(&self, changed: &Self) -> Result<Vec<PageReplacement>, ConfigurationError> {
        self.check_same(changed)?;
        for region in changed.regions() {
            let _read = self.bytes(region)?;
        }
        self.check_protected_bytes(changed)?;
        let mut replacements = Vec::new();
        for part in &self.parts {
            let changed_bytes = changed.bytes(part.region)?;
            let mut place = 0;
            while let Some(same) = first_difference(&part.bytes, changed_bytes, place) {
                let offset = u32::try_from(place + same)
                    .unwrap_or_else(|_| unreachable!("addresses fit u32"));
                let address = part.region.start() + offset;
                let page = Address::new(address)
                    .ok()
                    .and_then(writable_page_for)
                    .ok_or(ConfigurationError::NotWritable { address })?;
                replacements.push(self.replacement(changed, page)?);
                place = (page.end() - part.region.start()) as usize;
            }
        }
        order::sort(&mut replacements, changed);
        Ok(replacements)
    }

    /// Refuse a change of one of the [`FIXED_BYTES`], one of a key lock to a value
    /// that is neither off nor on, and one after which the radio resets itself.
    fn check_protected_bytes(&self, changed: &Self) -> Result<(), ConfigurationError> {
        let resets = Profile::ALL
            .into_iter()
            .map(last_menu_item)
            .filter(|item| matches!(changed.bytes(*item), Ok([0xFF, 0xFF])));
        let mut protected = FIXED_BYTES
            .into_iter()
            .chain(changed.unknown_key_locks())
            .chain(resets);
        let differs = protected.find(|place| {
            let (held, wanted) = (self.bytes(*place), changed.bytes(*place));
            held.is_ok() && wanted.is_ok() && held != wanted
        });
        differs.map_or(Ok(()), |place| {
            Err(ConfigurationError::NotWritable {
                address: place.start(),
            })
        })
    }

    /// [`Self::replacements`] and the pages that a change relies on, each page
    /// once. A programming session compares unchanged pages too before it writes.
    /// For a channel copy include the source and destination pages from
    /// [`crate::Channels::entry_pages`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::replacements`],
    /// [`ConfigurationError::NotRead`] for a missing guard and
    /// [`ConfigurationError::NotWritable`] for a guard that [`writable_page_for`]
    /// does not return.
    pub fn guarded_replacements(
        &self,
        changed: &Self,
        relied_on: impl IntoIterator<Item = Page>,
    ) -> Result<Vec<PageReplacement>, ConfigurationError> {
        let mut replacements: BTreeMap<Address, PageReplacement> = self
            .replacements(changed)?
            .into_iter()
            .map(|replacement| (replacement.page().address(), replacement))
            .collect();
        for page in relied_on {
            if writable_page_for(page.address()) != Some(page) {
                return Err(ConfigurationError::NotWritable {
                    address: page.address().as_u32(),
                });
            }
            if let Entry::Vacant(place) = replacements.entry(page.address()) {
                let _same = place.insert(self.replacement(changed, page)?);
            }
        }
        let mut replacements: Vec<PageReplacement> = replacements.into_values().collect();
        order::sort(&mut replacements, changed);
        Ok(replacements)
    }

    /// What turns `page` into that of `changed`.
    fn replacement(&self, changed: &Self, page: Page) -> Result<PageReplacement, NotRead> {
        let region = page.region();
        Ok(
            PageReplacement::new(page, self.bytes(region)?, changed.bytes(region)?)
                .unwrap_or_else(|_| unreachable!("a whole page that can be written")),
        )
    }

    /// The memory after `replacements` were written. It leaves out pages that
    /// were not read.
    pub(crate) fn with_pages(&self, replacements: &[PageReplacement]) -> Self {
        let mut after = self.clone();
        for written in replacements {
            if let Ok(page) = after.bytes_mut(written.page().region()) {
                page.copy_from_slice(written.replacement());
            }
        }
        after
    }

    /// Refuse a configuration of another radio. The firmware has to be the
    /// same if both were read from a radio.
    pub(crate) fn check_same(&self, other: &Self) -> Result<(), ConfigurationError> {
        self.check_same_radio(&other.identity, !self.from_file && !other.from_file)
    }

    fn check_same_radio(&self, other: &Identity, firmware: bool) -> Result<(), ConfigurationError> {
        let same = self.identity.model == other.model
            && self.identity.radio_type == other.radio_type
            && (!firmware || self.identity.firmware == other.firmware);
        if same {
            Ok(())
        } else {
            Err(ConfigurationError::IdentityMismatch {
                before: self.identity.clone(),
                after: other.clone(),
            })
        }
    }
}

impl fmt::Debug for Configuration {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Configuration")
            .field("identity", &self.identity)
            .field("regions", &self.regions().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// How far after `place` the first byte is that differs.
fn first_difference(before: &[u8], after: &[u8], place: usize) -> Option<usize> {
    let before = before.get(place..)?;
    let after = after.get(place..)?;
    before.iter().zip(after).position(|(old, new)| old != new)
}

/// Whether `parts` hold two different values.
fn holds_more_than_a_fill(parts: &[&[u8]]) -> bool {
    let mut bytes = parts.iter().copied().flatten();
    let first = bytes.next();
    bytes.any(|byte| Some(byte) != first)
}

/// Bytes that were asked for and not read from the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("bytes {}..{} were not all read", region.start(), region.end())]
pub struct NotRead {
    /// The bytes that were asked for.
    pub region: Region,
}

/// Why pages, a backup or a file make no [`Configuration`], why two of them
/// cannot be compared, or why a profile of one cannot be reset.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigurationError {
    /// The bytes given for a page do not fill it.
    #[error("page {page:?} was given {actual} bytes")]
    PageLength {
        /// The page.
        page: Page,
        /// How many bytes were given.
        actual: usize,
    },
    /// A page holds a byte that another one holds too.
    #[error("page {page:?} overlaps another page")]
    PageOverlap {
        /// The page given last.
        page: Page,
    },
    /// The backup does not say which radio it was read from.
    #[error("the backup does not say which radio it was read from")]
    NoIdentity,
    /// The header of a `.d750` file names no version or no type of a radio.
    #[error("the file does not say which radio it belongs to: {0}")]
    FileHeader(#[source] ValidationError),
    /// The two configurations, or the configuration and the file, belong to
    /// different radios, or were read with different firmware.
    #[error(
        "the configurations are of different radios or firmware versions: {before} and {after}"
    )]
    IdentityMismatch {
        /// The radio of the first.
        before: Identity,
        /// The radio of the other.
        after: Identity,
    },
    /// Bytes that are needed were not read.
    #[error(transparent)]
    NotRead(#[from] NotRead),
    /// A byte got a value that is never written. It lies outside the regions that
    /// can be written, or the radio would reset profiles or not work any more: a
    /// key lock that is neither off nor on, `0xFFFF` for the menu item that was
    /// selected last, another way to start, or another type of radio.
    #[error("byte {address} cannot be written")]
    NotWritable {
        /// Its address.
        address: u32,
    },
    /// A profile cannot be reset, because the defaults of this type of radio are
    /// not known.
    #[error(
        "the defaults of a radio of type {radio_type} are not known, only those of type {}",
        new_profile::RADIO_TYPE
    )]
    UnknownDefaults {
        /// The type of the radio.
        radio_type: RadioType,
    },
}
