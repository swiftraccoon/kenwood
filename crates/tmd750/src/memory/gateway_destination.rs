//! Where a profile's DV Gateway sends a call to: what PTT calls in Direct Mode
//! and in Terminal Mode. At the radio this is the TO field, which its Reflector
//! menu changes.
//!
//! The radio keeps a destination for each mode:
//!
//! | Menu 650 | Menu 670 | Destination |
//! |---|---|---|
//! | Terminal Mode | Reflector TERM Mode | [`GatewayDestinations::reflector_terminal`] |
//! | Terminal Mode | Repeater TERM Mode | [`GatewayDestinations::repeater_terminal`] |
//! | Direct Mode | either | [`GatewayDestinations::direct`] |
//!
//! ```
//! use kenwood_tmd750::memory::Configuration;
//! use kenwood_tmd750::memory::gateway_destination::{
//!     GatewayDestination, GatewayDestinations,
//! };
//! use kenwood_tmd750::types::Profile;
//!
//! fn change(memory: &mut Configuration) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut destinations = GatewayDestinations::read(memory, Profile::PmOff)?;
//!     destinations.set_reflector_terminal(&GatewayDestination::UseReflector);
//!     destinations.set_direct(&"Link to Reflector REF030C".parse()?);
//!     destinations.store(memory)?;
//!     Ok(())
//! }
//! ```
//!
//! The radio sends the destination through the network when somebody presses
//! the PTT key. A link is made that way too. Once Direct Mode is linked, the
//! radio changes its destination to [`GatewayDestination::UseReflector`] by
//! itself. In Terminal Mode the destination stays, so PTT asks for the link
//! again each time.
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
//! | `0x51070` | 1 | kind of the destination of Direct Mode |
//! | `0x5108E` | 1 | upper half: kind of the destination of Terminal Mode |
//! | `0x5108F` | 8 | destination of Reflector TERM Mode |
//!
//! The text is what the radio sends. The kind chooses what the radio shows for
//! it: the words of its Reflector menu, or the text.
//!
//! | Destination | Text | Direct Mode | Terminal Mode |
//! |---|---|---|---|
//! | Use Reflector | `CQCQCQ` | 0 | 9 |
//! | Link to Reflector, REF | the module and `L`: `REF030CL` | 1 | `A` |
//! | Link to Reflector, DCS | the module and `L` | 5 | `A` |
//! | Link to Reflector, XRF | the module and `L` | 6 | `A` |
//! | Link to Reflector, XLX | the module and `L` | 7 | `A` |
//! | Unlink Reflector | seven spaces and `U` | 2 | `B` |
//! | Echo Test | seven spaces and `E` | 3 | `C` |
//! | Reflector Info. | seven spaces and `I` | 4 | `D` |
//! | anything else | a callsign, or `/` and a repeater | `0xFF` | 8 |
//!
//! A new radio has `CQCQCQ` in all three, with the kinds `0xFF` and 9.

use std::fmt;
use std::str::FromStr;

use checked_newtype::checked_string_traits;

use super::{Configuration, NotRead};
use crate::types::{CrossToneField, Profile, Region, RepeaterRoute, StoredChannel, UrCallsign};

/// The destinations of Repeater TERM Mode and of Direct Mode, and the kind of
/// the latter, in PM Off.
const TEXTS: Region = Region::const_new(0x5_1060, 0x5_1071);
/// The kind of both destinations of Terminal Mode, and that of Reflector TERM
/// Mode, in PM Off. They belong to a record like that of a channel.
const TERMINAL: Region = Region::const_new(0x5_108E, 0x5_1097);

const CALL: &str = "CQCQCQ";
const UNLINK: &str = "       U";
const ECHO_TEST: &str = "       E";
const REFLECTOR_INFO: &str = "       I";
/// The networks of reflectors, each with its kind of destination in Direct
/// Mode.
const NETWORKS: [(&str, u8); 4] = [("REF", 1), ("DCS", 5), ("XRF", 6), ("XLX", 7)];
/// The kind of `Use Reflector` in Direct Mode.
const DIRECT_USE_REFLECTOR: u8 = 0;
/// The kind, in Direct Mode, of a destination that has no choice of its own at
/// the radio.
const DIRECT_OTHER: u8 = 0xFF;
/// The kind of such a destination in Terminal Mode and in a channel.
const RECORD_OTHER: u8 = 8;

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

