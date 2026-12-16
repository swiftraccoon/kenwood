//! Scripted CAT and packet-client flows feeding the live dashboard.

use super::*;
use crate::app::{App, AprsMode};
use kenwood_thd75::types::{
    BatteryLevel, GpsSettings, SMeterReading, SquelchLevel, TncDataBand, TncMode, TncState,
};
use kenwood_transport::MockTransport;
use tokio::sync::Mutex;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[derive(Clone, Debug)]
struct Script(Arc<Mutex<MockTransport>>);

impl Transport for Script {
    async fn write(&mut self, bytes: &[u8]) -> Result<(), TransportError> {
        self.0.lock().await.write(bytes).await
    }

    async fn read(&mut self, bytes: &mut [u8]) -> Result<usize, TransportError> {
        self.0.lock().await.read(bytes).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.0.lock().await.close().await
    }
}

fn dashboard_poll(mock: &mut MockTransport) {
    for (command, reply) in [
        ("FQ 0", "FQ 0,0145240000"),
        ("SQ 0", "SQ 0,02"),
        ("MD 0", "MD 0,0"),
        ("PC 0", "N"),
        ("RA 0", "N"),
        ("SF 0", "N"),
        ("FQ 1", "FQ 1,0445000000"),
        ("SQ 1", "SQ 1,04"),
        ("MD 1", "MD 1,1"),
        ("PC 1", "N"),
        ("RA 1", "N"),
        ("SF 1", "N"),
        ("BL", "BY 0,1\rBY 0,1\rBY 1,0\rBL 2"),
        ("DL", "DL 0"),
        ("BT", "N"),
        ("VX", "N"),
        ("VG", "N"),
        ("VD", "N"),
        ("AG", "N"),
        ("GP", "GP 1,0"),
        ("GS", "GS 1,1,1,1,1,1"),
        ("TN", "TN 1,1"),
        ("PT", "PT 0"),
        ("FS", "N"),
        ("SH 0", "N"),
        ("SH 1", "N"),
        ("SH 2", "N"),
        ("CS", "CS W1AW-7"),
        ("DC 1", "N"),
        ("DC 2", "N"),
        ("DC 3", "N"),
        ("DS", "N"),
    ] {
        mock.expect(
            format!("{command}\r").as_bytes(),
            format!("{reply}\r").as_bytes(),
        );
    }
}

#[tokio::test]
async fn dashboard_reads_settings_and_samples_only_one_meter_for_a_squelch_opening() -> TestResult {
    let mut mock = MockTransport::new();
    dashboard_poll(&mut mock);
    mock.expect(b"SM 0\r", b"SM 0,0003\r");
    mock.expect(b"BL\r", b"BY 0,0\rBL 1\r");
    let script = Script(Arc::new(Mutex::new(mock)));
    let ObservedRadio {
        mut radio,
        subscription,
    } = ObservedRadio::new(script.clone());
    let (messages, mut received) = mpsc::unbounded_channel();
    let (state, paused) = poll_once(&mut radio, None, subscription, &messages).await?;
    let mut app = App::with_cache_path("test".into(), None);
    assert!(app.update(Message::RadioUpdate(state)));
    assert_eq!(app.state.battery_level, Some(BatteryLevel::TwoThirds));
    assert_eq!(app.state.gps_reports, Some(0));
    assert_eq!(
        app.state.gps_settings,
        Some(GpsSettings::new().with_enabled(true))
    );
    assert_eq!(
        app.state.tnc,
        Some(TncState {
            mode: TncMode::Aprs,
            data_band: TncDataBand::B
        })
    );
    assert_eq!(app.state.band_a.squelch, Some(SquelchLevel::new(2)?));
    assert_eq!(app.state.band_b.squelch, Some(SquelchLevel::new(4)?));
    assert_eq!(app.state.band_a.busy, Some(true));
    assert_eq!(app.state.band_a.s_meter, None);
    assert_eq!(app.state.band_b.busy, Some(false));
    assert_eq!(app.state.band_b.s_meter, Some(SMeterReading::ZERO));

    let mut monitor = radio.resume_monitor(paused);
    monitor.sample_pending().await?;
    let sample = monitor.next_event().await?;
    assert!(publish_event(&monitor, &sample, &messages));
    assert!(app.update(received.try_recv()?));
    assert_eq!(app.state.band_a.s_meter, Some(SMeterReading::new(3)?));
    monitor.sample_pending().await?;
    let subscription = monitor.pause();
    assert_eq!(radio.get_battery_level().await?, BatteryLevel::OneThird);
    let mut monitor = radio.resume_monitor(subscription);
    let closed = monitor.next_event().await?;
    assert!(publish_event(&monitor, &closed, &messages));
    assert!(app.update(received.try_recv()?));
    assert_eq!(app.state.band_a.busy, Some(false));
    assert_eq!(app.state.band_a.s_meter, Some(SMeterReading::ZERO));
    monitor.sample_pending().await?;
    script.0.lock().await.assert_complete();
    Ok(())
}

