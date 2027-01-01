//! The Wi-Fi networks that the radio knows (Menu 711).

use std::fmt;
use std::ops::Range;

use encoding_rs::SHIFT_JIS;

use super::{Configuration, NotRead};
use crate::protocol::mcp::regions::ACCESS_POINT_LIST;
use crate::types::Region;

/// The networks that the list has room for.
pub const ACCESS_POINT_LIST_ENTRIES: usize = 7;

const SSID: Range<usize> = 0..32;
const SECURITY: usize = 32;
const PASSWORD: Range<usize> = 33..97;
const AUTO_RECONNECT: usize = 97;
/// The bytes of a slot that have a known meaning.
const KNOWN_SIZE: usize = 98;
const UNKNOWN_SIZE: usize = 30;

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

/// A Wi-Fi network.
///
/// `Debug` does not show the password.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct AccessPoint {
    bytes: [u8; KNOWN_SIZE],
}

impl AccessPoint {
    /// Maximum password length in printable ASCII bytes.
    pub const MAX_PASSWORD_BYTES: usize = PASSWORD.end - PASSWORD.start;

    /// What an empty slot holds: security for WPA2 and WPA3, and Auto Reconnect.
    const EMPTY: Self = {
        let mut bytes = [0; KNOWN_SIZE];
        bytes[SECURITY] = AccessPointSecurity::WpaPskSae.to_stored();
        bytes[AUTO_RECONNECT] = 1;
        Self { bytes }
    };

    /// A network with this name, security and password. The radio connects to it
    /// by itself; [`Self::set_auto_reconnect`] changes that.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::set_ssid`] and [`Self::set_security`].
    pub fn new(
        ssid: &str,
        security: AccessPointSecurity,
        password: &str,
    ) -> Result<Self, AccessPointError> {
        let mut network = Self::EMPTY;
        network.set_ssid(ssid)?;
        network.set_security(security, password)?;
        Ok(network)
    }

    /// The name of the network.
    #[must_use]
    pub fn ssid(&self) -> String {
        shift_jis(self.field(SSID)).unwrap_or_default()
    }