/// The kind, in Direct Mode, of a link to the reflector whose name begins
/// `name`.
fn kind_of_link(name: &str) -> Option<u8> {
    let mut networks = NETWORKS.into_iter();
    networks.find_map(|(network, kind)| name.starts_with(network).then_some(kind))
}

/// Where a call goes.
///
/// It is shown in the words of the radio's Reflector menu, such as
/// `Use Reflector`, and [`str::parse`] reads them back.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GatewayDestination {
    /// Whoever listens at the reflector that the gateway is linked to.
    UseReflector,
    /// The gateway is to link to this module.
    Link(ReflectorModule),
    /// The gateway is to end the link.
    Unlink,
    /// The gateway is to send the voice back.
    EchoTest,
    /// The gateway is to say what it is linked to.
    ReflectorInfo,
    /// Anything else: the callsign of a station, or a repeater as `/W1ABC B`.
    ///
    /// A command, such as `REF030CL`, is stored as what it is, and read as one of
    /// the others. So is `CQCQCQ` in Terminal Mode: it is [`Self::UseReflector`].
    /// In Direct Mode the radio shows it as it is, which a new radio does. An
    /// empty callsign is stored as `CQCQCQ`.
    Callsign(UrCallsign),
}

impl GatewayDestination {
    /// What the radio calls with this text, or `None` if it can be no destination.
    fn from_stored(text: [u8; 8]) -> Option<Self> {
        let end = text.iter().position(|&byte| byte == 0);
        let (text, filler) = text.split_at(end.unwrap_or(text.len()));
        if filler.iter().any(|&byte| byte != 0) {
            return None;
        }
        Some(match std::str::from_utf8(text).ok()?.trim_end() {
            CALL => Self::UseReflector,
            UNLINK => Self::Unlink,
            ECHO_TEST => Self::EchoTest,
            REFLECTOR_INFO => Self::ReflectorInfo,
            text => {
                let module = text.strip_suffix('L').map(ReflectorModule::new);
                match module {
                    Some(Ok(module)) => Self::Link(module),
                    _ => Self::Callsign(UrCallsign::from_wire_str(text).ok()?),
                }
            }
        })
    }

    /// The text for the memory.
    fn to_stored(&self) -> [u8; 8] {
        match self {
            Self::UseReflector => padded(CALL),
            Self::Link(module) => padded(&format!("{module}L")),
            Self::Unlink => padded(UNLINK),
            Self::EchoTest => padded(ECHO_TEST),
            Self::ReflectorInfo => padded(REFLECTOR_INFO),
            Self::Callsign(callsign) => or_call(padded(callsign.as_str())),
        }
    }

    /// The kind for the memory in Direct Mode.
    fn direct_kind(&self) -> u8 {
        match Self::from_stored(self.to_stored()) {
            Some(Self::UseReflector) if *self == Self::UseReflector => DIRECT_USE_REFLECTOR,
            Some(Self::Link(module)) => kind_of_link(module.as_str()).unwrap_or(DIRECT_OTHER),
            Some(Self::Unlink) => 2,
            Some(Self::EchoTest) => 3,
            Some(Self::ReflectorInfo) => 4,
            _ => DIRECT_OTHER,
        }
    }

    /// The kind for the memory in Terminal Mode and in a channel, half a byte.
    fn record_kind(&self) -> u8 {
        match Self::from_stored(self.to_stored()) {
            Some(Self::UseReflector) => 9,
            Some(Self::Link(_)) => 0xA,
            Some(Self::Unlink) => 0xB,
            Some(Self::EchoTest) => 0xC,
            Some(Self::ReflectorInfo) => 0xD,
            Some(Self::Callsign(_)) | None => RECORD_OTHER,
        }
    }
}

