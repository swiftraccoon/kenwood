//! Where a profile's DV Gateway sends a call to: the TO field of Direct Mode,
//! and that of Repeater TERM Mode (Menus 650 and 670).
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::gateway_destination::{
//!     GatewayDestination, GatewayDestinations,
//! };
//! use kenwood_tmd750::types::Profile;
//!
//! fn link(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut destinations = GatewayDestinations::read(memory, Profile::PmOff)?;
//!     destinations.set_direct(&GatewayDestination::Link("REF030C".parse()?));
//!     destinations.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! The radio sends the destination through the network when somebody presses
//! the PTT key. A link is made that way too. Once Direct Mode is linked, the
//! radio changes its destination to [`GatewayDestination::UseReflector`] by
//! itself. Reflector TERM Mode does not use these destinations.
//!
//! # Stored format
//!
//! The addresses of PM Off; those of another profile are
//! [`Profile::offset`] higher:
//!
//! | Address | Bytes | Field |
//! |---|---|---|
//! | `0x51060` | 8 | destination of Repeater TERM Mode, filled with NUL |
//! | `0x51068` | 8 | destination of Direct Mode |
//! | `0x51070` | 1 | what the destination of Direct Mode is |
//!
//! | Kind | Destination | Text |
//! |---|---|---|
//! | 0 | Use Reflector | `CQCQCQ` |
//! | 1 | Link to Reflector, REF | the module and `L`: `REF030CL` |
//! | 2 | Unlink Reflector | seven spaces and `U` |
//! | 3 | Echo Test | seven spaces and `E` |
//! | 4 | Reflector Info. | seven spaces and `I` |
//! | 5 | Link to Reflector, DCS | the module and `L` |
//! | 6 | Link to Reflector, XRF | the module and `L` |
//! | 7 | Link to Reflector, XLX | the module and `L` |
//! | `0xFF` | anything else | a callsign, or `/` and a repeater |
//!
//! A new radio has `CQCQCQ` twice and the kind `0xFF`.

use std::fmt;

use checked_newtype::checked_string_traits;

use super::{Configuration, NotRead};
use crate::types::{Profile, Region, UrCallsign};

/// The two destinations and the kind, in PM Off.
const REGION: Region = Region::const_new(0x5_1060, 0x5_1071);

const CALL: &str = "CQCQCQ";
const UNLINK: &str = "       U";
const ECHO_TEST: &str = "       E";
const REFLECTOR_INFO: &str = "       I";
/// The networks of reflectors, each with its kind of destination.
const NETWORKS: [(&str, u8); 4] = [("REF", 1), ("DCS", 5), ("XRF", 6), ("XLX", 7)];
/// The kind of a destination that has no choice of its own at the radio.
const OTHER: u8 = 0xFF;

/// A module of a reflector, such as `REF030C`: the network `REF`, `DCS`, `XRF`
/// or `XLX`, three digits or capital letters, and a module from `A` to `Z`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReflectorModule(String);

checked_string_traits!(ReflectorModule, GatewayDestinationError);

impl ReflectorModule {
    /// The module with this name.
    ///
    /// # Errors
    ///
    /// Returns [`GatewayDestinationError::InvalidReflector`] for a text of another
    /// form.
    pub fn new(name: &str) -> Result<Self, GatewayDestinationError> {
        Self::validate(name)?;
        Ok(Self(name.to_owned()))
    }

    fn validate(name: &str) -> Result<(), GatewayDestinationError> {
        let is_module = kind_of_link(name).is_some()
            && matches!(name.as_bytes(), [_, _, _, number @ .., b'A'..=b'Z']
                if number.len() == 3
                    && number.iter().all(|byte| byte.is_ascii_digit() || byte.is_ascii_uppercase()));
        if is_module {
            Ok(())
        } else {
            Err(GatewayDestinationError::InvalidReflector {
                name: name.to_owned(),
            })
        }
    }

    /// The name, such as `REF030C`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The kind of a link to the reflector whose name begins `name`.
fn kind_of_link(name: &str) -> Option<u8> {
    let mut networks = NETWORKS.into_iter();
    networks.find_map(|(network, kind)| name.starts_with(network).then_some(kind))
}

/// Where a call goes. It is shown in the words of the radio's TO menu, such as
/// `Use Reflector`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GatewayDestination {
    /// The stations at the reflector that the radio is linked to.
    UseReflector,
    /// The gateway is to link to this module.
    Link(ReflectorModule),
    /// The gateway is to end the link.
    Unlink,
    /// The gateway is to send the voice back.
    EchoTest,
    /// The gateway is to say what it is linked to.
    ReflectorInfo,
    /// Anything else: the callsign of a station, a repeater as `/W1ABC B`, or
    /// `CQCQCQ`. A command, such as `REF030CL`, is stored as what it is, and read
    /// as one of the others.
    Callsign(UrCallsign),
}

impl GatewayDestination {
    /// The destination with this stored text and kind, or `None` if the text can
    /// be no destination.
    fn from_stored(text: [u8; 8], kind: u8) -> Option<Self> {
        let end = text.iter().position(|&byte| byte == 0);
        let (text, filler) = text.split_at(end.unwrap_or(text.len()));
        let text = std::str::from_utf8(text).ok()?;
        if filler.iter().any(|&byte| byte != 0) {
            return None;
        }
        Some(match text {
            CALL if kind == 0 => Self::UseReflector,
            UNLINK => Self::Unlink,
            ECHO_TEST => Self::EchoTest,
            REFLECTOR_INFO => Self::ReflectorInfo,
            _ => {
                let module = text.strip_suffix('L').map(ReflectorModule::new);
                match module {
                    Some(Ok(module)) => Self::Link(module),
                    _ => Self::Callsign(UrCallsign::from_wire_str(text).ok()?),
                }
            }
        })
    }

    /// The text for the memory.
    fn text(&self) -> String {
        match self {
            Self::UseReflector => CALL.to_owned(),
            Self::Link(module) => format!("{module}L"),
            Self::Unlink => UNLINK.to_owned(),
            Self::EchoTest => ECHO_TEST.to_owned(),
            Self::ReflectorInfo => REFLECTOR_INFO.to_owned(),
            Self::Callsign(callsign) => callsign.as_str().to_owned(),
        }
    }

    /// The kind for the memory.
    fn kind(&self) -> u8 {
        match self {
            Self::UseReflector => 0,
            Self::Link(module) => kind_of_link(module.as_str()).unwrap_or(OTHER),
            Self::Unlink => 2,
            Self::EchoTest => 3,
            Self::ReflectorInfo => 4,
            Self::Callsign(callsign) => match Self::from_stored(padded(callsign.as_str()), OTHER) {
                Some(Self::Callsign(_)) | None => OTHER,
                Some(command) => command.kind(),
            },
        }
    }
}

impl fmt::Display for GatewayDestination {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UseReflector => formatter.write_str("Use Reflector"),
            Self::Link(module) => write!(formatter, "Link to Reflector {module}"),
            Self::Unlink => formatter.write_str("Unlink Reflector"),
            Self::EchoTest => formatter.write_str("Echo Test"),
            Self::ReflectorInfo => formatter.write_str("Reflector Info."),
            Self::Callsign(callsign) => formatter.write_str(callsign.as_str()),
        }
    }
}

