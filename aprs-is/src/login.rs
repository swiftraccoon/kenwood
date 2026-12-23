//! The login to a server, and its passcode.

use crate::error::AprsIsError;
use crate::{LoginField, LoginFieldError};
use std::num::NonZeroU16;

/// The number of a [`Passcode`], 0 to 32767.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PasscodeNumber(u16);

impl PasscodeNumber {
    /// Make a number, or return `None` above 32767.
    #[must_use]
    pub const fn new(value: u16) -> Option<Self> {
        if value <= 0x7fff {
            Some(Self(value))
        } else {
            None
        }
    }

    /// Return the number.
    #[must_use]
    pub const fn value(self) -> u16 {
        self.0
    }
}

impl std::fmt::Display for PasscodeNumber {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

impl TryFrom<u16> for PasscodeNumber {
    type Error = std::num::TryFromIntError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        i16::try_from(value).map(|_| Self(value))
    }
}

impl From<PasscodeNumber> for u16 {
    fn from(value: PasscodeNumber) -> Self {
        value.value()
    }
}

/// What a client sends with its callsign to be allowed to send packets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Passcode {
    /// The number that goes with the callsign. The server checks it.
    Number(PasscodeNumber),
    /// No number. The client only receives, and the server takes no packets
    /// from it.
    ReceiveOnly,
}

impl Passcode {
    /// Compute the passcode of a callsign, as [`aprs_is_passcode`] does.
    #[must_use]
    pub fn for_callsign(callsign: &str) -> Self {
        let value = aprs_is_passcode(callsign);
        let value = u16::try_from(value).unwrap_or_else(|_| unreachable!("hash is 15-bit"));
        Self::Number(PasscodeNumber(value))
    }

    /// Return the number in the login line, which is -1 for
    /// [`Self::ReceiveOnly`].
    #[must_use]
    pub const fn as_wire(self) -> i32 {
        match self {
            Self::Number(n) => n.value() as i32,
            Self::ReceiveOnly => -1,
        }
    }
}

impl std::fmt::Display for Passcode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_wire().fmt(f)
    }
}

/// Where a client logs in, with which name, and what it wants to receive.
///
/// Without other settings the server is `rotate.aprs2.net`, port 14580, there
/// is no filter, and the program is this crate.
///
/// ```
/// use aprs_is::AprsIsConfig;
///
/// let config = AprsIsConfig::receive_only("N0CALL")?
///     .with_software("my-program", "1.0")?
///     .with_raw_filter("r/35.25/-97.75/100")?;
/// assert_eq!(config.server(), "rotate.aprs2.net");
/// # Ok::<(), aprs_is::AprsIsError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AprsIsConfig {
    pub(crate) callsign: String,
    pub(crate) passcode: Passcode,
    pub(crate) server: String,
    pub(crate) port: u16,
    pub(crate) filter: String,
    pub(crate) software_name: String,
    pub(crate) software_version: String,
}

