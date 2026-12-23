//! The addresses of stations and the digipeaters in a path.

use alloc::string::{String, ToString};
use core::fmt;

use crate::error::Ax25Error;

/// A callsign without SSID: one to six characters, each an uppercase letter or
/// a digit (AX.25 v2.2 §3.12).
///
/// ```
/// use ax25_codec::Callsign;
///
/// assert_eq!(Callsign::new("W1AW")?, "W1AW");
/// assert_eq!(Callsign::new_case_insensitive("w1aw")?, "W1AW");
/// assert!(Callsign::new("w1aw").is_err());
/// # Ok::<(), ax25_codec::Ax25Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[doc(alias = "call-sign")]
#[doc(alias = "operator")]
pub struct Callsign(String);

impl Callsign {
    /// The most characters that a callsign has.
    pub const MAX_LEN: usize = 6;

    /// Read a callsign. [`Self::new_case_insensitive`] also takes lowercase
    /// letters.
    ///
    /// # Errors
    ///
    /// Returns [`Ax25Error::InvalidCallsign`] if the text is empty, has more
    /// than six bytes, or has another character than `A` to `Z` and `0` to `9`.
    pub fn new(s: &str) -> Result<Self, Ax25Error> {
        Self::validate(s)?;
        Ok(Self(s.to_string()))
    }

