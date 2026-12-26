//! Sends 1.2 seconds of silence to a module of a reflector.
//!
//! Everyone who listens to the module receives the transmission. The example
//! therefore links only, unless the last argument is `--transmit`.
//!
//! ```text
//! cargo run -p dstar-gateway --example send_voice -- N0CALL XRF000 127.0.0.1:30001 A --transmit
//! ```

use std::env;
use std::error::Error;
use std::time::Duration;

use dstar_gateway::tokio_shell::{AsyncSession, Connector, ShellError, fresh_stream_id};
use dstar_gateway_core::header::DstarHeader;
use dstar_gateway_core::slowdata;
use dstar_gateway_core::types::{FrameSequence, Suffix};
use dstar_gateway_core::voice::VoiceFrame;

mod common;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt::init();
    let mut arguments: Vec<String> = env::args().skip(1).collect();
    let is_sending = arguments
        .pop_if(|last| last.as_str() == "--transmit")
        .is_some();
    let [callsign, reflector, endpoint, module] = arguments.as_slice() else {
        return Err("arguments: CALLSIGN REFLECTOR HOST:PORT MODULE [--transmit]".into());
    };
    let target = common::target(callsign, reflector, endpoint, module)?;

    let mut link = Connector::new().connect(&target).await?;
    println!("linked to {reflector} {module} at {}", link.peer);
    let sent = if is_sending {
        let routing = target.routing(reflector.parse()?);
        let header = DstarHeader::for_relay(routing, target.callsign.into(), Suffix::EMPTY);
        send_silence(&mut link.session, header).await
    } else {
        println!("nothing is sent without --transmit");
        Ok(())
    };
    let ended = link.session.disconnect().await;
    sent?;
    Ok(ended?)
}

/// Sends a header, 60 frames in steps of 20 ms, and the end of the stream.
async fn send_silence(session: &mut AsyncSession, header: DstarHeader) -> Result<(), ShellError> {
    let stream = fresh_stream_id();
    session.send_header(header, stream).await?;
    let mut sequence = FrameSequence::ZERO;
    for _ in 0..60 {
        let frame = VoiceFrame {
            slow_data: slowdata::filler(sequence),
            ..VoiceFrame::silence()
        };
        session.send_voice(stream, sequence, frame).await?;
        sequence = sequence.next();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    session.send_eot(stream, sequence).await
}