/// The destinations of a profile's DV Gateway.
///
/// The radio takes `CQCQCQ` for a destination without a letter or a digit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GatewayDestinations {
    profile: Profile,
    repeater_terminal: [u8; 8],
    direct: [u8; 8],
    kind: u8,
}

impl GatewayDestinations {
    /// Where the destinations of `profile` are in the memory.
    #[must_use]
    pub fn regions(profile: Profile) -> Vec<Region> {
        vec![region(profile)]
    }

    /// Read the destinations of `profile`.
    ///
    /// # Errors
    ///
    /// Returns [`GatewayDestinationError::NotRead`] when `memory` does not hold
    /// them.
    pub fn read(memory: &Configuration, profile: Profile) -> Result<Self, GatewayDestinationError> {
        let stored: [u8; 17] = memory.array(region(profile))?;
        let ([repeater_terminal, direct], [kind]) = stored.as_chunks::<8>() else {
            unreachable!("17 bytes are two texts and a byte")
        };
        Ok(Self {
            profile,
            repeater_terminal: *repeater_terminal,
            direct: *direct,
            kind: *kind,
        })
    }

    /// The profile.
    #[must_use]
    pub const fn profile(&self) -> Profile {
        self.profile
    }

    /// The destination of Direct Mode, or `None` for bytes that are no text.
    #[must_use]
    pub fn direct(&self) -> Option<GatewayDestination> {
        GatewayDestination::from_stored(self.direct, self.kind)
    }

