//! A modem with which a test talks in text.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ax25_codec::Ax25Packet;
use kiss_link::{PacketPort, Received};

use crate::{TestResult, parse};

/// The radio behind a [`Port`].
#[derive(Debug, Clone, Default)]
pub(crate) struct Radio(Arc<Mutex<State>>);

impl Radio {
    pub(crate) fn port(&self) -> Port {
        Port(self.clone())
    }

    /// Receives a packet for the station.
    pub(crate) fn hears(&self, packet: &str) -> TestResult {
        self.brings(Received::Packet(parse(packet)?));
        Ok(())
    }

    /// Gives something to the station.
    pub(crate) fn brings(&self, received: Received) {
        self.state().from_radio.push_back(received);
    }

    /// Returns the packets that the station has sent since the last call.
    pub(crate) fn sent(&self) -> Vec<String> {
        std::mem::take(&mut self.state().sent)
    }

    /// Lets the connection fail from now on.
    pub(crate) fn breaks(&self) {
        self.state().is_broken = true;
    }

    /// Lets the connection fail behind the next packet that comes in.
    pub(crate) fn breaks_after_receiving(&self) {
        self.state().breaks_after_receiving = true;
    }

    /// Returns how often the station has begun to wait for a packet.
    pub(crate) fn receives(&self) -> usize {
        self.state().receives
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Default)]
struct State {
    from_radio: VecDeque<Received>,
    waiting: Vec<Ax25Packet>,
    sent: Vec<String>,
    is_broken: bool,
    breaks_after_receiving: bool,
    receives: usize,
}

impl State {
    fn queue(&mut self, packet: &Ax25Packet) -> Result<(), BrokenCable> {
        self.check()?;
        self.waiting.push(packet.clone());
        Ok(())
    }

    fn flush(&mut self) -> Result<(), BrokenCable> {
        self.check()?;
        let sent = std::mem::take(&mut self.waiting);
        self.sent.extend(sent.iter().map(ToString::to_string));
        Ok(())
    }

    fn receive(&mut self) -> Result<Option<Received>, BrokenCable> {
        self.flush()?;
        self.receives += 1;
        let received = self.from_radio.pop_front();
        self.is_broken = received.is_some() && self.breaks_after_receiving;
        Ok(received)
    }

    const fn check(&self) -> Result<(), BrokenCable> {
        if self.is_broken {
            return Err(BrokenCable);
        }
        Ok(())
    }
}

/// The connection of a station to a [`Radio`].
#[derive(Debug)]
pub(crate) struct Port(Radio);

/// The connection of a [`Port`] has failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the cable is broken")]
pub(crate) struct BrokenCable;

impl PacketPort for Port {
    type Error = BrokenCable;

    fn queue_packet(&mut self, packet: &Ax25Packet) -> Result<(), BrokenCable> {
        self.0.state().queue(packet)
    }

    fn flush(&mut self) -> impl Future<Output = Result<(), BrokenCable>> + Send {
        std::future::ready(self.0.state().flush())
    }

    async fn receive(&mut self) -> Result<Received, BrokenCable> {
        let received = self.0.state().receive()?;
        match received {
            Some(received) => Ok(received),
            None => std::future::pending().await,
        }
    }
}
