//! The task of a station. It has the link and the modem, and carries out what
//! [`Calls`] decides.
//!
//! It never waits for the program. A change of the link takes long, so that
//! runs beside the calls. A link ends when its events pile up, so nothing else
//! may take long here.

use std::collections::HashMap;
use std::future;
use std::mem;
use std::sync::{Arc, Weak};

use dstar_gateway::tokio_shell::{
    self, AsyncSession, Connector, LinkError, LinkTarget, ShellError,
};
use dstar_gateway_core::hosts::HostDirectory;
use dstar_gateway_core::{Event, RelayRouting, RoutingCallsign, SlowDataTextMessage, StreamId};
use mmdvm::dstar::{DstarError, DstarEvent};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;

use crate::calls::{Action, Calls, Part};
use crate::modem::{BoxedFuture, Modem};
use crate::{
    LinkLoss, LinkState, NotLinked, Reflector, ReflectorAddress, StationCallsign, StationError,
    StationEvent,
};

/// A change of the link. The next one begins when it is over.
pub(crate) enum LinkRequest {
    /// End the link, and make this one.
    Link(LinkTo, oneshot::Sender<Result<(), NotLinked>>),
    /// End the link.
    Unlink(oneshot::Sender<()>),
}

/// A reflector to link to.
pub(crate) enum LinkTo {
    /// The one that the program names.
    Named(Reflector),
    /// One that was dialed at the radio, without an address.
    Dialed(Reflector),
    /// The one that the program has named last.
    LastNamed,
}

/// What concerns the modem. This is quick.
pub(crate) enum Request {
    /// Work with this modem from now on.
    Attach(Box<dyn Modem>, oneshot::Sender<()>),
    /// End the calls, and let go of the modem.
    Detach(oneshot::Sender<Released>),
    /// Say this to the radio.
    Answer(SlowDataTextMessage),
}

/// The modem that a station has let go of.
pub(crate) struct Released {
    modem: Option<Box<dyn Modem>>,
    /// The modems before it, whose connections are being closed.
    closing: JoinSet<()>,
}

impl Released {
    /// Wait until every connection is closed.
    pub(crate) async fn close(mut self) -> Result<(), StationError> {
        let closed = match self.modem {
            Some(modem) => modem.close().await,
            None => Ok(()),
        };
        while self.closing.join_next().await.is_some() {}
        closed
    }
}

/// What the program is told.
pub(crate) enum Message {
    Event(StationEvent),
    /// The modem has failed, and its connection is closed.
    ModemFailed {
        /// Gone when the program has detached or replaced the modem since. The
        /// failure is of no interest then.
        modem: Weak<()>,
        error: DstarError,
    },
}

/// A link that runs.
struct Link {
    session: AsyncSession,
    reflector: Reflector,
}

/// A change of the link is over.
enum Changed {
    /// `link` is `None` when the program has given up.
    Linked {
        reflector: Reflector,
        routing: RelayRouting,
        link: Option<Result<Box<tokio_shell::Link>, LinkError>>,
        reply: oneshot::Sender<Result<(), NotLinked>>,
    },
    Unlinked(Option<oneshot::Sender<()>>),
}

pub(crate) struct Task {
    callsign: StationCallsign,
    hosts: HostDirectory,
    /// The addresses that the program has named.
    addresses: HashMap<RoutingCallsign, ReflectorAddress>,
    last_named: Option<Reflector>,
    link_requests: mpsc::Receiver<LinkRequest>,
    requests: mpsc::Receiver<Request>,
    messages: mpsc::Sender<Message>,
    /// How many events did not fit into `messages`.
    missed: u64,
    state: watch::Sender<LinkState>,
    calls: Calls,
    link: Option<Link>,
    /// The change of the link that is under way.
    change: Option<BoxedFuture<'static, Changed>>,
    modem: Option<Box<dyn Modem>>,
    /// Stands for the modem that the program has attached, also when that has
    /// failed.
    attached: Arc<()>,
    /// The modems whose connections are being closed beside the calls.
    closing: JoinSet<()>,
}

impl Task {
    pub(crate) fn new(
        callsign: StationCallsign,
        hosts: HostDirectory,
        link_requests: mpsc::Receiver<LinkRequest>,
        requests: mpsc::Receiver<Request>,
        messages: mpsc::Sender<Message>,
        state: watch::Sender<LinkState>,
    ) -> Self {
        Self {
            callsign,
            hosts,
            addresses: HashMap::new(),
            last_named: None,
            link_requests,
            requests,
            messages,
            missed: 0,
            state,
            calls: Calls::new(callsign),
            link: None,
            change: None,
            modem: None,
            attached: Arc::new(()),
            closing: JoinSet::new(),
        }
    }