    /// Change the name.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::InvalidSsid`] for an empty name, for one with a
    /// NUL in it, and for one that has no Shift-JIS form of at most 32 bytes.
    pub fn set_ssid(&mut self, ssid: &str) -> Result<(), AccessPointError> {
        let (stored, _, has_no_form) = SHIFT_JIS.encode(ssid);
        let fits = (1..=SSID.len()).contains(&stored.len());
        if has_no_form || !fits || stored.contains(&0) {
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

    /// The password.
    #[must_use]
    pub fn password(&self) -> &str {
        printable_ascii(self.field(PASSWORD)).unwrap_or_default()
    }

    /// Change how the network is secured, and its password. An open network has
    /// the password `""`.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::InvalidPassword`] for more than 64
    /// characters and for one that is not printable ASCII, and
    /// [`AccessPointError::InvalidWpa2Password`] when a network with WPA2 alone
    /// cannot have the password. The network then stays as it was.
    pub fn set_security(
        &mut self,
        security: AccessPointSecurity,
        password: &str,
    ) -> Result<(), AccessPointError> {
        let bytes = password.as_bytes();
        if bytes.len() > Self::MAX_PASSWORD_BYTES || !bytes.iter().copied().all(is_printable_ascii)
        {
            return Err(AccessPointError::InvalidPassword);
        }
        if security == AccessPointSecurity::Wpa2Psk && !is_wpa2_password(bytes) {
            return Err(AccessPointError::InvalidWpa2Password);
        }
        // Several stored values mean that there is none.
        if security != self.security() {
            self.bytes[SECURITY] = security.to_stored();
        }
        self.put(PASSWORD, bytes);
        Ok(())
    }

    /// Whether the radio connects to the network by itself (Auto Reconnect): when
    /// its wireless LAN is on, it has no connection and the network is in range.
    #[must_use]
    pub const fn auto_reconnect(&self) -> bool {
        self.bytes[AUTO_RECONNECT] == 1
    }

    /// Say whether the radio connects to the network by itself.
    pub const fn set_auto_reconnect(&mut self, on: bool) {
        self.bytes[AUTO_RECONNECT] = if on { 1 } else { 0 };
    }

    /// Whether the slot of these bytes has neither a name nor a password.
    fn is_empty(&self) -> bool {
        self.field(SSID).first() == Some(&0) && self.field(PASSWORD).first() == Some(&0)
    }

    /// Fail unless the stored name and the stored password are texts, and no shell
    /// can get the password.
    fn check(&self) -> Result<(), AccessPointError> {
        let ssid = self.field(SSID);
        if shift_jis(ssid).is_none_or(|name| name.is_empty()) {
            return Err(AccessPointError::InvalidSsid {
                bytes: ssid.to_vec(),
            });
        }
        if printable_ascii(self.field(PASSWORD)).is_none() {
            return Err(AccessPointError::InvalidPassword);
        }
        if self.can_run_commands() {
            return Err(AccessPointError::InvalidWpa2Password);
        }
        Ok(())
    }

    /// Whether the operation panel may run the password as a command: one of 64
    /// characters for WPA2 that is no key. It puts every other one in quotes.
    fn can_run_commands(&self) -> bool {
        let password = self.field(PASSWORD);
        self.security() == AccessPointSecurity::Wpa2Psk
            && !password.contains(&0)
            && !is_wpa2_password(password)
    }

    fn field(&self, range: Range<usize>) -> &[u8] {
        self.bytes
            .get(range)
            .unwrap_or_else(|| unreachable!("a slot holds each field"))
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

impl fmt::Debug for AccessPoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AccessPoint")
            .field("ssid", &self.ssid())
            .field("security", &self.security())
            .field("auto_reconnect", &self.auto_reconnect())
            .finish_non_exhaustive()
    }
}

/// The Wi-Fi networks that the radio knows (Menu 711). The default is an empty
/// list.
///
/// ```
/// use kenwood_tmd750::memory::{
///     AccessPoint, AccessPointList, AccessPointSecurity, Configuration,
/// };
///
/// fn add_the_car(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
///     let mut networks = AccessPointList::read(memory)?;
///     let car = AccessPoint::new("Car", AccessPointSecurity::Wpa2Psk, "a password")?;
///     let _slot = networks.upsert(car)?;
///     networks.store(memory)?;
///     Ok(())
/// }
/// ```
///
/// [`TmD750::change_memory_with`](crate::TmD750::change_memory_with) gives such
/// a function the memory of the radio when
/// [`MemoryPart::AccessPoints`](super::MemoryPart::AccessPoints) is asked for:
/// a standard backup does not hold the networks. The file that the radio saves
/// with Menu 800 does, with their passwords.
///
/// Turn WLAN off before you change the list
/// ([`TmD750::turn_wlan_off`](crate::TmD750::turn_wlan_off)). When it is on,
/// the operation panel may store the list as it was once more after it has
/// joined a network. Nobody tried that on a radio.
///
/// Slots are counted from 0. A slot is empty, holds a network, or cannot be
/// read.
///
/// # Stored format
///
/// Seven slots of 128 bytes from `0x51480` on:
///
/// | Offset | Bytes | Field |
/// |---|---|---|
/// | 0 | 32 | name (SSID) in Shift-JIS, filled with NUL |
/// | 32 | 1 | security: 0 WPA2, 1 WPA2 and WPA3, 2 WPA3, other values none |
/// | 33 | 64 | password in printable ASCII, filled with NUL |
/// | 97 | 1 | Auto Reconnect: 1 on, 0 off |
/// | 98 | 30 | unknown; it stays with the slot |
///
/// An empty slot has neither a name nor a password. The radio gives the network
/// the name in UTF-8.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct AccessPointList {
    slots: [Slot; ACCESS_POINT_LIST_ENTRIES],
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Slot {
    network: AccessPoint,
    unknown: [u8; UNKNOWN_SIZE],
}

impl Slot {
    /// The network, unless the slot is empty or cannot be read.
    fn network(&self) -> Option<&AccessPoint> {
        let network = &self.network;
        (!network.is_empty() && network.check().is_ok()).then_some(network)
    }
}

impl Default for AccessPointList {
    fn default() -> Self {
        let slot = Slot {
            network: AccessPoint::EMPTY,
            unknown: [0; UNKNOWN_SIZE],
        };
        Self {
            slots: std::array::from_fn(|_| slot.clone()),
        }
    }
}

impl AccessPointList {
    /// Where the list is in the memory.
    #[must_use]
    pub fn regions() -> Vec<Region> {
        vec![ACCESS_POINT_LIST]
    }

    /// Read the list. A slot that cannot be read is in [`Self::unreadable`].
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::NotRead`] when `memory` does not hold the list.
    pub fn read(memory: &Configuration) -> Result<Self, AccessPointError> {
        let (stored, _rest) = memory.bytes(ACCESS_POINT_LIST)?.as_chunks::<128>();
        let mut list = Self::default();
        for (slot, bytes) in list.slots.iter_mut().zip(stored) {
            let (known, unknown) = bytes.split_at(KNOWN_SIZE);
            slot.network.bytes.copy_from_slice(known);
            slot.unknown.copy_from_slice(unknown);
        }
        Ok(list)
    }

    /// How many networks there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.iter().count()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }

    /// The networks, each with its slot.
    pub fn iter(&self) -> impl Iterator<Item = (usize, &AccessPoint)> + Clone {
        let slots = self.slots.iter().enumerate();
        slots.filter_map(|(slot, stored)| Some((slot, stored.network()?)))
    }

    /// The network in `slot`. `None` if the slot is empty or cannot be read, and
    /// past the seventh.
    #[must_use]
    pub fn get(&self, slot: usize) -> Option<&AccessPoint> {
        self.slots.get(slot)?.network()
    }

    /// The slots whose name or password is no text, or that have a password of 64
    /// characters for WPA2 which is no key, each as an
    /// [`AccessPointError::Entry`]. [`Self::store`] keeps their bytes.
    pub fn unreadable(&self) -> impl Iterator<Item = AccessPointError> {
        let slots = self.slots.iter().enumerate();
        let written = slots.filter(|(_, stored)| !stored.network.is_empty());
        written.filter_map(|(slot, stored)| {
            let source = Box::new(stored.network.check().err()?);
            Some(AccessPointError::Entry { slot, source })
        })
    }

    /// Fail when the operation panel may run a password in `after` as a command,
    /// and the slot is another one in `before`. A memory without the list has no
    /// slots.
    pub(crate) fn check_new_passwords(
        before: &Configuration,
        after: &Configuration,
    ) -> Result<(), AccessPointError> {
        let (Ok(before), Ok(after)) = (Self::read(before), Self::read(after)) else {
            return Ok(());
        };
        let mut slots = after.slots.iter().zip(&before.slots);
        let refused = slots.position(|(new, old)| new != old && new.network.can_run_commands());
        refused.map_or(Ok(()), |slot| {
            let source = Box::new(AccessPointError::InvalidWpa2Password);
            Err(AccessPointError::Entry { slot, source })
        })
    }

    /// Put `network` into `slot`, in place of what is there.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::SlotOutOfRange`] past the seventh slot.
    pub fn set(&mut self, slot: usize, network: AccessPoint) -> Result<(), AccessPointError> {
        let stored = self.slots.get_mut(slot);
        stored
            .ok_or(AccessPointError::SlotOutOfRange { slot })?
            .network = network;
        Ok(())
    }

    /// Empty `slot`.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::SlotOutOfRange`] past the seventh slot.
    pub fn clear(&mut self, slot: usize) -> Result<(), AccessPointError> {
        self.set(slot, AccessPoint::EMPTY)
    }

    /// The slot of the network named `ssid`.
    #[must_use]
    pub fn find_ssid(&self, ssid: &str) -> Option<usize> {
        let mut networks = self.iter();
        networks.find_map(|(slot, network)| (network.ssid() == ssid).then_some(slot))
    }

    /// The first empty slot.
    #[must_use]
    pub fn first_empty(&self) -> Option<usize> {
        self.slots.iter().position(|slot| slot.network.is_empty())
    }

    /// Put `network` in place of the network with its name, or into the first
    /// empty slot, and return the slot it went into.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::Full`] when no network has the name of
    /// `network` and no slot is empty.
    pub fn upsert(&mut self, network: AccessPoint) -> Result<usize, AccessPointError> {
        let slot = self
            .find_ssid(&network.ssid())
            .or_else(|| self.first_empty())
            .ok_or(AccessPointError::Full)?;
        self.set(slot, network)?;
        Ok(slot)
    }

    /// Store the list. A slot that was not changed keeps its bytes.
    ///
    /// # Errors
    ///
    /// Returns [`AccessPointError::NotRead`] when `memory` does not hold the list;
    /// it then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), AccessPointError> {
        let (stored, _rest) = memory.bytes_mut(ACCESS_POINT_LIST)?.as_chunks_mut::<128>();
        for (stored, slot) in stored.iter_mut().zip(&self.slots) {
            let (known, unknown) = stored.split_at_mut(KNOWN_SIZE);
            known.copy_from_slice(&slot.network.bytes);
            unknown.copy_from_slice(&slot.unknown);
        }
        Ok(())
    }
}

