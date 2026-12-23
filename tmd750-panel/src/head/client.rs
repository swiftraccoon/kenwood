//! The client's side of a conversation with the server.

use super::{Command, Memory, Reply};

/// How many bytes a reply line can have.
pub const MAX_LINE_LENGTH: usize = 1_024;

/// How many lines that do not belong to a command the client skips while it
/// looks for the answer.
pub const MAX_OTHER_LINES: usize = 16;

/// What the server has answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The command is done and has no result.
    Done,
    /// The firmware version from [`Command::Ping`], without the `V` in front.
    Version(String),
    /// What [`Command::MemDump`] or [`Command::MemRead`] has read.
    Memory(Memory),
    /// The contents of the file from [`Command::SdRead`].
    File(String),
}

/// A command that the server refuses, or an answer that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ClientError {
    /// The server refuses the command.
    #[error("{command} refused: {reason}")]
    Refused {
        /// The name of the command.
        command: &'static str,
        /// The reason in the words of the server.
        reason: String,
    },
    /// A reply has not the form that the command requires, or it is one line
    /// more than the [`MAX_OTHER_LINES`] that the client skips.
    #[error("unexpected reply to {command}: {line:?}")]
    UnexpectedReply {
        /// The name of the command.
        command: &'static str,
        /// The line.
        line: String,
    },
    /// A line has more than [`MAX_LINE_LENGTH`] bytes.
    #[error("the reply to {command} has a line of more than {MAX_LINE_LENGTH} bytes")]
    LineTooLong {
        /// The name of the command.
        command: &'static str,
    },
    /// A line is not UTF-8.
    #[error("the reply to {command} is not UTF-8")]
    InvalidUtf8 {
        /// The name of the command.
        command: &'static str,
    },
}

/// A conversation with the server, without the port.
///
/// The caller writes the bytes from [`send`](Self::send) to the port and gives
/// the bytes that it reads to [`receive`](Self::receive), until
/// [`answer`](Self::answer) returns something. How long to wait is the
/// caller's decision.
///
/// The server writes the prompt `> ` before and after every reply line; the
/// client removes it. After the `<cpu>,OK` of a GPS command the server sends
/// `<command>_r NG,<CPU>`, although it has carried the command out; the client
/// skips that line when it reads the next answer.
///
/// ```
/// use tmd750_panel::head::{Answer, Client, Command};
///
/// let mut client = Client::new();
/// assert_eq!(client.send(Command::Ping), b"cpuping p\r\n");
///
/// client.receive(b"> cpuping_r OK,P,V1.0");
/// assert_eq!(client.answer()?, None);
/// client.receive(b"2.000\r\n> ");
/// let version = Answer::Version("1.02.000".to_owned());
/// assert_eq!(client.answer()?, Some(version));
/// # Ok::<(), tmd750_panel::head::ClientError>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct Client {
    received: Vec<u8>,
    exchange: Option<Exchange>,
    /// The last command, if it is a GPS command whose second line can still
    /// come.
    answered_gps: Option<&'static str>,
}

/// A command whose answer is not complete.
#[derive(Debug, Clone)]
struct Exchange {
    command: Command,
    other_lines: usize,
    memory: Option<Memory>,
}

impl Client {
    /// A client that has sent nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a command and returns the line to write, with its CR LF.
    ///
    /// The client gives up a command that is still under way and skips late
    /// replies to it. The replies do not tell two commands of the same name, or
    /// two GPS commands, apart: there a late reply counts for the new command.
    pub fn send(&mut self, command: Command) -> Vec<u8> {
        let line = format!("{command}\r\n").into_bytes();
        self.exchange = Some(Exchange {
            command,
            other_lines: 0,
            memory: None,
        });
        line
    }

    /// Takes bytes that the server has sent, in pieces of any size.
    pub fn receive(&mut self, bytes: &[u8]) {
        self.received.extend_from_slice(bytes);
    }

    /// The answer to the command under way, `None` while it is incomplete and
    /// when no command is under way.
    ///
    /// [`Command::Exit`] has no reply; its answer is there at once.
    ///
    /// # Errors
    ///
    /// Returns a [`ClientError`] when the server refuses the command or its
    /// reply cannot be read. The command is no longer under way then.
    pub fn answer(&mut self) -> Result<Option<Answer>, ClientError> {
        let Some(mut exchange) = self.exchange.take() else {
            return Ok(None);
        };
        if exchange.command == Command::Exit {
            return Ok(Some(Answer::Done));
        }
        let name = exchange.command.name();
        while let Some(line) = self.next_line(name)? {
            let reply = Reply::from(line.as_str());
            if self.belongs_to_answered_gps(&reply) {
                self.answered_gps = None;
            } else if let Some(answer) = exchange.read(reply)? {
                self.answered_gps = exchange.command.gps_cpu().map(|_cpu| name);
                return Ok(Some(answer));
            }
        }
        self.exchange = Some(exchange);
        Ok(None)
    }