impl AprsIsConfig {
    /// Log in to send and receive, with the passcode of `callsign`.
    ///
    /// The name is a callsign of three or more letters and digits, alone or with
    /// a hyphen and an SSID of one or two letters or digits. It has at most nine
    /// characters. Use another SSID for each program that is logged in at the
    /// same time.
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsError::InvalidLoginField`] for any other name, and for
    /// eight hexadecimal digits, as servers have such names.
    pub fn new(callsign: &str) -> Result<Self, AprsIsError> {
        validate_login_callsign(callsign)?;
        Ok(Self {
            callsign: callsign.to_owned(),
            passcode: Passcode::for_callsign(callsign),
            server: "rotate.aprs2.net".to_owned(),
            port: 14580,
            filter: String::new(),
            software_name: "aprs-is".to_owned(),
            software_version: env!("CARGO_PKG_VERSION").to_owned(),
        })
    }

    /// Log in only to receive. The name is as in [`Self::new`].
    ///
    /// # Errors
    ///
    /// As [`Self::new`].
    pub fn receive_only(callsign: &str) -> Result<Self, AprsIsError> {
        Self::new(callsign)?.with_passcode(Passcode::ReceiveOnly)
    }

    /// Set the server, a host name or an IP address, and its port.
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsError::InvalidLoginField`] for a text that is neither.
    pub fn with_endpoint(
        mut self,
        server: impl Into<String>,
        port: NonZeroU16,
    ) -> Result<Self, AprsIsError> {
        let server = server.into();
        let host = server.strip_suffix('.').unwrap_or(&server);
        let valid_dns = !host.is_empty()
            && host.len() <= 253
            && host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                    && !label.starts_with('-')
                    && !label.ends_with('-')
            });
        if server.parse::<std::net::IpAddr>().is_err() && !valid_dns {
            return Err(AprsIsError::InvalidLoginField {
                field: LoginField::Server,
                reason: LoginFieldError::InvalidEndpoint,
            });
        }
        self.server = server;
        self.port = port.get();
        Ok(self)
    }

    /// Set the passcode.
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsError::InvalidUplinkLine`] if the login line has more
    /// than 512 bytes with it.
    pub fn with_passcode(mut self, passcode: Passcode) -> Result<Self, AprsIsError> {
        self.passcode = passcode;
        self.checked()
    }

    /// Set the name and the version of the program, one ASCII word each.
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsError::InvalidLoginField`] for a text that is not one
    /// word, and [`AprsIsError::InvalidUplinkLine`] if the login line has more
    /// than 512 bytes with them.
    pub fn with_software(
        mut self,
        name: impl Into<String>,
        version: impl Into<String>,
    ) -> Result<Self, AprsIsError> {
        self.software_name = name.into();
        self.software_version = version.into();
        self.checked()
    }

    /// Set the [filter](https://www.aprs-is.net/javAPRSFilter.aspx) as text, one
    /// or more clauses with spaces between them. Whether the server understands
    /// them is not checked.
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsError::InvalidLoginField`] for control characters and
    /// text that is not ASCII, and [`AprsIsError::InvalidUplinkLine`] if the
    /// login line has more than 512 bytes with it.
    pub fn with_raw_filter(mut self, filter: impl Into<String>) -> Result<Self, AprsIsError> {
        self.filter = filter.into();
        self.checked()
    }

    /// Set the filter as clauses, which [`AprsIsFilter::join`] puts together.
    ///
    /// # Errors
    ///
    /// Returns [`AprsIsError::InvalidFilter`] for clauses that do not go
    /// together, and [`AprsIsError::InvalidUplinkLine`] if the login line has
    /// more than 512 bytes with them.
    ///
    /// [`AprsIsFilter::join`]: crate::AprsIsFilter::join
    pub fn with_filter<'filters, I>(self, filters: I) -> Result<Self, AprsIsError>
    where
        I: IntoIterator<Item = &'filters crate::AprsIsFilter>,
    {
        self.with_raw_filter(crate::AprsIsFilter::join(filters)?)
    }

    fn checked(self) -> Result<Self, AprsIsError> {
        let _line =
            crate::AprsIsUplinkLine::from_wire_bytes(build_login_string(&self)?.as_bytes())?;
        Ok(self)
    }

    /// Return the name of the login.
    #[must_use]
    pub fn callsign(&self) -> &str {
        &self.callsign
    }

    /// Return the passcode.
    #[must_use]
    pub const fn passcode(&self) -> Passcode {
        self.passcode
    }

    /// Return the server without its port.
    #[must_use]
    pub fn server(&self) -> &str {
        &self.server
    }

    /// Return the port of the server.
    #[must_use]
    pub const fn port(&self) -> NonZeroU16 {
        match NonZeroU16::new(self.port) {
            Some(port) => port,
            None => unreachable!(),
        }
    }

    /// Return the filter as text, empty if there is none.
    #[must_use]
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// Return the name and the version of the program.
    #[must_use]
    pub fn software(&self) -> (&str, &str) {
        (&self.software_name, &self.software_version)
    }
}

/// Compute the passcode of a callsign, 0 to 32767. The SSID and the case of the
/// letters do not matter.
///
/// The passcode is no secret: every APRS program can compute it, and it does
/// not show that somebody holds the callsign.
///
/// The computation begins with 0x73E2. Exclusive or adds the characters in
/// pairs, the first one of each in the high byte, and the highest bit is
/// cleared.
///
/// ```
/// assert_eq!(aprs_is::aprs_is_passcode("N0CALL-7"), 13023);
/// ```
#[must_use]
pub fn aprs_is_passcode(callsign: &str) -> i32 {
    let base = callsign
        .split('-')
        .next()
        .unwrap_or(callsign)
        .to_uppercase();

    let bytes = base.as_bytes();
    let mut hash: u16 = 0x73E2;

    let mut i = 0;
    while i < bytes.len() {
        let Some(first) = bytes.get(i) else {
            break;
        };
        hash ^= u16::from(*first) << 8;
        if let Some(second) = bytes.get(i + 1) {
            hash ^= u16::from(*second);
        }
        i += 2;
    }

    i32::from(hash & 0x7FFF)
}