    fn validate(s: &str) -> Result<(), Ax25Error> {
        if s.is_empty() {
            return Err(Ax25Error::InvalidCallsign("must not be empty".to_string()));
        }
        if s.len() > Self::MAX_LEN {
            return Err(Ax25Error::InvalidCallsign(
                "length exceeds 6 characters".to_string(),
            ));
        }
        for &b in s.as_bytes() {
            let valid = b.is_ascii_uppercase() || b.is_ascii_digit();
            if !valid {
                return Err(Ax25Error::InvalidCallsign(
                    "must be uppercase A-Z or digit 0-9".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Read a callsign after its lowercase letters are made uppercase.
    ///
    /// # Errors
    ///
    /// As [`Self::new`].
    pub fn new_case_insensitive(s: &str) -> Result<Self, Ax25Error> {
        Self::try_from(s.to_ascii_uppercase())
    }

    /// Return the callsign as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Return the callsign as ASCII bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }

    /// Return the number of characters, 1 to [`Self::MAX_LEN`].
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Return `false`: a callsign has at least one character.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        false
    }
}

impl fmt::Display for Callsign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl core::str::FromStr for Callsign {
    type Err = Ax25Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl TryFrom<&str> for Callsign {
    type Error = Ax25Error;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<String> for Callsign {
    type Error = Ax25Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::validate(&value)?;
        Ok(Self(value))
    }
}

impl From<Callsign> for String {
    fn from(c: Callsign) -> Self {
        c.0
    }
}

impl From<&Callsign> for String {
    fn from(c: &Callsign) -> Self {
        c.0.clone()
    }
}

impl AsRef<str> for Callsign {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl PartialEq<str> for Callsign {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for Callsign {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<String> for Callsign {
    fn eq(&self, other: &String) -> bool {
        self.0 == *other
    }
}

impl PartialEq<Callsign> for str {
    fn eq(&self, other: &Callsign) -> bool {
        self == other.0
    }
}

impl PartialEq<Callsign> for &str {
    fn eq(&self, other: &Callsign) -> bool {
        *self == other.0
    }
}

impl PartialEq<Callsign> for String {
    fn eq(&self, other: &Callsign) -> bool {
        *self == other.0
    }
}

/// A secondary station identifier (SSID), 0 to 15. It tells the stations of one
/// callsign apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[doc(alias = "SSID")]
#[doc(alias = "callsign-ssid")]
pub struct Ssid(u8);

impl Ssid {
    /// SSID 0. An [`Ax25Address`] with it is written without a suffix.
    pub const ZERO: Self = Self(0);

    /// The highest SSID.
    pub const MAX: u8 = 15;

    /// Make an SSID.
    ///
    /// # Errors
    ///
    /// Returns [`Ax25Error::InvalidSsid`] if `n` is above 15.
    pub const fn new(n: u8) -> Result<Self, Ax25Error> {
        if n <= Self::MAX {
            Ok(Self(n))
        } else {
            Err(Ax25Error::InvalidSsid(n))
        }
    }

    /// Return the number.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// Return this SSID minus one, and 0 for 0.
    ///
    /// A digipeater counts the hops that are left to a packet in the SSID of an
    /// alias such as `WIDE2-2`.
    #[must_use]
    pub const fn saturating_decrement(self) -> Self {
        Self(self.0.saturating_sub(1))
    }
}

impl fmt::Display for Ssid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl TryFrom<u8> for Ssid {
    type Error = Ax25Error;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<Ssid> for u8 {
    fn from(value: Ssid) -> Self {
        value.get()
    }
}

impl PartialEq<u8> for Ssid {
    fn eq(&self, other: &u8) -> bool {
        self.0 == *other
    }
}

impl PartialEq<Ssid> for u8 {
    fn eq(&self, other: &Ssid) -> bool {
        *self == other.0
    }
}

impl PartialOrd<u8> for Ssid {
    fn partial_cmp(&self, other: &u8) -> Option<core::cmp::Ordering> {
        self.0.partial_cmp(other)
    }
}

/// The address of a station: its callsign and SSID.
///
/// Its text is `W1AW` for SSID 0 and `N0CALL-7` for SSID 7. [`str::parse`]
/// reads no other form.
///
/// ```
/// use ax25_codec::Ax25Address;
///
/// let station: Ax25Address = "N0CALL-7".parse()?;
/// assert_eq!(station, Ax25Address::new("n0call", 7)?);
/// assert_eq!(Ax25Address::new("W1AW", 0)?.to_string(), "W1AW");
/// # Ok::<(), ax25_codec::Ax25Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Ax25Address {
    /// The callsign.
    pub callsign: Callsign,
    /// The SSID.
    pub ssid: Ssid,
}

impl Ax25Address {
    /// Make an address from a callsign, in uppercase or lowercase letters, and
    /// an SSID.
    ///
    /// # Errors
    ///
    /// Returns the error of [`Callsign::new_case_insensitive`] or
    /// [`Ssid::new`].
    pub fn new(callsign: &str, ssid: u8) -> Result<Self, Ax25Error> {
        Ok(Self {
            callsign: Callsign::new_case_insensitive(callsign)?,
            ssid: Ssid::new(ssid)?,
        })
    }
}

impl fmt::Display for Ax25Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ssid.get() == 0 {
            write!(f, "{}", self.callsign)
        } else {
            write!(f, "{}-{}", self.callsign, self.ssid)
        }
    }
}

/// Reads an address as [`Display`](fmt::Display) writes it: a callsign in
/// uppercase letters, and `-1` to `-15` for every SSID but 0.
///
/// # Errors
///
/// Returns [`Ax25Error::InvalidCallsign`] for the callsign,
/// [`Ax25Error::InvalidSsid`] for `-16` to `-255`, and
/// [`Ax25Error::InvalidAddress`] for every other wrong suffix, such as `-0`,
/// `-07` or `-A`.
impl core::str::FromStr for Ax25Address {
    type Err = Ax25Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let Some((callsign, suffix)) = value.split_once('-') else {
            return Ok(Self {
                callsign: Callsign::new(value)?,
                ssid: Ssid::ZERO,
            });
        };
        if suffix.is_empty() {
            return Err(Ax25Error::InvalidAddress(
                "SSID suffix must not be empty".to_string(),
            ));
        }
        if suffix.starts_with('0') {
            return Err(Ax25Error::InvalidAddress(
                "SSID zero must be omitted and nonzero SSIDs must not be zero-padded".to_string(),
            ));
        }
        if !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(Ax25Error::InvalidAddress(
                "SSID suffix must contain only decimal digits".to_string(),
            ));
        }
        let ssid = suffix.parse::<u8>().map_err(|_| {
            Ax25Error::InvalidAddress("SSID suffix must be in the range 1-15".to_string())
        })?;
        Ok(Self {
            callsign: Callsign::new(callsign)?,
            ssid: Ssid::new(ssid)?,
        })
    }
}

/// A digipeater in the path of a packet: its address, and whether it has
/// repeated the packet.
///
/// Its text is `WIDE1-1` before and `WIDE1-1*` after that.
///
/// ```
/// use ax25_codec::RouteEntry;
///
/// let entry = RouteEntry::new("WIDE1", 1)?;
/// assert_eq!(entry.to_string(), "WIDE1-1");
/// assert_eq!(entry.marked_used(), "WIDE1-1*".parse()?);
/// # Ok::<(), ax25_codec::Ax25Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RouteEntry {
    /// The address of the digipeater, or an alias such as `WIDE1-1`.
    pub address: Ax25Address,
    /// Whether the digipeater has repeated the packet: the H bit of the
    /// address, which the digipeater sets when it sends the packet again.
    pub has_repeated: bool,
}

impl RouteEntry {
    /// Make the entry of a digipeater that has not repeated the packet yet.
    ///
    /// # Errors
    ///
    /// As [`Ax25Address::new`].
    pub fn new(callsign: &str, ssid: u8) -> Result<Self, Ax25Error> {
        Ok(Self {
            address: Ax25Address::new(callsign, ssid)?,
            has_repeated: false,
        })
    }

    /// Return this entry as that of a digipeater that has repeated the packet.
    #[must_use]
    pub const fn marked_used(mut self) -> Self {
        self.has_repeated = true;
        self
    }
}

/// Makes the entry of a digipeater that has not repeated the packet yet.
impl From<Ax25Address> for RouteEntry {
    fn from(address: Ax25Address) -> Self {
        Self {
            address,
            has_repeated: false,
        }
    }
}

impl fmt::Display for RouteEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.address)?;
        if self.has_repeated {
            f.write_str("*")?;
        }
        Ok(())
    }
}

