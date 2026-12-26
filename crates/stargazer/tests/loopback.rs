// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later

//! Records a transmission from a local `DExtra` reflector.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dstar_gateway_core::codec::StreamEncoder;
use dstar_gateway_core::{
    Callsign, DstarHeader, FrameSequence, HeaderFlags, ProtocolKind, StreamId, Suffix, VoiceFrame,
};
use stargazer::config::Config;
use stargazer::control::Coordinator;
use stargazer::writer::Writer;
use tokio::net::UdpSocket;

// The library and the program use these packages.
use aprs as _;
use checked_newtype as _;
use chrono as _;
use clap as _;
use cli_console as _;
use dstar_gateway as _;
use durable_file as _;
use mbelib_rs as _;
use recorder_core as _;
use reqwest as _;
use serde as _;
use thiserror as _;
use tracing as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What the reflector sends to a client: a header, three voice frames and the
/// end.
fn transmission() -> Vec<Vec<u8>> {
    const SEQUENCES: [FrameSequence; 3] = [
        FrameSequence::ZERO,
        FrameSequence::new(1).unwrap(),
        FrameSequence::new(2).unwrap(),
    ];
    let stream = StreamEncoder {
        protocol: ProtocolKind::DExtra,
        stream_id: const { StreamId::new(0x1234).unwrap() },
        header: DstarHeader {
            flags: HeaderFlags::NONE,
            rpt2: Callsign::from_wire_bytes(*b"XRF001 G"),
            rpt1: Callsign::from_wire_bytes(*b"XRF001 B"),
            ur_call: Callsign::from_wire_bytes(*b"CQCQCQ  "),
            my_call: Callsign::from_wire_bytes(*b"W1AW    "),
            my_suffix: Suffix::from_wire_bytes(*b"D75 "),
        },
    };
    let mut packets = Vec::from_iter(stream.encode_header());
    // The encoder writes no flags, but other senders do.
    if let Some(flag) = packets.first_mut().and_then(|header| header.get_mut(15)) {
        *flag = 0x40;
    }
    packets.extend(SEQUENCES.map(|seq| stream.encode_frame(seq, &VoiceFrame::silence())));
    packets.push(stream.encode_end(const { FrameSequence::new(3).unwrap() }));
    packets
}

/// A `DExtra` reflector that accepts a link and then sends the transmission.
async fn fake_reflector()
-> Result<(SocketAddr, tokio::task::JoinHandle<std::io::Result<()>>), std::io::Error> {
    let sock = UdpSocket::bind("127.0.0.1:0").await?;
    let addr = sock.local_addr()?;
    let handle = tokio::spawn(async move {
        let mut buf = [0u8; 256];
        loop {
            let (n, src) = sock.recv_from(&mut buf).await?;
            if n == 11 && buf.get(9) == Some(&b'B') {
                let _sent = sock.send_to(b"N0CALL  DBACK\0", src).await?;
                for packet in transmission() {
                    let _sent = sock.send_to(&packet, src).await?;
                }
            }
            // Polls and the end of the link need no answer.
        }
    });
    Ok((addr, handle))
}

#[tokio::test]
async fn records_one_transmission_end_to_end() -> TestResult {
    let (reflector_addr, mut reflector) = fake_reflector().await?;
    let dir = tempfile::tempdir()?;

    let config: Config = format!(
        r#"
callsign = "N0CALL"
recordings_dir = {}
max_capture_seconds = 60
max_concurrent_captures = 2
[[record]]
reflector = "XRF001"
protocol = "dextra"
host = "{}"
port = {}
modules = ["B"]
"#,
        toml::Value::String(dir.path().to_string_lossy().into_owned()),
        reflector_addr.ip(),
        reflector_addr.port()
    )
    .parse()?;
    let writer = Arc::new(Writer::new(dir.path().to_path_buf(), true));
    let mut coordinator = Coordinator::new(config, dir.path().join("recorder.toml"), writer)?;
    coordinator.spawn_initial();

    let json_path = wait_for_json(dir.path().to_path_buf())
        .await?
        .ok_or("no recording appeared")?;

    let doc: serde_json::Value = serde_json::from_slice(&std::fs::read(&json_path)?)?;
    let at = |path: &str| {
        doc.pointer(path)
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    };
    assert_eq!(at("/reflector"), "XRF001");
    assert_eq!(at("/module"), "B");
    assert_eq!(at("/protocol"), "dextra");
    assert_eq!(at("/stream_id"), "1234");
    assert_eq!(at("/header/my_callsign"), "W1AW");
    let flags = serde_json::json!([0x40, 0, 0]);
    assert_eq!(at("/header/flags"), flags, "flags as they were received");
    assert_eq!(
        at("/header/diagnostics"),
        serde_json::json!(["the flags of the DExtra header are 40 00 00, not zero"]),
        "what the decoder tolerated is part of the recording"
    );
    assert_eq!(at("/frames/received"), 3);
    assert_eq!(at("/end_reason"), "eot");
    assert!(json_path.with_extension("ambe").exists());
    assert!(json_path.with_extension("wav").exists());

    let completed =
        tokio::time::timeout(Duration::from_secs(5), coordinator.shutdown_all()).await?;
    let summary = completed
        .into_iter()
        .next()
        .ok_or("the target has not ended")?
        .result?;
    assert_eq!(summary.recordings_written(), 1);
    assert_eq!(summary.failed_writes(), 0);
    reflector.abort();
    match (&mut reflector).await {
        Err(error) if error.is_cancelled() => {}
        Ok(result) => result?,
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

async fn wait_for_json(base: PathBuf) -> Result<Option<PathBuf>, std::io::Error> {
    for _ in 0..100u32 {
        if let Some(found) = find_json(&base)? {
            return Ok(Some(found));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(None)
}

fn find_json(dir: &Path) -> std::io::Result<Option<PathBuf>> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            if let Some(found) = find_json(&path)? {
                return Ok(Some(found));
            }
        } else if path.extension().is_some_and(|e| e == "json") {
            return Ok(Some(path));
        }
    }
    Ok(None)
}
