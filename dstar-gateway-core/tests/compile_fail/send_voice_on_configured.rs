//! A session without a link has no method `send_voice`.

use dstar_gateway_core::session::client::{DExtra, Session};
use dstar_gateway_core::types::{FrameSequence, Module, StreamId};
use dstar_gateway_core::voice::VoiceFrame;
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut session = Session::<DExtra, _>::builder()
        .callsign("W1AW".parse()?)
        .local_module(Module::B)
        .reflector_module(Module::C)
        .peer("127.0.0.1:30001".parse()?)
        .build();
    let frame = VoiceFrame::silence();
    const STREAM: StreamId = StreamId::new(0x1234).unwrap();
    let _ = session.send_voice(
        Instant::now(),
        STREAM,
        FrameSequence::ZERO,
        &frame,
    );
    Ok(())
}
