//! The station as a program sees it: the handle of its task.

use std::fmt;

use dstar_gateway::tokio_shell::LinkError;
use dstar_gateway_core::SlowDataTextMessage;
use kenwood_transport::Transport;
use mmdvm::dstar::{DstarError, DstarModem};
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::modem::{self, Modem};
use crate::task::{LinkRequest, LinkTo, Message, Request, Task};
use crate::{DialedCommand, LinkState, Reflector, StationConfig, StationEvent};

/// How many events wait for the program.
const EVENTS: usize = 256;

/// How many requests wait for the task. It takes them one after the other.
const REQUESTS: usize = 4;

/// A D-STAR station: a link to a reflector, a radio with a modem, and the calls
/// between them.
///
/// Both come and go as the program likes, in any order. The station works in a
/// Tokio task of its own, so the calls go on while the program does something
/// else. One part of a program can wait for events while another one changes
/// the link.
///
/// ```no_run
/// use dstar_station::{DstarStation, StationConfig, StationEvent};
/// # use kenwood_transport::Transport;
///
/// # async fn run(modem: impl Transport + 'static) -> Result<(), Box<dyn std::error::Error>> {
/// let station = DstarStation::new(StationConfig::new("N0CALL".parse()?));
/// station.link(&"REF030C".parse()?).await?;
/// station.attach(modem).await?;
/// loop {
///     match station.next_event().await? {
///         StationEvent::StationTalks(speaker) => println!("{speaker} talks."),
///         StationEvent::LinkLost { .. } => break,
///         _ => {}
///     }
/// }
/// station.stop().await;
/// # Ok(())
/// # }
/// ```
///
/// A station that is dropped ends as with [`stop`](Self::stop), in the
/// background and as long as the runtime goes on.
///
/// # Cancellation
///
/// Every future of the station can be dropped at any time. A link is then made
/// and ended as a whole or not at all, and no event is lost.
pub struct DstarStation {
    config: StationConfig,
    link_requests: mpsc::Sender<LinkRequest>,
    requests: mpsc::Sender<Request>,
    messages: Mutex<mpsc::Receiver<Message>>,
    state: watch::Receiver<LinkState>,
    task: JoinHandle<()>,
}

/// Shows the link.
impl fmt::Debug for DstarStation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DstarStation")
            .field("link", &self.link_state())
            .finish_non_exhaustive()
    }
}

impl DstarStation {
    /// Start a station that has neither a link nor a modem.
    ///
    /// # Panics
    ///
    /// When this is not called in a Tokio runtime.
    #[must_use]
    pub fn new(config: StationConfig) -> Self {
        let (link_requests, link_requests_of_task) = mpsc::channel(REQUESTS);
        let (requests, requests_of_task) = mpsc::channel(REQUESTS);
        let (messages_of_task, messages) = mpsc::channel(EVENTS);
        let (state_of_task, state) = watch::channel(LinkState::NotLinked);
        let task = Task::new(
            config.callsign,
            config.hosts.clone(),
            link_requests_of_task,
            requests_of_task,
            messages_of_task,
            state_of_task,
        );
        Self {
            config,
            link_requests,
            requests,
            messages: Mutex::new(messages),
            state,
            task: tokio::spawn(task.run()),
        }
    }

    /// Link to a reflector, with or without a modem.
    ///
    /// The present link ends first, even if it goes to the same reflector. The link
    /// lasts until the next call of this or of [`unlink`](Self::unlink), or until
    /// the reflector ends it or is silent for too long, which is
    /// [`StationEvent::LinkLost`].
    ///
    /// The address is the one that `reflector` has. Without one, it is the last one
    /// that the program gave here for this reflector, then that of
    /// [`StationConfig::hosts`], and then the known one of a REF reflector.
    ///
    /// This takes up to 40 seconds when the reflector does not answer. When the
    /// future is dropped, the attempt ends, and nothing is linked.
    ///
    /// # Errors
    ///
    /// [`NotLinked`]. The present link has ended all the same, except when the
    /// address is not known.
    pub async fn link(&self, reflector: &Reflector) -> Result<(), NotLinked> {
        self.link_to(LinkTo::Named(reflector.clone())).await
    }

