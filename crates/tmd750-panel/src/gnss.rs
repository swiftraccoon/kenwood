//! The GNSS receiver of the panel.
//!
//! The receiver is at [`PORT`]: [`BAUD_RATE`] baud, eight data bits, no parity
//! and one stop bit. A command to it and its answer is a [`Sentence`] that ends
//! with CR LF; a [`Message`] is a sentence whose meaning is known.
//!
//! The program [`DAEMON`] starts the receiver. It takes the steps in
//! [`START`] and waits for [`ANSWER_TIMEOUT`] for a line that starts with
//! `$PAIR`. Then it takes the step [`ANSWERED`] and ends with status 0. When no
//! such line comes, or on a signal, it ends with status 1. It does not check
//! the rest of the line and has 1024 bytes for one.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use crate::Error;
use crate::gpio::Line;
use crate::value::{hexadecimal, invalid, number, ranged_number, switch, text_enum};

/// The path of the program that starts the receiver.
pub const DAEMON: &str = "/usr/bin/ex5240-head_gnss";
/// The serial port of the receiver.
pub const PORT: &str = "/dev/ttySTM5";
/// The speed of the port.
pub const BAUD_RATE: u32 = 115_200;
/// How long the program waits for a line of the receiver.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// How many bytes a sentence has at most without CR LF.
pub const MAX_SENTENCE_LENGTH: usize = 255;

/// One step of the program that starts the receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Step {
    /// Sets a line.
    Set {
        /// The line.
        line: Line,
        /// Whether the line is high afterwards.
        high: bool,
    },
    /// Waits.
    Wait(Duration),
}

/// What the program does before it waits for the receiver: a reset of 20 µs.
pub const START: [Step; 4] = [
    Step::Set {
        line: Line::GNSS_POWER,
        high: false,
    },
    Step::Set {
        line: Line::GNSS_RESET,
        high: false,
    },
    Step::Wait(Duration::from_micros(20)),
    Step::Set {
        line: Line::GNSS_RESET,
        high: true,
    },
];

/// What the program does when the receiver has sent a line.
pub const ANSWERED: Step = Step::Set {
    line: Line::GNSS_POWER,
    high: true,
};

ranged_number! {
    /// The number of a command or an answer. A sentence has it with three
    /// digits.
    pub struct Number(u16): "PAIR number", 0..=999;
}

/// A line of the form `$PAIR<number>[,<field>...]*<checksum>`.
///
/// `Display` writes the line without a line ending. `FromStr` reads it with or
/// without one. It fails with [`Error::InvalidValue`] when the line has another
/// form, [`Error::Checksum`] when the checksum is wrong, and the errors of
/// [`Self::new`].
///
/// ```
/// use tmd750_panel::gnss::{Number, Sentence};
///
/// let sentence = Sentence::new(Number::new(62)?, ["0", "1"])?;
/// assert_eq!(sentence.to_string(), "$PAIR062,0,1*3F");
/// assert_eq!("$PAIR062,0,1*3F\r\n".parse::<Sentence>()?, sentence);
/// # Ok::<(), tmd750_panel::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Sentence {
    number: Number,
    fields: Vec<String>,
}

impl Sentence {
    /// Combines a number with fields.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidValue`] when a field has a character that is
    /// not printable ASCII or is one of `$`, `*` and `,`, and
    /// [`Error::TooLong`] when the sentence is longer than
    /// [`MAX_SENTENCE_LENGTH`].
    pub fn new<T: Into<String>>(
        number: Number,
        fields: impl IntoIterator<Item = T>,
    ) -> Result<Self, Error> {
        let fields: Vec<String> = fields.into_iter().map(Into::into).collect();
        let fits = |byte| matches!(byte, b' '..=b'~') && !matches!(byte, b'$' | b'*' | b',');
        if let Some(field) = fields.iter().find(|field| !field.bytes().all(fits)) {
            return Err(invalid(
                "field",
                field,
                "printable ASCII without `$`, `*` and `,`",
            ));
        }
        let sentence = Self { number, fields };
        let length = sentence.to_string().len();
        if length > MAX_SENTENCE_LENGTH {
            return Err(Error::TooLong {
                field: "sentence",
                length,
                maximum: MAX_SENTENCE_LENGTH,
            });
        }
        Ok(sentence)
    }

    /// The number after `$PAIR`.
    #[must_use]
    pub const fn number(&self) -> Number {
        self.number
    }

    /// The fields after the number.
    #[must_use]
    pub fn fields(&self) -> &[String] {
        &self.fields
    }
}