#[tokio::test]
async fn one_incoming_packet_counts_once_and_releases_the_aprs_session() -> TestResult {
    const AE: &[u8] = b"AE SYN00001,K01\r";
    // A KISS data frame carrying one W1AW position packet.
    const POSITION: &[u8] = b"\xc0\x00\x82\xa0\x96\x60\x60\x6a\xe0\xae\x62\x82\xae\x40\x40\x61\x03\xf0!3515.00N/09745.00W>mobile\xc0";
    let mut mock = MockTransport::new();
    mock.expect(b"AE\r", AE);
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    mock.expect(&[0xc0, 0x06, 0, 0xc0], POSITION);
    mock.expect(&[0xc0, 0xff, 0xc0], &[]);
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"AE\r", AE);
    mock.pend_when_empty();
    let script = Script(Arc::new(Mutex::new(mock)));
    let mut radio = Radio::new(script.clone());
    let _serial = radio.get_serial_information().await?;
    let (messages, mut received) = mpsc::unbounded_channel();
    let (requests, mut commands) = mpsc::channel(1);
    let (_stop, mut stop) = watch::channel(false);
    let config = kenwood_thd75::AprsClientConfig::receive_only(TncDataBand::A);
    let session = Box::pin(enter_aprs_session(
        radio,
        config,
        &messages,
        &mut commands,
        &mut stop,
    ));
    let mut app = App::with_cache_path("test".into(), None);
    let mut decoded = 0;
    let consume = async {
        while let Some(message) = received.recv().await {
            let done = matches!(
                message,
                Message::AprsStopped | Message::AprsRecoveryFailed(_)
            );
            if matches!(message, Message::AprsEvent(_)) {
                decoded += 1;
                if decoded == 2 {
                    requests.try_send(RadioCommand::ExitAprs)?;
                }
            }
            let _redraw = app.update(message);
            if done {
                break;
            }
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    let ((radio, errors), read) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(session, consume)
    })
    .await?;
    read?;
    assert!(errors.is_empty(), "APRS session failed: {errors:?}");
    assert_eq!(decoded, 2, "station and position events expected");
    assert_eq!(app.aprs_mode, AprsMode::Inactive);
    assert_eq!(
        app.positions.stations.len(),
        1,
        "duplicate history for one report"
    );
    let activity = app.packet_activity.ok_or("no packet session")?;
    assert_eq!(activity.received, 1);
    assert_eq!(
        activity.latest.ok_or("no packet source")?.0.to_string(),
        "W1AW"
    );
    radio.disconnect().await?;
    script.0.lock().await.assert_complete();
    Ok(())
}

fn nmea() -> Vec<u8> {
    let body = "GPGGA,120000.00,0100.000,S,00200.000,W,1,08,1.0,12.5,M,1.0,M,,";
    let checksum = body.bytes().fold(0_u8, |value, byte| value ^ byte);
    format!("${body}*{checksum:02X}\r\nID TH-D75\r").into_bytes()
}

#[tokio::test]
async fn guarded_frequency_entry_restores_auto_info_on_success_and_refusal() -> TestResult {
    use crate::editor::Tune;
    use kenwood_thd75::types::Frequency;
    let mut mock = MockTransport::new();
    mock.expect(b"AI 0\r", b"AI 0\r");
    mock.expect(b"BC\r", b"BC 0\r");
    mock.expect(b"VM 0\r", b"VM 0,0\r");
    mock.expect(b"FQ 0\r", b"FQ 0,0145240000\r");
    mock.expect(b"AI 1\r", b"AI 1\r");
    mock.expect(b"AI 0\r", b"AI 0\r");
    mock.expect(b"BC\r", b"BC 0\r");
    mock.expect(b"VM 0\r", b"VM 0,1\r");
    mock.expect(b"AI 1\r", b"AI 1\r");
    let script = Script(Arc::new(Mutex::new(mock)));
    let mut radio = Radio::new(script.clone());
    let request = Action::Tune(Tune::Steps(Band::A, Frequency::new(145_240_000)));
    let (tune, restore) = reviewed(&mut radio, &request).await;
    restore?;
    assert!(tune?.contains("145.240000"), "wrong frequency");
    let (refusal, restore) = reviewed(&mut radio, &request).await;
    restore?;
    assert!(refusal.is_err(), "walk accepted memory mode");
    radio.disconnect().await?;
    script.0.lock().await.assert_complete();
    Ok(())
}

