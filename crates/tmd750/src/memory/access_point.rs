//! The Wi-Fi networks that the radio knows (Menu 711), and its copies of the
//! address of the reflector list.
//!
//! A standard backup does not hold the networks. The file that the radio saves
//! with Menu 800 does, with their passwords.
//!
//! ```
//! use kenwood_tmd750::memory::{
//!     AccessPoint, AccessPointList, AccessPointSecurity, Configuration,
//! };
//!
//! fn add_the_car(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut networks = AccessPointList::read(memory)?;
//!     let car = AccessPoint::new("Car", AccessPointSecurity::Wpa2Psk, "a password", true)?;
//!     networks.set(6, car)?;
//!     networks.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! # Stored format of the networks
//!
//! Seven entries of 128 bytes from `0x51480` on:
//!
//! | Offset | Bytes | Field |
//! |---|---|---|
//! | 0 | 32 | name (SSID) in Shift-JIS, filled with NUL |
//! | 32 | 1 | security: 0 WPA2, 1 WPA2 and WPA3, 2 WPA3, other values none |
//! | 33 | 64 | password in printable ASCII, filled with NUL |
//! | 97 | 1 | 1 for a network that is enabled, 0 for one that is not |
//! | 98 | 30 | no known meaning, kept |
//!
//! The radio gives the network the name in UTF-8.
//!
//! # Stored format of the addresses
//!
//! Three texts of 96 bytes at `0x51A01`, `0x51B01` and `0x51C01`, in printable
//! ASCII and filled with NUL. With firmware 1.02 all three held the address of
//! the same `xlx_hostfile.txt`. The setting itself
//! ([`Setting::ReflectorHostsUrl`](crate::settings::Setting::ReflectorHostsUrl))
//! has a place of its own. They lie among the settings of PM Off, so that a
//! standard backup holds them.

use std::fmt;
use std::ops::Range;

use encoding_rs::SHIFT_JIS;

use super::{Configuration, NotRead};
use crate::protocol::mcp::regions::{ACCESS_POINT_LIST, REFLECTOR_HOSTS_URL_COPIES};
use crate::types::Region;

/// The networks that the list has room for.
pub const ACCESS_POINT_LIST_ENTRIES: usize = 7;

const ENTRY_SIZE: usize = 128;
const SSID: Range<usize> = 0..32;
const SECURITY: usize = 32;
const PASSWORD: Range<usize> = 33..97;
const ENABLED: usize = 97;

/// How a Wi-Fi network is secured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccessPointSecurity {
    /// WPA2-PSK.
    Wpa2Psk,
    /// WPA2-PSK or WPA3-SAE, whichever the network offers.
    WpaPskSae,
    /// WPA3-SAE.
    Sae,
    /// None.
    Open,
}

impl AccessPointSecurity {
    const fn from_stored(stored: u8) -> Self {
        match stored {
            0 => Self::Wpa2Psk,
            1 => Self::WpaPskSae,
            2 => Self::Sae,
            _ => Self::Open,
        }
    }

    const fn to_stored(self) -> u8 {
        match self {
            Self::Wpa2Psk => 0,
            Self::WpaPskSae => 1,
            Self::Sae => 2,
            Self::Open => 3,
        }
    }
}

/// A Wi-Fi network. The default is an empty entry of the list.
///
/// `Debug` does not show the password.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct AccessPoint {
    bytes: [u8; ENTRY_SIZE],
}

impl AccessPoint {
    /// Maximum password length in printable ASCII bytes.
    pub const MAX_PASSWORD_BYTES: usize = PASSWORD.end - PASSWORD.start;

    /// A network with this name, security and password, enabled or not.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::InvalidSsid`] and
    /// [`AccessPointError::InvalidPassword`] as [`Self::set_ssid`] and
    /// [`Self::set_password`] do.
    pub fn new(
        ssid: &str,
        security: AccessPointSecurity,
        password: &str,
        enabled: bool,
    ) -> Result<Self, AccessPointError> {
        let mut entry = Self {
            bytes: [0xFF; ENTRY_SIZE],
        };
        entry.set_ssid(ssid)?;
        entry.set_security(security);
        entry.set_password(password)?;
        entry.set_enabled(enabled);
        Ok(entry)
    }