    /// End the link, and wait until the reflector has confirmed it, but not longer
    /// than five seconds.
    ///
    /// Without a link this does nothing. When the future is dropped, the link ends
    /// all the same.
    pub async fn unlink(&self) {
        let (reply, ended) = oneshot::channel();
        // A station whose runtime has ended has no link either.
        if self
            .link_requests
            .send(LinkRequest::Unlink(reply))
            .await
            .is_ok()
        {
            let _ended = ended.await;
        }
    }

    /// Show what is linked at this moment.
    #[must_use]
    pub fn link_state(&self) -> LinkState {
        self.state.borrow().clone()
    }

    /// Do what was dialed at the radio, and answer it.
    ///
    /// This takes the command of a [`StationEvent::Dialed`] and returns what is
    /// linked afterwards. The radio gets that as a text, too, such as
    /// `Linked to REF030C` or `REF030C not linked`, in a short call without voice.
    /// It gets it when it has stopped talking.
    ///
    /// A command names no address, so the station looks for one as
    /// [`link`](Self::link) does. A program that hears [`NotLinked::NoAddress`] can
    /// find out the address and call `link` itself.
    ///
    /// The time and what a dropped future does are those of `link` and
    /// [`unlink`](Self::unlink).
    ///
    /// # Errors
    ///
    /// [`NotLinked`], as with `link`.
    pub async fn follow(&self, command: &DialedCommand) -> Result<LinkState, NotLinked> {
        let done = match command {
            DialedCommand::Link(reflector) => self.link_to(LinkTo::Dialed(reflector.clone())).await,
            DialedCommand::LinkOwn => self.link_to(LinkTo::LastNamed).await,
            DialedCommand::Unlink => {
                self.unlink().await;
                Ok(())
            }
            DialedCommand::AskState => Ok(()),
        };
        let done = done.map(|()| self.link_state());
        let answer = match &done {
            Ok(LinkState::Linked(reflector)) => format!("Linked to {reflector}"),
            Ok(LinkState::NotLinked) => "No reflector linked".to_owned(),
            Err(NotLinked::NoAddress(reflector)) => format!("{reflector}: no address"),
            Err(NotLinked::Failed { reflector, .. }) => format!("{reflector} not linked"),
            Err(NotLinked::NoneNamed | NotLinked::Ended) => "No reflector to link".to_owned(),
        };
        if let Ok(answer) = answer.parse::<SlowDataTextMessage>() {
            // Without a station there is nobody to answer.
            let _sent = self.request(Request::Answer(answer)).await;
        }
        done
    }

    /// Work with the modem at the other end of `connection`: a TM-D750 or a TH-D75
    /// in Terminal Mode.
    ///
    /// This starts D-STAR in the modem. The radio then hears what comes from the
    /// reflector, also the rest of a call that is running. A modem that the station
    /// had before is detached, and an error of that is not reported.
    ///
    /// When the future is dropped before the modem has started, the connection is
    /// dropped, too.
    ///
    /// # Errors
    ///
    /// - [`StationError::UnknownModem`] for a modem that reports another name, or
    ///   another version of the protocol than these radios. It gets no
    ///   configuration. That can be a TM-D750 with another name in Menu 673. For a
    ///   modem of another kind use [`attach_modem`](Self::attach_modem).
    /// - [`StationError::Modem`] if the modem has not answered after a few seconds,
    ///   or if the connection fails.
    /// - [`StationError::Ended`].
    ///
    /// The connection is closed then.
    pub async fn attach<C>(&self, connection: C) -> Result<(), StationError>
    where
        C: Transport + 'static,
    {
        let modem = modem::start(connection, self.config.callsign, self.config.echo).await?;
        self.work_with(modem).await
    }

    /// Work with a modem that the program has started, as with
    /// [`attach`](Self::attach).
    ///
    /// The echo is the one of the modem's own
    /// [`DstarModemConfig`](mmdvm::dstar::DstarModemConfig), whatever
    /// [`StationConfig::echo`] says. At the end the stream of the modem is dropped.
    ///
    /// # Errors
    ///
    /// [`StationError::Ended`].
    pub async fn attach_modem<S>(&self, modem: DstarModem<S>) -> Result<(), StationError>
    where
        S: mmdvm::Transport + 'static,
    {
        self.work_with(modem::own(modem)).await
    }

