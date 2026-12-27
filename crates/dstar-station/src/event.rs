//! What a station tells the program.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use dstar_gateway::auth::AuthError;
use dstar_gateway::tokio_shell::ShellError;
use dstar_gateway_core::{
    Callsign, DisconnectReason, DstarHeader, SlowDataTextMessage, Suffix, UrCallAction,
};

use crate::Reflector;

/// What [`DstarStation::next_event`](crate::DstarStation::next_event) returns.
///
/// Each event prints as a sentence.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum StationEvent {
    /// A station begins to talk on the reflector.
    StationTalks(Speaker),
    /// The radio begins to talk.
    RadioTalks {
        /// The callsign that is set at the radio.
        speaker: Speaker,
        /// Who hears it.
        to: Destination,
    },
    /// The one who talks has sent this text along.
    Text {
        /// Who talks.
        speaker: Speaker,
        /// The text, of 20 characters at most.
        text: SlowDataTextMessage,
    },
    /// A call has ended.
    Ended {
        /// Who talked.
        speaker: Speaker,
        /// For how long.
        lasted: Duration,
        /// Whether the end of the call came, or only nothing more.
        is_complete: bool,
    },
    /// The echo does not repeat a call that lasts longer than this.
    TooLongForEcho(Duration),
    /// The radio has called a command. [`DstarStation::follow`] does what it asks
    /// for.
    ///
    /// [`DstarStation::follow`]: crate::DstarStation::follow
    Dialed(DialedCommand),
    /// The link has ended, although the program did not end it.
    LinkLost {
        /// The reflector, for [`DstarStation::link`](crate::DstarStation::link).
        reflector: Reflector,
        /// Why the link ended.
        reason: LinkLoss,
    },
    /// The station is linked, but the login that REF reflectors want has failed.
    ///
    /// The reflector passes calls of the radio on only when it knows the callsign
    /// from an earlier login.
    LoginFailed(Arc<AuthError>),
    /// So many events were lost, because the program had not taken the last 256.
    ///
    /// The calls themselves went on.
    Missed(u64),
}

impl fmt::Display for StationEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StationTalks(speaker) => write!(formatter, "{speaker} talks."),
            Self::RadioTalks { speaker, to } => match to {
                Destination::Reflector => write!(formatter, "The radio talks as {speaker}."),
                Destination::NoReflector => write!(
                    formatter,
                    "The radio talks as {speaker}. No reflector is linked, so nobody hears it."
                ),
                Destination::Echo => write!(
                    formatter,
                    "The radio talks as {speaker} to the echo, which repeats it."
                ),
                Destination::Other(field) => write!(
                    formatter,
                    "The radio calls {} as {speaker}. Only calls to CQCQCQ go to the reflector.",
                    field.to_string().trim()
                ),
            },
            Self::Text { speaker, text } => write!(formatter, "{speaker} sends the text: {text}"),
            Self::Ended {
                speaker,
                lasted,
                is_complete,
            } => write!(
                formatter,
                "{speaker} {} after {:.1} seconds.",
                if *is_complete { "ended" } else { "broke off" },
                lasted.as_secs_f64()
            ),
            Self::TooLongForEcho(limit) => write!(
                formatter,
                "The echo repeats no call of more than {} seconds.",
                limit.as_secs()
            ),
            Self::Dialed(command) => command.fmt(formatter),
            Self::LinkLost { reflector, reason } => {
                write!(formatter, "The link to {reflector} has ended: {reason}.")
            }
            Self::LoginFailed(error) => write!(
                formatter,
                "The login for REF reflectors failed: {error}. The reflector may not take your \
                 calls."
            ),
            Self::Missed(count) => write!(
                formatter,
                "{count} events were lost, because the program was too slow."
            ),
        }
    }
}

/// The station that talks. It prints as `W1AW/ID51`, or as `W1AW` without a
/// suffix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Speaker {
    callsign: Callsign,
    suffix: Suffix,
}

impl Speaker {
    pub(crate) const fn of(header: &DstarHeader) -> Self {
        Self {
            callsign: header.my_call,
            suffix: header.my_suffix,
        }
    }

    /// The callsign, with all its bytes as they were received.
    #[must_use]
    pub const fn callsign(&self) -> Callsign {
        self.callsign
    }

    /// What stands behind the callsign, often the name of the radio.
    #[must_use]
    pub const fn suffix(&self) -> Suffix {
        self.suffix
    }
}

