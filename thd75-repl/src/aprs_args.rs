//! The arguments of the APRS commands, checked before anything is sent.
//!
//! A command comes as its words. The last words are a text; it has one space
//! between them, whatever stood there. An error names the argument.

use std::error::Error;
use std::fmt;
use std::num::ParseIntError;
use std::str::FromStr;
use std::time::Duration;

use aprs::{
    CompressedPositionText, Course, Heading, MiceSpeed, MiceStatusText, ObjectName,
    PositionReportText, Speed,
};
use aprs_station::IGateRules;
use ax25_codec::{Ax25Address, Callsign, Ssid};
use kenwood_thd75::types::TncDataBand;
use nmea_codec::{Latitude, Longitude, Position};

/// The argument that an error is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Argument {
    /// Latitude in decimal degrees.
    Latitude,
    /// Longitude in decimal degrees.
    Longitude,
    /// Speed, in the unit of the command.
    Speed,
    /// Course or heading in degrees.
    Course,
    /// Position or status text.
    Text,
    /// APRS object name.
    ObjectName,
    /// Callsign of the station.
    Address,
    /// The number after the callsign, 0 to 15.
    Ssid,
    /// Band of the packets.
    DataBand,
    /// The word `digi`.
    Keyword,
}

impl fmt::Display for Argument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Latitude => "latitude",
            Self::Longitude => "longitude",
            Self::Speed => "speed",
            Self::Course => "course",
            Self::Text => "text",
            Self::ObjectName => "object name",
            Self::Address => "station address",
            Self::Ssid => "SSID",
            Self::DataBand => "TNC data band",
            Self::Keyword => "keyword",
        })
    }
}

/// Why the arguments of a command were refused.
#[derive(Debug)]
pub(crate) enum ArgumentError {
    /// Words are missing, or there are too many.
    Usage {
        /// How to write the command.
        usage: &'static str,
    },
    /// A number or a text that is not allowed there.
    Invalid {
        /// Which argument.
        argument: Argument,
        /// What was entered.
        value: String,
        /// What is wrong with it.
        source: Box<dyn Error + Send + Sync>,
    },
    /// A word that is not one of the allowed ones.
    Token {
        /// Which argument.
        argument: Argument,
        /// What was entered.
        value: String,
        /// The allowed words.
        expected: &'static str,
    },
}

impl ArgumentError {
    fn invalid(
        argument: Argument,
        value: &str,
        source: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self::Invalid {
            argument,
            value: value.to_owned(),
            source: Box::new(source),
        }
    }

    fn token(argument: Argument, value: &str, expected: &'static str) -> Self {
        Self::Token {
            argument,
            value: value.to_owned(),
            expected,
        }
    }
}

impl fmt::Display for ArgumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage { usage } => write!(f, "usage: {usage}."),
            Self::Invalid {
                argument,
                value,
                source,
            } => {
                write!(f, "invalid {argument} {value:?}: {source}.")
            }
            Self::Token {
                argument,
                value,
                expected,
            } => {
                write!(f, "invalid {argument} {value:?}. Use {expected}.")
            }
        }
    }
}

impl Error for ArgumentError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Invalid { source, .. } => Some(source.as_ref()),
            Self::Usage { .. } | Self::Token { .. } => None,
        }
    }
}

/// Read a number and make the value of an argument of it.
fn number<N, V, E>(
    argument: Argument,
    token: &str,
    value: impl FnOnce(N) -> Result<V, E>,
) -> Result<V, ArgumentError>
where
    N: FromStr<Err: Error + Send + Sync + 'static>,
    E: Error + Send + Sync + 'static,
{
    let number = token
        .parse()
        .map_err(|error| ArgumentError::invalid(argument, token, error))?;
    value(number).map_err(|error| ArgumentError::invalid(argument, token, error))
}

/// Join the last tokens with spaces, and make the text of a report of them.
fn text<V, E>(tokens: &[&str], value: impl FnOnce(&str) -> Result<V, E>) -> Result<V, ArgumentError>
where
    E: Error + Send + Sync + 'static,
{
    let text = tokens.join(" ");
    value(&text).map_err(|error| ArgumentError::invalid(Argument::Text, &text, error))
}

