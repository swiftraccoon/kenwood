//! How a command is sent and answered.
//!
//! The radio answers the commands of a port one after the other. Some things
//! make it uncertain which of them an answer belongs to, and what it means:
//!
//! - The `?` for a line that the radio does not know goes to the port that used
//!   a known command last. So a `?` can come for the line of another program.
//! - What a stopped program has left at the port stands in front of the next
//!   line, and the radio refuses the two together.
//! - After a change of the volume, and after some of the lines that it refuses,
//!   the radio carries out the next command twice, whichever port that comes
//!   from, and answers each time. One answer can be an `N`, although the
//!   command was carried out. The second one can come after the next command
//!   was sent.
//! - For some 15 ms after a change of the volume at one port, the radio can put
//!   a command from another port aside. It carries that out when the next
//!   command comes, and answers both at the port of the next one. This was
//!   tried with firmware 1.02 and 1.03 in an emulator.
//!
//! So a [`Question`] follows an answer that does not confirm the command, and a
//! command that is not answered soon. Everything that comes before the answer
//! to it belongs to the command or to something earlier. It changes nothing, so
//! another one follows when the radio has put that aside as well.
//!
//! The radio can answer the question first, and then the command that it had
//! put aside. A command that does more the second time is not sent again, so
//! the other question follows it at once: the answer comes before the one to
//! that.
//!
//! The answer to the command can be there before the one to the question. Then
//! that one comes later, and must not end the wait for the next command. So the
//! next command is followed by the other question.

use std::time::Duration;

use kenwood_transport::Transport;
use tokio::time::Instant;

use super::beacon::Beacon;
use super::receive::{Wait, discarded, is_dv_data};
use super::roles::ToPutBack;
use super::{
    BLUETOOTH_WRITE_TIMEOUT, DEFAULT_TIMEOUT, FIRST_REPLY_TIMEOUT, ProtocolState, RELEASE_TIMEOUT,
    RESET_TIMEOUT, Radio, Transmission, value_in,
};
use crate::error::{CommandName, Error, ProtocolError, TimeoutOperation};
use crate::pc_output::PcOutput;
use crate::protocol::cat::{Command, Response};
use crate::types::{BandControl, RadioModel};

/// The time from an `N` until a change is sent again.
///
/// The first one has ended a scan, if there was one. The radio refuses changes
/// for up to 20 ms after that. This was tried with firmware 1.02 and 1.03 in an
/// emulator.
pub(super) const SCAN_END: Duration = Duration::from_millis(50);

/// How long the bands have to stay as they are before a command that the radio
/// never answers while someone tunes it.
///
/// The radio was busy for up to 37 ms after a click of the tuning dial or a key
/// that selects how a band is tuned, and for up to 72 ms after 100 steps from
/// another port. This was tried with firmware 1.02 and 1.03 in an emulator.
pub(super) const TUNING_TIME: Duration = Duration::from_millis(80);

/// How often the bands are read at most to see that. When they are still not at
/// rest, the radio is scanning, or someone goes on turning the dial.
pub(super) const TUNING_LOOKS: u32 = 12;

/// How long a command waits for its answer before a [`Question`] follows it,
/// and that one before the next.
///
/// The radio answers most commands within some milliseconds. When one takes
/// longer, the question is answered after it.
pub(super) const PATIENCE: Duration = Duration::from_millis(300);

/// How often a command is sent at most when the radio answers the [`Question`]
/// after it and not the command. Also how many questions follow a command at
/// most.
const TRIES: usize = 3;

/// What the radio says of its bands at one moment.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Look {
    pub(super) roles: BandControl,
    /// The reply with the frequency of the control band.
    pub(super) tuned: Response,
}

/// A reading that changes nothing and that the radio answers at any time. It
/// follows a command to find out whether the radio has answered that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Question {
    /// `ID`.
    Model,
    /// `TY`.
    Type,
}