    /// The network in a stored entry.
    fn from_stored(bytes: [u8; ENTRY_SIZE]) -> Result<Self, AccessPointError> {
        let entry = Self { bytes };
        let ssid = entry.field(SSID);
        if padded_shift_jis(ssid).is_none() {
            return Err(AccessPointError::InvalidSsid {
                bytes: ssid.to_vec(),
            });
        }
        if padded_printable_ascii(entry.field(PASSWORD)).is_none() {
            return Err(AccessPointError::InvalidPassword);
        }
        Ok(entry)
    }

    /// The name of the network.
    #[must_use]
    pub fn ssid(&self) -> String {
        padded_shift_jis(self.field(SSID)).unwrap_or_default()
    }

    /// Change the name.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::InvalidSsid`] for a name with a NUL in it
    /// and for one that has no Shift-JIS form of at most 32 bytes.
    pub fn set_ssid(&mut self, ssid: &str) -> Result<(), AccessPointError> {
        let (stored, _, has_no_form) = SHIFT_JIS.encode(ssid);
        if has_no_form || stored.len() > SSID.len() || stored.contains(&0) {
            return Err(AccessPointError::InvalidSsid {
                bytes: ssid.as_bytes().to_vec(),
            });
        }
        self.put(SSID, &stored);
        Ok(())
    }

    /// How the network is secured.
    #[must_use]
    pub const fn security(&self) -> AccessPointSecurity {
        AccessPointSecurity::from_stored(self.bytes[SECURITY])
    }

    /// Change how the network is secured.
    pub const fn set_security(&mut self, security: AccessPointSecurity) {
        self.bytes[SECURITY] = security.to_stored();
    }

    /// The password.
    #[must_use]
    pub fn password(&self) -> &str {
        padded_printable_ascii(self.field(PASSWORD)).unwrap_or_default()
    }

    /// Change the password.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::InvalidPassword`] for more than 64
    /// characters and for one that is not printable ASCII.
    pub fn set_password(&mut self, password: &str) -> Result<(), AccessPointError> {
        let bytes = password.as_bytes();
        if bytes.len() > Self::MAX_PASSWORD_BYTES || !bytes.iter().copied().all(is_printable_ascii)
        {
            return Err(AccessPointError::InvalidPassword);
        }
        self.put(PASSWORD, bytes);
        Ok(())
    }

    /// Whether the radio may connect to the network.
    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.bytes[ENABLED] == 1
    }

    /// Say whether the radio may connect to the network.
    pub const fn set_enabled(&mut self, enabled: bool) {
        self.bytes[ENABLED] = if enabled { 1 } else { 0 };
    }

    /// Whether the entry has neither a name nor a password.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.field(SSID).first() == Some(&0) && self.field(PASSWORD).first() == Some(&0)
    }

    fn field(&self, range: Range<usize>) -> &[u8] {
        self.bytes
            .get(range)
            .unwrap_or_else(|| unreachable!("an entry holds each field"))
    }

    /// Put `value` into a field and fill the rest of it with NUL.
    fn put(&mut self, range: Range<usize>, value: &[u8]) {
        let value = value.iter().copied().chain(std::iter::repeat(0));
        for (stored, byte) in self
            .bytes
            .iter_mut()
            .skip(range.start)
            .zip(value)
            .take(range.len())
        {
            *stored = byte;
        }
    }
}

impl Default for AccessPoint {
    fn default() -> Self {
        let mut entry = Self {
            bytes: [0; ENTRY_SIZE],
        };
        entry.set_security(AccessPointSecurity::WpaPskSae);
        entry.set_enabled(true);
        entry
    }
}

impl fmt::Debug for AccessPoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AccessPoint")
            .field("ssid", &self.ssid())
            .field("security", &self.security())
            .field("enabled", &self.is_enabled())
            .finish_non_exhaustive()
    }
}

/// The Wi-Fi networks that the radio knows (Menu 711). The default is a list of
/// empty entries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct AccessPointList {
    entries: [AccessPoint; ACCESS_POINT_LIST_ENTRIES],
}

