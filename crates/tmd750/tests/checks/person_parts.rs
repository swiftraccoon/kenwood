//! The checks that need somebody at the radio, and what each of them finds out.

use std::fmt;

/// One of the checks, each with a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub(crate) enum Check {
    /// Lists and settings that the radio takes from its memory card.
    Card = 1,
    /// What the display shows after a change.
    Display,
    /// What only the keys can store.
    Keys,
    /// A scan, DR mode and D-STAR data mode.
    Modes,
    /// A voice message.
    Voice,
    /// Calls through the computer.
    Calls,
}

impl Check {
    pub(crate) const ALL: [Self; 6] = [
        Self::Card,
        Self::Display,
        Self::Keys,
        Self::Modes,
        Self::Voice,
        Self::Calls,
    ];

    /// What it finds out, in the order of its steps.
    pub(crate) const fn parts(self) -> &'static [Part] {
        match self {
            Self::Card => &[
                Part::CardSeen,
                Part::RepeaterFile,
                Part::CallsignFile,
                Part::HotspotFile,
                Part::SettingsFile,
            ],
            Self::Display => &[
                Part::Picture,
                Part::NamedChannel,
                Part::Mute,
                Part::SquelchNumbers,
                Part::Ranges,
                Part::Position,
                Part::Station,
                Part::Message,
            ],
            Self::Keys => &[
                Part::StoredPosition,
                Part::Target,
                Part::Hotspot,
                Part::Lockout,
                Part::CallName,
                Part::Profile,
            ],
            Self::Modes => &[Part::Scan, Part::DrChannel, Part::DataMode],
            Self::Voice => &[Part::Recording, Part::Playback, Part::Clearing],
            Self::Calls => &[Part::CallToRadio, Part::CallFromRadio, Part::Echo],
        }
    }
}

impl fmt::Display for Check {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let title = match self {
            Self::Card => "files that the radio takes from its card",
            Self::Display => "what the display shows",
            Self::Keys => "what the keys store",
            Self::Modes => "a scan, DR mode and data mode",
            Self::Voice => "a voice message",
            Self::Calls => "calls through the computer",
        };
        write!(formatter, "Check {}: {title}", *self as u8)
    }
}

/// One thing that a check finds out. The end of a run has a line for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    CardSeen,
    RepeaterFile,
    CallsignFile,
    HotspotFile,
    SettingsFile,

    Picture,
    NamedChannel,
    Mute,
    SquelchNumbers,
    Ranges,
    Position,
    Station,
    Message,

    StoredPosition,
    Target,
    Hotspot,
    Lockout,
    CallName,
    Profile,

    Scan,
    DrChannel,
    DataMode,

    Recording,
    Playback,
    Clearing,

    CallToRadio,
    CallFromRadio,
    Echo,
}

impl fmt::Display for Part {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::CardSeen => "the radio sees its card",
            Self::RepeaterFile => "it takes the list of repeaters",
            Self::CallsignFile => "it takes the list of callsigns",
            Self::HotspotFile => "it takes the list of hotspots",
            Self::SettingsFile => "it takes the file with all settings and channels",

            Self::Picture => "the display shows the start-up picture",
            Self::NamedChannel => "the display shows the name and the mode of a channel",
            Self::Mute => "the display shows the sign for mute",
            Self::SquelchNumbers => "the display shows the numbers of the S-meter squelch",
            Self::Ranges => "band A leaves 220 MHz out",
            Self::Position => "the display shows a position and the target point",
            Self::Station => "the display shows an APRS station",
            Self::Message => "the display shows an APRS message",

            Self::StoredPosition => "the library reads a position that the keys stored",
            Self::Target => "the library reads a target point that the keys chose",
            Self::Hotspot => "the library reads a hotspot that the keys stored",
            Self::Lockout => "the library reads a repeater that the keys locked out",
            Self::CallName => "the library reads the name of a CALL channel from the keys",
            Self::Profile => "the library reads a profile that the keys stored",

            Self::Scan => "the first change ends a scan, and the second is taken",
            Self::DrChannel => "a channel gets the repeater of DR mode",
            Self::DataMode => "the library sees D-STAR data mode on and off",

            Self::Recording => "the library reads and names a recording",
            Self::Playback => "the recording plays after a restore",
            Self::Clearing => "the library sees the recording gone",

            Self::CallToRadio => "the display shows who calls through the computer",
            Self::CallFromRadio => "a call with PTT reaches the computer",
            Self::Echo => "the echo is heard",
        })
    }
}