impl Question {
    const fn command(self) -> Command {
        match self {
            Self::Model => Command::Identify,
            Self::Type => Command::RadioType,
        }
    }

    /// The one to ask while an answer to this one can still come.
    const fn other(self) -> Self {
        match self {
            Self::Model => Self::Type,
            Self::Type => Self::Model,
        }
    }
}

/// A command whose reply was not read, because the future that waited for it
/// was dropped.
#[derive(Debug, Clone)]
pub(super) struct Unanswered {
    command: Command,
    /// The wait for the reply, or `None` when the command was not completely
    /// written.
    wait: Option<Wait>,
}

/// The wait for the answer to a command.
#[derive(Debug)]
struct Awaited<'a> {
    command: &'a Command,
    /// What follows the command. The wait ends with the first answer to that at the
    /// latest.
    question: Question,
    /// How often that was sent.
    asked: usize,
    /// Whether it was answered.
    is_answered: bool,
    /// The answer so far. Until it confirms the command, another one can take its
    /// place.
    answer: Option<Response>,
}

impl<'command> Awaited<'command> {
    const fn new(command: &'command Command, question: Question) -> Self {
        Self {
            command,
            question,
            asked: 0,
            is_answered: false,
            answer: None,
        }
    }

    /// Whether the radio has said that it carried out the command.
    fn is_confirmed(&self) -> bool {
        self.answer
            .as_ref()
            .is_some_and(|answer| self.command.is_confirmed_by(answer))
    }

    /// Whether `response` answers the command or the question after it.
    fn concerns(&self, response: &Response) -> bool {
        self.command.correlates(response)
            || self.asked > 0 && self.question.command().correlates(response)
    }

    /// Take in a response that [concerns](Self::concerns) the command. Returns
    /// whether the wait ends with it.
    fn take(&mut self, response: Response) -> bool {
        if self.asked > 0 {
            if !self.command.correlates(&response) {
                self.is_answered = true;
                return true;
            }
            // Such a `?` is for another line, and the radio can answer twice.
            if self.is_confirmed() || matches!(response, Response::Rejected) {
                return false;
            }
        }
        self.answer = Some(response);
        self.asked == 0 || self.is_confirmed()
    }

    /// Whether an answer to the question can come after the end of the wait.
    fn leaves_an_answer(&self) -> bool {
        // The radio answers what follows a change of the volume twice, and what
        // follows some of the lines that it refuses.
        let comes_twice = self.command.sets_volume() || matches!(self.command, Command::Raw { .. });
        self.asked > usize::from(self.is_answered && !comes_twice)
    }

