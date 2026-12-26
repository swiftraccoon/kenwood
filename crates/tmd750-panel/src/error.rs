//! The error of the parsers and constructors.

/// A text, a number or a file that has not the form of its type.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A line is no command of the program.
    #[error("unknown command {command:?}")]
    UnknownCommand {
        /// The name of the command, or the whole line when the program has
        /// a command of that name with other arguments.
        command: String,
    },
    /// A command has too few or too many arguments.
    #[error("{command} takes {expected} arguments, not {actual}")]
    ArgumentCount {
        /// The command.
        command: &'static str,
        /// How many arguments the command takes.
        expected: usize,
        /// How many arguments the line has.
        actual: usize,
    },
    /// A text has no value for a field.
    #[error("{field} is missing")]
    Missing {
        /// The name of the field.
        field: &'static str,
    },
    /// A text is not a value of its field.
    #[error("{field} {value:?} is not {expected}")]
    InvalidValue {
        /// What the text stands for.
        field: &'static str,
        /// The text.
        value: String,
        /// What the field takes.
        expected: &'static str,
    },
    /// A text that can be secret is not a value of its field.
    #[error("{field} is not {expected}")]
    InvalidSecret {
        /// What the text stands for.
        field: &'static str,
        /// What the field takes.
        expected: &'static str,
    },
    /// A text is longer than its field.
    #[error("{field} has {length} bytes, more than {maximum}")]
    TooLong {
        /// What the text stands for.
        field: &'static str,
        /// How many bytes the text has.
        length: usize,
        /// How many bytes the field takes.
        maximum: usize,
    },
    /// A number is outside the range of its field.
    #[error("{field} {value} is outside {minimum} to {maximum}")]
    OutOfRange {
        /// What the number stands for.
        field: &'static str,
        /// The number.
        value: i64,
        /// The smallest number that the field takes.
        minimum: i64,
        /// The largest number that the field takes.
        maximum: i64,
    },
    /// The checksum of a line is not that of its text.
    #[error("the checksum is {received:02X}, not {calculated:02X}")]
    Checksum {
        /// The checksum in the line.
        received: u8,
        /// The checksum of the text.
        calculated: u8,
    },
    /// A name occurs more than once in a list in which it can occur only once.
    #[error("{name} occurs more than once")]
    Duplicate {
        /// The name.
        name: String,
    },
    /// A line of a file is wrong.
    #[error("line {number}: {error}")]
    Line {
        /// The number of the line; the first one is 1.
        number: usize,
        /// What is wrong.
        error: Box<Self>,
    },
    /// Bytes are not a text.
    #[error("the bytes are not {encoding} text")]
    InvalidEncoding {
        /// The encoding that the text has to have.
        encoding: &'static str,
    },
    /// Binary data does not start with the name of its format.
    #[error("the data does not start with {format}")]
    WrongFormat {
        /// The name of the format.
        format: &'static str,
    },
    /// Binary data ends before its last value.
    #[error("the data ends too early")]
    Truncated,
    /// Binary data goes on after its last value.
    #[error("{count} bytes follow the end of the data")]
    TrailingBytes {
        /// The number of these bytes.
        count: usize,
    },
}
