//! Live band events and local CAT link statistics.

use std::num::NonZeroU32;
use std::time::Duration;

use kenwood_thd75::protocol::Response;
use kenwood_thd75::radio::LinkState;
use kenwood_thd75::{CatMonitor, MonitorEvent, Radio};
use kenwood_transport::Transport;
use thd75_repl::{aprintln, output};
use tokio::time::Instant;

use crate::{AppResult, ProcessSignalRouter, SignalError, finish_output, finish_with_cleanup};

/// Print the current counters without sending a radio command.
fn health(radio: &Radio<impl Transport>) {
    let observed = *radio.link_state().borrow();
    let state = match observed {
        LinkState::Unverified => "unverified",
        LinkState::Up => "up",
        LinkState::Down => "down",
    };
    let metrics = radio.link_health();
    aprintln!("CAT link: {state}");
    aprintln!("Completed CAT exchanges: {}", metrics.exchanges);
    aprintln!(
        "Failed exchanges: {}, including {} timeouts",
        metrics.errors,
        metrics.timeouts
    );
    if let (Some(last), Some(longest)) = (metrics.last_latency, metrics.max_latency) {
        aprintln!("Last CAT latency: {} microseconds", last.as_micros());
        aprintln!("Longest CAT latency: {} microseconds", longest.as_micros());
    }
    aprintln!(
        "Reconnect attempts: {}, restored: {}",
        metrics.reconnects,
        metrics.restored
    );
    aprintln!("Missed CAT notifications: {}", metrics.missed_notifications);
}

#[derive(Clone, Copy)]
enum Watch {
    Events,
    Battery(Duration),
}

fn seconds(value: &str) -> Option<Duration> {
    let seconds = value.parse::<NonZeroU32>().ok()?;
    Some(Duration::from_secs(u64::from(seconds.get())))
}

pub(super) async fn diagnostics(
    radio: &mut Radio<impl Transport>,
    args: &[&str],
    signals: &ProcessSignalRouter,
) -> AppResult<()> {
    match args {
        [] => health(radio),
        ["watch", interval] if let Some(period) = seconds(interval) => {
            watch(radio, signals, Watch::Battery(period), None).await?;
        }
        ["watch", interval, limit]
            if let (Some(period), Some(duration)) = (seconds(interval), seconds(limit)) =>
        {
            watch(radio, signals, Watch::Battery(period), Some(duration)).await?;
        }
        _ => aprintln!("Usage: health [watch <interval seconds> [duration seconds]]"),
    }
    Ok(())
}

pub(super) async fn run(
    radio: &mut Radio<impl Transport>,
    args: &[&str],
    signals: &ProcessSignalRouter,
) -> AppResult<()> {
    let duration = match args {
        [] => None,
        [limit] if let Some(duration) = seconds(limit) => Some(duration),
        _ => {
            aprintln!("Usage: monitor [positive whole seconds]");
            return Ok(());
        }
    };
    watch(radio, signals, Watch::Events, duration).await?;
    aprintln!("CAT monitor stopped. Previous auto-information setting retained.");
    Ok(())
}

async fn watch(
    radio: &mut Radio<impl Transport>,
    signals: &ProcessSignalRouter,
    kind: Watch,
    duration: Option<Duration>,
) -> AppResult<()> {
    let (stop, mut interrupts) = tokio::sync::mpsc::channel(1);
    let mut guard = signals.begin_operation(Some(stop))?;
    let stopped = async {
        tokio::select! {
            biased;
            signal = guard.recv() => Err(SignalError::Received(signal?).into()),
            stopped = interrupts.recv() => Ok(stopped.ok_or(SignalError::RouterStopped)?),
        }
    };
    let operation = match kind {
        Watch::Events => {
            // The listening duration starts after auto-information setup.
            let limit = async { stop_at(stopped, duration.map(|d| Instant::now() + d)).await };
            monitor(radio, limit).await
        }
        Watch::Battery(period) => {
            let start = Instant::now();
            battery_watch(radio, period, start, duration, stopped).await
        }
    };
    finish_with_cleanup(operation, guard.finish().map_err(Into::into))
}

