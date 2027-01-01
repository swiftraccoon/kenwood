//! Listens to a `DPlus` reflector. All that the program sends is the login and
//! the packets that begin, keep and end the link.

use std::time::Duration;

use cli_console::aeprintln;
use dstar_gateway::auth::AuthError;
use dstar_gateway::tokio_shell::{AsyncSession, Connector, LinkTarget, ShellError};
use dstar_gateway_core::hosts::HostEndpoint;
use dstar_gateway_core::{
    ClientProtocol, Event, FrameArrival, FrameOrder, FrameSequence, Module, StreamId,
    VoiceEndReason,
};
use mbelib_rs::AmbeDecoder;
use tokio::time::timeout_at;

use super::{Audio, Failure, Receiver, controls::Controls};
use crate::with_end;

#[cfg(test)]
mod tests;

/// Read `HOST:PORT`.
fn endpoint(value: &str) -> Result<HostEndpoint, Failure> {
    value
        .parse()
        .map_err(|_| "Supply a reflector hostname or IP address and a nonzero port.".into())
}

/// Line after the link.
fn listening(module: Module) -> String {
    format!("Listening on reflector module {module}.")
}

/// Lines after a login that failed. The link can work all the same, because the
/// reflector may know the station from an earlier login.
fn without_login(error: &AuthError) -> String {
    format!("Warning: linked without a DPlus login.\nWarning: {error}.")
}

/// Command line of `--dstar-ref`.
pub(crate) struct Reflector {
    target: LinkTarget,
    duration: Duration,
}

impl Reflector {
    pub(super) fn new(
        peer: &str,
        callsign: &str,
        module: &str,
        duration: Duration,
    ) -> Result<Self, Failure> {
        Ok(Self {
            target: LinkTarget {
                protocol: ClientProtocol::DPlus,
                endpoint: endpoint(peer)?,
                callsign: callsign.parse()?,
                local_module: Module::B,
                reflector_module: module.parse()?,
            },
            duration,
        })
    }

    /// Link, play for the whole time, and end the link, also after an error.
    pub(super) async fn listen(
        self,
        send: impl FnMut(Audio) -> Result<(), Failure>,
        interactive: bool,
    ) -> Result<Receiver, Failure> {
        let mut controls = Controls::new(interactive)?;
        let link = Connector::new().connect(&self.target).await?;
        if let Some(Err(error)) = &link.login {
            aeprintln!("{}", without_login(error));
        }
        let mut client = link.session;
        aeprintln!("{}", listening(self.target.reflector_module));
        let result = self.receive(&mut client, send, &mut controls).await;
        let unlink = match client.disconnect().await {
            // The error of the session has said already that the link is over.
            Err(ShellError::DisconnectedBeforeUnlink { .. } | ShellError::SessionClosed)
                if result.is_err() =>
            {
                Ok(())
            }
            unlink => unlink.map_err(|error| format!("Disconnect failed: {error}.").into()),
        };
        with_end(result, unlink)
    }

    /// Play until the time is over or a person enters `stop`.
    async fn receive(
        &self,
        client: &mut AsyncSession,
        mut send: impl FnMut(Audio) -> Result<(), Failure>,
        controls: &mut Controls,
    ) -> Result<Receiver, Failure> {
        let end = tokio::time::Instant::now() + self.duration;
        let mut stream = Downlink::default();
        while tokio::time::Instant::now() < end {
            if controls.stop_requested(&stream.receiver) {
                break;
            }
            let Ok(event) = timeout_at(controls.deadline(end), client.next_event()).await else {
                continue;
            };
            let event = event.ok_or("Reflector session closed early.")?;
            if let Some(mut audio) = stream.consume(&event)? {
                controls.adjust(&mut audio);
                send(audio)?;
            }
        }
        Ok(stream.receiver)
    }
}

/// Puts the calls that the reflector sends into order.
#[derive(Default)]
struct Downlink {
    active: Option<StreamId>,
    order: FrameOrder,
    receiver: Receiver,
}

impl Downlink {
    /// End the call. `lost` says that its end did not come.
    const fn stop(&mut self, lost: bool) {
        if self.active.take().is_some() && lost {
            self.receiver.losses = self.receiver.losses.saturating_add(1);
        }
        self.receiver.decoder = None;
        self.order = FrameOrder::new();
    }

    /// Take an event and return the sound of a voice frame.
    ///
    /// Frames of other streams, and frames that come late or twice, are left out.
    /// After a gap the decoder begins anew. A place above 20 ends the call.
    ///
    /// # Errors
    ///
    /// Returns why the link ended.
    fn consume(&mut self, event: &Event) -> Result<Option<Audio>, Failure> {
        match event {
            Event::VoiceStart {
                stream_id, header, ..
            } => {
                self.stop(true);
                self.active = Some(*stream_id);
                self.receiver.start(header);
            }
            Event::VoiceFrame {
                stream_id,
                seq,
                frame,
            } if self.active == Some(*stream_id) => {
                let Some(index) = FrameSequence::new(*seq) else {
                    self.stop(true);
                    return Ok(None);
                };
                match self.order.observe(index) {
                    FrameArrival::Late => return Ok(None),
                    FrameArrival::AfterGap { .. } => {
                        self.receiver.losses = self.receiver.losses.saturating_add(1);
                        self.receiver.decoder = Some(AmbeDecoder::new());
                    }
                    FrameArrival::InOrder => {}
                }
                return Ok(self.receiver.decode(&frame.ambe));
            }
            Event::VoiceEnd { stream_id, reason } if self.active == Some(*stream_id) => {
                self.stop(*reason != VoiceEndReason::Eot);
            }
            Event::Disconnected { reason } => {
                return Err(format!("The link ended: {reason}.").into());
            }
            _ => {}
        }
        Ok(None)
    }
}