impl AccessPointList {
    /// Where the list is in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        vec![ACCESS_POINT_LIST]
    }

    /// Read the list.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::NotRead`] when the list was not read, and
    /// [`AccessPointError::Entry`] for a name or a password that is no text.
    pub fn read(memory: &Configuration) -> Result<Self, AccessPointError> {
        let (stored, _rest) = memory.bytes(ACCESS_POINT_LIST)?.as_chunks();
        let mut list = Self::default();
        for (slot, (entry, bytes)) in list.entries.iter_mut().zip(stored).enumerate() {
            *entry =
                AccessPoint::from_stored(*bytes).map_err(|source| AccessPointError::Entry {
                    slot,
                    source: Box::new(source),
                })?;
        }
        Ok(list)
    }

    /// The network in `slot`, counted from 0; an entry without a name
    /// [is empty](AccessPoint::is_empty). `None` past the seventh.
    #[must_use]
    pub fn get(&self, slot: usize) -> Option<&AccessPoint> {
        self.entries.get(slot)
    }

    /// The seven entries, empty ones too, each with its slot.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (usize, &AccessPoint)> {
        self.entries.iter().enumerate()
    }

    /// Put `network` into `slot`, in place of the one that is there.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::SlotOutOfRange`] past the seventh slot.
    pub fn set(&mut self, slot: usize, network: AccessPoint) -> Result<(), AccessPointError> {
        *self
            .entries
            .get_mut(slot)
            .ok_or(AccessPointError::SlotOutOfRange { slot })? = network;
        Ok(())
    }

    /// Empty `slot`, keeping the 30 bytes after the known fields.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::SlotOutOfRange`] past the seventh slot.
    pub fn clear(&mut self, slot: usize) -> Result<(), AccessPointError> {
        let entry = self
            .entries
            .get_mut(slot)
            .ok_or(AccessPointError::SlotOutOfRange { slot })?;
        entry.set_ssid("")?;
        entry.set_password("")?;
        entry.set_security(AccessPointSecurity::WpaPskSae);
        entry.set_enabled(true);
        Ok(())
    }

    /// The slot of the network named `ssid`, counted from 0. An empty entry
    /// has the name `""`.
    #[must_use]
    pub fn find_ssid(&self, ssid: &str) -> Option<usize> {
        self.entries.iter().position(|entry| entry.ssid() == ssid)
    }

    /// The first slot without a network, counted from 0.
    #[must_use]
    pub fn first_empty(&self) -> Option<usize> {
        self.entries.iter().position(AccessPoint::is_empty)
    }

    /// Put `network` in place of the network with its name, or into the first
    /// empty slot, and return the slot it went into.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::Full`] when every slot holds a network and
    /// none has the name of `network`.
    pub fn upsert(&mut self, network: AccessPoint) -> Result<usize, AccessPointError> {
        let slot = self
            .find_ssid(&network.ssid())
            .or_else(|| self.first_empty())
            .ok_or(AccessPointError::Full)?;
        self.set(slot, network)?;
        Ok(slot)
    }

    /// Store the list.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::NotRead`] when the list was not read;
    /// `memory` then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), AccessPointError> {
        let (stored, _rest) = memory.bytes_mut(ACCESS_POINT_LIST)?.as_chunks_mut();
        for (stored, entry) in stored.iter_mut().zip(&self.entries) {
            *stored = entry.bytes;
        }
        Ok(())
    }
}

/// The copies that the radio keeps of the address of the reflector list.
pub const REFLECTOR_HOSTS_URL_COPY_COUNT: usize = 3;

const URL_SIZE: usize = 96;
/// Where each copy begins in [`REFLECTOR_HOSTS_URL_COPIES`].
const URL_OFFSETS: [usize; REFLECTOR_HOSTS_URL_COPY_COUNT] = [0x001, 0x101, 0x201];

/// The copies that the radio keeps of the address of the reflector list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ReflectorHostsUrlCopies {
    urls: [String; REFLECTOR_HOSTS_URL_COPY_COUNT],
}

