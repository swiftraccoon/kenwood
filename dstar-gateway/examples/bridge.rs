//! Passes voice between a module of one reflector and a module of another.
//!
//! Each header gets the routing of its new reflector; stream identifiers,
//! voice and slow data stay as they are. The example does not detect loops:
//! two bridges between the same modules repeat every call without end. Use it
//! between reflectors of your own only. It refuses to start unless the last
//! argument is `--forward`.
//!
//! ```text
//! cargo run -p dstar-gateway --example bridge -- N0CALL \
//!     XRF000 127.0.0.1:30001 A XRF000 127.0.0.1:30001 B --forward
//! ```

use std::env;
use std::error::Error;

use dstar_gateway::tokio_shell::{AsyncSession, Connector, ShellError};
use dstar_gateway_core::Event;
use dstar_gateway_core::header::{DstarHeader, RelayRouting};
use dstar_gateway_core::types::{FrameSequence, StreamId};

mod common;

const USAGE: &str = "arguments: CALLSIGN REFLECTOR HOST:PORT MODULE REFLECTOR HOST:PORT MODULE \
                     --forward";

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt::init();
    let arguments: Vec<String> = env::args().skip(1).collect();
    let [callsign, first @ .., confirmation] = arguments.as_slice() else {
        return Err(USAGE.into());
    };
    let [
        name,
        endpoint,
        module,
        other_name,
        other_endpoint,
        other_module,
    ] = first
    else {
        return Err(USAGE.into());
    };
    if confirmation != "--forward" {
        return Err(USAGE.into());
    }
    let target = common::target(callsign, name, endpoint, module)?;
    let other_target = common::target(callsign, other_name, other_endpoint, other_module)?;

    let connector = Connector::new();
    let (link, other_link) =
        tokio::try_join!(connector.connect(&target), connector.connect(&other_target))?;
    let mut side = Side {
        session: link.session,
        routing: target.routing(name.parse()?),
        sending: None,
    };
    let mut other = Side {
        session: other_link.session,
        routing: other_target.routing(other_name.parse()?),
        sending: None,
    };
    println!("the bridge is up");

    let forwarded = forward(&mut side, &mut other).await;
    // A link that has ended by itself says so here.
    for end in [&mut side, &mut other] {
        if let Err(error) = end.session.disconnect().await {
            println!("{error}");
        }
    }
    Ok(forwarded?)
}

/// One end of the bridge.
#[derive(Debug)]
struct Side {
    session: AsyncSession,
    routing: RelayRouting,
    /// The stream that goes out here.
    sending: Option<StreamId>,
}

/// Passes events on until one of the links ends.
async fn forward(side: &mut Side, other: &mut Side) -> Result<(), ShellError> {
    loop {
        let (event, receiver) = tokio::select! {
            event = side.session.next_event() => (event, &mut *other),
            event = other.session.next_event() => (event, &mut *side),
        };
        let Some(event) = event else {
            return Ok(());
        };
        receiver.send(event).await?;
    }
}

impl Side {
    async fn send(&mut self, event: Event) -> Result<(), ShellError> {
        match event {
            Event::VoiceStart {
                stream_id, header, ..
            } => {
                self.sending = Some(stream_id);
                let header = DstarHeader::for_relay(self.routing, header.my_call, header.my_suffix)
                    .with_flags(header.flags);
                self.session.send_header(header, stream_id).await
            }
            Event::VoiceFrame {
                stream_id,
                seq,
                frame,
            } if self.sending == Some(stream_id) => match FrameSequence::new(seq) {
                Some(sequence) => self.session.send_voice(stream_id, sequence, frame).await,
                None => Ok(()),
            },
            Event::VoiceEnd { stream_id, .. } if self.sending == Some(stream_id) => {
                self.sending = None;
                self.session.send_eot(stream_id, FrameSequence::ZERO).await
            }
            _ => Ok(()),
        }
    }
}