/// Put the kind of its destination into a channel for DR mode, which has it
/// in the place of the cross tone.
///
/// The Reflector menu calls through the gateway, so with another route a
/// destination is none of its choices.
pub(super) fn set_kind_of_destination(channel: &mut StoredChannel) {
    let choice = match channel.route {
        RepeaterRoute::InterZone => GatewayDestination::from_stored(*channel.ur_call.as_bytes()),
        _ => None,
    };
    let kind = choice.map_or(RECORD_OTHER, |choice| choice.record_kind());
    channel.cross_tone =
        CrossToneField::new(kind).unwrap_or_else(|_| unreachable!("a kind is half a byte"));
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

impl FromStr for GatewayDestination {
    type Err = GatewayDestinationError;

    /// Take the words of the radio's menu, a module such as `REF030C` for the link
    /// to it, or a callsign. Case does not matter, nor do spaces and punctuation in
    /// the words of the menu: `use-reflector` is [`Self::UseReflector`].
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let capitals = text.to_ascii_uppercase();
        let mut words = capitals.clone();
        words.retain(|character| character.is_ascii_alphanumeric());
        let module = words.strip_prefix("LINKTOREFLECTOR").unwrap_or(&words);
        if let Ok(module) = ReflectorModule::new(module) {
            return Ok(Self::Link(module));
        }
        let destination = match words.as_str() {
            "" => None,
            "USEREFLECTOR" => Some(Self::UseReflector),
            "UNLINKREFLECTOR" => Some(Self::Unlink),
            "ECHOTEST" => Some(Self::EchoTest),
            "REFLECTORINFO" => Some(Self::ReflectorInfo),
            CALL => Some(Self::Callsign(UrCallsign::default())),
            _ => UrCallsign::new(&capitals)
                .ok()
                .and_then(|callsign| Self::from_stored(padded(callsign.as_str()))),
        };
        destination.ok_or_else(|| GatewayDestinationError::InvalidDestination {
            text: text.to_owned(),
        })
    }
}

/// The destinations of a profile's DV Gateway.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GatewayDestinations {
    profile: Profile,
    repeater_terminal: [u8; 8],
    direct: [u8; 8],
    direct_kind: u8,
    /// The kind in the upper half, and what else the radio keeps in this byte.
    terminal_kind: u8,
    reflector_terminal: [u8; 8],
}

impl GatewayDestinations {
    /// Where the destinations of `profile` are in the memory.
    #[must_use]
    pub fn regions(profile: Profile) -> Vec<Region> {
        [TEXTS, TERMINAL]
            .map(|region| of_profile(region, profile))
            .to_vec()
    }

    /// Read the destinations of `profile`.
    ///
    /// # Errors
    ///
    /// Returns [`GatewayDestinationError::NotRead`] when `memory` does not hold
    /// them.
    pub fn read(memory: &Configuration, profile: Profile) -> Result<Self, GatewayDestinationError> {
        let texts: [u8; 17] = memory.array(of_profile(TEXTS, profile))?;
        let ([repeater_terminal, direct], [direct_kind]) = texts.as_chunks::<8>() else {
            unreachable!("17 bytes are two texts and a byte")
        };
        let [terminal_kind, reflector_terminal @ ..] =
            memory.array::<9>(of_profile(TERMINAL, profile))?;
        Ok(Self {
            profile,
            repeater_terminal: *repeater_terminal,
            direct: *direct,
            direct_kind: *direct_kind,
            terminal_kind,
            reflector_terminal,
        })
    }

    /// The profile.
    #[must_use]
    pub const fn profile(&self) -> Profile {
        self.profile
    }

    /// The destination of Reflector TERM Mode, or `None` for bytes that are no
    /// text.
    ///
    /// This is what PTT calls while a program has the radio as its D-STAR modem,
    /// with [`TmD750::run_terminal`](crate::TmD750::run_terminal) for example.
    #[must_use]
    pub fn reflector_terminal(&self) -> Option<GatewayDestination> {
        GatewayDestination::from_stored(self.reflector_terminal)
    }