    /// Work until the station is dropped, then end everything.
    pub(crate) async fn run(mut self) {
        loop {
            tokio::select! {
                biased;
                request = self.requests.recv() => match request {
                    Some(request) => self.on_request(request).await,
                    None => break,
                },
                Some(request) = self.link_requests.recv(), if self.change.is_none() => {
                    self.on_link_request(request).await;
                }
                changed = finished(self.change.as_mut()) => {
                    self.change = None;
                    self.on_changed(changed).await;
                }
                event = link_event(self.link.as_mut()) => {
                    let actions = match event {
                        Ok(event) => self.calls.on_reflector(&event),
                        Err(loss) => self.on_loss(loss),
                    };
                    self.carry_out(actions).await;
                }
                event = modem_event(self.modem.as_mut()) => {
                    let actions = match event {
                        Ok(Some(event)) => self.calls.on_radio(&event),
                        Ok(None) => Vec::new(),
                        Err(error) => self.on_failure(error),
                    };
                    self.carry_out(actions).await;
                }
            }
        }
        self.end().await;
    }

    /// End the calls, the modem and the link. Nobody is left who could be told.
    async fn end(mut self) {
        let released = self.release_modem().await;
        let link = self.release_link().await;
        let _closed = tokio::join!(released.close(), unlink(link));
        // Who asked for a change has gone, so it is over soon.
        while let Some(change) = self.change.take() {
            let changed = change.await;
            self.on_changed(changed).await;
        }
    }

    async fn on_request(&mut self, request: Request) {
        match request {
            Request::Attach(modem, reply) => {
                let actions = self.calls.detach();
                self.carry_out(actions).await;
                self.attached = Arc::new(());
                if let Some(old) = self.modem.replace(modem) {
                    self.close_beside(async {
                        let _closed = old.close().await;
                    });
                }
                let actions = self.calls.attach();
                self.carry_out(actions).await;
                let _heard = reply.send(());
            }
            Request::Detach(reply) => {
                let released = self.release_modem().await;
                let _heard = reply.send(released);
            }
            Request::Answer(text) => {
                let actions = self.calls.answer(text);
                self.carry_out(actions).await;
            }
        }
    }

    async fn on_link_request(&mut self, request: LinkRequest) {
        match request {
            LinkRequest::Link(to, reply) => match self.look_up(to) {
                Ok((reflector, target)) => self.change_link(reflector, target, reply).await,
                Err(error) => {
                    let _heard = reply.send(Err(error));
                }
            },
            LinkRequest::Unlink(reply) => self.end_link(Some(reply)).await,
        }
    }

    /// Find the address of a reflector.
    fn look_up(&mut self, to: LinkTo) -> Result<(Reflector, LinkTarget), NotLinked> {
        let is_named = matches!(to, LinkTo::Named(_));
        let reflector = match to {
            LinkTo::Named(reflector) | LinkTo::Dialed(reflector) => reflector,
            LinkTo::LastNamed => self.last_named.clone().ok_or(NotLinked::NoneNamed)?,
        };
        let reflector = match self.addresses.get(&reflector.name()) {
            Some(address) if reflector.address().is_none() => reflector.at(address.clone()),
            _ => reflector,
        };
        let Some(target) = reflector.target(self.callsign, &self.hosts) else {
            return Err(NotLinked::NoAddress(reflector));
        };
        if is_named {
            if let Some(address) = reflector.address() {
                let _before = self.addresses.insert(reflector.name(), address.clone());
            }
            self.last_named = Some(reflector.clone());
        }
        Ok((reflector, target))
    }

    /// Begin to link to a reflector instead of the present one.
    async fn change_link(
        &mut self,
        reflector: Reflector,
        target: LinkTarget,
        mut reply: oneshot::Sender<Result<(), NotLinked>>,
    ) {
        let old = self.release_link().await;
        let routing = target.routing(reflector.name());
        self.change = Some(Box::pin(async move {
            unlink(old).await;
            let connector = Connector::new();
            let link = tokio::select! {
                biased;
                () = reply.closed() => None,
                link = connector.connect(&target) => Some(link.map(Box::new)),
            };
            Changed::Linked {
                reflector,
                routing,
                link,
                reply,
            }
        }));
    }

    /// Begin to end the link.
    async fn end_link(&mut self, reply: Option<oneshot::Sender<()>>) {
        let old = self.release_link().await;
        self.change = Some(Box::pin(async move {
            unlink(old).await;
            Changed::Unlinked(reply)
        }));
    }

    async fn on_changed(&mut self, changed: Changed) {
        match changed {
            Changed::Linked {
                reflector,
                routing,
                link: Some(Ok(link)),
                reply,
            } => {
                self.calls.link(routing);
                let state = LinkState::Linked(reflector.clone());
                let _before = self.state.send_replace(state);
                self.link = Some(Link {
                    session: link.session,
                    reflector,
                });
                if let Some(Err(error)) = link.login {
                    self.tell(StationEvent::LoginFailed(Arc::new(error)));
                }
                if reply.send(Ok(())).is_err() {
                    // The program has given up in this moment.
                    self.end_link(None).await;
                }
            }
            Changed::Linked {
                reflector,
                link: Some(Err(error)),
                reply,
                ..
            } => {
                let _heard = reply.send(Err(NotLinked::Failed { reflector, error }));
            }
            Changed::Linked { link: None, .. } | Changed::Unlinked(None) => {}
            Changed::Unlinked(Some(reply)) => {
                let _heard = reply.send(());
            }
        }
    }