/// Read a latitude from -90 to 90 and a longitude from -180 to 180 degrees.
///
/// # Errors
///
/// One of them is not a number or outside its range.
pub(crate) fn parse_position(latitude: &str, longitude: &str) -> Result<Position, ArgumentError> {
    Ok(Position {
        latitude: number(Argument::Latitude, latitude, Latitude::new)?,
        longitude: number(Argument::Longitude, longitude, Longitude::new)?,
    })
}

/// The arguments of `position`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PositionArgs {
    /// Where the station is.
    pub(crate) position: Position,
    /// The text, which can be empty.
    pub(crate) comment: PositionReportText,
}

impl PositionArgs {
    /// Read latitude, longitude and the text.
    ///
    /// # Errors
    ///
    /// Words are missing, or one of the values is not allowed.
    pub(crate) fn parse(args: &[&str]) -> Result<Self, ArgumentError> {
        let [lat, lon, comment @ ..] = args else {
            return Err(ArgumentError::Usage {
                usage: "position <latitude> <longitude> [comment]",
            });
        };
        Ok(Self {
            position: parse_position(lat, lon)?,
            comment: text(comment, PositionReportText::new)?,
        })
    }
}

/// The arguments of `compressed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CompressedPositionArgs {
    /// Where the station is.
    pub(crate) position: Position,
    /// The text, which can be empty.
    pub(crate) comment: CompressedPositionText,
}

impl CompressedPositionArgs {
    /// Read latitude, longitude and the text.
    ///
    /// # Errors
    ///
    /// Words are missing, or one of the values is not allowed.
    pub(crate) fn parse(args: &[&str]) -> Result<Self, ArgumentError> {
        let [lat, lon, comment @ ..] = args else {
            return Err(ArgumentError::Usage {
                usage: "compressed <latitude> <longitude> [comment]",
            });
        };
        Ok(Self {
            position: parse_position(lat, lon)?,
            comment: text(comment, CompressedPositionText::new)?,
        })
    }
}

/// The arguments of `mice`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MiceArgs {
    /// Where the station is.
    pub(crate) position: Position,
    /// Speed in whole knots.
    pub(crate) speed: MiceSpeed,
    /// Course in whole degrees; 0 means unknown.
    pub(crate) course: Course,
    /// The text, which can be empty.
    pub(crate) status_text: MiceStatusText,
}

impl MiceArgs {
    /// Read latitude, longitude, speed, course and the text.
    ///
    /// # Errors
    ///
    /// Words are missing, or one of the values is not allowed.
    pub(crate) fn parse(args: &[&str]) -> Result<Self, ArgumentError> {
        let [lat, lon, speed, course, comment @ ..] = args else {
            return Err(ArgumentError::Usage {
                usage: "mice <latitude> <longitude> <knots> <degrees> [comment]",
            });
        };
        Ok(Self {
            position: parse_position(lat, lon)?,
            speed: number(Argument::Speed, speed, MiceSpeed::new)?,
            course: number(Argument::Course, course, Course::new)?,
            status_text: text(comment, MiceStatusText::new)?,
        })
    }
}

/// The arguments of `motion`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MotionArgs {
    /// Where the station is.
    pub(crate) position: Position,
    /// Its speed.
    pub(crate) speed: Speed,
    /// Its direction in degrees.
    pub(crate) heading: Heading,
}

impl MotionArgs {
    /// Read latitude, longitude, speed in kilometers per hour and direction.
    ///
    /// # Errors
    ///
    /// Words are missing, or one of the values is not allowed.
    pub(crate) fn parse(args: &[&str]) -> Result<Self, ArgumentError> {
        let [lat, lon, speed, course] = args else {
            return Err(ArgumentError::Usage {
                usage: "motion <latitude> <longitude> <kilometers per hour> <degrees>",
            });
        };
        Ok(Self {
            position: parse_position(lat, lon)?,
            speed: number(Argument::Speed, speed, Speed::from_kmh)?,
            heading: number(Argument::Course, course, Heading::new)?,
        })
    }
}

/// The arguments of `object`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ObjectArgs {
    /// Name of the object.
    pub(crate) name: ObjectName,
    /// Where the object is.
    pub(crate) position: Position,
    /// The text, which can be empty.
    pub(crate) comment: PositionReportText,
}

