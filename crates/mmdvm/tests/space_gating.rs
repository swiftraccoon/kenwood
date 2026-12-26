//! Queued frames go out only when the modem has space for them.

use std::time::Duration;

use mmdvm::{AsyncModem, ShellError};
use mmdvm_core::{Command, MmdvmFrame};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::time::timeout;

use checked_newtype as _;
#[cfg(feature = "dstar")]
use dstar_gateway_core as _;
use kenwood_transport as _;
use thiserror as _;
use tracing as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The two ends of a stream. The answer to the question for the version,
/// version 2, is written already.
async fn duplex_pair() -> Result<(DuplexStream, DuplexStream), Box<dyn std::error::Error>> {
    let (client, mut peer) = tokio::io::duplex(4096);
    let mut payload = vec![0_u8; 20];
    *payload.first_mut().ok_or("version header byte")? = 2;
    payload.extend_from_slice(b"TEST");
    modem_write(
        &mut peer,
        &MmdvmFrame::with_payload(Command::GET_VERSION, payload)?,
    )
    .await?;
    Ok((client, peer))
}

/// Read all complete frames that the program has written so far.
async fn drain_frames(stream: &mut DuplexStream, deadline: Duration) -> Vec<MmdvmFrame> {
    let mut buf = Vec::with_capacity(4096);
    let mut out = Vec::new();
    let mut scratch = [0u8; 512];
    let deadline_at = tokio::time::Instant::now() + deadline;

    loop {
        let remaining = deadline_at.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match timeout(remaining, stream.read(&mut scratch)).await {
            Ok(Ok(0) | Err(_)) | Err(_) => break,
            Ok(Ok(n)) => {
                if let Some(slice) = scratch.get(..n) {
                    buf.extend_from_slice(slice);
                }
            }
        }
        loop {
            match MmdvmFrame::from_bytes(&buf) {
                Ok(Some((frame, consumed))) => {
                    out.push(frame);
                    drop(buf.drain(..consumed));
                }
                Ok(None) => break,
                Err(_) => {
                    if buf.is_empty() {
                        break;
                    }
                    let _discarded = buf.remove(0);
                }
            }
        }
    }
    out
}

async fn modem_write(stream: &mut DuplexStream, frame: &MmdvmFrame) -> TestResult {
    let bytes = frame.to_bytes();
    stream.write_all(&bytes).await?;
    stream.flush().await?;
    Ok(())
}

/// A status of version 2 with this number of free slots for D-STAR.
fn status_v2(dstar_space: u8) -> Vec<u8> {
    // D-STAR, no flags, and no space for the other modes.
    vec![1, 0, 0, dstar_space, 0, 0, 0, 0, 0, 0, 0, 0]
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn zero_space_means_no_header_drained() -> TestResult {
    let (client_side, mut modem_side) = duplex_pair().await?;
    let mut modem = AsyncModem::spawn(client_side);

    tokio::time::advance(Duration::from_millis(5)).await;
    let _init = drain_frames(&mut modem_side, Duration::from_millis(100)).await;

    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(0))?,
    )
    .await?;

    modem.send_dstar_header([1u8; 41]).await?;

    tokio::time::advance(Duration::from_millis(1000)).await;
    let frames = drain_frames(&mut modem_side, Duration::from_millis(100)).await;

    assert!(
        !frames.iter().any(|f| f.command() == Command::DSTAR_HEADER),
        "header MUST NOT drain with 0 dstar_space: {:?}",
        frames.iter().map(MmdvmFrame::command).collect::<Vec<_>>()
    );
    Ok(())
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn header_needs_five_slots() -> TestResult {
    let (client_side, mut modem_side) = duplex_pair().await?;
    let mut modem = AsyncModem::spawn(client_side);

    tokio::time::advance(Duration::from_millis(5)).await;
    let _init = drain_frames(&mut modem_side, Duration::from_millis(100)).await;

    // `m_dstarSpace > 4U` in `MMDVMHost/Modem.cpp:1053`: 4 are not enough.
    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(4))?,
    )
    .await?;
    modem.send_dstar_header([2u8; 41]).await?;

    tokio::time::advance(Duration::from_millis(200)).await;
    let frames = drain_frames(&mut modem_side, Duration::from_millis(100)).await;
    assert!(
        !frames.iter().any(|f| f.command() == Command::DSTAR_HEADER),
        "header must NOT drain with only 4 slots: {:?}",
        frames.iter().map(MmdvmFrame::command).collect::<Vec<_>>()
    );

    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(5))?,
    )
    .await?;
    tokio::time::advance(Duration::from_millis(200)).await;
    let frames = drain_frames(&mut modem_side, Duration::from_millis(100)).await;
    assert!(
        frames.iter().any(|f| f.command() == Command::DSTAR_HEADER),
        "header must drain once 5 slots reported: {:?}",
        frames.iter().map(MmdvmFrame::command).collect::<Vec<_>>()
    );
    Ok(())
}

