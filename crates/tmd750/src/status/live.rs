//! The status of a radio, kept up to date.

use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::pin::Pin;
use std::time::Duration;

use kenwood_transport::Transport;
use tokio::time::Instant;

use super::{Item, Status, StatusEvent};
use crate::error::{Error, McpError};
use crate::radio::Radio;
use crate::transport::SerialTransport;
use crate::types::Band;

/// The pause after each round of readings, unless [`LiveStatus::set_pause`] sets
/// another.
pub const ROUND_PAUSE: Duration = Duration::from_millis(100);

/// How old the last answer may be when a reading is sent that could end the
/// transfer of another program.
///
/// The radio needs 170 ms to enter programming mode and ignores commands
/// meanwhile, so that it cannot be in it this soon after an answer.
const FRESH: Duration = Duration::from_millis(100);

/// How many of the readings that take turns are in one round.
const IN_TURN_PER_ROUND: usize = 2;

/// Follows what a radio is doing, and reports every change and what the radio sends
/// by itself.
///
/// [`UsbRadio::watch`](crate::UsbRadio::watch) and [`Radio::watch`] start it.
/// [`Self::next`] waits for the next change, [`Self::status`] has everything as it
/// was read last, and [`Self::radio`] gives commands to the same radio in between:
///
/// ```no_run
/// use std::time::Duration;
///
/// use kenwood_tmd750::types::PowerLevel;
/// use kenwood_tmd750::{Band, UsbRadio};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let mut live = UsbRadio::find()?.watch().await?;
/// live.radio().await.set_power_level(Band::A, PowerLevel::Low).await?;
///
/// let mut minutes = tokio::time::interval(Duration::from_secs(60));
/// loop {
///     tokio::select! {
///         Some(event) = live.next() => println!("{}", event?),
///         _ = minutes.tick() => println!("{}", live.status().band(Band::A)),
///     }
/// }
/// # }
/// ```
///
/// It has no task of its own and reads the radio only while [`Self::next`] is
/// awaited. What changes at other times is reported by the next call.
///
/// To end it, drop it; the connection closes. [`Self::stop`] gives the connection
/// back instead.
pub struct LiveStatus<T: Transport = SerialTransport> {
    status: Status,
    /// The connection, unless a reading has it.
    radio: Option<Radio<T>>,
    /// The reading that is under way. It is kept here and not in the future of
    /// [`Self::next`], which the caller may drop at any time.
    reading: Option<Reading<T>>,
    /// What was found and not yet returned.
    found: VecDeque<Result<StatusEvent, Error>>,
    /// What could not be read the last time.
    unreadable: HashSet<Item>,
    /// What is left to read in this round.
    round: VecDeque<Item>,
    /// Which of [`Item::IN_TURN`] is next.
    turn: usize,
    pause: Duration,
    next_round: Instant,
    /// When the last reading was answered.
    answered: Instant,
    /// Whether the connection can be used no more.
    lost: bool,
}

/// A reading that has the connection until it ends.
type Reading<T> = Pin<Box<dyn Future<Output = Finished<T>> + Send>>;

/// What a reading leaves behind.
struct Finished<T: Transport> {
    radio: Radio<T>,
    status: Status,
    item: Item,
    outcome: Result<(), Error>,
}

impl<T: Transport> fmt::Debug for LiveStatus<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveStatus")
            .field("status", &self.status)
            .field("pause", &self.pause)
            .field("lost", &self.lost)
            .finish_non_exhaustive()
    }
}