impl fmt::Debug for AccessPointList {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_map().entries(self.iter()).finish()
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
    /// A name is empty, has a NUL in it, or has no Shift-JIS form of at most 32
    /// bytes.
    #[error("the name of a Wi-Fi network is not 1 to 32 bytes of Shift-JIS without a NUL")]
    InvalidSsid {
        /// The bytes of the name.
        bytes: Vec<u8>,
    },
    /// A password has more than 64 characters or one that is not printable
    /// ASCII. The error does not show it.
    #[error("the password of a Wi-Fi network is not up to 64 characters of printable ASCII")]
    InvalidPassword,
    /// A network with WPA2 alone has neither a password of 8 to 63 characters nor
    /// a key of 64 hexadecimal digits. The operation panel may run another text of
    /// 64 characters as a command.
    #[error(
        "a WPA2 network has a password of 8 to 63 characters or a key of 64 hexadecimal digits"
    )]
    InvalidWpa2Password,
    /// A slot cannot be read.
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

const fn is_printable_ascii(byte: u8) -> bool {
    byte >= b' ' && byte <= b'~'
}

/// Whether a network with WPA2 alone can have this password: a text, or a key
/// of hexadecimal digits.
fn is_wpa2_password(password: &[u8]) -> bool {
    match password.len() {
        0..8 => false,
        8..AccessPoint::MAX_PASSWORD_BYTES => true,
        _ => password.iter().all(u8::is_ascii_hexdigit),
    }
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
fn shift_jis(bytes: &[u8]) -> Option<String> {
    let (text, had_errors) = SHIFT_JIS.decode_without_bom_handling(before_padding(bytes)?);
    (!had_errors).then(|| text.into_owned())
}

/// The text of a field in printable ASCII, or `None` for other bytes.
fn printable_ascii(bytes: &[u8]) -> Option<&str> {
    let text = before_padding(bytes)?;
    let is_text = text.iter().copied().all(is_printable_ascii);
    std::str::from_utf8(text).ok().filter(|_| is_text)
}

#[cfg(test)]
mod tests {
    use super::super::configuration::fixture;
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn network(ssid: &str) -> Result<AccessPoint, AccessPointError> {
        AccessPoint::new(ssid, AccessPointSecurity::Wpa2Psk, "password")
    }

    /// A memory that holds `list`, with 0x37 in every byte without a known
    /// meaning.
    fn memory(list: &AccessPointList) -> Result<Configuration, Box<dyn std::error::Error>> {
        let mut memory = fixture::whole(0x37)?;
        let mut stored = AccessPointList::read(&memory)?;
        for (slot, wanted) in stored.slots.iter_mut().zip(&list.slots) {
            slot.network = wanted.network.clone();
        }
        stored.store(&mut memory)?;
        Ok(memory)
    }

    #[test]
    fn the_unknown_bytes_stay_with_their_slot() -> TestResult {
        let mut memory = memory(&AccessPointList::default())?;
        let empty = memory.clone();
        let mut list = AccessPointList::read(&memory)?;
        assert!(list.is_empty(), "{list:?}");
        list.set(3, network("Home")?)?;
        list.store(&mut memory)?;
        let bytes = memory.bytes(ACCESS_POINT_LIST)?;
        let slot = bytes.as_chunks::<128>().0.get(3).ok_or("slot 3")?;
        assert_eq!(slot.get(..5), Some(&b"Home\0"[..]), "the name");
        assert_eq!(slot.get(98..), Some(&[0x37; 30][..]), "the unknown bytes");
        list.clear(3)?;
        list.store(&mut memory)?;
        assert!(memory == empty, "an emptied slot is like one never used");
        Ok(())
    }

    #[test]
    fn a_slot_that_cannot_be_read_is_named_and_keeps_its_bytes() -> TestResult {
        let mut list = AccessPointList::default();
        list.set(0, network("Home")?)?;
        list.set(2, network("Car")?)?;
        let mut memory = memory(&list)?;
        let slots = memory.bytes_mut(ACCESS_POINT_LIST)?.as_chunks_mut::<128>();
        for (slot, offset, byte) in [(1, 0, 0xFF), (2, 40, 0x07), (4, 33, b'p')] {
            let stored = slots.0.get_mut(slot).ok_or("a slot")?;
            *stored.get_mut(offset).ok_or("a byte")? = byte;
        }
        let before = memory.clone();
        let mut list = AccessPointList::read(&memory)?;
        assert_eq!(list.len(), 1, "only Home can be read: {list:?}");
        let reasons: Vec<String> = list.unreadable().map(|error| error.to_string()).collect();
        let name = "the name of a Wi-Fi network is not 1 to 32 bytes of Shift-JIS without a NUL";
        let password =
            "the password of a Wi-Fi network is not up to 64 characters of printable ASCII";
        assert_eq!(
            reasons,
            [
                format!("access point slot 1: {name}"),
                format!("access point slot 2: {password}"),
                format!("access point slot 4: {name}"),
            ],
            "a name, a password, and a password without a name"
        );
        assert_eq!(list.get(2), None, "slot 2 has no network that can be read");
        assert_eq!(list.first_empty(), Some(3), "slot 1 is not empty");
        list.store(&mut memory)?;
        assert!(memory == before, "every byte stays");
        list.set(2, network("Boat")?)?;
        assert_eq!(list.unreadable().count(), 2, "slot 2 was replaced");
        Ok(())
    }

    #[test]
    fn a_wpa2_network_has_a_password_or_a_key() -> TestResult {
        let (key, text) = ("0aF9".repeat(16), "a b;".repeat(16));
        let wpa2 = |password| AccessPoint::new("Home", AccessPointSecurity::Wpa2Psk, password);
        let longest = text.get(..63).ok_or("63 characters")?;
        for password in ["a b;a b;", longest, &key] {
            assert_eq!(wpa2(password)?.password(), password);
        }
        for password in ["", "7 chars", &text] {
            let refused = wpa2(password).err();
            assert_eq!(refused, Some(AccessPointError::InvalidWpa2Password));
        }
        for security in [
            AccessPointSecurity::WpaPskSae,
            AccessPointSecurity::Sae,
            AccessPointSecurity::Open,
        ] {
            let mut network = AccessPoint::new("Home", security, &text)?;
            let before = network.clone();
            let refused = network.set_security(AccessPointSecurity::Wpa2Psk, &text);
            assert_eq!(refused, Err(AccessPointError::InvalidWpa2Password));
            assert_eq!(network, before, "it stays as it was");
            network.set_security(AccessPointSecurity::Wpa2Psk, &key)?;
            assert_eq!(network, wpa2(&key)?, "{security:?}");
        }
        Ok(())
    }

    /// The operation panel puts every other password in quotes.
    #[test]
    fn a_wpa2_password_that_fills_its_field_has_to_be_a_key() -> TestResult {
        let text = "a b;".repeat(16);
        let mut list = AccessPointList::default();
        for (slot, password) in [&"0aF9".repeat(16), &text].into_iter().enumerate() {
            let network = AccessPoint::new("Home", AccessPointSecurity::Sae, password)?;
            list.set(slot, network)?;
        }
        let before = memory(&list)?;
        let mut after = before.clone();
        let slots = after.bytes_mut(ACCESS_POINT_LIST)?.as_chunks_mut::<128>().0;
        for stored in slots.iter_mut().take(2) {
            *stored.get_mut(SECURITY).ok_or("a byte")? = 0;
        }
        let refused = AccessPointError::Entry {
            slot: 1,
            source: Box::new(AccessPointError::InvalidWpa2Password),
        };
        let list = AccessPointList::read(&after)?;
        assert_eq!(list.len(), 1, "the key can be read: {list:?}");
        assert!(list.unreadable().eq([refused.clone()]));
        let check = AccessPointList::check_new_passwords;
        assert_eq!(check(&before, &after), Err(refused.clone()));
        assert_eq!(check(&after, &after), Ok(()), "the radio has it already");

        // It is no text either, but a shell gets it all the same.
        let slots = after.bytes_mut(ACCESS_POINT_LIST)?.as_chunks_mut::<128>().0;
        let stored = slots.get_mut(1).ok_or("slot 1")?;
        *stored.get_mut(PASSWORD.end - 1).ok_or("a byte")? = 0xFF;
        assert_eq!(check(&before, &after), Err(refused));
        let slots = after.bytes_mut(ACCESS_POINT_LIST)?.as_chunks_mut::<128>().0;
        let stored = slots.get_mut(1).ok_or("slot 1")?;
        *stored.get_mut(PASSWORD.end - 1).ok_or("a byte")? = 0;
        assert_eq!(check(&before, &after), Ok(()), "63 characters");
        Ok(())
    }

    #[test]
    fn a_name_is_never_empty() -> TestResult {
        let empty = AccessPoint::new("", AccessPointSecurity::Open, "");
        assert!(
            matches!(empty, Err(AccessPointError::InvalidSsid { .. })),
            "{empty:?}"
        );
        let mut home = network("Home")?;
        let result = home.set_ssid("");
        assert!(result.is_err(), "{result:?}");
        assert_eq!(home, network("Home")?, "the name stays");
        Ok(())
    }

    #[test]
    fn upsert_replaces_the_network_with_the_same_ssid() -> TestResult {
        let mut list = AccessPointList::default();
        let first = network("Home")?;
        assert_eq!(
            list.upsert(first.clone())?,
            0,
            "the first network goes into slot 0"
        );
        assert_eq!(
            list.upsert(network("Car")?)?,
            1,
            "the second network goes into slot 1"
        );
        let mut replacement = AccessPoint::new("Car", AccessPointSecurity::Sae, "other")?;
        replacement.set_auto_reconnect(false);
        assert_eq!(
            list.upsert(replacement.clone())?,
            1,
            "the matching SSID is replaced in place"
        );
        assert_eq!(
            list.iter().collect::<Vec<_>>(),
            [(0, &first), (1, &replacement)],
            "the two networks"
        );
        Ok(())
    }

    #[test]
    fn upsert_reports_full_when_every_slot_is_occupied() -> TestResult {
        let mut list = AccessPointList::default();
        for slot in 0..ACCESS_POINT_LIST_ENTRIES {
            assert_eq!(list.first_empty(), Some(slot), "the first empty slot");
            assert_eq!(list.upsert(network(&format!("Net {slot}"))?)?, slot);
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
    fn find_ssid_returns_none_for_a_missing_name() -> TestResult {
        let mut list = AccessPointList::default();
        assert_eq!(list.find_ssid(""), None, "an empty slot has no name");
        list.set(2, network("Home")?)?;
        assert_eq!(list.find_ssid("Home"), Some(2), "Home is in slot 2");
        assert_eq!(list.find_ssid("Car"), None, "Car is not in the list");
        Ok(())
    }
}