    /// The link has ended by itself.
    fn on_loss(&mut self, reason: LinkLoss) -> Vec<Action> {
        let mut actions = self.calls.unlink();
        let _before = self.state.send_replace(LinkState::NotLinked);
        if let Some(Link { reflector, .. }) = self.link.take() {
            actions.push(Action::Tell(StationEvent::LinkLost { reflector, reason }));
        }
        actions
    }

    /// The modem has failed. The program is told when the connection is closed.
    fn on_failure(&mut self, error: DstarError) -> Vec<Action> {
        if let Some(failed) = self.modem.take() {
            let messages = self.messages.clone();
            let modem = Arc::downgrade(&self.attached);
            self.close_beside(async move {
                // `error` says already what is wrong with the connection.
                let _closed = failed.close().await;
                // This waits for room, so nobody waits for this.
                drop(tokio::spawn(async move {
                    let failure = Message::ModemFailed { modem, error };
                    let _heard = messages.send(failure).await;
                }));
            });
        }
        self.calls.detach()
    }

    /// Close a connection beside the calls.
    fn close_beside(&mut self, close: impl Future<Output = ()> + Send + 'static) {
        // Forget those that are closed.
        while self.closing.try_join_next().is_some() {}
        let _task = self.closing.spawn(close);
    }

    /// End the calls on the link, and take it.
    async fn release_link(&mut self) -> Option<Link> {
        let actions = self.calls.unlink();
        self.carry_out(actions).await;
        let _before = self.state.send_replace(LinkState::NotLinked);
        self.link.take()
    }

    /// End the calls of the radio, and let go of its modem.
    async fn release_modem(&mut self) -> Released {
        let actions = self.calls.detach();
        self.carry_out(actions).await;
        self.attached = Arc::new(());
        Released {
            modem: self.modem.take(),
            closing: mem::take(&mut self.closing),
        }
    }

    async fn carry_out(&mut self, actions: Vec<Action>) {
        for action in actions {
            match action {
                Action::Radio(part) => {
                    if let Some(modem) = &mut self.modem {
                        // A part is lost when the modem has not taken the last 64
                        // yet, which are more than a second of voice. When the modem
                        // has failed, its next event says so.
                        let _sent = modem.send(part).await;
                    }
                }
                Action::Reflector(stream, part) => {
                    if let Some(link) = &mut self.link {
                        // When the link has ended, its next event says why.
                        let _sent = send_to_reflector(&mut link.session, stream, part).await;
                    }
                }
                Action::Tell(event) => self.tell(event),
            }
        }
    }

    /// Queue an event for the program, or count it when the program is too slow.
    fn tell(&mut self, event: StationEvent) {
        if self.missed > 0 {
            let missed = Message::Event(StationEvent::Missed(self.missed));
            if self.messages.try_send(missed).is_ok() {
                self.missed = 0;
            }
        }
        if self.missed > 0 || self.messages.try_send(Message::Event(event)).is_err() {
            self.missed = self.missed.saturating_add(1);
        }
    }
}

/// Wait for the end of a change, or forever when there is none.
async fn finished(change: Option<&mut BoxedFuture<'static, Changed>>) -> Changed {
    match change {
        Some(change) => change.await,
        None => future::pending().await,
    }
}

/// End a link. The reflector has two seconds to confirm it.
async fn unlink(link: Option<Link>) {
    if let Some(mut link) = link {
        // A link that has ended by itself is an error here, too.
        let _ended = link.session.disconnect().await;
    }
}

/// Wait for the next event of the link, or forever without a link.
async fn link_event(link: Option<&mut Link>) -> Result<Event, LinkLoss> {
    let Some(Link { session, .. }) = link else {
        return future::pending().await;
    };
    match session.next_event().await {
        Some(Event::Disconnected { reason }) => Err(LinkLoss::Ended(reason)),
        Some(event) => Ok(event),
        None => {
            let ended = session.join().await;
            let ended = ended.map(|()| session.disconnect_reason());
            Err(match ended {
                Ok(Some(reason)) => LinkLoss::Ended(reason),
                Ok(None) => LinkLoss::Failed(Arc::new(ShellError::SessionClosed)),
                Err(error) => LinkLoss::Failed(Arc::new(error)),
            })
        }
    }
}

/// Wait for the next event of the modem, or forever without a modem.
async fn modem_event(modem: Option<&mut Box<dyn Modem>>) -> Result<Option<DstarEvent>, DstarError> {
    match modem {
        Some(modem) => modem.next_event().await,
        None => future::pending().await,
    }
}

async fn send_to_reflector(
    session: &mut AsyncSession,
    stream: StreamId,
    part: Part,
) -> Result<(), ShellError> {
    match part {
        Part::Header(header) => session.send_header(header, stream).await,
        Part::Voice(number, frame) => session.send_voice(stream, number, frame).await,
        Part::End(number) => session.send_eot(stream, number).await,
    }
}