fn key(app: &mut App, code: crossterm::event::KeyCode) {
    use crossterm::event::{KeyEvent, KeyModifiers};
    let _redraw = app.update(Message::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn screen(app: &App) -> Result<String, Box<dyn std::error::Error>> {
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Cell;
    let mut terminal = ratatui::Terminal::new(TestBackend::new(120, 34))?;
    let _frame = terminal.draw(|frame| crate::ui::render(app, frame))?;
    Ok(terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(Cell::symbol)
        .collect())
}

fn beacon_script() -> Result<(Script, kenwood_thd75::AprsClientConfig), Box<dyn std::error::Error>>
{
    use kenwood_thd75::{
        AprsClientConfig, AprsFrameHeader, Ax25Address, DigipeaterPath, Latitude, Longitude,
        PositionReportText,
    };
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", nmea());
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    mock.expect(&[0xc0, 0x06, 0, 0xc0], &[]);
    let source = Ax25Address::new("W1AW", 1)?;
    let config = AprsClientConfig::builder(source.clone(), TncDataBand::A)?
        .auto_ack(false)
        .auto_query_response(false)
        .digipeater_path(DigipeaterPath::empty())
        .build();
    let header = AprsFrameHeader::new(source, config.tocall().clone(), DigipeaterPath::empty());
    let expected = header.position_report(
        Latitude::new(-1.0)?,
        Longitude::new(-2.0)?,
        config.symbol(),
        &PositionReportText::default(),
    );
    mock.expect(&expected, &[]);
    mock.expect(&[0xc0, 0xff, 0xc0], &[]);
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    mock.pend_when_empty();
    Ok((Script(Arc::new(Mutex::new(mock))), config))
}

#[tokio::test(start_paused = true)]
async fn gps_and_map_are_passive_until_a_specific_fresh_beacon_is_confirmed() -> TestResult {
    use crate::app::{MainView, Pane};
    use crossterm::event::KeyCode;
    use kenwood_thd75::AprsClient;
    let (script, config) = beacon_script()?;
    let source = config.source().ok_or("no source")?.clone();
    let mut radio = Radio::new(script.clone());
    let _id = radio.identify().await?;
    let _serial = radio.get_serial_information().await?;
    let fix = radio.live_gps_fix().ok_or("missing live fix")?;
    let mut app = App::with_cache_path("test".into(), None);
    let (feedback, _rx) = mpsc::unbounded_channel();
    let (sender, mut commands) = crate::event::command_channel(feedback);
    app.cmd_tx = Some(sender);
    app.connected = true;
    app.main_view = MainView::Gps;
    app.focus = Pane::Main;
    assert!(app.update(Message::GpsFix(Some(fix))));
    let gps = screen(&app)?;
    assert!(
        gps.contains("Satellites 8") && gps.contains("-1.000000 / -2.000000"),
        "{gps}"
    );
    key(&mut app, KeyCode::Char('z'));
    let map = screen(&app)?;
    assert!(
        map.contains("GPS track") && map.contains("From GPS"),
        "{map}"
    );
    key(&mut app, KeyCode::Char('z'));
    let mut client = AprsClient::start(radio, config)
        .await
        .map_err(|failure| failure.1)?;
    app.main_view = MainView::Aprs;
    assert!(app.update(Message::AprsStarted {
        band: TncDataBand::A,
        local: Some(source)
    }));
    key(&mut app, KeyCode::Char('b'));
    let review = screen(&app)?;
    assert!(
        review.contains("Y transmit once") && review.contains("W1AW-1"),
        "{review}"
    );
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Char('b'));
    assert!(commands.try_recv().is_err(), "implicit position request");
    key(&mut app, KeyCode::Char('Y'));
    let RadioCommand::Reviewed(action) = commands.try_recv()? else {
        return Err("wrong request".into());
    };
    let Action::Beacon(request) = *action else {
        return Err("missing beacon".into());
    };
    assert!(
        request.send(&mut client, None).await.is_err(),
        "different session accepted"
    );
    let _message = request
        .send(&mut client, Some(fix))
        .await
        .map_err(|error| error.to_string())?;
    tokio::time::advance(Duration::from_secs(10)).await;
    assert!(
        request.send(&mut client, Some(fix)).await.is_err(),
        "stale position transmitted"
    );
    assert!(
        request.check(&app).is_err(),
        "stale request accepted for dispatch"
    );
    let cat = client.stop().await.map_err(|failure| failure.1)?;
    let radio = cat.restore().await.map_err(|failure| failure.1)?;
    radio.disconnect().await?;
    script.0.lock().await.assert_complete();
    Ok(())
}
