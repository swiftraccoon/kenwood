// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

//! The request for the list of the `DPlus` login server.

use dstar_gateway::auth::AuthClient;
use dstar_gateway_core::types::RoutingCallsign;
use tokio::task::JoinSet;

use super::{SessionEvent, SessionEvents};

/// Loads the list in a task beside the link. The request does not wait for an
/// attempt to link, and the end of a link does not end it.
#[derive(Debug)]
pub(super) struct DirectoryLoader {
    login: AuthClient,
    events: SessionEvents,
    /// The request that is under way, if there is one. It ends with the loader.
    request: JoinSet<()>,
}

impl DirectoryLoader {
    /// Loads nothing yet.
    pub(super) fn new(login: AuthClient, events: SessionEvents) -> Self {
        Self {
            login,
            events,
            request: JoinSet::new(),
        }
    }

    /// Asks the server for the list, unless a request is under way. Its answer
    /// or its failure comes as a [`SessionEvent::DirectoryUpdate`].
    pub(super) fn load(&mut self, callsign: RoutingCallsign) {
        while self.request.try_join_next().is_some() {}
        if !self.request.is_empty() {
            let log = SessionEvent::Log("the list is loading already".to_owned());
            let _sent = self.events.send(log);
            return;
        }
        let (login, events) = (self.login.clone(), self.events.clone());
        let _request = self.request.spawn(async move {
            let update = login.authenticate(callsign.into()).await;
            let _sent = events.send(SessionEvent::DirectoryUpdate(update)).await;
        });
    }
}
