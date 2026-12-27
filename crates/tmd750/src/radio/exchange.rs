//! How a command is sent and answered.
//!
//! The radio answers the commands of a port one after the other. Three things
//! make it uncertain which of them an answer belongs to:
//!
//! - The `?` for a line that the radio does not know goes to the port that used
//!   a known command last. So a `?` can come for the line of another program.
//! - What a stopped program has left at the port stands in front of the next
//!   line, and the radio refuses the two together.
//! - After a change of the volume, and after some of the lines that it refuses,
//!   the radio answers the next command twice.
//!
//! In these cases an `ID` follows the command. It changes nothing, and the
//! radio always answers it. Everything that comes before that answer belongs to
//! the command or to something earlier.

use std::time::Duration;

use kenwood_transport::Transport;

use super::receive::{Wait, discarded, is_dv_data};
use super::{
    BLUETOOTH_WRITE_TIMEOUT, DEFAULT_TIMEOUT, FIRST_REPLY_TIMEOUT, ProtocolState, RELEASE_TIMEOUT,
    Radio, value_in,
};
use crate::error::{Error, ProtocolError, TimeoutOperation};
use crate::pc_output::PcOutput;
use crate::protocol::cat::{Command, Response};
use crate::types::RadioModel;

/// The time from an `N` until a change is sent again.
///
/// The first one has ended a scan, if there was one. The radio refuses changes
/// for up to 20 ms after that. This was tried with firmware 1.02 and 1.03 in an
/// emulator.
const SCAN_END: Duration = Duration::from_millis(50);

/// A command whose reply was not read, because the future that waited for it
/// was dropped.
#[derive(Debug, Clone)]
pub(super) struct Unanswered {
    command: Command,
    /// The wait for the reply, or `None` when the command was not completely
    /// written.
    wait: Option<Wait>,
}

/// What a wait for a reply ends with.
#[derive(Debug)]
struct Awaited<'a> {
    command: &'a Command,
    /// The first answer, when an `ID` was sent after it. It is the reply to the
    /// command unless another one comes before that of the `ID`.
    first: Option<Response>,
}

impl Awaited<'_> {
    /// The reply to the command, if the wait ends with `response`.
    fn reply(&self, response: &Response) -> Option<Response> {
        let is_identify = matches!(self.command, Command::Identify);
        match (&self.first, response) {
            // This one, too, is for another line.
            (Some(_), Response::Rejected) => None,
            (Some(_), Response::NotAvailable) if is_identify => None,
            (Some(first), Response::Identity { .. }) if !is_identify => Some(first.clone()),
            _ => self.command.correlates(response).then(|| response.clone()),
        }
    }

    /// The reply at the end of `line`, and the D-STAR data in front of it that came
    /// without a line end.
    ///
    /// A reply without a space, such as `RX`, is not looked for: a text can end
    /// with such letters.
    fn reply_after_data<'a>(&self, line: &'a [u8]) -> Option<(&'a [u8], Response)> {
        (1..line.len()).rev().find_map(|start| {
            let (data, end) = line.split_at(start);
            let has_values = |name: &str| {
                end.strip_prefix(name.as_bytes())
                    .is_some_and(|rest| rest.starts_with(b" "))
            };
            if !has_values(self.command.name().as_str()) && !has_values("ID") {
                return None;
            }
            let reply = self.reply(&Response::from_bytes(end).ok()?)?;
            Some((data, reply))
        })
    }

    /// Whether `line`, which cannot be read, is the reply to the command all the
    /// same.
    fn is_named_in(&self, line: &[u8]) -> bool {
        line.strip_prefix(self.command.name().as_str().as_bytes())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(b" "))
    }
}

impl<T: Transport> Radio<T> {
    /// Send one command and return the reply that answers it.
    pub(crate) async fn command(&mut self, command: &Command) -> Result<Response, Error> {
        self.ready().await?;
        self.exchange(command).await
    }

    /// Finish what dropped futures have left, and check that the radio takes
    /// commands.
    ///
    /// This ends the transmission of a dropped [`Self::transmit_until`], and waits
    /// for the reply to a dropped command, which it discards.
    pub(crate) async fn ready(&mut self) -> Result<(), Error> {
        if self.release_owed || self.unanswered.is_some() {
            // On the heap, because the future of every method holds this one.
            Box::pin(self.finish_dropped()).await?;
        }
        self.require_cat()
    }

    async fn finish_dropped(&mut self) -> Result<(), Error> {
        if self.release_owed {
            self.release(None).await?;
        }
        let Some(Unanswered { command, wait }) = self.unanswered.as_deref().cloned() else {
            return Ok(());
        };
        let answer = match wait {
            Some(wait) => self.answer(&command, wait.resumed()).await,
            // A part of its line can stand at the port.
            None => self.ask(&Command::Identify).await,
        };
        match answer {
            Err(error) if self.protocol_state == ProtocolState::CatUncertain => Err(error),
            _ => Ok(()),
        }
    }

