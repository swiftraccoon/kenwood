//! Home-screen layout and availability through the in-memory terminal.

use super::*;
use crate::app::{BandState, MainView, Message, RadioState};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use kenwood_thd75::types::{
    AprsCallsign, BeaconMode, Frequency, OperatingMode, SMeterReading, SquelchLevel, TncDataBand,
    TncMode, TncState,
};
use kenwood_thd75::{Ax25Address, LinkHealth};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Cell;
use std::time::Duration;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn screen(app: &App, width: u16, height: u16) -> Result<String, Box<dyn std::error::Error>> {
    let mut terminal = Terminal::new(TestBackend::new(width, height))?;
    let _frame = terminal.draw(|frame| crate::ui::render(app, frame))?;
    Ok(terminal
        .backend()
        .buffer()
        .content()
        .chunks(usize::from(width))
        .map(|row| row.iter().map(Cell::symbol).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n"))
}

fn press(app: &mut App, key: char) {
    let _redraw = app.update(Message::Key(KeyEvent::new(
        KeyCode::Char(key),
        KeyModifiers::NONE,
    )));
}

fn fixture() -> Result<App, Box<dyn std::error::Error>> {
    let mut app = App::with_cache_path("usb-1".into(), None);
    let sample = RadioState {
        band_a: BandState {
            frequency: Some(Frequency::new(145_240_000)),
            mode: Some(OperatingMode::Fm),
            squelch: Some(SquelchLevel::new(2)?),
            busy: Some(true),
            s_meter: Some(SMeterReading::new(3)?),
            ..BandState::default()
        },
        band_b: BandState {
            frequency: Some(Frequency::new(445_000_000)),
            squelch: Some(SquelchLevel::OPEN),
            busy: Some(false),
            s_meter: Some(SMeterReading::ZERO),
            ..BandState::default()
        },
        battery_level: Some(BatteryLevel::TwoThirds),
        gps_settings: Some(GpsSettings::new().with_enabled(true)),
        tnc: Some(TncState {
            mode: TncMode::Aprs,
            data_band: TncDataBand::B,
        }),
        beacon_mode: Some(BeaconMode::Manual),
        aprs_callsign: Some(AprsCallsign::new("W1AW-7")?),
        ..RadioState::default()
    };
    assert!(app.update(Message::RadioUpdate(sample)));
    assert!(app.update(Message::LinkHealth(LinkHealth {
        exchanges: 189,
        errors: 4,
        timeouts: 2,
        missed_notifications: 5,
        last_latency: Some(Duration::from_micros(250)),
        max_latency: Some(Duration::from_millis(386)),
        restored: 1,
        reconnects: 2,
    })));
    Ok(app)
}

#[test]
fn live_dashboard_fits_eighty_columns_and_navigation_is_passive() -> TestResult {
    let mut app = fixture()?;
    let (feedback, _messages) = tokio::sync::mpsc::unbounded_channel();
    let (commands, mut requests) = crate::event::command_channel(feedback);
    app.cmd_tx = Some(commands);
    assert_eq!(app.main_view, MainView::Dashboard);
    for key in ['g', 'h', 'a', 'h', 'h', 'c', 'h'] {
        press(&mut app, key);
    }
    assert_eq!(app.main_view, MainView::Dashboard);
    assert!(
        matches!(
            requests.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ),
        "view changes must not queue commands"
    );
    let view = screen(&app, 80, 24)?;
    for value in [
        "145.240000 MHz",
        "445.000000 MHz",
        " RX ",
        "Idle",
        "SQ2",
        "SQ0",
        " S5",
        " S0",
        "▓▓░  2/3",
        "GPS        On",
        "PC output  Off",
        "Local fix  Unavailable",
        "APRS · Band B",
        "Host KISS  Inactive",
        "Packets RX Unavailable",
        "W1AW-7",
        "Manual",
        "CAT connected",
        "CAT 189",
        "errors 4",
        "timeouts 2",
        "missed 5",
        "last 250us",
        "max 386ms",
        "restored 1/2",
        "[?] Help",
    ] {
        assert!(view.contains(value), "missing {value:?} in\n{view}");
    }
    let compact = screen(&app, 60, 20)?;
    for value in [
        "145.240000 MHz",
        "445.000000 MHz",
        "SQ2",
        "SQ0",
        "2/3",
        "GPS",
        "APRS",
        "CAT 189",
    ] {
        assert!(compact.contains(value), "missing {value:?} in\n{compact}");
    }
    Ok(())
}

#[test]
fn packet_activity_distinguishes_current_previous_and_never_started() -> TestResult {
    let mut app = fixture()?;
    let begin = || Message::AprsStarted {
        band: TncDataBand::B,
        local: None,
    };
    let source = Ax25Address::new("W2AW", 1)?;
    let packet = || Message::PacketReceived {
        source: source.clone(),
        received: Instant::now(),
    };
    assert!(!app.update(packet()), "unsolicited packet outside KISS");
    assert!(app.update(begin()));
    assert!(app.update(packet()));
    assert!(app.update(packet()));
    let active = screen(&app, 80, 24)?;
    for text in [
        "KISS active",
        "CAT paused",
        "Active · Band B",
        "Packets RX 2",
        "W2AW-1",
        "Current KISS session",
        "Battery    Unavailable",
    ] {
        assert!(active.contains(text), "missing {text} in\n{active}");
    }
    assert!(
        !active.contains("145.240000"),
        "old CAT values shown while suspended"
    );
    assert!(app.update(Message::AprsStopped));
    assert!(
        !app.update(packet()),
        "stopped session accepted an additional packet"
    );
    let stopped = screen(&app, 80, 24)?;
    for text in ["Previous KISS session", "Prior RX   2", "W2AW-1"] {
        assert!(stopped.contains(text), "missing {text} in\n{stopped}");
    }
    assert!(app.update(begin()));
    let restarted = screen(&app, 80, 24)?;
    assert!(restarted.contains("Packets RX 0"), "{restarted}");
    assert!(
        !restarted.contains("W2AW-1"),
        "source from old KISS session leaked"
    );
    Ok(())
}

#[test]
fn disconnect_discards_live_readings_and_replacement_updates_the_endpoint() -> TestResult {
    let mut app = fixture()?;
    assert!(app.update(Message::Disconnected));
    let lost = screen(&app, 80, 24)?;
    for text in [
        "Disconnected",
        "CAT health unavailable",
        "Host KISS  Inactive",
        "GPS        Unavailable",
    ] {
        assert!(lost.contains(text), "missing {text} in\n{lost}");
    }
    for stale in [
        "2/3",
        "145.240000",
        "445.000000",
        " S5",
        "W1AW-7",
        "CAT 189",
    ] {
        assert!(!lost.contains(stale), "stale {stale} in\n{lost}");
    }
    assert!(app.last_poll.is_none(), "old sample timestamp retained");
    assert!(app.update(Message::Reconnected("usb-2".into())));
    let restored = screen(&app, 80, 24)?;
    assert!(restored.contains("replacements 1 · usb-2"), "{restored}");
    assert!(!restored.contains("usb-1"), "old USB path retained");
    Ok(())
}

#[test]
fn ages_advance_across_minute_and_hour_boundaries() {
    let heard = Instant::now();
    let elapsed = |s| age(heard + Duration::from_secs(s), heard);
    assert_eq!(elapsed(0), "0s ago");
    assert_eq!(elapsed(59), "59s ago");
    assert_eq!(elapsed(60), "1m 0s ago");
    assert_eq!(elapsed(3_599), "59m 59s ago");
    assert_eq!(elapsed(3_600), "1h 0m ago");
}