/// Every written frame counts against the space until the next status.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn local_space_depletes_between_status_polls() -> TestResult {
    let (client_side, mut modem_side) = duplex_pair().await?;
    let mut modem = AsyncModem::spawn(client_side);

    tokio::time::advance(Duration::from_millis(5)).await;
    let _init = drain_frames(&mut modem_side, Duration::from_millis(100)).await;

    // The only status for now.
    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(3))?,
    )
    .await?;

    // Two frames go out, and one slot stays free.
    modem.send_dstar_data([1u8; 12]).await?;
    modem.send_dstar_data([2u8; 12]).await?;
    modem.send_dstar_data([3u8; 12]).await?;

    tokio::time::advance(Duration::from_millis(1000)).await;
    let frames = drain_frames(&mut modem_side, Duration::from_millis(100)).await;
    let data_count = frames
        .iter()
        .filter(|f| f.command() == Command::DSTAR_DATA)
        .count();
    assert_eq!(
        data_count,
        2,
        "exactly two data frames may drain from 3 reported slots: {:?}",
        frames.iter().map(MmdvmFrame::command).collect::<Vec<_>>()
    );

    // With the next status, the third one goes out.
    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(3))?,
    )
    .await?;
    tokio::time::advance(Duration::from_millis(500)).await;
    let frames = drain_frames(&mut modem_side, Duration::from_millis(100)).await;
    let data_count = frames
        .iter()
        .filter(|f| f.command() == Command::DSTAR_DATA)
        .count();
    assert_eq!(
        data_count, 1,
        "the held frame drains after a fresh status report"
    );
    Ok(())
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn data_needs_two_slots() -> TestResult {
    let (client_side, mut modem_side) = duplex_pair().await?;
    let mut modem = AsyncModem::spawn(client_side);

    tokio::time::advance(Duration::from_millis(5)).await;
    let _init = drain_frames(&mut modem_side, Duration::from_millis(100)).await;

    // `m_dstarSpace > 1U` in `MMDVMHost/Modem.cpp:1054`: 1 is not enough.
    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(1))?,
    )
    .await?;
    modem.send_dstar_data([3u8; 12]).await?;

    tokio::time::advance(Duration::from_millis(200)).await;
    let frames = drain_frames(&mut modem_side, Duration::from_millis(100)).await;
    assert!(
        !frames.iter().any(|f| f.command() == Command::DSTAR_DATA),
        "data frame must NOT drain with only 1 slot: {:?}",
        frames.iter().map(MmdvmFrame::command).collect::<Vec<_>>()
    );

    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(2))?,
    )
    .await?;
    tokio::time::advance(Duration::from_millis(200)).await;
    let frames = drain_frames(&mut modem_side, Duration::from_millis(100)).await;
    assert!(
        frames.iter().any(|f| f.command() == Command::DSTAR_DATA),
        "data frame must drain with 2 slots: {:?}",
        frames.iter().map(MmdvmFrame::command).collect::<Vec<_>>()
    );
    Ok(())
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn eot_needs_two_slots() -> TestResult {
    let (client_side, mut modem_side) = duplex_pair().await?;
    let mut modem = AsyncModem::spawn(client_side);

    tokio::time::advance(Duration::from_millis(5)).await;
    let _init = drain_frames(&mut modem_side, Duration::from_millis(100)).await;

    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(1))?,
    )
    .await?;
    modem.send_dstar_eot().await?;

    tokio::time::advance(Duration::from_millis(200)).await;
    let frames = drain_frames(&mut modem_side, Duration::from_millis(100)).await;
    assert!(
        !frames.iter().any(|f| f.command() == Command::DSTAR_EOT),
        "EOT must NOT drain with only 1 slot: {:?}",
        frames.iter().map(MmdvmFrame::command).collect::<Vec<_>>()
    );

    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(2))?,
    )
    .await?;
    tokio::time::advance(Duration::from_millis(200)).await;
    let frames = drain_frames(&mut modem_side, Duration::from_millis(100)).await;
    assert!(
        frames.iter().any(|f| f.command() == Command::DSTAR_EOT),
        "EOT must drain with 2 slots: {:?}",
        frames.iter().map(MmdvmFrame::command).collect::<Vec<_>>()
    );
    Ok(())
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn playout_paces_one_frame_per_tick() -> TestResult {
    let (client_side, mut modem_side) = duplex_pair().await?;
    let mut modem = AsyncModem::spawn(client_side);

    tokio::time::advance(Duration::from_millis(5)).await;
    let _init = drain_frames(&mut modem_side, Duration::from_millis(100)).await;

    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(20))?,
    )
    .await?;
    tokio::time::advance(Duration::from_millis(11)).await;
    let _cleared = drain_frames(&mut modem_side, Duration::from_millis(2)).await;

    modem.send_dstar_data([1u8; 12]).await?;
    modem.send_dstar_data([2u8; 12]).await?;
    modem.send_dstar_data([3u8; 12]).await?;

    // As in `MMDVMHost/Modem.cpp:1049-1084`.
    tokio::time::advance(Duration::from_millis(10)).await;
    let first = drain_frames(&mut modem_side, Duration::from_millis(2)).await;
    let first_data = first
        .iter()
        .filter(|f| f.command() == Command::DSTAR_DATA)
        .count();
    assert_eq!(
        first_data, 1,
        "exactly one data frame per playout tick, got {first_data}: {first:?}"
    );

    tokio::time::advance(Duration::from_millis(10)).await;
    let second = drain_frames(&mut modem_side, Duration::from_millis(2)).await;
    let second_data = second
        .iter()
        .filter(|f| f.command() == Command::DSTAR_DATA)
        .count();
    assert_eq!(second_data, 1, "second tick must release the second frame");
    Ok(())
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn queue_cap_returns_buffer_full() -> TestResult {
    let (client_side, mut modem_side) = duplex_pair().await?;
    let mut modem = AsyncModem::spawn(client_side);

    tokio::time::advance(Duration::from_millis(5)).await;
    let _init = drain_frames(&mut modem_side, Duration::from_millis(100)).await;

    for i in 0..64 {
        modem
            .send_dstar_data([0u8; 12])
            .await
            .map_err(|e| format!("send {i} failed early: {e}"))?;
    }
    let overflow = modem.send_dstar_data([0u8; 12]).await;
    assert!(
        matches!(overflow, Err(ShellError::BufferFull { .. })),
        "send past the cap must fail with BufferFull, got {overflow:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn queue_blocked_then_replenished_drains_in_order() -> TestResult {
    let (client_side, mut modem_side) = duplex_pair().await?;
    let mut modem = AsyncModem::spawn(client_side);

    tokio::time::advance(Duration::from_millis(5)).await;
    let _init = drain_frames(&mut modem_side, Duration::from_millis(100)).await;

    // Enough space for voice, but the header is first.
    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(2))?,
    )
    .await?;
    modem.send_dstar_header([1u8; 41]).await?;
    modem.send_dstar_data([2u8; 12]).await?;
    modem.send_dstar_eot().await?;

    tokio::time::advance(Duration::from_millis(100)).await;
    let blocked = drain_frames(&mut modem_side, Duration::from_millis(50)).await;
    assert!(
        !blocked.iter().any(|f| matches!(
            f.command(),
            Command::DSTAR_HEADER | Command::DSTAR_DATA | Command::DSTAR_EOT
        )),
        "a blocked head must hold the whole queue: {blocked:?}"
    );

    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(10))?,
    )
    .await?;
    tokio::time::advance(Duration::from_millis(100)).await;
    let released = drain_frames(&mut modem_side, Duration::from_millis(100)).await;
    let seq: Vec<Command> = released
        .iter()
        .filter_map(|f| match f.command() {
            Command::DSTAR_HEADER | Command::DSTAR_DATA | Command::DSTAR_EOT => Some(f.command()),
            _ => None,
        })
        .collect();
    assert_eq!(
        seq,
        vec![
            Command::DSTAR_HEADER,
            Command::DSTAR_DATA,
            Command::DSTAR_EOT
        ],
        "replenished queue must drain in FIFO order"
    );
    Ok(())
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn shutdown_with_stuck_queue_returns_within_flush_deadline() -> TestResult {
    let (client_side, mut modem_side) = duplex_pair().await?;
    let mut modem = AsyncModem::spawn(client_side);

    tokio::time::advance(Duration::from_millis(5)).await;
    let _init = drain_frames(&mut modem_side, Duration::from_millis(100)).await;

    // The modem never has space for it.
    modem.send_dstar_data([7u8; 12]).await?;

    let result = timeout(Duration::from_secs(30), modem.shutdown()).await;
    let completed = result
        .map_err(|_| "shutdown must not hang forever on a stuck TX queue")?
        .map_err(|e| format!("shutdown must recover the transport: {e}"))?;
    assert_eq!(
        completed.summary().dropped_frames(),
        Some(1),
        "the frame that was not sent"
    );
    assert!(
        completed
            .summary()
            .events()
            .iter()
            .any(|event| matches!(event, mmdvm::Event::TxDropped { frames: 1 })),
        "the event that was not read"
    );
    drop(completed.into_transport());
    Ok(())
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn shutdown_flush_drains_when_modem_grants_space() -> TestResult {
    let (client_side, mut modem_side) = duplex_pair().await?;
    let mut modem = AsyncModem::spawn(client_side);

    tokio::time::advance(Duration::from_millis(5)).await;
    let _init = drain_frames(&mut modem_side, Duration::from_millis(100)).await;

    // The modem has no space for it yet.
    modem.send_dstar_data([9u8; 12]).await?;

    let shutdown_task = tokio::spawn(modem.shutdown());
    tokio::time::advance(Duration::from_millis(50)).await;

    // The task still asks for the status, or it would never learn of the space.
    let polls = {
        let mut buf = Vec::new();
        let mut scratch = [0u8; 512];
        let deadline = tokio::time::Instant::now() + Duration::from_millis(400);
        let mut frames = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match timeout(remaining, modem_side.read(&mut scratch)).await {
                Ok(Ok(0) | Err(_)) | Err(_) => break,
                Ok(Ok(n)) => {
                    if let Some(slice) = scratch.get(..n) {
                        buf.extend_from_slice(slice);
                    }
                }
            }
            while let Ok(Some((frame, consumed))) = MmdvmFrame::from_bytes(&buf) {
                frames.push(frame);
                drop(buf.drain(..consumed));
            }
            if frames.iter().any(|f| f.command() == Command::GET_STATUS) {
                break;
            }
        }
        frames
    };
    assert!(
        polls.iter().any(|f| f.command() == Command::GET_STATUS),
        "status polling must continue during the shutdown flush: {polls:?}"
    );

    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(10))?,
    )
    .await?;

    let flushed = drain_frames(&mut modem_side, Duration::from_millis(300)).await;
    assert!(
        flushed.iter().any(|f| f.command() == Command::DSTAR_DATA),
        "queued frame must drain once space is granted during shutdown: {flushed:?}"
    );

    let completed = timeout(Duration::from_secs(30), shutdown_task)
        .await
        .map_err(|_| "shutdown must complete after the queue drains")?
        .map_err(|e| format!("shutdown task panicked: {e}"))?
        .map_err(|e| format!("shutdown must succeed: {e}"))?;
    assert_eq!(
        completed.summary().dropped_frames(),
        Some(0),
        "successful FIFO draining leaves no queued-frame loss"
    );
    drop(completed.into_transport());
    Ok(())
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn shutdown_after_loop_exit_still_recovers_transport() -> TestResult {
    let (client_side, modem_side) = duplex_pair().await?;
    let mut modem = AsyncModem::spawn(client_side);

    tokio::time::advance(Duration::from_millis(5)).await;

    modem.send_dstar_data([0x55; 12]).await?;
    // The end of the stream, and of the task.
    drop(modem_side);
    let mut observed_drop = false;
    while let Ok(Some(event)) = timeout(Duration::from_millis(200), modem.next_event()).await {
        observed_drop |= matches!(event, mmdvm::Event::TxDropped { frames: 1 });
    }
    assert!(
        observed_drop,
        "the ordinary event path reports the discarded queued frame"
    );

    let completed = timeout(Duration::from_secs(5), modem.shutdown())
        .await
        .map_err(|_| "shutdown after loop exit must not hang")?
        .map_err(|e| format!("shutdown after loop exit must recover the transport: {e}"))?;
    assert_eq!(
        completed.summary().dropped_frames(),
        Some(1),
        "the completion count survives consumption of every shutdown event"
    );
    assert!(
        completed.summary().events().is_empty(),
        "already consumed events are not duplicated"
    );
    drop(completed.into_transport());
    Ok(())
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn fifo_order_preserved_end_to_end() -> TestResult {
    let (client_side, mut modem_side) = duplex_pair().await?;
    let mut modem = AsyncModem::spawn(client_side);

    tokio::time::advance(Duration::from_millis(5)).await;
    let _init = drain_frames(&mut modem_side, Duration::from_millis(100)).await;

    modem_write(
        &mut modem_side,
        &MmdvmFrame::with_payload(Command::GET_STATUS, status_v2(20))?,
    )
    .await?;

    modem.send_dstar_header([1u8; 41]).await?;
    modem.send_dstar_data([2u8; 12]).await?;
    modem.send_dstar_data([3u8; 12]).await?;
    modem.send_dstar_eot().await?;

    tokio::time::advance(Duration::from_millis(200)).await;
    let frames = drain_frames(&mut modem_side, Duration::from_millis(200)).await;

    // Without the questions for the status.
    let seq: Vec<Command> = frames
        .iter()
        .filter_map(|f| match f.command() {
            Command::DSTAR_HEADER | Command::DSTAR_DATA | Command::DSTAR_EOT => Some(f.command()),
            _ => None,
        })
        .collect();
    assert_eq!(
        seq,
        vec![
            Command::DSTAR_HEADER,
            Command::DSTAR_DATA,
            Command::DSTAR_DATA,
            Command::DSTAR_EOT
        ],
        "FIFO order must be preserved end-to-end"
    );
    Ok(())
}
