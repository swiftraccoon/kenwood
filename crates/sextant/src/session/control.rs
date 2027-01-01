// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The channels between the window and the session. A request to stop does not
//! wait behind voice, and a window that is hidden does not stop the session.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tokio::sync::{mpsc, watch};

use super::{ConnStatus, SessionCommand, SessionEvent};

/// The window's side: a queue of commands, and requests to stop that need no
/// place in it.
#[derive(Debug, Clone)]
pub(crate) struct SessionHandle {
    commands: mpsc::Sender<SessionCommand>,
    control: watch::Sender<ControlState>,
}

/// The requests to stop.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ControlState {
    /// Counts the requests to end the link. A new number is a new request.
    pub(super) generation: u64,
    /// Whether the session has to end as well.
    pub(super) shutdown: bool,
}

impl SessionHandle {
    /// Returns the window's side, and the session's side of the commands and of
    /// the requests to stop. 32 commands can wait.
    pub(crate) fn channel() -> (
        Self,
        mpsc::Receiver<SessionCommand>,
        watch::Receiver<ControlState>,
    ) {
        let (commands, receiver) = mpsc::channel(32);
        let (control, terminal) = watch::channel(ControlState::default());
        (Self { commands, control }, receiver, terminal)
    }

    /// Puts a command into the queue.
    ///
    /// # Errors
    ///
    /// The queue is full, or the session has ended.
    pub(crate) fn try_send(
        &self,
        command: SessionCommand,
    ) -> Result<(), mpsc::error::TrySendError<SessionCommand>> {
        self.commands.try_send(command)
    }

    /// The same queue, for the frames of the audio thread.
    pub(crate) fn audio_sender(&self) -> mpsc::Sender<SessionCommand> {
        self.commands.clone()
    }

    /// Ends the link or the attempts to link, and drops the commands that wait.
    /// Only a request for the list of the login server goes on.
    pub(crate) fn disconnect(&self) {
        self.control
            .send_modify(|state| state.generation = state.generation.wrapping_add(1));
    }

    /// Ends the link and then the session.
    pub(crate) fn shutdown(&self) {
        self.control.send_modify(|state| {
            state.generation = state.generation.wrapping_add(1);
            state.shutdown = true;
        });
    }
}

/// Whether the window needs no `waiting` event any more after this one.
///
/// The end of a link takes away what the window shows of it, so the window has
/// to see it even if the next attempt to link follows at once.
const fn replaces(event: &SessionEvent, waiting: &SessionEvent) -> bool {
    use SessionEvent::{LinkHealth, RxStats, Status};

    match (event, waiting) {
        (Status(status), Status(ConnStatus::Disconnected)) => {
            matches!(status, ConnStatus::Disconnected)
        }
        (Status(_), Status(_))
        | (RxStats { .. }, RxStats { .. })
        | (LinkHealth { .. }, LinkHealth { .. }) => true,
        _ => false,
    }
}

/// How many events wait for the window. Received audio does not come this way.
const EVENT_CAPACITY: usize = 1024;

/// The events that wait for the window. Both sides have a copy of this handle.
///
/// A new status, new counters and a new link age replace the ones before,
/// except that the end of a link stays before a newer status. If too many other
/// events wait, the oldest are dropped and counted.
#[derive(Debug, Clone, Default)]
pub(crate) struct SessionEvents(Arc<Mutex<EventState>>);

#[derive(Debug, Default)]
struct EventState {
    events: VecDeque<SessionEvent>,
    /// Events that were dropped since the window last looked.
    lost: u64,
}

impl SessionEvents {
    /// Adds an event. The returned future is ready: nothing waits for the
    /// window.
    pub(crate) fn send(
        &self,
        event: SessionEvent,
    ) -> std::future::Ready<Result<(), std::convert::Infallible>> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.events.retain(|waiting| !replaces(&event, waiting));
        if state.events.len() == EVENT_CAPACITY {
            let disposable = state
                .events
                .iter()
                .position(|item| !matches!(item, SessionEvent::Status(_)));
            if let Some(index) = disposable {
                let _discarded = state.events.remove(index);
                state.lost = state.lost.saturating_add(1);
            }
        }
        state.events.push_back(event);
        drop(state);
        std::future::ready(Ok(()))
    }

    /// Takes the oldest event. If events were dropped, an error that says how
    /// many comes first.
    pub(crate) fn try_recv(&self) -> Result<SessionEvent, mpsc::error::TryRecvError> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lost = std::mem::take(&mut state.lost);
        if lost > 0 {
            return Ok(SessionEvent::Error(format!(
                "{lost} events are missing here, because too many came at once"
            )));
        }
        state
            .events
            .pop_front()
            .ok_or(mpsc::error::TryRecvError::Empty)
    }
}

#[cfg(test)]
mod tests {
    use super::{EVENT_CAPACITY, SessionEvents, SessionHandle};
    use crate::session::{ConnStatus, SessionCommand, SessionEvent};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn requests_to_stop_need_no_place_in_the_queue() -> TestResult {
        let (handle, _receiver, terminal) = SessionHandle::channel();
        for _ in 0..32 {
            handle.try_send(SessionCommand::EndTx)?;
        }
        assert!(
            handle.try_send(SessionCommand::EndTx).is_err(),
            "the queue is full"
        );
        handle.disconnect();
        assert_eq!(terminal.borrow().generation, 1, "end of the link");
        handle.shutdown();
        assert!(terminal.borrow().shutdown, "end of the session");
        Ok(())
    }

    #[tokio::test]
    async fn the_newest_state_waits_and_so_does_the_end_of_a_link() -> TestResult {
        let connecting = ConnStatus::Connecting {
            peer: "127.0.0.1:30001".parse()?,
        };
        let connected = ConnStatus::Connected {
            reflector: "POLARIS".to_owned(),
            module: 'C',
        };
        let ended = ConnStatus::Disconnected;
        for (sent, expected) in [
            (
                vec![&connected, &ConnStatus::Disconnecting],
                vec![&ConnStatus::Disconnecting],
            ),
            (vec![&connected, &ended], vec![&ended]),
            (vec![&ended, &connecting], vec![&ended, &connecting]),
            (
                vec![&ended, &connecting, &connected],
                vec![&ended, &connected],
            ),
            (vec![&ended, &connecting, &ended], vec![&ended]),
        ] {
            let events = SessionEvents::default();
            for status in &sent {
                events.send(SessionEvent::Status((*status).clone())).await?;
            }
            let mut waiting = Vec::new();
            while let Ok(SessionEvent::Status(status)) = events.try_recv() {
                waiting.push(status);
            }
            assert_eq!(waiting.iter().collect::<Vec<_>>(), expected, "{sent:?}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn the_oldest_events_are_dropped_and_counted_but_not_the_status() -> TestResult {
        let events = SessionEvents::default();
        events
            .send(SessionEvent::Status(ConnStatus::Disconnecting))
            .await?;
        for index in 0..2000 {
            events.send(SessionEvent::Log(index.to_string())).await?;
        }
        assert!(
            matches!(events.try_recv()?, SessionEvent::Error(message) if message.contains("977")),
            "number of dropped events"
        );
        assert!(
            matches!(
                events.try_recv()?,
                SessionEvent::Status(ConnStatus::Disconnecting)
            ),
            "the status is still there"
        );
        let mut count = 1;
        while events.try_recv().is_ok() {
            count += 1;
        }
        assert_eq!(count, EVENT_CAPACITY, "events that waited");
        Ok(())
    }
}