    /// Change the destination of Direct Mode.
    pub fn set_direct(&mut self, destination: &GatewayDestination) {
        self.direct = padded(&destination.text());
        self.kind = destination.kind();
    }

    /// The destination of Repeater TERM Mode, or `None` for bytes that are no
    /// text.
    #[must_use]
    pub fn repeater_terminal(&self) -> Option<GatewayDestination> {
        GatewayDestination::from_stored(self.repeater_terminal, OTHER)
    }

    /// Change the destination of Repeater TERM Mode. The radio stores only the
    /// text here, so [`GatewayDestination::UseReflector`] is read again as
    /// `CQCQCQ`.
    pub fn set_repeater_terminal(&mut self, destination: &GatewayDestination) {
        self.repeater_terminal = padded(&destination.text());
    }

    /// Store the destinations. What was not changed keeps its bytes.
    ///
    /// # Errors
    ///
    /// Returns [`GatewayDestinationError::NotRead`] when `memory` does not hold
    /// them; it then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), GatewayDestinationError> {
        let stored = memory.bytes_mut(region(self.profile))?;
        let bytes = self.repeater_terminal.iter().chain(&self.direct);
        for (stored, byte) in stored.iter_mut().zip(bytes.chain([&self.kind])) {
            *stored = *byte;
        }
        Ok(())
    }
}

/// Why the destinations of the DV Gateway cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GatewayDestinationError {
    /// The destinations were not read from the radio.
    #[error("the destinations of the DV Gateway were not read: {0}")]
    NotRead(#[from] NotRead),
    /// A text is no module of a reflector.
    #[error("{name:?} is no module of a reflector, such as REF030C, DCS001A, XRF757A or XLX000B")]
    InvalidReflector {
        /// The text.
        name: String,
    },
}

const fn region(profile: Profile) -> Region {
    let offset = profile.offset();
    Region::const_new(REGION.start() + offset, REGION.end() + offset)
}

/// The first eight bytes of `text`, filled with NUL.
fn padded(text: &str) -> [u8; 8] {
    let mut stored = [0; 8];
    for (stored, byte) in stored.iter_mut().zip(text.bytes()) {
        *stored = byte;
    }
    stored
}

#[cfg(test)]
mod tests {
    use super::super::configuration::fixture;
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const PM2: u32 = 0x5_1060 + 2 * 0x2000;

