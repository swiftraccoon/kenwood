//! The clients of an endpoint by address and by module.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::time::Instant;

use dstar_gateway_core::session::server::ServerStateKind;
use dstar_gateway_core::types::{Callsign, Module, StreamId};
use tokio::sync::Mutex;

use crate::reflector::AccessPolicy;

use super::ClientHandle;

/// Failed sends in a row after which a client is removed.
pub(crate) const DEFAULT_UNHEALTHY_THRESHOLD: u32 = 5;

/// What follows from a failed send. `failure_count` counts those in a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum UnhealthyOutcome {
    StillHealthy { failure_count: u32 },
    ShouldEvict { failure_count: u32 },
}

/// A client of an endpoint, as it was when
/// [`ProtocolEndpoint::clients_snapshot`](crate::ProtocolEndpoint::clients_snapshot)
/// was called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClientSnapshot {
    /// Address of the station.
    pub peer: SocketAddr,
    /// When the last packet of the station arrived. A damaged one does not
    /// count.
    pub last_heard: Instant,
    /// Module of the reflector. `None` for a `DPlus` station between its two
    /// link packets.
    pub module: Option<Module>,
    /// Callsign of the station. `None` as long as `module` is.
    pub client_callsign: Option<Callsign>,
    /// Module of the station, or that of the reflector for `DPlus`, whose
    /// requests name none. `None` as long as `module` is.
    pub client_module: Option<Module>,
    /// What the station may do. [`AccessPolicy::ReadOnly`] as long as `module`
    /// is `None`.
    pub access: AccessPolicy,
    /// How many sends of [`ProtocolEndpoint::run`] to the station have failed in
    /// a row. The fifth removes the station.
    ///
    /// [`ProtocolEndpoint::run`]: crate::ProtocolEndpoint::run
    pub send_failure_count: u32,
}

/// `by_module` always has the clients of `clients` that have a module.
#[derive(Debug)]
struct PoolState {
    clients: HashMap<SocketAddr, ClientHandle>,
    by_module: HashMap<Module, HashSet<SocketAddr>>,
}

impl PoolState {
    /// Takes a client out of its module.
    fn remove_membership(&mut self, peer: &SocketAddr, module: Option<Module>) {
        if let Some(module) = module
            && let Some(members) = self.by_module.get_mut(&module)
        {
            let _removed = members.remove(peer);
            if members.is_empty() {
                drop(self.by_module.remove(&module));
            }
        }
    }

    fn add_membership(&mut self, peer: SocketAddr, module: Option<Module>) {
        if let Some(module) = module {
            let _inserted = self.by_module.entry(module).or_default().insert(peer);
        }
    }
}

/// The clients of an endpoint.
///
/// Every method waits for the lock once and then does all its changes. A future
/// that is dropped has therefore changed nothing.
#[derive(Debug)]
pub(crate) struct ClientPool {
    state: Mutex<PoolState>,
}