impl fmt::Display for Sentence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut body = format!("PAIR{:03}", self.number);
        for field in &self.fields {
            body.push(',');
            body.push_str(field);
        }
        write!(formatter, "${body}*{:02X}", checksum(&body))
    }
}

impl FromStr for Sentence {
    type Err = Error;

    fn from_str(line: &str) -> Result<Self, Error> {
        let line = line.trim_end_matches(['\r', '\n']);
        let malformed = || invalid("line", line, "$PAIR, a number, fields, * and a checksum");
        let (body, received) = line
            .strip_prefix('$')
            .and_then(|line| line.rsplit_once('*'))
            .filter(|(_body, checksum)| checksum.len() == 2)
            .ok_or_else(malformed)?;
        let received = hexadecimal("checksum", received, 0..=u8::MAX)?;
        let mut fields = body.strip_prefix("PAIR").ok_or_else(malformed)?.split(',');
        let calculated = checksum(body);
        if received != calculated {
            return Err(Error::Checksum {
                received,
                calculated,
            });
        }
        let number = read_number(fields.next().unwrap_or_default())?;
        Self::new(number, fields)
    }
}

text_enum! {
    /// A kind of NMEA sentence. The text is its number in `$PAIR062`.
    pub enum NmeaSentence: "NMEA sentence" {
        /// Time, position and quality of the fix.
        Gga = "0",
        /// Latitude and longitude.
        Gll = "1",
        /// Satellites of the fix and its dilution of precision.
        Gsa = "2",
        /// Satellites in view.
        Gsv = "3",
        /// Time, date, position, course and speed.
        Rmc = "4",
        /// Course and speed.
        Vtg = "5",
    }
}

ranged_number! {
    /// How often the receiver sends an NMEA sentence. With 0 it never does.
    pub struct OutputRate(u8): "output rate", 0..=20;
}

text_enum! {
    /// Where the receiver takes corrections from. The text is the number in
    /// `$PAIR400`.
    pub enum DgpsMode: "DGPS mode" {
        /// Nowhere.
        None = "0",
        /// SBAS satellites: WAAS, EGNOS, GAGAN and MSAS.
        Sbas = "2",
        /// SLAS satellites.
        Slas = "3",
    }
}

ranged_number! {
    /// How many seconds the receiver sleeps.
    pub struct SleepTime(u32): "sleep time", 10..=62_208_000;
}

text_enum! {
    /// What the receiver says about a command. The text is the number in
    /// `$PAIR001`.
    pub enum Outcome: "outcome" {
        /// The receiver has accepted the command.
        Success = "0",
        /// The receiver is working on the command.
        Processing = "1",
        /// The command could not be sent.
        SendFailed = "2",
        /// The receiver does not support the command.
        Unsupported = "3",
        /// A parameter is missing or out of range, or the checksum is wrong.
        InvalidParameter = "4",
        /// The service in the receiver is busy.
        Busy = "5",
    }
}

/// A sentence whose meaning is known.
///
/// The conversions from and to a [`Sentence`] read and write it. Reading fails
/// with [`Error::UnknownCommand`] for any other sentence and for a known number
/// with another count of fields, and with the errors of the fields.
///
/// The program `ex5240-Head_main` of the panel sends the sentences
/// `PAIR033,0`, `PAIR062,<sentence>,1`, `PAIR066,1,0,1,0,1,0`, `PAIR400,0`,
/// `PAIR400,2`, `PAIR410,0`, `PAIR410,1` and `PAIR650,0`.
///
/// ```
/// use tmd750_panel::gnss::{Message, NmeaSentence, OutputRate, Sentence};
///
/// let message = Message::SetOutputRate {
///     sentence: NmeaSentence::Rmc,
///     rate: OutputRate::new(1)?,
/// };
/// let sentence = Sentence::from(message);
/// assert_eq!(sentence.to_string(), "$PAIR062,4,1*3B");
/// assert_eq!(Message::try_from(&sentence)?, message);
/// # Ok::<(), tmd750_panel::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Message {
    /// `$PAIR001,<number>,<outcome>` (`PAIR_ACK`) is the answer to a command.
    Acknowledge {
        /// The number of the command.
        command: Number,
        /// What the receiver says about it.
        outcome: Outcome,
    },
    /// `$PAIR033,<value>`. What the command does is unverified.
    Pair033(u8),
    /// `$PAIR062,<sentence>,<rate>` (`PAIR_COMMON_SET_NMEA_OUTPUT_RATE`) sets
    /// how often an NMEA sentence comes.
    SetOutputRate {
        /// The NMEA sentence.
        sentence: NmeaSentence,
        /// How often it comes.
        rate: OutputRate,
    },
    /// `$PAIR066,<GPS>,<GLONASS>,<Galileo>,<BeiDou>,<QZSS>,<NavIC>`
    /// (`PAIR_COMMON_SET_GNSS_SEARCH_MODE`) selects satellites; each field is
    /// 0 or 1.
    SetSystems {
        /// Whether to use GPS.
        gps: bool,
        /// Whether to use GLONASS.
        glonass: bool,
        /// Whether to use Galileo.
        galileo: bool,
        /// Whether to use `BeiDou`.
        beidou: bool,
        /// Whether to use QZSS.
        qzss: bool,
        /// Whether to use `NavIC`.
        navic: bool,
    },
    /// `$PAIR400,<mode>` (`PAIR_DGPS_SET_MODE`) selects the source of
    /// corrections.
    SetDgpsMode(DgpsMode),
    /// `$PAIR410,<0|1>` (`PAIR_SBAS_ENABLE`) turns the search for SBAS
    /// satellites off or on.
    SetSbas(bool),
    /// `$PAIR650,<seconds>` (`PAIR_LOW_POWER_ENTRY_RTC_MODE`) puts the
    /// receiver to sleep.
    Sleep {
        /// How long the receiver sleeps, `None` for a sleep without a timer: a
        /// 0 in the sentence.
        time: Option<SleepTime>,
    },
}