impl fmt::Display for Speaker {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.callsign.text() == Ok("") {
            return formatter.write_str("a station without a callsign");
        }
        write!(formatter, "{}", self.callsign)?;
        if self.suffix == Suffix::EMPTY {
            Ok(())
        } else {
            write!(formatter, "/{}", self.suffix)
        }
    }
}

/// Where a call of the radio goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Destination {
    /// To the reflector.
    Reflector,
    /// To everybody, but there is no reflector.
    NoReflector,
    /// Back to the radio, when it has ended.
    Echo,
    /// To what this field names, which gets nothing.
    Other(Callsign),
}

/// A command that was dialed at the radio, as the destination of a call.
///
/// It prints as a sentence that says what the radio asks for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DialedCommand {
    /// `REF030CL`: link to this reflector.
    Link(Reflector),
    /// Seven spaces and `L`: link to the reflector that the program linked last
    /// with [`DstarStation::link`](crate::DstarStation::link).
    LinkOwn,
    /// `U` in the eighth place: end the link.
    Unlink,
    /// Seven spaces and `I`: say what is linked.
    AskState,
}

impl DialedCommand {
    /// The command in the destination of a call, if there is one.
    pub(crate) fn read(destination: UrCallAction) -> Option<Self> {
        match destination {
            UrCallAction::Link { reflector, module } => {
                Reflector::dialed(reflector, module).map(Self::Link)
            }
            UrCallAction::LinkStartup => Some(Self::LinkOwn),
            UrCallAction::Unlink => Some(Self::Unlink),
            UrCallAction::Info => Some(Self::AskState),
            UrCallAction::Cq | UrCallAction::Echo | UrCallAction::Callsign(_) => None,
        }
    }
}

impl fmt::Display for DialedCommand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Link(reflector) => write!(formatter, "The radio asks for a link to {reflector}."),
            Self::LinkOwn => {
                formatter.write_str("The radio asks for the reflector that the program has linked.")
            }
            Self::Unlink => formatter.write_str("The radio asks to end the link."),
            Self::AskState => formatter.write_str("The radio asks what is linked."),
        }
    }
}

/// What a station is linked to. It prints as a sentence.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LinkState {
    /// To this module of a reflector.
    Linked(Reflector),
    /// To nothing.
    NotLinked,
}

impl fmt::Display for LinkState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Linked(reflector) => write!(formatter, "Linked to {reflector}."),
            Self::NotLinked => formatter.write_str("No reflector is linked."),
        }
    }
}

/// Why a link ended by itself.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum LinkLoss {
    /// The reflector ended it, or was silent for too long.
    Ended(DisconnectReason),
    /// This computer could not send or receive any more.
    Failed(Arc<ShellError>),
}

impl fmt::Display for LinkLoss {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ended(reason) => reason.fmt(formatter),
            Self::Failed(error) => error.fmt(formatter),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn events_of_the_link_print_as_sentences() -> TestResult {
        let reflector: Reflector = "REF030C".parse()?;
        for (event, sentence) in [
            (
                StationEvent::LinkLost {
                    reflector: reflector.clone(),
                    reason: LinkLoss::Failed(Arc::new(ShellError::SendStalled)),
                },
                "The link to REF030C has ended: UDP send took longer than two seconds.",
            ),
            (
                StationEvent::Dialed(DialedCommand::Link(reflector.clone())),
                "The radio asks for a link to REF030C.",
            ),
            (
                StationEvent::Missed(3),
                "3 events were lost, because the program was too slow.",
            ),
        ] {
            assert_eq!(event.to_string(), sentence);
        }
        let states = [LinkState::Linked(reflector), LinkState::NotLinked];
        assert_eq!(
            states.map(|state| state.to_string()),
            ["Linked to REF030C.", "No reflector is linked."]
        );
        Ok(())
    }

    #[test]
    fn a_destination_can_be_a_command() -> TestResult {
        for (field, command) in [
            (*b"REF030CL", Some(DialedCommand::Link("REF030C".parse()?))),
            (*b"       L", Some(DialedCommand::LinkOwn)),
            (*b"       U", Some(DialedCommand::Unlink)),
            (*b"       I", Some(DialedCommand::AskState)),
            (*b"       E", None),
            (*b"CQCQCQ  ", None),
            (*b"W1AW    ", None),
        ] {
            let destination = UrCallAction::from(Callsign::from_wire_bytes(field));
            assert_eq!(DialedCommand::read(destination), command, "{field:?}");
        }
        Ok(())
    }
}