impl ClientPool {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(PoolState {
                clients: HashMap::new(),
                by_module: HashMap::new(),
            }),
        }
    }

    /// Adds a client at its own address and returns the one that it replaces.
    #[cfg(test)]
    pub(crate) async fn insert(&self, handle: ClientHandle) -> Option<ClientHandle> {
        let peer = handle.peer();
        let module = handle.module();
        let mut state = self.state.lock().await;
        let previous = state.clients.insert(peer, handle);
        state.remove_membership(&peer, previous.as_ref().and_then(ClientHandle::module));
        state.add_membership(peer, module);
        previous
    }

    pub(crate) async fn remove(&self, peer: &SocketAddr) -> Option<ClientHandle> {
        let mut state = self.state.lock().await;
        let handle = state.clients.remove(peer)?;
        state.remove_membership(peer, handle.module());
        drop(state);
        Some(handle)
    }

    pub(crate) async fn members_of_module(&self, module: Module) -> Vec<SocketAddr> {
        self.state
            .lock()
            .await
            .by_module
            .get(&module)
            .map(|members| members.iter().copied().collect())
            .unwrap_or_default()
    }

    pub(crate) async fn len(&self) -> usize {
        self.state.lock().await.clients.len()
    }

    pub(crate) async fn contains(&self, peer: &SocketAddr) -> bool {
        self.state.lock().await.clients.contains_key(peer)
    }

    pub(crate) async fn mark_unhealthy(&self, peer: &SocketAddr) -> UnhealthyOutcome {
        let mut state = self.state.lock().await;
        let count = state.clients.get_mut(peer).map_or(0, |handle| {
            handle.send_failure_count = handle.send_failure_count.saturating_add(1);
            handle.send_failure_count
        });
        drop(state);
        if count >= DEFAULT_UNHEALTHY_THRESHOLD {
            UnhealthyOutcome::ShouldEvict {
                failure_count: count,
            }
        } else {
            UnhealthyOutcome::StillHealthy {
                failure_count: count,
            }
        }
    }

    /// Begins to count failed sends anew.
    pub(crate) async fn record_send_success(&self, peer: &SocketAddr) {
        if let Some(handle) = self.state.lock().await.clients.get_mut(peer) {
            handle.send_failure_count = 0;
        }
    }

    pub(crate) async fn record_last_heard(&self, peer: &SocketAddr, now: Instant) {
        if let Some(handle) = self.state.lock().await.clients.get_mut(peer) {
            handle.last_heard = handle.last_heard.max(now);
        }
    }

    pub(crate) async fn module_of(&self, peer: &SocketAddr) -> Option<Module> {
        self.state
            .lock()
            .await
            .clients
            .get(peer)
            .and_then(ClientHandle::module)
    }

    /// Stream that the client sends, whether or not anybody hears it.
    pub(crate) async fn stream_of(&self, peer: &SocketAddr) -> Option<StreamId> {
        self.state
            .lock()
            .await
            .clients
            .get(peer)
            .and_then(|handle| handle.session.stream_id())
    }

    pub(crate) async fn access_of(&self, peer: &SocketAddr) -> Option<AccessPolicy> {
        self.state
            .lock()
            .await
            .clients
            .get(peer)
            .map(|handle| handle.access)
    }

    pub(crate) async fn try_consume_tx_token(&self, peer: &SocketAddr, now: Instant) -> bool {
        self.state
            .lock()
            .await
            .clients
            .get_mut(peer)
            .is_some_and(|handle| handle.tx_budget.try_consume(now))
    }

    pub(crate) async fn sweep_snapshot(&self) -> Vec<ClientSnapshot> {
        self.state
            .lock()
            .await
            .clients
            .iter()
            .map(|(peer, handle)| ClientSnapshot {
                peer: *peer,
                last_heard: handle.last_heard,
                module: handle.module(),
                client_callsign: handle.session.client_callsign(),
                client_module: handle.session.client_module(),
                access: handle.access,
                send_failure_count: handle.send_failure_count,
            })
            .collect()
    }

    /// Runs `operation` on the client at `peer`, which `create` makes if there is
    /// none.
    ///
    /// Afterwards the client is in the module that it then has. A client whose
    /// session has ended is removed.
    pub(crate) async fn get_or_update<F, C, R>(
        &self,
        peer: SocketAddr,
        create: C,
        operation: F,
    ) -> R
    where
        C: FnOnce() -> ClientHandle,
        F: FnOnce(&mut ClientHandle) -> R,
    {
        let mut state = self.state.lock().await;
        let created = !state.clients.contains_key(&peer);
        let handle = state.clients.entry(peer).or_insert_with(create);
        let previous = handle.module();
        let result = operation(handle);
        let current = handle.module();
        let closed = handle.session.state_kind() == ServerStateKind::Closed;
        if closed {
            let _removed = state.clients.remove(&peer);
            state.remove_membership(&peer, previous);
        } else if created || previous != current {
            state.remove_membership(&peer, previous);
            state.add_membership(peer, current);
        }
        drop(state);
        result
    }

    #[cfg(test)]
    pub(crate) async fn hold_registry_for_test(&self) -> impl Sized + '_ {
        self.state.lock().await
    }

    /// State of a client's session.
    #[cfg(test)]
    pub(crate) async fn session_state(&self, peer: &SocketAddr) -> Option<ServerStateKind> {
        self.state
            .lock()
            .await
            .clients
            .get(peer)
            .map(|handle| handle.session.state_kind())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_pool::FrameRate;
    use dstar_gateway_core::codec::Packet;
    use dstar_gateway_core::types::{ProtocolKind, RepeaterIdentity};
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::Arc;
    use std::time::Duration;

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;
    const PEER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 30001);
    const RATE: FrameRate = match FrameRate::new(1.0) {
        Ok(rate) => rate,
        Err(_) => unreachable!(),
    };

    fn linked_handle(module: Module) -> Result<ClientHandle, dstar_gateway_core::TypeError> {
        let now = Instant::now();
        let mut handle = ClientHandle::new(
            ProtocolKind::DExtra,
            PEER,
            module,
            AccessPolicy::ReadWrite,
            RATE,
            now,
        );
        let link = Packet::Link {
            station: RepeaterIdentity {
                callsign: "W1AW".parse()?,
                module: Module::B,
            },
            reflector_module: module,
            wants_unlinked: false,
        };
        handle.session.handle_packet(now, link);
        Ok(handle)
    }

    async fn assert_consistent(pool: &ClientPool) {
        let state = pool.state.lock().await;
        let mut expected: HashMap<Module, HashSet<SocketAddr>> = HashMap::new();
        for (peer, handle) in &state.clients {
            assert_eq!(*peer, handle.peer(), "address of the session");
            if let Some(module) = handle.module() {
                let _inserted = expected.entry(module).or_default().insert(*peer);
            }
        }
        assert_eq!(state.by_module, expected, "clients by module");
        drop(state);
    }

    #[tokio::test]
    async fn a_client_is_only_in_its_present_module() -> TestResult {
        let pool = ClientPool::new();
        assert!(pool.insert(linked_handle(Module::C)?).await.is_none());
        assert!(pool.insert(linked_handle(Module::D)?).await.is_some());
        assert_eq!(pool.len().await, 1);
        assert_eq!(
            pool.members_of_module(Module::C).await,
            Vec::<SocketAddr>::new()
        );
        assert_eq!(pool.members_of_module(Module::D).await, [PEER]);
        assert_consistent(&pool).await;
        assert!(pool.remove(&PEER).await.is_some());
        assert_eq!(
            pool.members_of_module(Module::D).await,
            Vec::<SocketAddr>::new()
        );
        assert!(pool.remove(&PEER).await.is_none());
        assert_consistent(&pool).await;
        Ok(())
    }

    #[tokio::test]
    async fn a_change_that_is_cancelled_has_no_effect() -> TestResult {
        let pool = ClientPool::new();
        drop(pool.insert(linked_handle(Module::C)?).await);
        let guard = pool.state.lock().await;
        let result = tokio::time::timeout(
            Duration::from_millis(1),
            pool.insert(linked_handle(Module::D)?),
        )
        .await;
        assert!(result.is_err(), "the change has to wait for the lock");
        drop(guard);
        assert_eq!(pool.module_of(&PEER).await, Some(Module::C));
        assert_eq!(pool.members_of_module(Module::C).await, [PEER]);
        assert_eq!(
            pool.members_of_module(Module::D).await,
            Vec::<SocketAddr>::new()
        );
        assert_consistent(&pool).await;
        Ok(())
    }

    #[tokio::test]
    async fn changes_of_many_tasks_leave_no_wrong_module() -> TestResult {
        let pool = Arc::new(ClientPool::new());
        let mut writers = Vec::new();
        for index in 0..64 {
            let pool = Arc::clone(&pool);
            let module = if index % 2 == 0 { Module::C } else { Module::D };
            let handle = linked_handle(module)?;
            writers.push(tokio::spawn(async move {
                drop(pool.insert(handle).await);
            }));
        }
        for _ in 0..64 {
            assert_consistent(&pool).await;
            tokio::task::yield_now().await;
        }
        for writer in writers {
            writer.await?;
        }
        assert_eq!(pool.len().await, 1);
        assert_consistent(&pool).await;
        Ok(())
    }

    #[tokio::test]
    async fn a_send_that_works_begins_the_count_anew() -> TestResult {
        let pool = ClientPool::new();
        drop(pool.insert(linked_handle(Module::C)?).await);
        for expected in 1..DEFAULT_UNHEALTHY_THRESHOLD {
            assert_eq!(
                pool.mark_unhealthy(&PEER).await,
                UnhealthyOutcome::StillHealthy {
                    failure_count: expected
                }
            );
        }
        pool.record_send_success(&PEER).await;
        assert_eq!(
            pool.mark_unhealthy(&PEER).await,
            UnhealthyOutcome::StillHealthy { failure_count: 1 }
        );
        assert_consistent(&pool).await;
        Ok(())
    }
}