impl<T: Transport + 'static> LiveStatus<T> {
    /// Follow the radio on a connection of your own, starting from `status`.
    ///
    /// Everything that differs from `status` is reported as a change. With the
    /// status from before a connection was lost, that is what changed in between.
    #[must_use]
    pub fn new(radio: Radio<T>, status: Status) -> Self {
        Self {
            status,
            radio: Some(radio),
            reading: None,
            found: VecDeque::new(),
            unreadable: HashSet::new(),
            round: VecDeque::new(),
            turn: 0,
            pause: ROUND_PAUSE,
            next_round: Instant::now(),
            answered: Instant::now(),
            lost: false,
        }
    }

    /// The status as it was read last. It is never behind the events that
    /// [`Self::next`] has returned.
    #[must_use]
    pub const fn status(&self) -> &Status {
        &self.status
    }

    /// Wait for the next change, or for the next line that the radio sends by itself.
    ///
    /// A value that cannot be read is an error, once until it can be read again, and
    /// the next call goes on with the others. When the connection fails, that is the
    /// last error, and every call after it returns `None`;
    /// [`UsbRadio::watch`](crate::UsbRadio::watch) makes a new connection.
    ///
    /// # Cancellation safety
    ///
    /// The future may be dropped at any time, as `tokio::select!` does. Nothing is
    /// lost: the next call takes up the reading that was under way.
    pub async fn next(&mut self) -> Option<Result<StatusEvent, Error>> {
        loop {
            if let Some(found) = self.found.pop_front() {
                return Some(found);
            }
            if self.lost {
                return None;
            }
            if self.reading.is_none() {
                if self.round.is_empty() {
                    self.listen().await;
                }
                if self.found.is_empty() {
                    self.start_reading();
                }
            }
            self.finish_reading().await;
        }
    }

    /// The connection, for commands of your own.
    ///
    /// This waits for the reading that is under way. What the commands change is
    /// reported by [`Self::next`] like every other change.
    ///
    /// ```no_run
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// use kenwood_tmd750::types::Frequency;
    /// use kenwood_tmd750::{Band, UsbRadio};
    ///
    /// let mut live = UsbRadio::find()?.watch().await?;
    /// let frequency = Frequency::from_mhz_str("146.520")?;
    /// live.radio().await.set_frequency(Band::A, frequency).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn radio(&mut self) -> &mut Radio<T> {
        self.finish_reading().await;
        self.next_round = Instant::now();
        self.radio
            .as_mut()
            .unwrap_or_else(|| unreachable!("no reading is under way"))
    }

    /// Set the pause after each round of readings, [`ROUND_PAUSE`] at first.
    ///
    /// A shorter pause shows a change sooner. A longer one gives the radio fewer
    /// commands to answer.
    pub const fn set_pause(&mut self, pause: Duration) {
        self.pause = pause;
    }

    /// End it and take the connection back.
    ///
    /// This waits for the reading that is under way.
    pub async fn stop(mut self) -> Radio<T> {
        self.finish_reading().await;
        self.radio
            .unwrap_or_else(|| unreachable!("no reading is under way"))
    }

    /// Listen until the pause after a round is over, or until the radio sends
    /// something by itself.
    async fn listen(&mut self) {
        let Some(radio) = &mut self.radio else {
            return;
        };
        while Instant::now() < self.next_round {
            match tokio::time::timeout_at(self.next_round, radio.next_output()).await {
                Ok(Ok(output)) => {
                    self.found.push_back(Ok(StatusEvent::Output(output)));
                    return;
                }
                // The reply to a command of the caller did not come. The next reading
                // shows whether the radio still answers.
                Ok(Err(Error::Timeout { .. } | Error::Mcp(McpError::RecoveryRequired))) => return,
                Ok(Err(error)) => {
                    self.lost = true;
                    self.found.push_back(Err(error));
                    return;
                }
                Err(_) => {}
            }
        }
    }

    /// Start the next reading.
    fn start_reading(&mut self) {
        if self.round.is_empty() {
            self.round.extend(Item::OFTEN);
            for _ in 0..IN_TURN_PER_ROUND {
                self.round.extend(Item::IN_TURN.get(self.turn));
                self.turn = (self.turn + 1) % Item::IN_TURN.len();
            }
        }
        if let Some(item) = self.round.pop_front()
            && let Some(mut radio) = self.radio.take()
        {
            let mut status = self.status.clone();
            let ask_first = item.can_end_a_transfer() && self.answered.elapsed() > FRESH;
            self.reading = Some(Box::pin(async move {
                let outcome = read(item, ask_first, &mut radio, &mut status).await;
                Finished {
                    radio,
                    status,
                    item,
                    outcome,
                }
            }));
        }
    }

    /// Wait for the reading that is under way, and keep what it found.
    async fn finish_reading(&mut self) {
        let Some(reading) = &mut self.reading else {
            return;
        };
        let Finished {
            mut radio,
            status,
            item,
            outcome,
        } = reading.await;
        self.reading = None;
        self.answered = Instant::now();
        while let Some(output) = radio.take_output() {
            self.found.push_back(Ok(StatusEvent::Output(output)));
        }
        self.found
            .extend(self.status.differences(&status).into_iter().map(Ok));
        self.status = status;
        self.lost = radio.require_cat().is_err();
        if let Err(error) = outcome {
            if self.unreadable.insert(item) || self.lost {
                self.found.push_back(Err(error));
            }
        } else {
            let _was_unreadable = self.unreadable.remove(&item);
        }
        self.radio = Some(radio);
        if self.round.is_empty() {
            self.next_round = Instant::now() + self.pause;
        }
    }
}

/// Read `item`, and a second time when the reply is lost and the radio still
/// answers.
///
/// With `ask_first`, read something harmless before that, and go on only if the
/// radio answers it.
///
/// After an error, the connection takes commands again unless the radio does not
/// answer or the connection has failed.
async fn read<T: Transport>(
    item: Item,
    ask_first: bool,
    radio: &mut Radio<T>,
    status: &mut Status,
) -> Result<(), Error> {
    let mut outcome = if ask_first {
        radio.get_busy(Band::A).await.map(|_is_busy| ())
    } else {
        Ok(())
    };
    // An `N`, for example, is an answer too.
    if outcome.is_ok() || radio.require_cat().is_ok() {
        outcome = item.read(radio, status).await;
    }
    if is_unanswered(&outcome) {
        // `ID` ends no transfer of another program.
        let _model = radio.read_model().await?;
        outcome = item.read(radio, status).await;
    }
    if is_unanswered(&outcome) {
        let _model = radio.read_model().await?;
    }
    outcome
}

/// Whether a command was not answered, this one or one before it.
const fn is_unanswered(outcome: &Result<(), Error>) -> bool {
    matches!(
        outcome,
        Err(Error::Timeout { .. } | Error::Mcp(McpError::RecoveryRequired))
    )
}

impl<T: Transport + 'static> Radio<T> {
    /// Read the status, and report every change from there.
    ///
    /// [`UsbRadio::watch`](crate::UsbRadio::watch) does the same and makes the
    /// connection too.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Self::read_status`], and drops the connection. To
    /// keep it, call [`Self::read_status`] and [`LiveStatus::new`].
    pub async fn watch(mut self) -> Result<LiveStatus<T>, Error> {
        let status = self.read_status().await?;
        Ok(LiveStatus::new(self, status))
    }
}