impl ObjectArgs {
    /// Read the name, latitude, longitude and the text.
    ///
    /// # Errors
    ///
    /// Words are missing, or one of the values is not allowed.
    pub(crate) fn parse(args: &[&str]) -> Result<Self, ArgumentError> {
        let [name, lat, lon, comment @ ..] = args else {
            return Err(ArgumentError::Usage {
                usage: "object <name> <latitude> <longitude> [comment]",
            });
        };
        Ok(Self {
            name: ObjectName::new(name)
                .map_err(|error| ArgumentError::invalid(Argument::ObjectName, name, error))?,
            position: parse_position(lat, lon)?,
            comment: text(comment, PositionReportText::new)?,
        })
    }
}

/// The arguments of `aprs start`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StartArgs {
    address: Ax25Address,
    data_band: TncDataBand,
    digi: bool,
}

impl StartArgs {
    /// How to write the command.
    pub(crate) const USAGE: &str = "aprs start <callsign> <a or b> [0 through 15] [digi]";

    /// Read the callsign, the band, the SSID and the word `digi`.
    ///
    /// The callsign becomes capital letters and has no SSID itself. Without an
    /// SSID it is 0.
    ///
    /// # Errors
    ///
    /// Words are missing, or one of the values is not allowed.
    pub(crate) fn parse(args: &[&str]) -> Result<Self, ArgumentError> {
        let [callsign, band, rest @ ..] = args else {
            return Err(ArgumentError::Usage { usage: Self::USAGE });
        };
        let data_band = if band.eq_ignore_ascii_case("a") {
            TncDataBand::A
        } else if band.eq_ignore_ascii_case("b") {
            TncDataBand::B
        } else {
            return Err(ArgumentError::token(Argument::DataBand, band, "a or b"));
        };
        let (ssid, digi) = match rest {
            [] => (None, false),
            [keyword] if keyword.eq_ignore_ascii_case("digi") => (None, true),
            [ssid] => (Some(ssid), false),
            [ssid, keyword] if keyword.eq_ignore_ascii_case("digi") => (Some(ssid), true),
            [_, keyword] => {
                return Err(ArgumentError::token(Argument::Keyword, keyword, "digi"));
            }
            _ => {
                return Err(ArgumentError::Usage { usage: Self::USAGE });
            }
        };
        let ssid = match ssid {
            Some(ssid) => number(Argument::Ssid, ssid, Ssid::new)?,
            None => Ssid::ZERO,
        };
        let callsign = Callsign::new_case_insensitive(callsign)
            .map_err(|error| ArgumentError::invalid(Argument::Address, callsign, error))?;
        Ok(Self {
            address: Ax25Address { callsign, ssid },
            data_band,
            digi,
        })
    }

    /// The band of the packets.
    #[must_use]
    pub(crate) const fn data_band(&self) -> TncDataBand {
        self.data_band
    }

    /// Whether packets with the path `WIDE1-1` are relayed.
    #[must_use]
    pub(crate) const fn digipeater(&self) -> bool {
        self.digi
    }

    /// The station.
    #[must_use]
    pub(crate) fn into_address(self) -> Ax25Address {
        self.address
    }
}

/// One of the four numbers of `igate`, by the name that the help gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IGateNumber {
    /// Relays between the receiver of a message and this station.
    Hops,
    /// Minutes since the receiver was heard on the radio.
    Heard,
    /// Minutes for which the sender was not heard on the radio.
    Sender,
    /// Minutes for which the receiver was not heard from the Internet.
    Internet,
}

impl fmt::Display for IGateNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Hops => "hops",
            Self::Heard => "heard",
            Self::Sender => "sender",
            Self::Internet => "internet",
        })
    }
}

/// Why a number of `igate` was refused.
#[derive(Debug)]
pub(crate) enum IGateNumberError {
    /// It is no whole number.
    NoNumber {
        /// Which number.
        number: IGateNumber,
        /// What is wrong with it.
        source: ParseIntError,
    },
    /// The time is too long to count in seconds.
    TooLong(IGateNumber),
    /// A packet has no room for so many relays.
    TooManyHops(u8),
}

impl fmt::Display for IGateNumberError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoNumber { number, source } => write!(f, "{number} is no number: {source}"),
            Self::TooLong(number) => write!(f, "{number} is too long"),
            Self::TooManyHops(hops) => write!(f, "hops is {hops}, and {MAX_HOPS} is the most"),
        }
    }
}