    /// Read the model (`ID`), also after a command that was not answered. When the
    /// radio answers, it takes commands again.
    pub(crate) async fn read_model(&mut self) -> Result<RadioModel, Error> {
        if self.release_owed {
            self.release(None).await?;
        }
        self.require_normal_operation()?;
        let command = Command::Identify;
        let response = self.exchange(&command).await?;
        value_in(&response, command.name(), |response| match response {
            Response::Identity { model } => Some(*model),
            _ => None,
        })
    }

    /// Send `RX` at once, also after a command that was not answered, and return
    /// its reply.
    pub(crate) async fn release_command(&mut self) -> Result<Response, Error> {
        self.require_normal_operation()?;
        self.exchange(&Command::Receive).await
    }

    /// Send `command` and return the reply that answers it.
    pub(super) async fn exchange(&mut self, command: &Command) -> Result<Response, Error> {
        let response = self.ask(command).await?;
        if command.is_sent_again_after(&response) {
            if matches!(response, Response::NotAvailable) && !matches!(command, Command::Receive) {
                tokio::time::sleep(SCAN_END).await;
            }
            return self.ask(command).await;
        }
        Ok(response)
    }

    /// Send `command` once and return the reply that answers it.
    async fn ask(&mut self, command: &Command) -> Result<Response, Error> {
        // On the heap, because the future of every method holds this one.
        Box::pin(async {
            let wait = self.send(command).await?;
            self.answer(command, wait).await
        })
        .await
    }

    /// Write `command` and begin the wait for its reply.
    ///
    /// The connection is not usable until [`Self::answer`] has returned a reply.
    async fn send(&mut self, command: &Command) -> Result<Wait, Error> {
        self.protocol_state = ProtocolState::CatUncertain;
        self.unanswered = Some(Box::new(Unanswered {
            command: command.clone(),
            wait: None,
        }));
        let timeout = self.reply_timeout(command);
        if let Err(error) = self.write_all(&command.encode()).await {
            self.unanswered = None;
            return Err(error);
        }
        let wait = Wait::new(TimeoutOperation::Command(command.name()), timeout);
        if let Some(unanswered) = &mut self.unanswered {
            unanswered.wait = Some(wait.clone());
        }
        Ok(wait)
    }

    /// Read the reply to `command`, which [`Self::send`] wrote, and send an `ID`
    /// after it when the reply can belong to something else, or when the radio
    /// answers the next command twice.
    async fn answer(&mut self, command: &Command, wait: Wait) -> Result<Response, Error> {
        let awaited = Awaited {
            command,
            first: None,
        };
        let first = self.await_reply(&awaited, wait).await?;
        let is_doubtful = match first {
            Response::Rejected => true,
            // What stood in front of it was the beginning of a command.
            Response::NotAvailable => matches!(command, Command::Identify),
            _ => false,
        };
        if !is_doubtful && !command.sets_volume() {
            return Ok(first);
        }
        let wait = self.send(&Command::Identify).await?;
        let awaited = Awaited {
            command,
            first: Some(first),
        };
        self.await_reply(&awaited, wait).await
    }

    /// Read until a line ends the wait. After this the next command can be sent.
    async fn await_reply(
        &mut self,
        awaited: &Awaited<'_>,
        mut wait: Wait,
    ) -> Result<Response, Error> {
        let reply = self.read_reply(awaited, &mut wait).await;
        self.unanswered = None;
        match reply {
            Err(Error::Timeout { .. }) => self.is_silent = true,
            Err(
                Error::Transport(_) | Error::Protocol(ProtocolError::UnexpectedIdentity { .. }),
            ) => {}
            // Also a reply that cannot be read is a whole line.
            _ => {
                self.is_silent = false;
                self.mark_cat_ready();
            }
        }
        reply
    }

    async fn read_reply(
        &mut self,
        awaited: &Awaited<'_>,
        wait: &mut Wait,
    ) -> Result<Response, Error> {
        loop {
            let line = self.reply_line(wait).await?;
            let read = Response::from_bytes(&line);
            if let Ok(response) = &read
                && let Some(reply) = awaited.reply(response)
            {
                return Ok(reply);
            }
            if let Some((data, reply)) = awaited.reply_after_data(&line) {
                self.keep(PcOutput::DvData(data.to_vec()));
                return Ok(reply);
            }
            match read {
                Err(error @ ProtocolError::UnexpectedIdentity { .. }) => return Err(error.into()),
                Err(error) if awaited.is_named_in(&line) => return Err(error.into()),
                read if is_dv_data(&read) => self.keep(PcOutput::DvData(line)),
                _ => discarded(&line),
            }
            wait.go_on()?;
        }
    }

    /// How long the reply to `command` may take. Uses up what
    /// [`Self::set_next_reply_timeout`] has set.
    pub(super) fn reply_timeout(&mut self, command: &Command) -> Duration {
        let usual = match self.timeout {
            Some(timeout) => timeout,
            None if self.is_silent => FIRST_REPLY_TIMEOUT,
            None => DEFAULT_TIMEOUT,
        };
        // By the name, so that it holds for a line of the caller, too.
        let least = match command.name().as_str() {
            "BT" if command.is_write() => BLUETOOTH_WRITE_TIMEOUT,
            "RX" => RELEASE_TIMEOUT,
            _ => Duration::ZERO,
        };
        let next = self.next_reply_timeout.take().unwrap_or_default();
        usual.max(least).max(next)
    }
}