/// Reads the text of an [`Ax25Address`], with an asterisk behind it if the
/// digipeater has repeated the packet.
///
/// # Errors
///
/// As [`Ax25Address`].
impl core::str::FromStr for RouteEntry {
    type Err = Ax25Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (address, has_repeated) = value
            .strip_suffix('*')
            .map_or((value, false), |address| (address, true));
        Ok(Self {
            address: address.parse()?,
            has_repeated,
        })
    }
}

#[cfg(test)]
mod tests {
    use alloc::boxed::Box;

    use super::*;

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    #[test]
    fn callsign_accepts_uppercase_and_digits() {
        assert!(Callsign::new("N0CALL").is_ok());
        assert!(Callsign::new("W1AW").is_ok());
        assert!(
            Callsign::new("2E0ABC").is_ok(),
            "a callsign can begin with a digit"
        );
        assert!(Callsign::new("K").is_ok()); // shortest
    }

    #[test]
    fn callsign_rejects_lowercase() {
        let r = Callsign::new("n0call");
        assert!(
            matches!(r, Err(Ax25Error::InvalidCallsign(_))),
            "expected InvalidCallsign, got {r:?}"
        );
    }

    #[test]
    fn callsign_rejects_empty() {
        let r = Callsign::new("");
        assert!(
            matches!(r, Err(Ax25Error::InvalidCallsign(_))),
            "expected InvalidCallsign, got {r:?}"
        );
    }

    #[test]
    fn callsign_rejects_too_long() {
        let r = Callsign::new("TOOLONG");
        assert!(
            matches!(r, Err(Ax25Error::InvalidCallsign(_))),
            "expected InvalidCallsign, got {r:?}"
        );
    }

    #[test]
    fn callsign_rejects_punctuation() {
        let r = Callsign::new("N0-CAL");
        assert!(
            matches!(r, Err(Ax25Error::InvalidCallsign(_))),
            "expected InvalidCallsign, got {r:?}"
        );
    }

    #[test]
    fn callsign_case_insensitive_ctor() -> TestResult {
        let a = Callsign::new_case_insensitive("n0call")?;
        let b = Callsign::new("N0CALL")?;
        assert_eq!(a, b);
        Ok(())
    }

    #[test]
    fn owned_callsign_conversion_preserves_the_allocation() -> TestResult {
        let input = String::from("N0CALL");
        let allocation = input.as_ptr();
        let callsign = Callsign::try_from(input)?;
        assert_eq!(callsign.as_str(), "N0CALL");
        assert_eq!(callsign.as_str().as_ptr(), allocation);
        let recovered = String::from(callsign);
        assert_eq!(recovered.as_ptr(), allocation);
        Ok(())
    }

    #[test]
    fn ssid_conversions_preserve_values_and_reject_out_of_range() -> TestResult {
        for value in 0..=u8::MAX {
            let converted = Ssid::try_from(value);
            assert_eq!(converted, Ssid::new(value), "SSID {value}");
            if value <= Ssid::MAX {
                assert_eq!(u8::from(converted?), value);
            }
        }
        Ok(())
    }