impl Error for IGateNumberError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::NoNumber { source, .. } => Some(source),
            Self::TooLong(_) | Self::TooManyHops(_) => None,
        }
    }
}

/// The most relays that the path of a packet names.
const MAX_HOPS: u8 = 8;

/// Read the four numbers of `igate`: relays, and three times in minutes.
///
/// [`IGate::new`](aprs_station::IGate::new) checks how long the times may be.
///
/// # Errors
///
/// One of them is no number or too large.
pub(crate) fn igate_rules(numbers: &[&str; 4]) -> Result<IGateRules, IGateNumberError> {
    let [hops, heard, sender, internet] = *numbers;
    let max_digipeaters = hops.parse().map_err(|source| IGateNumberError::NoNumber {
        number: IGateNumber::Hops,
        source,
    })?;
    if max_digipeaters > MAX_HOPS {
        return Err(IGateNumberError::TooManyHops(max_digipeaters));
    }
    let minutes = |number, text: &str| {
        let minutes: u64 = text
            .parse()
            .map_err(|source| IGateNumberError::NoNumber { number, source })?;
        minutes
            .checked_mul(60)
            .map(Duration::from_secs)
            .ok_or(IGateNumberError::TooLong(number))
    };
    Ok(IGateRules {
        max_digipeaters,
        receiver_heard_within: minutes(IGateNumber::Heard, heard)?,
        sender_not_heard_for: minutes(IGateNumber::Sender, sender)?,
        receiver_not_online_for: minutes(IGateNumber::Internet, internet)?,
    })
}

#[cfg(test)]
mod tests {
    use ax25_codec::Ax25Error;

    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;

    #[test]
    fn the_numbers_of_a_gateway_have_their_names_and_limits() -> TestResult {
        let rules = igate_rules(&["2", "60", "30", "15"])?;
        let expected = IGateRules {
            max_digipeaters: 2,
            receiver_heard_within: Duration::from_mins(60),
            sender_not_heard_for: Duration::from_mins(30),
            receiver_not_online_for: Duration::from_mins(15),
        };
        assert_eq!(rules, expected, "in the order of the help");
        assert!(igate_rules(&["8", "60", "30", "15"]).is_ok(), "most hops");
        for (numbers, message) in [
            (
                ["2", "sixty", "30", "15"],
                "heard is no number: invalid digit found in string",
            ),
            (
                ["-1", "60", "30", "15"],
                "hops is no number: invalid digit found in string",
            ),
            (["9", "60", "30", "15"], "hops is 9, and 8 is the most"),
            (
                ["2", "60", "18446744073709551615", "15"],
                "sender is too long",
            ),
        ] {
            let refused = igate_rules(&numbers).map_err(|error| error.to_string());
            assert_eq!(refused, Err(message.to_owned()), "{numbers:?}");
        }
        Ok(())
    }

    #[test]
    fn coordinates_reject_nonfinite_and_outside_values_before_rounding() -> TestResult {
        assert_eq!(
            parse_position("35.25", "-97.75")?,
            Position::new(35.25, -97.75)?,
            "decimal degrees"
        );
        for latitude in ["NaN", "inf", "91", "-90.000000001", "north"] {
            assert!(parse_position(latitude, "0").is_err(), "{latitude}");
        }
        for longitude in ["NaN", "-inf", "-181", "180.000000001", "east"] {
            assert!(parse_position("0", longitude).is_err(), "{longitude}");
        }
        Ok(())
    }

    #[test]
    fn startup_rejects_invalid_identity_band_ssid_and_extra_tokens() -> TestResult {
        let start = StartArgs::parse(&["w1aw", "B", "7", "DIGI"])?;
        assert_eq!(start.data_band(), TncDataBand::B);
        assert!(start.digipeater());
        assert_eq!(
            start.into_address(),
            Ax25Address::new("W1AW", 7)?,
            "the callsign is stored in capitals"
        );
        assert_eq!(
            StartArgs::parse(&["W1AW", "a"])?.into_address(),
            Ax25Address::new("W1AW", 0)?,
            "the SSID is 0 unless it is given"
        );
        for invalid in ["", "TOOLONG", "W1-AW", "W1AW-7", "W1AW\n", "é"] {
            assert!(StartArgs::parse(&[invalid, "a"]).is_err(), "{invalid:?}");
        }
        for args in [
            vec![],
            vec!["W1AW"],
            vec!["W1AW", "c"],
            vec!["W1AW", "a", "16"],
            vec!["W1AW", "a", "seven"],
            vec!["W1AW", "a", "7", "loud"],
            vec!["W1AW", "a", "7", "digi", "extra"],
        ] {
            assert!(StartArgs::parse(&args).is_err(), "{args:?}");
        }
        Ok(())
    }