    /// Change the destination of Reflector TERM Mode.
    ///
    /// A program that uses the radio as its D-STAR modem chooses here what PTT
    /// calls, before it calls
    /// [`TmD750::run_terminal`](crate::TmD750::run_terminal):
    ///
    /// ```no_run
    /// use kenwood_tmd750::memory::gateway_destination::{
    ///     GatewayDestination, GatewayDestinations,
    /// };
    /// use kenwood_tmd750::{Settings, TmD750};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut radio = TmD750::find()?;
    /// let report = radio
    ///     .change_memory("destination.d750", |memory| {
    ///         let profile = Settings::new(memory.clone())?.active_profile();
    ///         let mut destinations = GatewayDestinations::read(memory, profile)?;
    ///         destinations.set_reflector_terminal(&GatewayDestination::UseReflector);
    ///         destinations.store(memory)?;
    ///         Ok(())
    ///     })
    ///     .await?;
    /// println!("{report}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Both TERM Modes keep the words that the radio shows, such as
    /// `Use Reflector`, in one place. So when a program changes both destinations,
    /// the radio shows the words for the last one.
    pub fn set_reflector_terminal(&mut self, destination: &GatewayDestination) {
        self.reflector_terminal = destination.to_stored();
        self.show_in_terminal_mode(destination);
    }

    /// The destination of Repeater TERM Mode, or `None` for bytes that are no
    /// text.
    #[must_use]
    pub fn repeater_terminal(&self) -> Option<GatewayDestination> {
        GatewayDestination::from_stored(or_call(self.repeater_terminal))
    }

    /// Change the destination of Repeater TERM Mode. It shares the words that the
    /// radio shows with [`Self::set_reflector_terminal`].
    pub fn set_repeater_terminal(&mut self, destination: &GatewayDestination) {
        self.repeater_terminal = destination.to_stored();
        self.show_in_terminal_mode(destination);
    }

    /// The destination of Direct Mode, or `None` for bytes that are no text.
    #[must_use]
    pub fn direct(&self) -> Option<GatewayDestination> {
        let destination = GatewayDestination::from_stored(or_call(self.direct))?;
        let is_shown_as_text = destination == GatewayDestination::UseReflector
            && self.direct_kind != DIRECT_USE_REFLECTOR;
        Some(if is_shown_as_text {
            GatewayDestination::Callsign(UrCallsign::default())
        } else {
            destination
        })
    }

    /// Change the destination of Direct Mode.
    pub fn set_direct(&mut self, destination: &GatewayDestination) {
        self.direct = destination.to_stored();
        self.direct_kind = destination.direct_kind();
    }

    /// Store the destinations. What was not changed keeps its bytes.
    ///
    /// # Errors
    ///
    /// Returns [`GatewayDestinationError::NotRead`] when `memory` does not hold
    /// them; it then stays as it was.
    pub fn store(&self, memory: &mut Configuration) -> Result<(), GatewayDestinationError> {
        memory.require(&Self::regions(self.profile))?;
        let texts = [
            self.repeater_terminal.as_slice(),
            &self.direct,
            &[self.direct_kind],
        ];
        let terminal = [&[self.terminal_kind], self.reflector_terminal.as_slice()];
        for (region, bytes) in [(TEXTS, texts.concat()), (TERMINAL, terminal.concat())] {
            let stored = memory.bytes_mut(of_profile(region, self.profile))?;
            stored.copy_from_slice(&bytes);
        }
        Ok(())
    }

    /// Let the radio show the words for `destination` in Terminal Mode.
    fn show_in_terminal_mode(&mut self, destination: &GatewayDestination) {
        self.terminal_kind = (destination.record_kind() << 4) | (self.terminal_kind & 0x0F);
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
    /// A text names no destination.
    #[error(
        "{text:?} is no destination: take \"Use Reflector\", \"Unlink Reflector\", \"Echo Test\", \
         \"Reflector Info.\", a module to link to, such as REF030C, or a callsign"
    )]
    InvalidDestination {
        /// The text.
        text: String,
    },
}

/// Where `profile` has what is at `region` in PM Off.
const fn of_profile(region: Region, profile: Profile) -> Region {
    let offset = profile.offset();
    Region::const_new(region.start() + offset, region.end() + offset)
}

/// The first eight bytes of `text`, filled with NUL.
fn padded(text: &str) -> [u8; 8] {
    let mut stored = [0; 8];
    for (stored, byte) in stored.iter_mut().zip(text.bytes()) {
        *stored = byte;
    }
    stored
}

