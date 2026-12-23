//! Checks the commands of `guarded_round_trip` and their order.

use super::{
    COMMAND_GUARDED_KEY, COMMAND_KEY, COMMAND_SNAPSHOT, FrontPanelKey, GuardedKeyOutcomeKind,
    KeyPhase, METADATA_OFFSET, MetadataFixture, RESULT_CONTEXT_CHANGED, RESULT_OK, RLE_OFFSET,
    TestResult, direct_automation_session_without_snapshot, encode_solid_frame, metadata_bytes,
    queue_range,
};
use crate::radio::Radio;
use crate::radio::automation::workflow::{NavigationError, NavigationKey, NavigationStep};
use crate::screen::{SCREEN_BYTES, ScreenFrame};
use kenwood_transport::MockTransport;
use std::time::Duration;

fn capture(mock: &mut MockTransport, sequence: u32, color: u8) -> TestResult {
    let encoded = encode_solid_frame(color, color)?;
    let count = 3 * sequence + 1;
    let metadata = metadata_bytes(MetadataFixture {
        seqlock: 2 * count,
        command_count: count,
        generation: sequence + 1,
        capture_result: RESULT_OK,
        capture_attempts: 1,
        crc32: ScreenFrame::from_rgb565_le(vec![color; SCREEN_BYTES])?.crc32(),
        last_command: COMMAND_SNAPSHOT,
        last_host_sequence: sequence,
        rle_encoded_length: u32::try_from(encoded.len())?,
        ..MetadataFixture::default()
    })?;
    mock.expect(
        format!("GM S{sequence:06X}\r").into_bytes(),
        format!("GM S{sequence:06X}00\r").into_bytes(),
    );
    queue_range(mock, METADATA_OFFSET, &metadata)?;
    queue_range(mock, RLE_OFFSET, &encoded)?;
    queue_range(mock, METADATA_OFFSET, &metadata)
}

fn menu_tap(mock: &mut MockTransport, sequence: u32) -> TestResult {
    let color = u8::try_from(sequence)?;
    let count = 3 * sequence + 3;
    let metadata = metadata_bytes(MetadataFixture {
        seqlock: 2 * count,
        command_count: count,
        generation: sequence + 1,
        capture_result: RESULT_OK,
        capture_attempts: 1,
        crc32: ScreenFrame::from_rgb565_le(vec![color; SCREEN_BYTES])?.crc32(),
        last_command: COMMAND_KEY,
        last_host_sequence: 2 * sequence + 1,
        last_key: u32::from(FrontPanelKey::Menu.as_raw()),
        last_phase: u32::from(KeyPhase::Release.as_raw()),
        ..MetadataFixture::default()
    })?;
    if sequence == 0 {
        mock.expect(b"GM G01,000\r", b"GM G01,00000\r");
        mock.expect(b"GM K01,101\r", b"GM K01,10100\r");
    } else {
        mock.expect(b"GM G01,002\r", b"GM G01,00200\r");
        mock.expect(b"GM K01,103\r", b"GM K01,10300\r");
    }
    queue_range(mock, METADATA_OFFSET, &metadata)?;
    queue_range(mock, METADATA_OFFSET, &metadata)
}

fn menu_step(before: &ScreenFrame) -> NavigationStep<'_> {
    NavigationStep {
        before,
        key: NavigationKey::Menu,
    }
}

