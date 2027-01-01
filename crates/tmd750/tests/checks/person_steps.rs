//! What somebody at the radio is asked for in the checks of
//! [`person`](super::person), in plain words.
//!
//! The words are those of the display and of the keys, so that nobody needs the
//! manual.

use std::fmt;

use kenwood_tmd750::Profile;
use kenwood_tmd750::memory::voice_message::VoiceMessageNumber;

use super::person_card::{LIST_FILE, SETTINGS_FILE};
use super::person_keys::{TARGET, TYPED};
use super::person_voice::{INTERVAL, NAME};

/// How somebody answers a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Something to do. The answer is that it is done.
    Task,
    /// Something to know, before it goes on.
    Remark,
    /// Something to look at or to listen to. The answer is yes or no.
    Question,
    /// One of a row of questions with a short answer: yes needs no letter.
    Glance,
}

/// One thing that somebody at the radio is asked to do, or to look at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Take the repeaters from the card.
    ImportRepeaters,
    /// Take the callsigns from the card.
    ImportCallsigns,
    /// Take the hotspots from the card.
    ImportHotspots,
    /// Take the settings, channels and lists from the card.
    ImportSettings,

    /// The radio is about to start again.
    WatchTheStart,
    /// The picture that it showed.
    Picture,
    /// The name and the mode of the channel on band A.
    NamedChannel,
    /// The sign for a muted band.
    Muted,
    /// The number at the squelch of band A.
    SquelchNumber(u8),
    /// Tune band A through its frequency ranges.
    NextRanges,
    /// The stored position, and the sign of the target point.
    Position,
    /// The list of APRS stations.
    Station,
    /// The APRS message.
    Message,

    /// Copy the position of a station into the position memory.
    StorePosition,
    /// Make another position the target point.
    SetTarget,
    /// Type letters behind the name of a hotspot, and write it back.
    NameHotspot,
    /// Leave a repeater out of the scan.
    LockRepeater,
    /// Type letters behind the name of a CALL channel.
    NameCallChannel,
    /// Store the state of the radio in this profile.
    StoreProfile(Profile),

    /// Start a scan of the VFO.
    StartScan,
    /// Store the repeater of DR mode in this channel.
    StoreRepeater(u16),
    /// Turn D-STAR data mode on.
    DataModeOn,
    /// Turn it off again.
    DataModeOff,

    /// Record this voice message.
    Record(VoiceMessageNumber),
    /// Change how it is repeated.
    Repeat(VoiceMessageNumber),
    /// Play it. By then it has a name.
    Play(VoiceMessageNumber),
    /// Clear it.
    Clear(VoiceMessageNumber),

    /// The callsign of a station that calls through the computer.
    CallShown,
    /// Call the computer.
    Talk,
    /// Choose the echo as the destination.
    ChooseEcho,
    /// Talk to the echo.
    Echo,

    /// This is wrong after the steps of a part. The answer decides whether the
    /// part begins again.
    Wrong(String),
}

impl Step {
    /// How this is answered.
    pub(crate) const fn kind(&self) -> Kind {
        match self {
            Self::Picture
            | Self::NamedChannel
            | Self::Muted
            | Self::Position
            | Self::Station
            | Self::Message
            | Self::Play(_)
            | Self::CallShown
            | Self::Echo => Kind::Question,
            Self::SquelchNumber(_) => Kind::Glance,
            Self::Wrong(_) => Kind::Remark,
            Self::ImportRepeaters
            | Self::ImportCallsigns
            | Self::ImportHotspots
            | Self::ImportSettings
            | Self::WatchTheStart
            | Self::NextRanges
            | Self::StorePosition
            | Self::SetTarget
            | Self::NameHotspot
            | Self::LockRepeater
            | Self::NameCallChannel
            | Self::StoreProfile(_)
            | Self::StartScan
            | Self::StoreRepeater(_)
            | Self::DataModeOn
            | Self::DataModeOff
            | Self::Record(_)
            | Self::Repeat(_)
            | Self::Clear(_)
            | Self::Talk
            | Self::ChooseEcho => Kind::Task,
        }
    }