async fn battery_watch(
    radio: &mut Radio<impl Transport>,
    period: Duration,
    start: Instant,
    duration: Option<Duration>,
    stop: impl Future<Output = AppResult<()>> + Send,
) -> AppResult<()> {
    let deadline = duration.map(|d| start + d);
    let mut timer = tokio::time::interval_at(start, period);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let stop = stop_at(stop, deadline);
    tokio::pin!(stop);
    let mut samples = 0_u64;
    let mut last = None;
    let reconnects = radio.link_health().reconnects;
    aprintln!("Watching battery and CAT statistics. Press Ctrl-C to stop.");
    aprintln!("A lost link allows one identity-checked reconnect during this watch.");
    finish_output(Ok(()))?;
    let result = loop {
        let tick = tokio::select! {
            biased;
            result = &mut stop => break result,
            tick = timer.tick() => tick,
        };
        // A late wake can deliver an earlier tick after the cutoff.
        if deadline.is_some_and(|end| tick >= end || Instant::now() >= end) {
            break Ok(());
        }
        // Finish the exchange before observing a deadline or interrupt.
        let can_reconnect = reconnects < u64::MAX && radio.link_health().reconnects == reconnects;
        let sample = if can_reconnect {
            radio.get_battery_level_reconnecting().await
        } else {
            radio.get_battery_level().await
        };
        let level = match sample {
            Ok(level) => level,
            Err(error) => {
                aprintln!(
                    "{}",
                    output::error(format_args!("Battery read failed: {error}"))
                );
                // Stop the session before the command loop's generic CAT
                // recovery can start a second or ambiguous reconnect.
                if radio.cat_recovery_required() {
                    break Err(error.into());
                }
                break Ok(());
            }
        };
        if can_reconnect && radio.link_health().reconnects > reconnects {
            aprintln!("Radio identity verified. Battery watch resumed.");
            finish_output(Ok(()))?;
        }
        samples = samples.saturating_add(1);
        last = Some(level);
        if thd75_repl::is_verbose() {
            aprintln!("Battery sample {samples}: {level}");
            health(radio);
            finish_output(Ok(()))?;
        }
    };
    aprintln!("Battery watch stopped. Completed samples: {samples}.");
    if let Some(level) = last {
        aprintln!("Last battery level: {level}");
    }
    health(radio);
    finish_output(result)
}

async fn stop_at(
    stop: impl Future<Output = AppResult<()>>,
    deadline: Option<Instant>,
) -> AppResult<()> {
    let Some(end) = deadline else {
        return stop.await;
    };
    tokio::select! {
        biased;
        result = stop => result,
        () = tokio::time::sleep_until(end) => Ok(()),
    }
}

async fn monitor(
    radio: &mut Radio<impl Transport>,
    stop: impl Future<Output = AppResult<()>> + Send,
) -> AppResult<()> {
    let enabled = radio.get_auto_info().await?;
    aprintln!("Monitoring CAT updates. Press Ctrl-C to return to the prompt.");
    finish_output(Ok(()))?;
    let operation = listen(radio.monitor(), enabled, stop).await;
    if enabled {
        return operation;
    }
    // Even a missing acknowledgement can follow a successful setting change.
    let cleanup = radio
        .disable_auto_info_after_monitor()
        .await
        .map_err(Into::into);
    if cleanup.is_err() {
        aprintln!("Warning: Auto-information restoration failed. Check the radio setting.");
    }
    finish_with_cleanup(operation, cleanup)
}