/// `text`, or `CQCQCQ` for one without a capital letter and without a digit.
/// The radio sends that in Direct Mode and in Repeater TERM Mode. In Reflector
/// TERM Mode it sends spaces.
fn or_call(text: [u8; 8]) -> [u8; 8] {
    let is_in_callsigns = |byte: &u8| byte.is_ascii_uppercase() || byte.is_ascii_digit();
    if text.iter().any(is_in_callsigns) {
        text
    } else {
        padded(CALL)
    }
}

#[cfg(test)]
mod tests {
    use super::super::configuration::fixture;
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The first destination of PM2, and the kind of those of Terminal Mode.
    const PM2: u32 = 0x5_1060 + 2 * 0x2000;
    const PM2_TERMINAL: u32 = 0x5_108E + 2 * 0x2000;

    fn link(name: &str) -> Result<GatewayDestination, GatewayDestinationError> {
        ReflectorModule::new(name).map(GatewayDestination::Link)
    }

    #[test]
    fn each_choice_of_the_radio_has_its_text_and_kinds() -> TestResult {
        let callsign = |text: &str| UrCallsign::new(text).map(GatewayDestination::Callsign);
        for (destination, text, direct, terminal, shown) in [
            (
                GatewayDestination::UseReflector,
                b"CQCQCQ\0\0",
                0,
                0x9,
                "Use Reflector",
            ),
            (
                link("REF030C")?,
                b"REF030CL",
                1,
                0xA,
                "Link to Reflector REF030C",
            ),
            (
                GatewayDestination::Unlink,
                b"       U",
                2,
                0xB,
                "Unlink Reflector",
            ),
            (
                GatewayDestination::EchoTest,
                b"       E",
                3,
                0xC,
                "Echo Test",
            ),
            (
                GatewayDestination::ReflectorInfo,
                b"       I",
                4,
                0xD,
                "Reflector Info.",
            ),
            (
                link("DCS00AZ")?,
                b"DCS00AZL",
                5,
                0xA,
                "Link to Reflector DCS00AZ",
            ),
            (
                link("XRF757A")?,
                b"XRF757AL",
                6,
                0xA,
                "Link to Reflector XRF757A",
            ),
            (
                link("XLX000B")?,
                b"XLX000BL",
                7,
                0xA,
                "Link to Reflector XLX000B",
            ),
            (callsign("/W1AW  B")?, b"/W1AW  B", 0xFF, 0x8, "/W1AW  B"),
        ] {
            let mut memory = fixture::standard(0x05)?;
            let mut destinations = GatewayDestinations::read(&memory, Profile::Pm2)?;
            destinations.set_direct(&destination);
            destinations.set_reflector_terminal(&destination);
            destinations.store(&mut memory)?;
            assert_eq!(memory.stored(PM2 + 8, 8)?, text, "{destination}");
            assert_eq!(memory.stored(PM2 + 16, 1)?, [direct], "{destination}");
            let kind = (terminal << 4) | 0x05;
            assert_eq!(memory.stored(PM2_TERMINAL, 1)?, [kind], "{destination}");
            assert_eq!(memory.stored(PM2_TERMINAL + 1, 8)?, text, "{destination}");
            assert_eq!(destination.to_string(), shown);
            assert_eq!(shown.parse(), Ok(destination.clone()));
            let read = GatewayDestinations::read(&memory, Profile::Pm2)?;
            assert_eq!(read.direct(), Some(destination.clone()));
            assert_eq!(read.reflector_terminal(), Some(destination));
        }
        Ok(())
    }

    /// The radio keeps one kind for both destinations of Terminal Mode, so it can
    /// belong to the other one.
    #[test]
    fn the_text_says_what_ptt_calls() -> TestResult {
        let mut memory = fixture::standard(0xA5)?;
        for (text, called) in [
            (*b"CQCQCQ\0\0", Some(GatewayDestination::UseReflector)),
            (*b"CQCQCQ  ", Some(GatewayDestination::UseReflector)),
            (*b"REF030CL", Some(link("REF030C")?)),
            (
                *b"REF030C\0",
                Some(GatewayDestination::Callsign("REF030C".parse()?)),
            ),
            (*b"CQ\0CQCQ\0", None),
            ([0xFF; 8], None),
        ] {
            memory.put(PM2_TERMINAL + 1, &text)?;
            let read = GatewayDestinations::read(&memory, Profile::Pm2)?;
            assert_eq!(read.reflector_terminal(), called, "{text:?}");
        }
        Ok(())
    }