    /// The text of a step that has the same words every time.
    const fn words(&self) -> &'static str {
        match self {
            Self::WatchTheStart => {
                "The radio will start again and show a picture for some seconds. Press \
                 Enter, then watch the display."
            }
            Self::Picture => {
                "Was the picture white above and black below, with a red corner at the \
                 upper left, green at the upper right, blue at the lower left and yellow \
                 at the lower right? If you missed it, turn the radio off and on."
            }
            Self::NamedChannel => {
                "Band A is the upper one. Does it show the name Zürich, with the two \
                 dots, and NFM?"
            }
            Self::Muted => "Is there a loudspeaker with a red cross in the top line?",
            Self::NextRanges => {
                "Press F, then push the upper BAND SEL knob: band A goes to its next \
                 frequency range. Do this four times."
            }
            Self::Position => {
                "Press KEY until there is a key MARK, and press MARK. Is NEWINGTON in the \
                 list, and a small flag at the right of the time?"
            }
            Self::Station => {
                "Press ESC, then KEY until there is a key LIST, and press LIST. Is W1AW \
                 in the list?"
            }
            Self::Message => {
                "Press ESC, then the key MSG. Press ENC on the message from W1AW. Does it \
                 say: made up?"
            }
            Self::StorePosition => {
                "Press KEY until there is a key LIST, and press LIST. Press F, then the \
                 key POS.MEM. Turn ENC to a number without a name, and press ENC. Then \
                 press ESC."
            }
            Self::LockRepeater => {
                "Menu 210: press ENC until you see the list Repeater Select. Press the \
                 key LOCKOUT, then ESC."
            }
            Self::StartScan => "Hold the key VFO until the frequency of band A runs, then let go.",
            Self::DataModeOn => {
                "Press KEY until there is a key FROM. Press F, then FROM: a sign with the \
                 word DATA comes up."
            }
            Self::DataModeOff => {
                "Press KEY until there is a key FROM. Press F, then FROM: the sign with \
                 the word DATA goes away."
            }
            Self::CallShown => {
                "Somebody calls through the computer now. Does the display show W1AW and the \
                 text made up?"
            }
            Self::Talk => {
                "Hold PTT for about three seconds and say something. Your voice goes to \
                 this computer, not on the air."
            }
            Self::ChooseEcho => {
                "Press KEY until there is a key TO, and hold TO until a list comes. Turn ENC \
                 to Reflector and press it, then turn it to Echo Test and press it."
            }
            Self::Echo => {
                "Hold PTT for about three seconds and say something. Do you hear yourself \
                 after that?"
            }
            _ => "",
        }
    }
}

/// The line of a voice message in Menu 310.
const fn line(number: VoiceMessageNumber) -> u8 {
    number as u8 + 1
}

impl fmt::Display for Step {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ImportRepeaters => write!(
                formatter,
                "Menu 812: mark the file {LIST_FILE} and press ENC. Mark the line for \
                 your radio and press ENC. Press OK until the radio starts again."
            ),
            Self::ImportCallsigns => write!(
                formatter,
                "Menu 813: mark the file {LIST_FILE} and press ENC. Press OK until the \
                 radio starts again."
            ),
            Self::ImportHotspots => write!(
                formatter,
                "Menu 814: mark the file {LIST_FILE} and press ENC. Press OK until the \
                 radio starts again."
            ),
            Self::ImportSettings => write!(
                formatter,
                "Menu 810: mark the file {SETTINGS_FILE} and press ENC. Press OK until \
                 the radio starts again. This takes up to a minute."
            ),
            Self::SquelchNumber(number) => write!(
                formatter,
                "Does the small box above the frequency of band A show {number}?"
            ),
            Self::SetTarget => write!(
                formatter,
                "Press KEY until there is a key MARK, and press MARK. Turn ENC to \
                 {TARGET} and press the key TP. Then press ESC."
            ),
            Self::NameHotspot => write!(
                formatter,
                "Menu 230: press the key EDIT, then ENC. Type {TYPED} behind the name with \
                 the keys 2, 3 and 4, and press ENC. Press the key WRITE, then ESC."
            ),
            Self::NameCallChannel => write!(
                formatter,
                "Menu 204: press the key EDIT, then ENC. Type {TYPED} behind the name with \
                 the keys 2, 3 and 4, and press ENC. Then press ESC."
            ),
            Self::StoreProfile(profile) => write!(
                formatter,
                "Press F, then the key PM.IN, then the key {}:{profile}.",
                profile.index()
            ),
            Self::StoreRepeater(channel) => write!(
                formatter,
                "Press F, then the key M.IN. Turn ENC to channel {channel} and press ENC. \
                 Then press ESC."
            ),
            Self::Record(number) => write!(
                formatter,
                "Menu 310: mark line {} and press the key REC. Hold PTT, say three words, \
                 and let go. Press BACK, then ESC.",
                line(*number)
            ),
            Self::Repeat(number) => write!(
                formatter,
                "Menu 310: mark line {} and press the key EDIT. Set Repeat to On and \
                 Repeat Interval to {INTERVAL}. Press BACK, then ESC.",
                line(*number)
            ),
            Self::Play(number) => write!(
                formatter,
                "Menu 310: is line {} called {NAME}? Mark it and press the key PLAY, never \
                 SEND. Do you hear your words?",
                line(*number)
            ),
            Self::Clear(number) => write!(
                formatter,
                "Menu 310: mark line {}, press the key CLEAR and then OK. Then press ESC.",
                line(*number)
            ),
            Self::Wrong(what) => write!(
                formatter,
                "This is not as it has to be:\n{what}\nIf a key went wrong, begin this \
                 part again. Otherwise go on: it is noted."
            ),
            step => formatter.write_str(step.words()),
        }
    }
}