    #[test]
    fn each_choice_of_the_radio_has_its_text_and_kind() -> TestResult {
        let link = |name: &str| ReflectorModule::new(name).map(GatewayDestination::Link);
        let callsign = |text: &str| UrCallsign::new(text).map(GatewayDestination::Callsign);
        for (destination, kind, text, shown) in [
            (
                GatewayDestination::UseReflector,
                0,
                b"CQCQCQ\0\0",
                "Use Reflector",
            ),
            (
                link("REF030C")?,
                1,
                b"REF030CL",
                "Link to Reflector REF030C",
            ),
            (
                GatewayDestination::Unlink,
                2,
                b"       U",
                "Unlink Reflector",
            ),
            (GatewayDestination::EchoTest, 3, b"       E", "Echo Test"),
            (
                GatewayDestination::ReflectorInfo,
                4,
                b"       I",
                "Reflector Info.",
            ),
            (
                link("DCS00AZ")?,
                5,
                b"DCS00AZL",
                "Link to Reflector DCS00AZ",
            ),
            (
                link("XRF757A")?,
                6,
                b"XRF757AL",
                "Link to Reflector XRF757A",
            ),
            (
                link("XLX000B")?,
                7,
                b"XLX000BL",
                "Link to Reflector XLX000B",
            ),
            (callsign("CQCQCQ")?, 0xFF, b"CQCQCQ\0\0", "CQCQCQ"),
            (callsign("/W1AW  B")?, 0xFF, b"/W1AW  B", "/W1AW  B"),
        ] {
            let mut memory = fixture::standard(0)?;
            let mut destinations = GatewayDestinations::read(&memory, Profile::Pm2)?;
            destinations.set_direct(&destination);
            destinations.store(&mut memory)?;
            assert_eq!(memory.stored(PM2 + 8, 8)?, text, "{destination}");
            assert_eq!(memory.stored(PM2 + 16, 1)?, [kind], "{destination}");
            assert_eq!(destination.to_string(), shown);
            let read = GatewayDestinations::read(&memory, Profile::Pm2)?.direct();
            assert_eq!(read, Some(destination));
        }
        Ok(())
    }

    #[test]
    fn a_command_is_known_by_its_text() -> TestResult {
        for (text, kind) in [("DCS001AL", 5), ("       E", 3), ("REF030C", 0xFF)] {
            let typed = GatewayDestination::Callsign(text.parse()?);
            assert_eq!(typed.kind(), kind, "{text}");
        }
        let link = GatewayDestination::Link("REF030C".parse()?);
        let callsign = GatewayDestination::Callsign("CALL".parse()?);
        for (kind, text, destination) in [
            (0xFF, *b"REF030CL", Some(link)),
            (1, *b"CALL\0\0\0\0", Some(callsign)),
            (0, *b"CQ\0CQCQ\0", None),
            (0xFF, [0xFF; 8], None),
        ] {
            let read = GatewayDestination::from_stored(text, kind);
            assert_eq!(read, destination, "{text:?}");
        }
        Ok(())
    }

    #[test]
    fn destinations_are_stored_in_their_profile_and_nothing_else_changes() -> TestResult {
        let mut memory = fixture::standard(0xFF)?;
        memory.put(PM2, b"CQCQCQ\0\0")?;
        let mut expected = memory.clone();
        let mut destinations = GatewayDestinations::read(&memory, Profile::Pm2)?;
        assert_eq!(destinations.profile(), Profile::Pm2);
        assert_eq!(destinations.direct(), None, "bytes that are no text");
        let everyone = GatewayDestination::Callsign("CQCQCQ".parse()?);
        assert_eq!(destinations.repeater_terminal(), Some(everyone.clone()));
        destinations.store(&mut memory)?;
        assert!(memory == expected, "unchanged destinations alter no byte");

        destinations.set_repeater_terminal(&GatewayDestination::Unlink);
        destinations.store(&mut memory)?;
        expected.put(PM2, b"       U")?;
        assert!(memory == expected, "Direct Mode keeps its bytes");
        destinations.set_repeater_terminal(&GatewayDestination::UseReflector);
        assert_eq!(destinations.repeater_terminal(), Some(everyone));
        Ok(())
    }

    #[test]
    fn a_module_of_a_reflector_has_one_form() {
        for name in [
            "REF030", "REF030CL", "REF30C", "ref030C", "REF030c", "REF0 0C", "ABC030C", "",
        ] {
            let result = ReflectorModule::new(name);
            assert!(
                matches!(
                    &result,
                    Err(GatewayDestinationError::InvalidReflector { .. })
                ),
                "{name:?}: {result:?}"
            );
        }
    }
}