#[tokio::test(start_paused = true)]
async fn verifies_intermediate_and_return_frames() -> TestResult {
    let mut mock = MockTransport::new();
    capture(&mut mock, 0, 0)?;
    menu_tap(&mut mock, 0)?;
    capture(&mut mock, 1, 1)?;
    menu_tap(&mut mock, 1)?;
    capture(&mut mock, 2, 0)?;
    let mut radio = Radio::new(mock);
    let mut session = direct_automation_session_without_snapshot(&mut radio);
    let home = ScreenFrame::from_rgb565_le(vec![0; SCREEN_BYTES])?;
    let menu = ScreenFrame::from_rgb565_le(vec![1; SCREEN_BYTES])?;
    let result = session
        .guarded_round_trip(menu_step(&home), &[menu_step(&menu)])
        .await?;
    assert_eq!(
        result.metadata().generation(),
        3,
        "return must be freshly captured"
    );
    assert!(
        result.frame() == &home,
        "returned screen must be the original"
    );
    assert!(
        session.is_valid(),
        "checked navigation keeps the session usable"
    );
    radio.transport.assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn screen_mismatch_stops_at_entry_midway_or_after_return() -> TestResult {
    let home = ScreenFrame::from_rgb565_le(vec![0; SCREEN_BYTES])?;
    let menu = ScreenFrame::from_rgb565_le(vec![1; SCREEN_BYTES])?;
    for completed in 0..=2 {
        let mut mock = MockTransport::new();
        for index in 0..completed {
            capture(&mut mock, index, u8::try_from(index)?)?;
            menu_tap(&mut mock, index)?;
        }
        capture(&mut mock, completed, 2)?;
        let mut radio = Radio::new(mock);
        let mut session = direct_automation_session_without_snapshot(&mut radio);
        let result = session
            .guarded_round_trip(menu_step(&home), &[menu_step(&menu)])
            .await;
        let expected = usize::try_from(completed)?;
        assert!(
            matches!(result, Err(NavigationError::ScreenMismatch { completed }) if completed == expected),
            "screen mismatch must stop after {expected} taps"
        );
        assert!(
            session.guarded_input_lease.is_none(),
            "no mismatched lease may survive"
        );
        assert_eq!(
            radio.transport.writes().len(),
            expected * 9 + 5,
            "no cleanup key"
        );
        radio.transport.assert_complete();
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn live_context_change_stops_without_a_return_key() -> TestResult {
    let home = ScreenFrame::from_rgb565_le(vec![0; SCREEN_BYTES])?;
    let menu = ScreenFrame::from_rgb565_le(vec![1; SCREEN_BYTES])?;
    let mut mock = MockTransport::new();
    capture(&mut mock, 0, 0)?;
    mock.expect(b"GM G01,000\r", b"GM G01,00002\r");
    let changed = metadata_bytes(MetadataFixture {
        seqlock: 4,
        generation: 1,
        command_count: 2,
        capture_result: RESULT_OK,
        capture_attempts: 1,
        crc32: home.crc32(),
        last_command: COMMAND_GUARDED_KEY,
        last_key: u32::from(FrontPanelKey::Menu.as_raw()),
        last_phase: u32::from(KeyPhase::Press.as_raw()),
        last_key_result: RESULT_CONTEXT_CHANGED,
        ..MetadataFixture::default()
    })?;
    queue_range(&mut mock, METADATA_OFFSET, &changed)?;
    queue_range(&mut mock, METADATA_OFFSET, &changed)?;
    let mut radio = Radio::new(mock);
    let mut session = direct_automation_session_without_snapshot(&mut radio);
    let result = session
        .guarded_round_trip(menu_step(&home), &[menu_step(&menu)])
        .await;
    assert!(
        matches!(result, Err(NavigationError::Stopped { completed: 0, outcome })
            if outcome.kind() == GuardedKeyOutcomeKind::ContextChanged),
        "the workflow must preserve the firmware refusal"
    );
    assert_eq!(
        radio.transport.writes().len(),
        8,
        "no release or recovery key"
    );
    radio.transport.assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn cancellation_during_settle_leaves_no_lease_or_cleanup_input() -> TestResult {
    let home = ScreenFrame::from_rgb565_le(vec![0; SCREEN_BYTES])?;
    let menu = ScreenFrame::from_rgb565_le(vec![1; SCREEN_BYTES])?;
    let mut mock = MockTransport::new();
    capture(&mut mock, 0, 0)?;
    menu_tap(&mut mock, 0)?;
    let mut radio = Radio::new(mock);
    let mut session = direct_automation_session_without_snapshot(&mut radio);
    let result = tokio::time::timeout(
        Duration::from_millis(150),
        session.guarded_round_trip(menu_step(&home), &[menu_step(&menu)]),
    )
    .await;
    assert!(result.is_err(), "cancel during the post-release delay");
    assert!(
        session.is_valid(),
        "the authenticated release must complete"
    );
    assert!(
        session.guarded_input_lease.is_none(),
        "the first tap used its lease"
    );
    assert_eq!(radio.transport.writes().len(), 9, "no cancellation input");
    radio.transport.assert_complete();
    Ok(())
}