    /// End the calls of the radio and close the connection to its modem. The link
    /// stays.
    ///
    /// When this returns, no connection that the station had is open any more. A
    /// failure of the modem that the program has not heard of yet is forgotten.
    /// Without a modem this does nothing. When the future is dropped, the
    /// connection is dropped, too.
    ///
    /// # Errors
    ///
    /// - [`StationError::Connection`] if the connection has failed, or did not
    ///   close in five seconds. The station has no modem all the same.
    /// - [`StationError::Ended`].
    pub async fn detach(&self) -> Result<(), StationError> {
        let (reply, released) = oneshot::channel();
        self.request(Request::Detach(reply)).await?;
        let released = released.await.map_err(|_ended| StationError::Ended)?;
        released.close().await
    }

    /// Wait for the next event, however long that takes.
    ///
    /// Up to 256 events wait for this call. The calls between the radio and the
    /// reflector do not wait for it. When several parts of a program wait here,
    /// each event reaches one of them.
    ///
    /// # Errors
    ///
    /// - [`StationError::Modem`] when the modem has failed, for example because the
    ///   radio was switched off. Its connection is closed then, and the link stays:
    ///   the program can [`attach`](Self::attach) the radio again.
    /// - [`StationError::Ended`].
    pub async fn next_event(&self) -> Result<StationEvent, StationError> {
        let mut messages = self.messages.lock().await;
        loop {
            match messages.recv().await {
                Some(Message::Event(event)) => return Ok(event),
                Some(Message::ModemFailed { modem, error }) => {
                    if modem.strong_count() > 0 {
                        return Err(error.into());
                    }
                }
                None => return Err(StationError::Ended),
            }
        }
    }

    /// End the calls, close the connection to the modem, and end the link.
    ///
    /// This waits until all of that is done. A modem or a reflector that does not
    /// answer any more is given up after a few seconds. When the future is dropped,
    /// the rest is done in the background. To hear of an error of the connection,
    /// call [`detach`](Self::detach) before.
    pub async fn stop(self) {
        let Self {
            link_requests,
            requests,
            task,
            ..
        } = self;
        // The task ends when nobody can ask for anything any more.
        drop((link_requests, requests));
        let _ended = task.await;
    }

    async fn link_to(&self, to: LinkTo) -> Result<(), NotLinked> {
        let (reply, linked) = oneshot::channel();
        let request = LinkRequest::Link(to, reply);
        if self.link_requests.send(request).await.is_err() {
            return Err(NotLinked::Ended);
        }
        linked.await.unwrap_or(Err(NotLinked::Ended))
    }

    async fn work_with(&self, modem: Box<dyn Modem>) -> Result<(), StationError> {
        let (reply, attached) = oneshot::channel();
        self.request(Request::Attach(modem, reply)).await?;
        attached.await.map_err(|_ended| StationError::Ended)
    }

    async fn request(&self, request: Request) -> Result<(), StationError> {
        let sent = self.requests.send(request).await;
        sent.map_err(|_ended| StationError::Ended)
    }
}

/// Why a [`DstarStation`] has not linked to a reflector.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum NotLinked {
    /// Where this reflector is, is known neither from the program nor from its
    /// name. The present link stays.
    #[error("the address of {0} is not known")]
    NoAddress(Reflector),
    /// The radio asked for the reflector of the program, but the program has linked
    /// none yet. The present link stays.
    #[error("the program has not linked a reflector itself yet")]
    NoneNamed,
    /// The reflector has not taken the link.
    #[error("{reflector} is not linked: {error}")]
    Failed {
        /// The reflector.
        reflector: Reflector,
        /// What failed.
        #[source]
        error: LinkError,
    },
    /// The task of the station has ended, because its runtime shuts down.
    #[error("the station has ended with its runtime")]
    Ended,
}

/// Why a [`DstarStation`] has no modem.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StationError {
    /// The modem has failed, or does not answer.
    #[error("the modem failed: {0}")]
    Modem(#[from] DstarError),
    /// The modem reports neither the name of a TM-D750 nor that of a TH-D75. A
    /// TM-D750 takes the name from its Menu 673, which has to be `TM-D750`, as in a
    /// new radio.
    #[error(
        "the modem names itself neither TM-D750 nor TH-D75; a TM-D750 has this name in Menu 673"
    )]
    UnknownModem,
    /// The connection to the modem did not end as it should.
    #[error("the connection to the modem did not close: {0}")]
    Connection(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The task of the station has ended, because its runtime shuts down.
    #[error("the station has ended with its runtime")]
    Ended,
}
