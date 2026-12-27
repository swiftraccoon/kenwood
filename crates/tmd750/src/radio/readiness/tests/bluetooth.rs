//! Waiting for a radio that is reached over Bluetooth.

use super::*;

/// A paired radio.
fn radio() -> Result<Endpoint, Box<dyn std::error::Error>> {
    Ok(Endpoint::Bluetooth {
        address: "00:11:22:33:44:55".parse()?,
        channel: None,
    })
}

async fn wait_for_radio(
    host: &mut FakeHost,
    cancelled: &AtomicBool,
) -> Result<ReadinessReport, Box<dyn std::error::Error>> {
    let expected = identity()?;
    let radio = radio()?;
    Ok(verify_readiness(host, &radio, DEFAULT_BAUD, &expected, None, cancelled).await)
}

/// A radio whose first reply comes after `delay`.
fn slow_script(delay: Duration) -> MockTransport {
    let mut script = MockTransport::new();
    script.expect_reads(b"ID\r", []);
    script.queue_read_delayed(b"ID TM-D750\r", delay);
    script.expect(b"FV\r", b"FV 1.02\r");
    script.expect(b"TY\r", b"TY K,2,1\r");
    script
}

#[tokio::test(start_paused = true)]
async fn it_connects_anew_without_looking_for_a_port() -> TestResult {
    let mut host = FakeHost::new([ready_script()]);
    host.snapshot = Vec::new();
    let report = wait_for_radio(&mut host, &AtomicBool::new(false)).await?;
    assert_eq!(report.endpoint(), Some(&radio()?), "{report:?}");
    assert_eq!(host.enumerations, 0, "a paired radio has no port");
    let wait = format!("{:?}", Seen::Wait(BLUETOOTH_SETTLE));
    assert_eq!(host.seen()?.first(), Some(&wait));
    Ok(())
}

/// The radio holds back its first reply until 30 seconds after the end of the
/// session at the latest, here with 25 of them left. The next connection gets 10
/// seconds in any case.
#[tokio::test(start_paused = true)]
async fn the_first_reply_may_come_late() -> TestResult {
    let second = Duration::from_secs(1);
    for (delay, is_in_time) in [(second * 24, true), (second * 26, false)] {
        let mut host = FakeHost::new([slow_script(delay), ready_script()]);
        let report = wait_for_radio(&mut host, &AtomicBool::new(false)).await?;
        assert!(report.succeeded(), "{report:?}");
        assert_eq!(
            report.attempts.len(),
            if is_in_time { 1 } else { 2 },
            "{delay:?}"
        );
    }
    // Connecting took so long that only the least time is left.
    for (delay, is_in_time) in [(second * 9, true), (second * 11, false)] {
        let mut host = FakeHost::new([slow_script(delay), ready_script()]);
        host.open_cost = second * 24;
        let report = wait_for_radio(&mut host, &AtomicBool::new(false)).await?;
        assert!(report.succeeded(), "{report:?}");
        assert_eq!(
            report.attempts.len(),
            if is_in_time { 1 } else { 2 },
            "{delay:?}"
        );
    }
    Ok(())
}

/// Over USB, an attempt that could end after the budget does not begin.
#[tokio::test(start_paused = true)]
async fn attempts_begin_until_the_budget_is_used_up() -> TestResult {
    let mut host = FakeHost::new([]);
    host.open_cost = Duration::from_secs(20);
    host.open_errors = std::iter::repeat_n(io::ErrorKind::TimedOut, 10).collect();
    let report = wait_for_radio(&mut host, &AtomicBool::new(false)).await?;
    assert_eq!(report.ending, ReadinessEnding::BudgetExhausted);
    // They begin after 0, 22 and 44 seconds, and the last one ends after 64.
    assert_eq!(report.attempts.len(), 3);
    assert_eq!(report.elapsed, Duration::from_secs(64));
    Ok(())
}

#[test]
fn a_program_without_bluetooth_does_not_try_again() {
    for (error, can_be_repeated) in [
        (TransportError::BluetoothUnsupported, false),
        (TransportError::NotFound, true),
    ] {
        let attempt = ReadinessAttempt {
            outcome: ReadinessOutcome::Failed(ReadinessError::Open(error)),
            ..ReadinessAttempt::pending()
        };
        assert_eq!(attempt.can_be_repeated(), can_be_repeated, "{attempt:?}");
    }
}

/// Connecting can take 20 seconds, and so can the first reply. Neither holds up a
/// stop.
#[tokio::test(start_paused = true)]
async fn a_stop_ends_the_connecting_and_the_first_reply() -> TestResult {
    for never_opens in [true, false] {
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut host = FakeHost::new([slow_script(Duration::from_secs(20))]);
        host.never_opens = never_opens;
        let stop = Arc::clone(&cancelled);
        let stopping = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            stop.store(true, Ordering::Relaxed);
        });
        let started = tokio::time::Instant::now();
        let report = wait_for_radio(&mut host, &cancelled).await?;
        stopping.await?;
        assert_eq!(report.ending, ReadinessEnding::Cancelled);
        assert!(
            started.elapsed() <= Duration::from_secs(1) + STOP_INTERVAL,
            "{:?}",
            started.elapsed()
        );
        assert!(report.released(), "{report:?}");
        let expected: &[&[&[u8]]] = if never_opens { &[] } else { &[&[b"ID\r"]] };
        host.assert_wire(expected)?;
    }
    Ok(())
}

/// Without a wait before it, the radio is asked once.
#[tokio::test(start_paused = true)]
async fn an_observation_waits_for_the_first_reply_of_a_new_connection() -> TestResult {
    for (delay, is_in_time) in [(9, true), (11, false)] {
        let mut script = slow_script(Duration::from_secs(delay));
        script.expect(b"GW\r", b"GW 0\r");
        let mut host = FakeHost::new([script]);
        let any = Expectation::default();
        let stop = AtomicBool::new(false);
        let report = observe_control(&mut host, &radio()?, DEFAULT_BAUD, any, &stop).await;
        assert_eq!(report.succeeded(), is_in_time, "{delay}: {report:?}");
    }
    Ok(())
}
