//! Prints for one minute the positions that stations send in the slow data of
//! their voice.
//!
//! ```text
//! cargo run -p dstar-gateway --example dprs_positions -- N0CALL REF000 HOST:20001 C
//! ```

use std::env;
use std::error::Error;
use std::time::Duration;

use aprs::{AprsData, dprs::DprsPacket};
use dstar_gateway::tokio_shell::Connector;
use dstar_gateway_core::Event;
use dstar_gateway_core::slowdata::{SlowData, SlowDataCollector};
use dstar_gateway_core::types::{FrameSequence, StreamId};
use dstar_gateway_core::voice::VoiceFrame;

mod common;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt::init();
    let arguments: Vec<String> = env::args().skip(1).collect();
    let [callsign, reflector, endpoint, module] = arguments.as_slice() else {
        return Err("arguments: CALLSIGN REFLECTOR HOST:PORT MODULE".into());
    };
    let target = common::target(callsign, reflector, endpoint, module)?;

    let mut link = Connector::new().connect(&target).await?;
    let mut positions = Positions::default();
    let end = tokio::time::Instant::now() + Duration::from_secs(60);
    while let Ok(Some(event)) = tokio::time::timeout_at(end, link.session.next_event()).await {
        if let Event::VoiceFrame {
            stream_id,
            seq,
            frame,
        } = event
        {
            positions.print(stream_id, seq, frame);
        }
    }
    link.session.disconnect().await?;
    Ok(())
}

/// The slow data of one stream after the other.
#[derive(Debug, Default)]
struct Positions {
    stream: Option<StreamId>,
    slow_data: SlowDataCollector,
}

impl Positions {
    fn print(&mut self, stream: StreamId, number: u8, frame: VoiceFrame) {
        if self.stream != Some(stream) {
            self.stream = Some(stream);
            self.slow_data = SlowDataCollector::new();
        }
        let Some(sequence) = FrameSequence::new(number) else {
            return;
        };
        for received in self.slow_data.push(sequence, frame.slow_data) {
            match received {
                Ok(SlowData::Gps(line)) => println!("{}", description(line.as_str())),
                Ok(_) => {}
                Err(error) => println!("damaged slow data: {error}"),
            }
        }
    }
}

/// What a line of GPS data says, in words.
fn description(line: &str) -> String {
    let packet = match line.parse::<DprsPacket>() {
        Ok(packet) => packet,
        Err(error) => return format!("no D-PRS sentence, {error}: {line}"),
    };
    let source = packet.source();
    match packet.data() {
        Ok(AprsData::Position(report)) => {
            format!("{source} is at {}: {}", report.position(), report.comment())
        }
        Ok(_) => format!("{source} sends no position: {line}"),
        Err(error) => format!("{source} sends an unreadable packet, {error}: {line}"),
    }
}