    /// The response at the end of `line`, and the D-STAR data in front of it that
    /// came without a line end.
    ///
    /// A response without a space, such as `RX`, is not looked for, nor a `TY` with
    /// a type of another form than `K,2,1`: a text can end with such letters.
    fn response_after_data<'a>(&self, line: &'a [u8]) -> Option<(&'a [u8], Response)> {
        let names = [self.command.name(), self.question.command().name()];
        (1..line.len()).rev().find_map(|start| {
            let (data, end) = line.split_at(start);
            let has_values = |name: &CommandName| {
                end.strip_prefix(name.as_str().as_bytes())
                    .is_some_and(|rest| rest.starts_with(b" "))
            };
            if !names.iter().any(has_values) {
                return None;
            }
            let response = Response::from_bytes(end).ok()?;
            if matches!(&response, Response::RadioType(text) if text.model_code().is_none()) {
                return None;
            }
            self.concerns(&response).then_some((data, response))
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
    /// commands. After a transmission, put back the control band and the display if
    /// the radio takes that now.
    pub(crate) async fn ready(&mut self) -> Result<(), Error> {
        self.ready_but_lent().await?;
        let is_over = self.transmission == Transmission::Ended && self.beacon == Beacon::Over;
        if is_over && self.to_put_back != ToPutBack::NOTHING {
            Box::pin(self.put_back_or_later(Duration::ZERO)).await?;
        }
        Ok(())
    }

    /// [`Self::ready`] before the bands get other roles: an error when the radio
    /// does not take back what an earlier call has lent it.
    ///
    /// The refusal can be the end of a scan. The next change would be taken, and
    /// the radio would transmit on whatever frequency the scan has reached.
    pub(super) async fn ready_with_all_back(&mut self) -> Result<(), Error> {
        self.ready_but_lent().await?;
        self.put_back().await
    }

    /// [`Self::ready`] without putting anything back.
    ///
    /// This sends the end of a transmission that [is owed](Transmission::EndOwed),
    /// and waits for the reply to a dropped command, which it discards.
    pub(super) async fn ready_but_lent(&mut self) -> Result<(), Error> {
        if self.transmission == Transmission::EndOwed || self.unanswered.is_some() {
            // On the heap, because the future of every method holds this one.
            Box::pin(self.finish_dropped()).await?;
        }
        self.require_cat()
    }

    async fn finish_dropped(&mut self) -> Result<(), Error> {
        if self.transmission == Transmission::EndOwed {
            self.release().await?;
        }
        let Some(Unanswered { command, wait }) = self.unanswered.as_deref().cloned() else {
            return Ok(());
        };
        if command == self.question.command() {
            // It can have been sent more than once.
            self.question = self.question.other();
        }
        let answer = match wait {
            Some(wait) => self.answer(&command, wait.resumed()).await.map(drop),
            // A part of its line can stand at the port.
            None => self.ask_now(&Command::Identify).await.map(drop),
        };
        match answer {
            Err(error) if self.protocol_state == ProtocolState::CatUncertain => Err(error),
            _ => Ok(()),
        }
    }

    /// Read the model (`ID`), also after a command that was not answered. When the
    /// radio answers, it takes commands again.
    pub(crate) async fn read_model(&mut self) -> Result<RadioModel, Error> {
        if self.transmission == Transmission::EndOwed {
            self.release().await?;
        }
        self.require_normal_operation()?;
        let command = Command::Identify;
        let response = self.exchange(&command).await?;
        value_in(&response, command.name(), |response| match response {
            Response::Identity { model } => Some(*model),
            _ => None,
        })
    }

    /// [`Self::ready`], and wait until nobody tunes the radio.
    ///
    /// A command that [needs that](Command::needs_a_band_at_rest) looks again. A
    /// method calls this before it reads what has to hold for such a command, so
    /// that little time passes between the two.
    pub(super) async fn ready_at_rest(&mut self) -> Result<(), Error> {
        self.ready().await?;
        let _at_rest = self.await_rest().await?;
        Ok(())
    }

    /// Check that the bands stay as they are for [`TUNING_TIME`] from now on, and
    /// return what the radio has said of them last.
    ///
    /// What was seen before does not count: until a moment ago the other band can
    /// have been the control band, and someone can have tuned that.
    pub(super) async fn require_rest(&mut self) -> Result<Look, Error> {
        self.tuned_since = None;
        self.await_rest().await?.ok_or(Error::BeingTuned)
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

    /// Wait until the bands have stayed as they are for [`TUNING_TIME`]. Returns
    /// the last look at them, or `None` when they are still not at rest.
    ///
    /// This does not wait for the end of a scan. The radio answers `N` then, and
    /// ends it.
    pub(super) async fn await_rest(&mut self) -> Result<Option<Look>, Error> {
        for _ in 0..TUNING_LOOKS {
            let Some(look) = self.look().await? else {
                return Ok(None);
            };
            let now = Instant::now();
            let since = match &self.tuned_since {
                Some((before, since)) if *before == look => *since,
                _ => now,
            };
            self.tuned_since = Some((look.clone(), since));
            let at_rest = since + TUNING_TIME;
            if at_rest <= now {
                return Ok(Some(look));
            }
            tokio::time::sleep_until(at_rest).await;
        }
        Ok(None)
    }

    /// Read the roles of the bands, and then the frequency of the control band.
    /// Returns `None` when the radio does not name the roles.
    pub(super) async fn look(&mut self) -> Result<Option<Look>, Error> {
        let Response::BandControl(roles) = self.ask_now(&Command::GetBandControl).await? else {
            return Ok(None);
        };
        let band = roles.control;
        let tuned = self.ask_now(&Command::GetFrequency { band }).await?;
        Ok(Some(Look { roles, tuned }))
    }

    /// Send `command`, when the radio can take it, and return the reply that
    /// answers it.
    async fn ask(&mut self, command: &Command) -> Result<Response, Error> {
        if command.needs_a_band_at_rest() {
            // First, so that little time passes after the look at the bands.
            let _is_out = self.await_beacon().await?;
            // On the heap, because the future of every method holds this one.
            let _at_rest = Box::pin(self.await_rest()).await?;
        }
        self.ask_now(command).await
    }

    /// Send `command` and return the reply that answers it. A change
    /// [waits for a beacon](Command::waits_for_a_beacon) first.
    ///
    /// When the reply was lost, the command is sent again, unless it would do more
    /// the second time.
    pub(super) async fn ask_now(&mut self, command: &Command) -> Result<Response, Error> {
        // On the heap, because the future of every method holds this one.
        Box::pin(async {
            if command.waits_for_a_beacon() {
                let _is_out = self.await_beacon().await?;
            }
            let tries = if command.may_be_repeated() { TRIES } else { 1 };
            for _ in 0..tries {
                self.take_arrived().await;
                let wait = self.send(command).await?;
                if let Some(reply) = self.answer(command, wait).await? {
                    return Ok(reply);
                }
                tracing::debug!(command = %command.name(), "the reply to a command was lost");
            }
            Err(Error::Timeout {
                operation: TimeoutOperation::Command(command.name()),
                timeout: PATIENCE,
            })
        })
        .await
    }

    /// [`Self::ask_now`], and return what `extract` finds in the reply.
    pub(super) async fn ask_for<V>(
        &mut self,
        command: &Command,
        extract: fn(&Response) -> Option<V>,
    ) -> Result<V, Error> {
        let response = self.ask_now(command).await?;
        value_in(&response, command.name(), extract)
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

    /// Read the reply to `command`, which [`Self::send`] wrote.
    ///
    /// Returns `None` when the radio has answered the [`Question`] after it and not
    /// the command, and the other question as well if the command does more the
    /// second time.
    async fn answer(&mut self, command: &Command, wait: Wait) -> Result<Option<Response>, Error> {
        let mut awaited = Awaited::new(command, self.question);
        let mut answered = self.await_answer_and_ask(&mut awaited, wait).await;
        if answered.is_ok() && awaited.answer.is_none() && !command.may_be_repeated() {
            // The radio can have put the command aside until the question came.
            self.question = self.question.other();
            awaited = Awaited::new(command, self.question);
            answered = self.ask_after(&mut awaited, None).await;
        }
        if awaited.leaves_an_answer() {
            self.question = self.question.other();
        }
        answered.map(|()| awaited.answer)
    }

    /// Read until the wait for a command ends. The question follows the command
    /// when no reply comes for a while, when the reply does not confirm what was
    /// sent, and when the radio answers the next command twice.
    async fn await_answer_and_ask(
        &mut self,
        awaited: &mut Awaited<'_>,
        wait: Wait,
    ) -> Result<(), Error> {
        let command = awaited.command;
        let is_late = if self.is_silent || command.can_silence_the_port() {
            self.await_answer(awaited, wait.clone()).await?;
            false
        } else {
            !self.await_answer_soon(awaited, &wait).await?
        };
        if awaited.is_confirmed() && !command.sets_volume() {
            return Ok(());
        }
        // A command that is late still has the time that it had.
        self.ask_after(awaited, is_late.then_some(wait)).await
    }

    /// Send the question after a command, and read until the radio answers it or
    /// confirms the command. This takes `whole` at most, or the usual time.
    async fn ask_after(
        &mut self,
        awaited: &mut Awaited<'_>,
        mut whole: Option<Wait>,
    ) -> Result<(), Error> {
        let question = awaited.question.command();
        for _ in 1..TRIES {
            let sent = self.send(&question).await?;
            awaited.asked += 1;
            let wait = whole.get_or_insert(sent);
            if self.await_answer_soon(awaited, wait).await? {
                return Ok(());
            }
        }
        let sent = self.send(&question).await?;
        awaited.asked += 1;
        self.await_answer(awaited, whole.unwrap_or(sent)).await
    }

    /// [`Self::await_answer`], for [`PATIENCE`] at most. Returns whether that was
    /// enough. The radio can be busy with a command from another port.
    async fn await_answer_soon(
        &mut self,
        awaited: &mut Awaited<'_>,
        wait: &Wait,
    ) -> Result<bool, Error> {
        let part = wait.part(PATIENCE);
        let is_part = part.is_some();
        let answered = self
            .await_answer(awaited, part.unwrap_or_else(|| wait.clone()))
            .await;
        if is_part && matches!(answered, Err(Error::Timeout { .. })) {
            self.is_silent = false;
            return Ok(false);
        }
        answered.map(|()| true)
    }

    /// Read until a line ends the wait. After this the next command can be sent.
    async fn await_answer(
        &mut self,
        awaited: &mut Awaited<'_>,
        mut wait: Wait,
    ) -> Result<(), Error> {
        let answered = self.read_answer(awaited, &mut wait).await;
        self.unanswered = None;
        match answered {
            Err(Error::Timeout { .. }) => self.is_silent = true,
            Err(
                Error::Transport(_)
                | Error::Starting
                | Error::Protocol(ProtocolError::UnexpectedIdentity { .. }),
            ) => {}
            // Also a reply that cannot be read is a whole line.
            _ => {
                self.is_silent = false;
                self.mark_cat_ready();
            }
        }
        answered
    }

    async fn read_answer(
        &mut self,
        awaited: &mut Awaited<'_>,
        wait: &mut Wait,
    ) -> Result<(), Error> {
        loop {
            let line = self.reply_line(wait).await?;
            let response = self.response_in(line, awaited)?;
            if response.is_some_and(|response| awaited.take(response)) {
                return Ok(());
            }
            wait.go_on()?;
        }
    }

    /// The response in `line` that concerns the command, if there is one. D-STAR
    /// data is kept, and anything else discarded.
    fn response_in(
        &mut self,
        line: Vec<u8>,
        awaited: &Awaited<'_>,
    ) -> Result<Option<Response>, Error> {
        let read = match Response::from_bytes(&line) {
            Ok(response) if awaited.concerns(&response) => return Ok(Some(response)),
            read => read,
        };
        if let Some((data, response)) = awaited.response_after_data(&line) {
            self.keep(PcOutput::DvData(data.to_vec()));
            return Ok(Some(response));
        }
        match read {
            // No radio answers without its model: the port has sent the `ID` back.
            Err(ProtocolError::UnexpectedIdentity { reply }) if reply.is_empty() => {
                return Err(Error::Starting);
            }
            Err(error @ ProtocolError::UnexpectedIdentity { .. }) => return Err(error.into()),
            Err(error) if awaited.is_named_in(&line) => return Err(error.into()),
            read if is_dv_data(&read) => self.keep(PcOutput::DvData(line)),
            _ => discarded(&line),
        }
        Ok(None)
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
            "SR" => RESET_TIMEOUT,
            _ => Duration::ZERO,
        };
        let next = self.next_reply_timeout.take().unwrap_or_default();
        usual.max(least).max(next)
    }
}