async fn listen(
    mut monitor: CatMonitor<'_, impl Transport>,
    enabled: bool,
    stop: impl Future<Output = AppResult<()>> + Send,
) -> AppResult<()> {
    if !enabled {
        monitor.enable_auto_info().await?;
    }
    tokio::pin!(stop);
    loop {
        let event = tokio::select! {
            biased;
            result = &mut stop => return result,
            event = monitor.next_event() => event?,
        };
        match event {
            MonitorEvent::Lagged { missed } => {
                aprintln!("Warning: Missed {missed} CAT updates. Waiting for fresh band state.");
            }
            MonitorEvent::Notification {
                response,
                change: Some(_),
            } if thd75_repl::is_verbose() => {
                announce(&response);
            }
            _ => {}
        }
        finish_output(Ok(()))?;
        // Only idle reception can be cancelled. Complete any meter exchange
        // before checking for an interrupt or elapsed listening time.
        monitor.sample_pending().await?;
    }
}

fn announce(response: &Response) {
    match *response {
        Response::Busy { band, busy: true } => aprintln!("Band {}: busy", output::band_name(band)),
        Response::Busy { band, busy: false } => {
            aprintln!("Band {}: idle. S-meter: S0", output::band_name(band));
        }
        Response::Frequency { band, frequency } => {
            aprintln!("{}", output::frequency(band, frequency));
        }
        Response::OperatingMode { band, mode } => aprintln!("{}", output::mode_read(band, mode)),
        Response::Squelch { band, level } => aprintln!("{}", output::squelch_read(band, level)),
        Response::Smeter { band, level } => aprintln!("{}", output::smeter(band, level)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kenwood_thd75::types::Band;
    use kenwood_transport::{MockTransport, TransportError};
    use std::sync::Arc;
    use tokio::sync::Mutex;

    struct BluetoothScript(Arc<Mutex<MockTransport>>);

    impl Transport for BluetoothScript {
        fn uses_bluetooth(&self) -> bool {
            true
        }

        async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
            self.0.lock().await.write(data).await
        }

        async fn read(&mut self, data: &mut [u8]) -> Result<usize, TransportError> {
            self.0.lock().await.read(data).await
        }

        async fn close(&mut self) -> Result<(), TransportError> {
            self.0.lock().await.close().await
        }

        async fn reopen(&mut self) -> Result<(), TransportError> {
            self.0.lock().await.reopen().await
        }
    }

    #[tokio::test(start_paused = true)]
    async fn battery_watch_excludes_the_final_tick_even_after_late_startup() -> AppResult<()> {
        let mut mock = MockTransport::new();
        mock.expect(b"BL\r", b"BL 3\r");
        mock.expect(b"BL\r", b"BL 4\r");
        mock.expect(b"FQ 0\r", b"FQ 0,0145000000\r");
        let script = Arc::new(Mutex::new(mock));
        let mut radio = Radio::new(BluetoothScript(Arc::clone(&script)));
        let start = Instant::now();
        let duration = Duration::from_secs(2);
        // Delay the first poll as if printing the startup messages took time.
        tokio::time::advance(Duration::from_millis(50)).await;
        battery_watch(
            &mut radio,
            Duration::from_secs(1),
            start,
            Some(duration),
            std::future::pending(),
        )
        .await?;
        assert_eq!(radio.link_health().exchanges, 2);
        assert!(start.elapsed() >= duration, "watch ended before the cutoff");
        assert_eq!(radio.get_frequency(Band::A).await?.as_hz(), 145_000_000);
        let mock = script.lock().await;
        mock.assert_complete();
        mock.assert_reopen_script_complete();
        drop(mock);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn battery_watch_finishes_an_in_flight_read_past_the_deadline() -> AppResult<()> {
        let mut mock = MockTransport::new();
        mock.expect_reads(b"BL\r", []);
        mock.queue_read_delayed(b"BL 3\r", Duration::from_millis(1_200));
        mock.expect(b"FQ 0\r", b"FQ 0,0145000000\r");
        let script = Arc::new(Mutex::new(mock));
        let mut radio = Radio::new(BluetoothScript(Arc::clone(&script)));
        let start = Instant::now();
        battery_watch(
            &mut radio,
            Duration::from_secs(1),
            start,
            Some(Duration::from_secs(1)),
            std::future::pending(),
        )
        .await?;
        assert!(
            start.elapsed() >= Duration::from_millis(1_200),
            "cancelled a pending read"
        );
        assert_eq!(radio.link_health().exchanges, 1);
        assert_eq!(radio.get_frequency(Band::A).await?.as_hz(), 145_000_000);
        let mock = script.lock().await;
        mock.assert_complete();
        mock.assert_reopen_script_complete();
        drop(mock);
        Ok(())
    }

    #[tokio::test]
    async fn battery_watch_recovers_once_then_stops_the_session_on_a_second_loss() -> AppResult<()>
    {
        let mut mock = MockTransport::new();
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect_eof(b"BL\r");
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"BL\r", b"BL 3\r");
        mock.expect_eof(b"BL\r");
        let script = Arc::new(Mutex::new(mock));
        let mut radio = Radio::new(BluetoothScript(Arc::clone(&script)));
        let _identity = radio.get_serial_information().await?;
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            battery_watch(
                &mut radio,
                Duration::from_millis(1),
                Instant::now(),
                None,
                std::future::pending(),
            ),
        )
        .await?;
        assert!(
            result.is_err(),
            "lost link returned to the ordinary CAT loop"
        );
        assert!(radio.cat_recovery_required(), "second loss allowed CAT");
        assert_eq!(radio.link_health().reconnects, 1);
        assert_eq!(radio.link_health().restored, 1);
        let mock = script.lock().await;
        assert_eq!(mock.writes().len(), 6);
        mock.assert_complete();
        mock.assert_reopen_script_complete();
        drop(mock);
        Ok(())
    }

    #[tokio::test]
    async fn already_streaming_leaves_setting_untouched() -> AppResult<()> {
        let mut mock = MockTransport::new();
        mock.expect(b"AI\r", b"AI 1\r");
        mock.expect(b"FQ 0\r", b"FQ 0,0145000000\r");
        let mut radio = Radio::new(mock);
        monitor(&mut radio, std::future::ready(Ok(()))).await?;
        assert_eq!(radio.get_frequency(Band::A).await?.as_hz(), 145_000_000);
        Ok(())
    }

    #[tokio::test]
    async fn incomplete_final_push_restores_auto_info_after_identity_check() -> AppResult<()> {
        let mut mock = MockTransport::new();
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"AI\r", b"AI 0\r");
        mock.expect(b"AI 1\r", b"AI 1\rBY 0,");
        mock.expect_reopen(Ok(()));
        mock.expect(b"ID\r", b"ID TH-D75\r");
        mock.expect(b"AE\r", b"AE SYN00001,K01\r");
        mock.expect(b"AI 0\r", b"AI 0\r");
        mock.expect(b"AI\r", b"AI 0\r");
        let mut radio = Radio::new(mock);
        let _identity = radio.get_serial_information().await?;
        monitor(&mut radio, std::future::ready(Ok(()))).await?;
        assert!(!radio.get_auto_info().await?, "streaming must be disabled");
        assert_eq!(radio.link_health().restored, 1);
        Ok(())
    }

    #[tokio::test]
    async fn setup_and_restoration_errors_survive_together() -> AppResult<()> {
        let mut mock = MockTransport::new();
        mock.expect(b"AI\r", b"AI 0\r");
        mock.expect(b"AI 1\r", b"?\r");
        mock.expect(b"AI 0\r", b"?\r");
        mock.expect(b"FQ 0\r", b"FQ 0,0145000000\r");
        let mut radio = Radio::new(mock);
        let result = monitor(&mut radio, std::future::ready(Ok(()))).await;
        let failure = result.err().ok_or("expected both operations to fail")?;
        assert!(failure.is::<crate::CleanupFailure>(), "{failure}");
        assert_eq!(radio.get_frequency(Band::A).await?.as_hz(), 145_000_000);
        Ok(())
    }
}