    #[test]
    fn everybody_is_called_without_a_callsign() -> TestResult {
        let everybody = GatewayDestination::Callsign("CQCQCQ".parse()?);
        let mut memory = fixture::standard(0xFF)?;
        let mut destinations = GatewayDestinations::read(&memory, Profile::Pm2)?;
        let use_reflector = Some(GatewayDestination::UseReflector);
        assert_eq!(destinations.direct(), Some(everybody.clone()));
        assert_eq!(destinations.repeater_terminal(), use_reflector);
        assert_eq!(destinations.reflector_terminal(), None, "it sends spaces");

        let empty = GatewayDestination::Callsign(UrCallsign::new("")?);
        for destination in [empty, everybody.clone()] {
            destinations.set_direct(&destination);
            destinations.set_repeater_terminal(&destination);
            destinations.set_reflector_terminal(&destination);
            assert_eq!(destinations.direct(), Some(everybody.clone()));
            assert_eq!(destinations.repeater_terminal(), use_reflector);
            assert_eq!(destinations.reflector_terminal(), use_reflector);
            destinations.store(&mut memory)?;
            let stored = memory.stored(PM2, 17)?;
            assert_eq!(stored, b"CQCQCQ\0\0CQCQCQ\0\0\xFF", "{destination:?}");
            let stored = memory.stored(PM2_TERMINAL, 9)?;
            assert_eq!(stored, b"\x9FCQCQCQ\0\0", "{destination:?}");
        }
        Ok(())
    }

    #[test]
    fn a_destination_is_typed_in_the_words_of_the_menu() -> TestResult {
        let link = link("REF030C")?;
        let callsign = |text: &str| UrCallsign::new(text).map(GatewayDestination::Callsign);
        for (typed, destination) in [
            ("use reflector", GatewayDestination::UseReflector),
            ("unlink-reflector", GatewayDestination::Unlink),
            ("echo_test", GatewayDestination::EchoTest),
            ("Reflector Info", GatewayDestination::ReflectorInfo),
            ("link to reflector ref030c", link.clone()),
            ("REF030C", link.clone()),
            ("REF030CL", link),
            ("       U", GatewayDestination::Unlink),
            ("cqcqcq", callsign("CQCQCQ")?),
            ("w1aw", callsign("W1AW")?),
        ] {
            assert_eq!(typed.parse(), Ok(destination), "{typed:?}");
        }
        for typed in ["", "   ", "Link to Reflector", "REF030C,L", "W1AW-9"] {
            let result = typed.parse::<GatewayDestination>();
            let text = typed.to_owned();
            assert_eq!(
                result,
                Err(GatewayDestinationError::InvalidDestination { text })
            );
        }
        Ok(())
    }

    #[test]
    fn destinations_are_stored_in_their_profile_and_nothing_else_changes() -> TestResult {
        let mut memory = fixture::standard(0xFF)?;
        let mut expected = memory.clone();
        let mut destinations = GatewayDestinations::read(&memory, Profile::Pm2)?;
        assert_eq!(destinations.profile(), Profile::Pm2);
        destinations.store(&mut memory)?;
        assert!(memory == expected, "unchanged destinations alter no byte");

        destinations.set_repeater_terminal(&GatewayDestination::Unlink);
        destinations.store(&mut memory)?;
        expected.put(PM2, b"       U")?;
        expected.put(PM2_TERMINAL, &[0xBF])?;
        assert!(memory == expected, "the text and its kind");
        destinations.set_reflector_terminal(&GatewayDestination::EchoTest);
        destinations.store(&mut memory)?;
        expected.put(PM2_TERMINAL, b"\xCF       E")?;
        assert!(memory == expected, "the kind of the last one");
        let unlink = Some(GatewayDestination::Unlink);
        assert_eq!(destinations.repeater_terminal(), unlink);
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