    fn belongs_to_answered_gps(&self, reply: &Reply) -> bool {
        matches!(reply, Reply::Refused { command, .. }
            if self.answered_gps.is_some_and(|name| command.eq_ignore_ascii_case(name)))
    }

    /// Takes the next line that holds more than a prompt out of the received
    /// bytes. CR and LF each end a line.
    fn next_line(&mut self, command: &'static str) -> Result<Option<String>, ClientError> {
        loop {
            let end = self
                .received
                .iter()
                .position(|byte| matches!(byte, b'\r' | b'\n'));
            let length = end.unwrap_or(self.received.len());
            if length > MAX_LINE_LENGTH {
                drop(self.received.drain(..length));
                return Err(ClientError::LineTooLong { command });
            }
            let Some(end) = end else {
                return Ok(None);
            };
            let line = self.received.drain(..=end).collect();
            let line =
                String::from_utf8(line).map_err(|_error| ClientError::InvalidUtf8 { command })?;
            let line = line
                .trim_start_matches(|character: char| character == '>' || character.is_whitespace())
                .trim_end();
            if !line.is_empty() {
                return Ok(Some(line.to_owned()));
            }
        }
    }
}

impl Exchange {
    /// Reads one line; returns the answer when the line completes it.
    fn read(&mut self, reply: Reply) -> Result<Option<Answer>, ClientError> {
        let name = self.command.name();
        let unexpected = ClientError::UnexpectedReply {
            command: name,
            line: reply.to_string(),
        };
        if !self.is_reply(&reply) {
            self.other_lines += 1;
            return if self.other_lines > MAX_OTHER_LINES {
                Err(unexpected)
            } else {
                Ok(None)
            };
        }
        match (&self.command, reply) {
            (_, Reply::Refused { reason, .. }) => Err(ClientError::Refused {
                command: name,
                reason,
            }),
            (Command::MemDump { .. }, Reply::Part { data, .. }) => {
                self.add_memory(&data).ok_or(unexpected)?;
                Ok(None)
            }
            (
                Command::MemDump { .. } | Command::MemRead { .. },
                Reply::Done {
                    data: Some(data), ..
                },
            ) => {
                self.add_memory(&data).ok_or(unexpected)?;
                Ok(self.memory.take().map(Answer::Memory))
            }
            (
                Command::Ping,
                Reply::Done {
                    data: Some(data), ..
                },
            ) => {
                let version = data.strip_prefix('V').unwrap_or(&data).trim();
                Ok(Some(Answer::Version(version.to_owned())))
            }
            (
                Command::SdRead { .. },
                Reply::Done {
                    data: Some(data), ..
                },
            ) => Ok(Some(Answer::File(data))),
            (
                Command::MemWrite { .. }
                | Command::SdMount
                | Command::SdUnmount
                | Command::SdWrite { .. }
                | Command::Audio { .. },
                Reply::Done { .. },
            ) => Ok(Some(Answer::Done)),
            (command, Reply::GpsDone { cpu }) if command.gps_cpu() == Some(cpu) => {
                Ok(Some(Answer::Done))
            }
            _ => Err(unexpected),
        }
    }

    /// Whether a line answers the command, well or not.
    fn is_reply(&self, reply: &Reply) -> bool {
        match reply {
            Reply::Done { command, .. }
            | Reply::Part { command, .. }
            | Reply::Refused { command, .. } => command.eq_ignore_ascii_case(self.command.name()),
            Reply::GpsDone { .. } => self.command.gps_cpu().is_some(),
            Reply::Other { .. } => false,
        }
    }

    /// Appends the values of a line; `None` when it holds no memory.
    fn add_memory(&mut self, data: &str) -> Option<()> {
        let part = Memory::from_data(data)?;
        match &mut self.memory {
            Some(memory) => memory.values.extend(part.values),
            None => self.memory = Some(part),
        }
        Some(())
    }
}

#[cfg(test)]
mod tests;