impl ReflectorHostsUrlCopies {
    /// Where the copies are in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        vec![REFLECTOR_HOSTS_URL_COPIES]
    }

    /// Read the copies.
    ///
    /// # Errors
    ///
    /// Returns [`ReflectorHostsUrlError::NotRead`] when they were not read,
    /// and [`ReflectorHostsUrlError::InvalidUrl`] for one that is not
    /// printable ASCII, filled with NUL.
    pub fn read(memory: &Configuration) -> Result<Self, ReflectorHostsUrlError> {
        let stored = memory.bytes(REFLECTOR_HOSTS_URL_COPIES)?;
        let mut copies = Self::default();
        for (url, offset) in copies.urls.iter_mut().zip(URL_OFFSETS) {
            let bytes = stored
                .get(offset..offset + URL_SIZE)
                .unwrap_or_else(|| unreachable!("the region holds each copy"));
            padded_printable_ascii(bytes)
                .ok_or_else(|| ReflectorHostsUrlError::InvalidUrl {
                    bytes: bytes.to_vec(),
                })?
                .clone_into(url);
        }
        Ok(copies)
    }

    /// The copies, in the order of their addresses.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &str> {
        self.urls.iter().map(String::as_str)
    }

    /// Change the copy at `index`, counted from 0.
    ///
    /// # Errors
    ///
    /// Returns [`ReflectorHostsUrlError::InvalidUrl`] for more than 96
    /// characters and for one that is not printable ASCII, and
    /// [`ReflectorHostsUrlError::IndexOutOfRange`] past the third copy.
    pub fn set(&mut self, index: usize, url: &str) -> Result<(), ReflectorHostsUrlError> {
        if url.len() > URL_SIZE || !url.bytes().all(is_printable_ascii) {
            return Err(ReflectorHostsUrlError::InvalidUrl {
                bytes: url.as_bytes().to_vec(),
            });
        }
        let copy = self
            .urls
            .get_mut(index)
            .ok_or(ReflectorHostsUrlError::IndexOutOfRange { index })?;
        url.clone_into(copy);
        Ok(())
    }

    /// Store the copies. The bytes between them stay as they are.
    ///
    /// # Errors
    ///
    /// Returns [`ReflectorHostsUrlError::NotRead`] when they were not read;
    /// `memory` then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), ReflectorHostsUrlError> {
        let stored = memory.bytes_mut(REFLECTOR_HOSTS_URL_COPIES)?;
        for (url, offset) in self.urls.iter().zip(URL_OFFSETS) {
            let bytes = url.bytes().chain(std::iter::repeat(0));
            for (stored, byte) in stored.iter_mut().skip(offset).zip(bytes).take(URL_SIZE) {
                *stored = byte;
            }
        }
        Ok(())
    }
}

crate::error::debug_is_message!(AccessPointError);

/// Why the Wi-Fi networks cannot be read or changed. Neither `Display` nor
/// `Debug` shows the network name or password.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AccessPointError {
    /// The networks were not read from the radio.
    #[error("the Wi-Fi networks were not read: {0}")]
    NotRead(#[from] NotRead),
    /// A name has a NUL in it, or no Shift-JIS form of at most 32 bytes.
    #[error("a Wi-Fi network name must fit in 32 bytes of Shift-JIS without embedded NULs")]
    InvalidSsid {
        /// The bytes of the name.
        bytes: Vec<u8>,
    },
    /// A password has more than 64 characters or one that is not printable
    /// ASCII. The error does not show it.
    #[error("the password of a Wi-Fi network is not up to 64 characters of printable ASCII")]
    InvalidPassword,
    /// A stored entry cannot be read.
    #[error("access point slot {slot}: {source}")]
    Entry {
        /// The slot, counted from 0.
        slot: usize,
        /// What is wrong with it.
        #[source]
        source: Box<Self>,
    },
    /// The list has only [`ACCESS_POINT_LIST_ENTRIES`] slots.
    #[error("there is no access point slot {slot}; the last one is 6")]
    SlotOutOfRange {
        /// The slot that was asked for.
        slot: usize,
    },
    /// Every slot holds a network.
    #[error("the access point list is full; clear a slot in Menu 711")]
    Full,
}

/// Why the copies of the address of the reflector list cannot be read or
/// changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ReflectorHostsUrlError {
    /// The copies were not read from the radio.
    #[error("the addresses of the reflector list were not read: {0}")]
    NotRead(#[from] NotRead),
    /// An address has more than 96 characters or one that is not printable
    /// ASCII.
    #[error(
        "the address of a reflector list is not up to 96 characters of printable ASCII: {bytes:02X?}"
    )]
    InvalidUrl {
        /// The bytes of the address.
        bytes: Vec<u8>,
    },
    /// There are only [`REFLECTOR_HOSTS_URL_COPY_COUNT`] copies.
    #[error("there is no copy {index} of the address; the last one is 2")]
    IndexOutOfRange {
        /// The copy that was asked for.
        index: usize,
    },
}

const fn is_printable_ascii(byte: u8) -> bool {
    byte >= b' ' && byte <= b'~'
}

/// The bytes before the first NUL, unless something else follows it.
fn before_padding(bytes: &[u8]) -> Option<&[u8]> {
    let length = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    let (text, padding) = bytes.split_at(length);
    padding.iter().all(|&byte| byte == 0).then_some(text)
}