    #[test]
    fn ssid_valid_range() -> TestResult {
        assert_eq!(Ssid::new(0)?.get(), 0);
        assert_eq!(Ssid::new(15)?.get(), 15);
        Ok(())
    }

    #[test]
    fn ssid_rejects_too_large() {
        let r = Ssid::new(16);
        assert!(
            matches!(r, Err(Ax25Error::InvalidSsid(16))),
            "expected InvalidSsid(16), got {r:?}"
        );
    }

    #[test]
    fn ssid_saturating_decrement_preserves_the_valid_range() -> TestResult {
        assert_eq!(Ssid::ZERO.saturating_decrement(), Ssid::ZERO);
        assert_eq!(Ssid::new(1)?.saturating_decrement(), Ssid::ZERO);
        assert_eq!(Ssid::new(Ssid::MAX)?.saturating_decrement().get(), 14);
        Ok(())
    }

    #[test]
    fn an_address_is_read_as_it_is_displayed() -> TestResult {
        let without_ssid: Ax25Address = "W1AW".parse()?;
        let with_ssid: Ax25Address = "N0CALL-15".parse()?;

        assert_eq!(without_ssid.to_string(), "W1AW");
        assert_eq!(without_ssid.ssid, Ssid::ZERO);
        assert_eq!(with_ssid.to_string(), "N0CALL-15");
        assert_eq!(with_ssid.ssid, Ssid::new(15)?);
        Ok(())
    }

    #[test]
    fn another_spelling_of_an_address_is_refused() {
        for text in ["", "-7", "n0call-7", "TOOLONG-7", "N0CALL*"] {
            let result = text.parse::<Ax25Address>();
            assert!(
                matches!(result, Err(Ax25Error::InvalidCallsign(_))),
                "{text:?}: {result:?}"
            );
        }
        for text in ["N0CALL-16", "N0CALL-255"] {
            let result = text.parse::<Ax25Address>();
            assert!(
                matches!(result, Err(Ax25Error::InvalidSsid(_))),
                "{text:?}: {result:?}"
            );
        }
        for text in [
            "N0CALL-",
            "N0CALL-0",
            "N0CALL-00",
            "N0CALL-07",
            "N0CALL-+7",
            "N0CALL-A",
            "N0CALL-7-1",
            "N0CALL-7*",
            "N0CALL-256",
        ] {
            let result = text.parse::<Ax25Address>();
            assert!(
                matches!(result, Err(Ax25Error::InvalidAddress(_))),
                "{text:?}: {result:?}"
            );
        }
    }

    #[test]
    fn the_entry_of_an_address_is_unused() -> TestResult {
        let entry = RouteEntry::from(Ax25Address::new("WIDE1", 1)?);
        assert_eq!(entry, RouteEntry::new("WIDE1", 1)?);
        assert!(!entry.has_repeated, "{entry}");
        Ok(())
    }

    #[test]
    fn an_address_displays_without_an_asterisk() -> TestResult {
        assert_eq!(
            Ax25Address::new("APRS", 0)?.to_string(),
            "APRS",
            "SSID 0 is left out"
        );
        assert_eq!(
            Ax25Address::new("N0CALL", 7)?.to_string(),
            "N0CALL-7",
            "SSID 7 is shown"
        );
        Ok(())
    }

    #[test]
    fn the_asterisk_of_a_route_entry_is_written_and_read() -> TestResult {
        let entry = RouteEntry::new("WIDE1", 1)?;
        assert_eq!(entry.to_string(), "WIDE1-1", "an unused entry is written");
        assert_eq!(
            "WIDE1-1".parse(),
            Ok(entry.clone()),
            "an unused entry is read"
        );
        let used = entry.marked_used();
        assert_eq!(used.to_string(), "WIDE1-1*", "a used entry is written");
        assert_eq!("WIDE1-1*".parse(), Ok(used), "a used entry is read");
        for invalid in ["*", "WIDE1-1**", "*WIDE1-1", "WIDE1*-1", "WIDE1-1 *"] {
            let result = invalid.parse::<RouteEntry>();
            assert!(result.is_err(), "{invalid:?} was read as {result:?}");
        }
        Ok(())
    }
}