impl From<Message> for Sentence {
    fn from(message: Message) -> Self {
        let flag = |on: bool| u8::from(on).to_string();
        let (number, fields) = match message {
            Message::Acknowledge { command, outcome } => {
                (1, vec![format!("{command:03}"), outcome.to_string()])
            }
            Message::Pair033(value) => (33, vec![value.to_string()]),
            Message::SetOutputRate { sentence, rate } => {
                (62, vec![sentence.to_string(), rate.to_string()])
            }
            Message::SetSystems {
                gps,
                glonass,
                galileo,
                beidou,
                qzss,
                navic,
            } => (
                66,
                [gps, glonass, galileo, beidou, qzss, navic]
                    .map(flag)
                    .to_vec(),
            ),
            Message::SetDgpsMode(mode) => (400, vec![mode.to_string()]),
            Message::SetSbas(on) => (410, vec![flag(on)]),
            Message::Sleep { time } => (650, vec![time.map_or(0, SleepTime::get).to_string()]),
        };
        Self {
            number: Number(number),
            fields,
        }
    }
}

impl TryFrom<&Sentence> for Message {
    type Error = Error;

    fn try_from(sentence: &Sentence) -> Result<Self, Error> {
        let fields: Vec<&str> = sentence.fields.iter().map(String::as_str).collect();
        match (sentence.number.get(), fields.as_slice()) {
            (1, [command, outcome]) => Ok(Self::Acknowledge {
                command: read_number(command)?,
                outcome: outcome.parse()?,
            }),
            (33, [value]) => Ok(Self::Pair033(number("value", value, 0..=u8::MAX)?)),
            (62, [sentence, rate]) => Ok(Self::SetOutputRate {
                sentence: sentence.parse()?,
                rate: rate.parse()?,
            }),
            (66, [gps, glonass, galileo, beidou, qzss, navic]) => Ok(Self::SetSystems {
                gps: switch("GPS", gps)?,
                glonass: switch("GLONASS", glonass)?,
                galileo: switch("Galileo", galileo)?,
                beidou: switch("BeiDou", beidou)?,
                qzss: switch("QZSS", qzss)?,
                navic: switch("NavIC", navic)?,
            }),
            (400, [mode]) => Ok(Self::SetDgpsMode(mode.parse()?)),
            (410, [on]) => Ok(Self::SetSbas(switch("SBAS", on)?)),
            (650, ["0"]) => Ok(Self::Sleep { time: None }),
            (650, [seconds]) => Ok(Self::Sleep {
                time: Some(seconds.parse()?),
            }),
            _ => Err(Error::UnknownCommand {
                command: sentence.to_string(),
            }),
        }
    }
}

/// Reads a number with three digits.
fn read_number(text: &str) -> Result<Number, Error> {
    if text.len() == 3 && text.bytes().all(|byte| byte.is_ascii_digit()) {
        text.parse()
    } else {
        Err(invalid("PAIR number", text, "a number with three digits"))
    }
}

/// The exclusive or of all bytes between `$` and `*`.
fn checksum(body: &str) -> u8 {
    body.bytes().fold(0, |sum, byte| sum ^ byte)
}

#[cfg(test)]
mod tests;