/// The text of a field in Shift-JIS, or `None` for other bytes.
fn padded_shift_jis(bytes: &[u8]) -> Option<String> {
    let (text, had_errors) = SHIFT_JIS.decode_without_bom_handling(before_padding(bytes)?);
    (!had_errors).then(|| text.into_owned())
}

/// The text of a field in printable ASCII, or `None` for other bytes.
fn padded_printable_ascii(bytes: &[u8]) -> Option<&str> {
    let text = before_padding(bytes)?;
    let is_text = text.iter().copied().all(is_printable_ascii);
    std::str::from_utf8(text).ok().filter(|_| is_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn network(ssid: &str) -> Result<AccessPoint, AccessPointError> {
        AccessPoint::new(ssid, AccessPointSecurity::Wpa2Psk, "password", true)
    }

    #[test]
    fn clearing_keeps_the_unknown_bytes_of_the_slot() -> TestResult {
        let mut list = AccessPointList::default();
        let mut original = network("Home")?;
        original.bytes[ENTRY_SIZE - 1] = 0x37;
        list.set(0, original.clone())?;
        list.clear(0)?;
        let cleared = list.get(0).ok_or("slot 0")?;
        assert!(cleared.is_empty(), "both texts are empty");
        assert_eq!(
            cleared.bytes.get(98..),
            original.bytes.get(98..),
            "reserved bytes"
        );
        assert_eq!(
            cleared.security(),
            AccessPointSecurity::WpaPskSae,
            "empty slot security"
        );
        assert!(cleared.is_enabled(), "empty slots start enabled");
        Ok(())
    }

    #[test]
    fn upsert_replaces_the_network_with_the_same_ssid() -> TestResult {
        let mut list = AccessPointList::default();
        let first = network("Home")?;
        let second = network("Car")?;
        assert_eq!(
            list.upsert(first.clone())?,
            0,
            "the first network goes into slot 0"
        );
        assert_eq!(
            list.upsert(second)?,
            1,
            "the second network goes into slot 1"
        );
        let replacement = AccessPoint::new("Car", AccessPointSecurity::Sae, "other", false)?;
        assert_eq!(
            list.upsert(replacement.clone())?,
            1,
            "the matching SSID is replaced in place"
        );
        assert_eq!(
            list.get(1),
            Some(&replacement),
            "slot 1 holds the replacement"
        );
        assert_eq!(list.get(0), Some(&first), "slot 0 is unchanged");
        Ok(())
    }

    #[test]
    fn upsert_uses_the_first_empty_slot() -> TestResult {
        let mut list = AccessPointList::default();
        let first = network("Home")?;
        list.set(0, first)?;
        let added = network("Car")?;
        assert_eq!(list.upsert(added.clone())?, 1, "the first empty slot is 1");
        assert_eq!(list.get(1), Some(&added), "slot 1 holds the added network");
        Ok(())
    }

    #[test]
    fn upsert_reports_full_when_every_slot_is_occupied() -> TestResult {
        let mut list = AccessPointList::default();
        for slot in 0..ACCESS_POINT_LIST_ENTRIES {
            list.set(slot, network(&format!("Net {slot}"))?)?;
        }
        assert_eq!(list.first_empty(), None, "no slot is empty");
        let result = list.upsert(network("Extra")?);
        assert!(
            matches!(&result, Err(AccessPointError::Full)),
            "a full list returns Full: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn empty_list_has_no_network_and_inserts_at_zero() -> TestResult {
        let mut list = AccessPointList::default();
        assert_eq!(
            list.find_ssid("Home"),
            None,
            "an empty list has no named network"
        );
        assert_eq!(
            list.first_empty(),
            Some(0),
            "slot 0 is the first empty slot"
        );
        let added = network("Home")?;
        assert_eq!(
            list.upsert(added.clone())?,
            0,
            "the first network goes into slot 0"
        );
        assert_eq!(list.get(0), Some(&added), "slot 0 holds the added network");
        Ok(())
    }

    #[test]
    fn find_ssid_returns_none_for_a_missing_name() -> TestResult {
        let mut list = AccessPointList::default();
        list.set(2, network("Home")?)?;
        assert_eq!(list.find_ssid("Home"), Some(2), "Home is in slot 2");
        assert_eq!(list.find_ssid("Car"), None, "Car is not in the list");
        Ok(())
    }
}