/// Check the name of a login.
fn validate_login_callsign(value: &str) -> Result<(), AprsIsError> {
    let invalid = |reason| AprsIsError::InvalidLoginField {
        field: LoginField::Callsign,
        reason,
    };

    if !value.is_ascii() {
        return Err(invalid(LoginFieldError::NonAscii));
    }
    if value.len() > 9 {
        return Err(invalid(LoginFieldError::IdentityTooLong));
    }
    if value.len() == 8 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid(LoginFieldError::ReservedServerIdentity));
    }
    if value.matches('-').count() > 1 {
        return Err(invalid(LoginFieldError::MultipleSsidSeparators));
    }

    let (base, suffix) = value
        .split_once('-')
        .map_or((value, None), |(base, suffix)| (base, Some(suffix)));
    if base.len() < 3 {
        return Err(invalid(LoginFieldError::BaseTooShort));
    }
    if !base.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(invalid(LoginFieldError::InvalidBase));
    }
    if let Some(suffix) = suffix {
        if !(1..=2).contains(&suffix.len()) {
            return Err(invalid(LoginFieldError::InvalidSsidLength));
        }
        if !suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err(invalid(LoginFieldError::InvalidSsid));
        }
        if suffix == "0" {
            return Err(invalid(LoginFieldError::ExplicitZeroSsid));
        }
    }
    Ok(())
}

/// Check that a value is one word, since spaces divide the login line.
fn validate_login_word(field: LoginField, value: &str) -> Result<(), AprsIsError> {
    if value.is_empty() {
        return Err(AprsIsError::InvalidLoginField {
            field,
            reason: LoginFieldError::Empty,
        });
    }
    if !value.is_ascii() {
        return Err(AprsIsError::InvalidLoginField {
            field,
            reason: LoginFieldError::NonAscii,
        });
    }
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(AprsIsError::InvalidLoginField {
            field,
            reason: LoginFieldError::NotSingleWord,
        });
    }
    Ok(())
}

/// Check a filter, which can have spaces and no line end.
fn validate_filter(value: &str) -> Result<(), AprsIsError> {
    if !value.is_ascii() {
        return Err(AprsIsError::InvalidLoginField {
            field: LoginField::Filter,
            reason: LoginFieldError::NonAscii,
        });
    }
    if value.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(AprsIsError::InvalidLoginField {
            field: LoginField::Filter,
            reason: LoginFieldError::ControlCharacter,
        });
    }
    Ok(())
}