    #[test]
    fn parse_error_retains_numeric_and_domain_causes() {
        let numeric = parse_position("north", "0");
        assert!(
            matches!(numeric, Err(ArgumentError::Invalid {
            argument: Argument::Latitude, ref source, ..
        }) if source.downcast_ref::<std::num::ParseFloatError>().is_some()),
            "{numeric:?}"
        );
        let ssid = StartArgs::parse(&["W1AW", "a", "16"]);
        assert!(
            matches!(ssid, Err(ArgumentError::Invalid {
            argument: Argument::Ssid, ref source, ..
        }) if source.downcast_ref() == Some(&Ax25Error::InvalidSsid(16))),
            "{ssid:?}"
        );
        let domain = StartArgs::parse(&["W1-AW", "a"]);
        assert!(
            matches!(domain, Err(ArgumentError::Invalid {
            argument: Argument::Address, ref source, ..
        }) if source.downcast_ref::<Ax25Error>().is_some()),
            "{domain:?}"
        );
    }

    #[test]
    fn beacon_text_motion_and_object_domains_are_checked() -> TestResult {
        let position = PositionArgs::parse(&["35.25", "-97.75", "two", "words"])?;
        assert_eq!(
            position.comment.as_str(),
            "two words",
            "the words become one comment"
        );
        assert!(
            PositionArgs::parse(&["35.25"]).is_err(),
            "the longitude is missing"
        );
        let maximum = "c".repeat(CompressedPositionText::MAX_LEN);
        assert_eq!(
            CompressedPositionArgs::parse(&["35.25", "-97.75", &maximum])?
                .comment
                .as_str(),
            maximum,
            "the longest comment"
        );
        assert!(
            CompressedPositionArgs::parse(&["35.25", "-97.75", &format!("{maximum}c")]).is_err(),
            "one byte more does not fit"
        );
        let mice = MiceArgs::parse(&["35.25", "-97.75", "25", "90", ",ordinary", "status"])?;
        assert_eq!(mice.speed.as_knots(), 25, "speed in knots");
        assert_eq!(mice.course.as_degrees(), 90, "course in degrees");
        assert_eq!(
            mice.status_text.as_str(),
            ",ordinary status",
            "the words become one text"
        );
        assert!(
            MiceArgs::parse(&["35.25", "-97.75", "800", "90"]).is_err(),
            "the speed ends at 799 knots"
        );
        assert!(
            MiceArgs::parse(&["35.25", "-97.75", "25", "361"]).is_err(),
            "a course ends at 360 degrees"
        );
        assert!(
            MiceArgs::parse(&["35.25", "-97.75", "25", "90", "`telemetry"]).is_err(),
            "the text would be read as telemetry"
        );
        let motion = MotionArgs::parse(&["35.25", "-97.75", "55.5", "180"])?;
        assert_eq!(motion.speed, Speed::from_kmh(55.5)?, "speed in km/h");
        assert_eq!(motion.heading, Heading::new(180.0)?, "heading in degrees");
        assert!(
            MotionArgs::parse(&["35.25", "-97.75", "-5", "180"]).is_err(),
            "a speed is not negative"
        );
        assert!(
            MotionArgs::parse(&["35.25", "-97.75", "55", "NaN"]).is_err(),
            "a heading is a number"
        );
        let object = ObjectArgs::parse(&["CAMP", "35.26", "-97.74"])?;
        assert_eq!(object.name.as_str(), "CAMP", "name of the object");
        for name in ["TENCHARSXX", "CAMPé", "CAMP\n"] {
            assert!(
                ObjectArgs::parse(&[name, "35.26", "-97.74"]).is_err(),
                "{name:?}"
            );
        }
        Ok(())
    }
}