/// Make the [login line](https://www.aprs-is.net/Connecting.aspx) with its line
/// end, for a program with a connection of its own.
/// [`AprsIsClient::connect`](crate::AprsIsClient::connect) sends it by itself.
///
/// ```
/// use aprs_is::{AprsIsConfig, build_login_string};
///
/// let config = AprsIsConfig::receive_only("N0CALL")?
///     .with_software("my-program", "1.0")?
///     .with_raw_filter("t/m")?;
/// let line = build_login_string(&config)?;
/// assert_eq!(line, "user N0CALL pass -1 vers my-program 1.0 filter t/m\r\n");
/// # Ok::<(), aprs_is::AprsIsError>(())
/// ```
///
/// # Errors
///
/// Returns [`AprsIsError::InvalidLoginField`] for a setting that the line
/// cannot have. The methods of [`AprsIsConfig`] refuse such a setting before.
pub fn build_login_string(config: &AprsIsConfig) -> Result<String, AprsIsError> {
    validate_login_callsign(&config.callsign)?;
    validate_login_word(LoginField::SoftwareName, &config.software_name)?;
    validate_login_word(LoginField::SoftwareVersion, &config.software_version)?;
    validate_filter(&config.filter)?;

    let mut login = format!(
        "user {} pass {} vers {} {}",
        config.callsign, config.passcode, config.software_name, config.software_version,
    );

    if !config.filter.is_empty() {
        login.push_str(" filter ");
        login.push_str(&config.filter);
    }

    login.push_str("\r\n");
    Ok(login)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passcode_n0call() {
        // The value that other APRS programs compute.
        assert_eq!(aprs_is_passcode("N0CALL"), 13023);
    }

    #[test]
    fn passcode_strips_ssid() {
        assert_eq!(aprs_is_passcode("N0CALL-10"), aprs_is_passcode("N0CALL"));
    }

    #[test]
    fn passcode_case_insensitive() {
        assert_eq!(aprs_is_passcode("n0call"), aprs_is_passcode("N0CALL"));
    }

    #[test]
    fn passcode_is_positive() {
        let code = aprs_is_passcode("W1AW");
        assert!(
            (0..=0x7FFF).contains(&code),
            "passcode out of 15-bit range: {code}"
        );
    }

    #[test]
    fn passcode_odd_length_callsign() {
        let code = aprs_is_passcode("K1ABC");
        assert!(
            (0..=0x7FFF).contains(&code),
            "passcode out of 15-bit range: {code}"
        );
    }

    #[test]
    fn passcode_w1aw() {
        assert_eq!(aprs_is_passcode("W1AW"), 25988);
    }

    #[test]
    fn config_defaults() -> Result<(), Box<dyn std::error::Error>> {
        let config = AprsIsConfig::new("N0CALL-10")?;
        assert_eq!(config.callsign, "N0CALL-10");
        assert_eq!(config.passcode.as_wire(), 13023);
        assert_eq!(config.server, "rotate.aprs2.net");
        assert_eq!(config.port, 14580);
        assert_eq!(config.filter, "");
        assert_eq!(config.software_name, "aprs-is");
        Ok(())
    }

    #[test]
    fn receive_only_config() -> Result<(), Box<dyn std::error::Error>> {
        let config = AprsIsConfig::receive_only("N0CALL")?;
        assert_eq!(config.passcode, Passcode::ReceiveOnly);
        assert_eq!(config.passcode.as_wire(), -1);
        Ok(())
    }

    #[test]
    fn passcode_for_callsign_matches_hash() {
        assert_eq!(Passcode::for_callsign("N0CALL").as_wire(), 13023);
        assert_eq!(Passcode::for_callsign("W1AW").as_wire(), 25988);
    }

    #[test]
    fn passcode_receive_only_as_wire() {
        assert_eq!(Passcode::ReceiveOnly.as_wire(), -1);
        assert_eq!(PasscodeNumber::new(0).map(PasscodeNumber::value), Some(0));
        assert_eq!(
            PasscodeNumber::new(32767).map(PasscodeNumber::value),
            Some(32767)
        );
        assert_eq!(PasscodeNumber::new(32768), None);
        assert_eq!(PasscodeNumber::new(u16::MAX), None);
    }

    #[test]
    fn login_string_no_filter() -> Result<(), Box<dyn std::error::Error>> {
        let config = AprsIsConfig::new("N0CALL")?;
        let login = build_login_string(&config)?;
        assert!(
            login.starts_with("user N0CALL pass 13023 vers aprs-is "),
            "unexpected login prefix: {login:?}"
        );
        assert!(login.ends_with("\r\n"), "missing CRLF: {login:?}");
        assert!(
            !login.contains("filter"),
            "filter clause unexpectedly present: {login:?}"
        );
        Ok(())
    }

    #[test]
    fn login_string_with_filter() -> Result<(), Box<dyn std::error::Error>> {
        let config = AprsIsConfig::new("N0CALL")?.with_raw_filter("r/35.25/-97.75/100")?;
        let login = build_login_string(&config)?;
        assert!(
            login.contains("filter r/35.25/-97.75/100"),
            "filter not in login string: {login:?}"
        );
        assert!(login.ends_with("\r\n"), "missing CRLF: {login:?}");
        Ok(())
    }

    #[test]
    fn login_string_rejects_software_name_with_space() -> Result<(), Box<dyn std::error::Error>> {
        let result = AprsIsConfig::new("N0CALL")?.with_software("my app", "1");
        assert!(
            matches!(
                result,
                Err(AprsIsError::InvalidLoginField {
                    field: LoginField::SoftwareName,
                    ..
                })
            ),
            "expected InvalidLoginField(software_name), got {result:?}"
        );
        Ok(())
    }

    #[test]
    fn login_string_rejects_software_version_with_space() -> Result<(), Box<dyn std::error::Error>>
    {
        let result = AprsIsConfig::new("N0CALL")?.with_software("test", "1 0");
        assert!(
            matches!(
                result,
                Err(AprsIsError::InvalidLoginField {
                    field: LoginField::SoftwareVersion,
                    ..
                })
            ),
            "expected InvalidLoginField(software_version), got {result:?}"
        );
        Ok(())
    }

    #[test]
    fn login_string_rejects_filter_with_crlf() -> Result<(), Box<dyn std::error::Error>> {
        // The text behind the line end would be a line of its own.
        let result = AprsIsConfig::new("N0CALL")?.with_raw_filter("r/1/2/3\r\ninject");
        assert!(
            matches!(
                result,
                Err(AprsIsError::InvalidLoginField {
                    field: LoginField::Filter,
                    ..
                })
            ),
            "expected InvalidLoginField(filter), got {result:?}"
        );
        Ok(())
    }

    #[test]
    fn login_string_rejects_callsign_with_whitespace() {
        let result = AprsIsConfig::new("N0 CALL");
        assert!(
            matches!(
                result,
                Err(AprsIsError::InvalidLoginField {
                    field: LoginField::Callsign,
                    ..
                })
            ),
            "expected InvalidLoginField(callsign), got {result:?}"
        );
    }

    #[test]
    fn login_string_rejects_a_callsign_that_aprs_is_does_not_allow() {
        for invalid in [
            "",
            "NO",
            "N0_CALL",
            "N0CALL-0",
            "N0CALL-",
            "N0CALL-ABC",
            "N0CALL-A-",
            "N0CALL-1-2",
            "N0CALL1234",
            "NØCALL",
            "N0CALL*",
            "DEADBEEF",
            "deadbeef",
        ] {
            assert!(
                matches!(
                    AprsIsConfig::new(invalid),
                    Err(AprsIsError::InvalidLoginField {
                        field: LoginField::Callsign,
                        ..
                    })
                ),
                "accepted invalid login identity {invalid:?}"
            );
        }
    }

    #[test]
    fn login_string_accepts_an_ssid_of_two_letters_and_keeps_the_case()
    -> Result<(), Box<dyn std::error::Error>> {
        let config = AprsIsConfig::new("ae5pl-TS")?;
        let login = build_login_string(&config)?;
        assert!(login.starts_with("user ae5pl-TS pass "));
        Ok(())
    }

    #[test]
    fn login_string_allows_filter_with_internal_spaces() -> Result<(), Box<dyn std::error::Error>> {
        let config = AprsIsConfig::new("N0CALL")?.with_raw_filter("m/200 -p/CW")?;
        let login = build_login_string(&config)?;
        assert!(
            login.contains("filter m/200 -p/CW"),
            "multi-clause filter not preserved: {login:?}"
        );
        Ok(())
    }

    #[test]
    fn a_wrong_host_name_and_a_login_that_is_too_long_are_refused()
    -> Result<(), Box<dyn std::error::Error>> {
        for invalid in [
            "",
            "host:14580",
            "host/name",
            "bad host",
            "-host",
            "host..name",
            "host\n",
        ] {
            assert!(
                AprsIsConfig::new("N0CALL")?
                    .with_endpoint(invalid, NonZeroU16::MIN)
                    .is_err(),
                "{invalid:?}"
            );
        }
        let config = AprsIsConfig::new("N0CALL")?.with_endpoint("::1", NonZeroU16::MIN)?;
        assert_eq!(config.server(), "::1");
        assert_eq!(config.port(), NonZeroU16::MIN);
        for invalid in ["a\tfilter", "a\0filter", "é"] {
            assert!(config.clone().with_raw_filter(invalid).is_err());
        }
        let prefix_len = build_login_string(&config)?.len() + " filter ".len();
        let maximum = config
            .clone()
            .with_raw_filter("x".repeat(crate::MAX_IS_LINE_BYTES - prefix_len))?;
        assert_eq!(
            build_login_string(&maximum)?.len(),
            crate::MAX_IS_LINE_BYTES
        );
        let result = config.with_raw_filter("x".repeat(crate::MAX_IS_LINE_BYTES - prefix_len + 1));
        assert!(matches!(
            result,
            Err(AprsIsError::InvalidUplinkLine(
                crate::AprsIsUplinkLineError::TooLong { .. }
            ))
        ));
        Ok(())
    }
}
