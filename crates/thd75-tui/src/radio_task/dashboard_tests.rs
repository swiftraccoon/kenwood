//! Scripted CAT and packet-client flows feeding the live dashboard.

use super::*;
use crate::app::{App, AprsMessageState, AprsMode, Direction};
use aprs::StationEntry;
use aprs_station::AprsStation;
use ax25_codec::Ax25Packet;
use kenwood_thd75::memory::MemoryImage;
use kenwood_thd75::types::{
    BatteryLevel, GpsSettings, SMeterReading, SquelchLevel, TncDataBand, TncMode, TncState,
};
use kenwood_transport::MockTransport;
use kiss_tnc::KissFrame;
use nmea_codec::{NmeaError, RawSentence};
use tokio::sync::Mutex;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[derive(Clone, Debug)]
pub(crate) struct Script(Arc<Mutex<MockTransport>>);

impl Script {
    pub(crate) fn new(mock: MockTransport) -> Self {
        Self(Arc::new(Mutex::new(mock)))
    }

    /// Check that every step was used.
    pub(crate) async fn assert_complete(&self) {
        let mock = self.0.lock().await;
        mock.assert_complete();
        mock.assert_reopen_script_complete();
    }
}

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

    async fn reopen(&mut self) -> Result<(), TransportError> {
        self.0.lock().await.reopen().await
    }
}

pub(crate) fn dashboard_poll(mock: &mut MockTransport) {
    for (command, reply) in [
        ("FQ 0", "FQ 0,0145240000"),
        ("SQ 0", "SQ 0,02"),
        ("MD 0", "MD 0,0"),
        ("PC 0", "N"),
        ("RA 0", "N"),
        ("SF 0", "N"),
        ("VM 0", "VM 0,1"),
        ("FO 0", "N"),
        ("FQ 1", "FQ 1,0445000000"),
        ("SQ 1", "SQ 1,04"),
        ("MD 1", "MD 1,1"),
        ("PC 1", "N"),
        ("RA 1", "N"),
        ("SF 1", "N"),
        ("VM 1", "VM 1,0"),
        (
            "FO 1",
            "FO 1,0445000000,0005000000,0,0,1,0,0,0,0,0,0,0,0,08,08,000,0,REF030CL,0,00",
        ),
        ("DC 1", "DC 1,W1AW    ,D75A"),
        ("DC 2", "DC 2,N0CALL  ,    "),
        ("DC 3", "DC 3,,"),
        ("DC 4", "DC 4,,"),
        ("DC 5", "DC 5,,"),
        ("DC 6", "N"),
        ("BC", "BC 1"),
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
        ("AS", "AS 1"),
        ("FS", "N"),
        ("SH 0", "N"),
        ("SH 1", "N"),
        ("SH 2", "N"),
        ("CS", "CS W1AW-7"),
        ("DS", "DS 2"),
        ("FR", "FR 1"),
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
    let mut app = App::new("test".into(), None);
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
async fn the_dstar_page_shows_the_own_callsigns_and_the_destinations() -> TestResult {
    use crate::app::MainView;
    use kenwood_thd75::protocol::programming::{DSTAR_RPT_START, PAGE_SIZE, TOTAL_SIZE};
    let mut mock = MockTransport::new();
    dashboard_poll(&mut mock);
    let script = Script(Arc::new(Mutex::new(mock)));
    let ObservedRadio {
        mut radio,
        subscription,
    } = ObservedRadio::new(script.clone());
    let (messages, _received) = mpsc::unbounded_channel();
    let (state, _paused) = poll_once(&mut radio, None, subscription, &messages).await?;
    let mut app = App::new("test".into(), None);
    app.main_view = MainView::Dstar;
    assert!(app.update(Message::RadioUpdate(state)));
    let page = screen_of(&app, 80, 24)?;
    for line in [
        "   MY1              W1AW (D75A) ",
        " > MY2              N0CALL ",
        "   MY3              unset ",
        "   MY6              Unavailable ",
        "   Band A           Unavailable ",
        "   Band B           REF030CL ",
        "   Menu 650         Unavailable ",
        "   Menu 651         Not read yet: m, r",
        "   Repeater list    Not read yet: m, r",
        "   checks the modem of Terminal Mode",
    ] {
        assert!(page.contains(line), "missing {line:?}: {page}");
    }
    let repeaters = usize::from(DSTAR_RPT_START) * PAGE_SIZE;
    let mut memory = vec![0; TOTAL_SIZE];
    memory
        .get_mut(repeaters..)
        .ok_or("no repeater list")?
        .fill(0xFF);
    assert!(app.update(Message::McpReadComplete(MemoryImage::from_raw(memory)?)));
    let page = screen_of(&app, 80, 24)?;
    for line in [
        "   Menu 651         none ",
        "   Repeater list    0 repeaters ",
    ] {
        assert!(page.contains(line), "missing {line:?}: {page}");
    }
    app.main_view = MainView::SettingsCat;
    app.settings_cat_index = crate::app::cat_settings()
        .iter()
        .position(|row| *row == crate::app::SettingRow::DstarSlot)
        .ok_or("the settings have no slot")?;
    let settings = screen(&app)?;
    assert!(settings.contains("MY2"), "the slot is known: {settings}");
    radio.disconnect().await?;
    script.0.lock().await.assert_complete();
    Ok(())
}

#[tokio::test]
async fn the_page_of_commands_shows_what_each_command_has_read() -> TestResult {
    use crate::app::{MainView, SettingRow, cat_settings};
    let mut mock = MockTransport::new();
    dashboard_poll(&mut mock);
    let script = Script(Arc::new(Mutex::new(mock)));
    let ObservedRadio {
        mut radio,
        subscription,
    } = ObservedRadio::new(script.clone());
    let (messages, _received) = mpsc::unbounded_channel();
    let (state, _paused) = poll_once(&mut radio, None, subscription, &messages).await?;
    let mut app = App::new("test".into(), None);
    app.main_view = MainView::SettingsCat;
    let shown = |app: &mut App, row: SettingRow| {
        app.settings_cat_index = cat_settings()
            .iter()
            .position(|candidate| *candidate == row)
            .ok_or("the page has no such row")?;
        screen_of(app, 80, 24)
    };
    let rows = [
        (SettingRow::ActiveBand, "B"),
        (SettingRow::TuningModeA, "Memory"),
        (SettingRow::TuningModeB, "VFO"),
        (SettingRow::PacketDataRate, "9600 bps"),
    ];
    for (row, _value) in rows {
        let page = shown(&mut app, row)?;
        let line = format!("{:<22}Unavailable ", row.label());
        assert!(page.contains(&line), "missing {line:?}: {page}");
    }
    assert!(app.update(Message::RadioUpdate(state)));
    for (row, value) in rows {
        let page = shown(&mut app, row)?;
        let line = format!("{:<22}{value} ", row.label());
        assert!(page.contains(&line), "missing {line:?}: {page}");
    }
    radio.disconnect().await?;
    script.0.lock().await.assert_complete();
    Ok(())
}

#[tokio::test]
async fn the_fm_radio_is_on_or_off_as_the_radio_says_and_else_unknown() -> TestResult {
    use crate::app::{MainView, SettingRow, cat_settings};
    let mut mock = MockTransport::new();
    dashboard_poll(&mut mock);
    let script = Script(Arc::new(Mutex::new(mock)));
    let ObservedRadio {
        mut radio,
        subscription,
    } = ObservedRadio::new(script.clone());
    let (messages, _received) = mpsc::unbounded_channel();
    let (state, _paused) = poll_once(&mut radio, None, subscription, &messages).await?;
    assert_eq!(state.fm_radio, Some(true), "the radio answered FR 1");
    let mut app = App::new("test".into(), None);
    app.settings_cat_index = cat_settings()
        .iter()
        .position(|row| *row == SettingRow::FmRadio)
        .ok_or("the settings have no FM radio")?;
    assert!(app.update(Message::RadioUpdate(state)));
    for (told, words) in [
        (Some(true), "On"),
        (Some(false), "Off"),
        (None, "Unavailable"),
    ] {
        app.state.fm_radio = told;
        for (view, line) in [
            (MainView::FmRadio, format!("Status:     {words} ")),
            (MainView::SettingsCat, format!("{:<22}{words} ", "FM Radio")),
        ] {
            app.main_view = view;
            let page = screen_of(&app, 80, 24)?;
            assert!(page.contains(&line), "missing {line:?}: {page}");
        }
    }
    radio.disconnect().await?;
    script.0.lock().await.assert_complete();
    Ok(())
}

// APRS.

/// The bytes of a packet between the radio and the program.
fn wire(text: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let packet = Ax25Packet::from_text(text.as_bytes())?;
    Ok(KissFrame::data(packet.to_bytes()).to_bytes())
}

/// KISS mode goes on, off and on again on Band A.
pub(crate) fn expect_kiss_mode(mock: &mut MockTransport) {
    mock.pend_when_empty();
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    mock.expect(b"\xC0\xFF\xC0", b"");
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
}

/// The end of KISS mode.
pub(crate) fn expect_commands_again(mock: &mut MockTransport) {
    mock.expect(b"\xC0\xFF\xC0", b"");
    mock.expect(b"TN\r", b"TN 0,0\r");
}

/// What sets 1200 bits per second.
const SPEED: &[u8] = b"\xC0\x06\x00\xC0";

/// Run APRS on Band A as `N0CALL-7` with this script, and show each message in
/// the app. After each one, `press` can give a command.
///
/// Returns the app, the radio and what went wrong.
async fn aprs_session(
    script: &Script,
    mut press: impl FnMut(&App) -> Option<RadioCommand> + Send,
) -> Result<(App, Radio<Script>, Vec<Error>), String> {
    let (messages, mut received) = mpsc::unbounded_channel();
    let (requests, mut commands) = mpsc::channel(1);
    let (_stop, mut stop) = watch::channel(false);
    let radio = Radio::new(script.clone());
    let source = Ax25Address::new("N0CALL", 7).map_err(|error| error.to_string())?;
    let session = async move {
        let band = TncDataBand::A;
        aprs_mode::run(radio, band, source, &messages, &mut commands, &mut stop).await
    };
    let mut app = App::new("test".into(), None);
    app.connected = true;
    let screen = async {
        while let Some(message) = received.recv().await {
            let _redraw = app.update(message);
            if let Some(command) = press(&app) {
                requests
                    .try_send(command)
                    .map_err(|error| error.to_string())?;
            }
        }
        Ok::<(), String>(())
    };
    let both = async { tokio::join!(Box::pin(session), screen) };
    let ((radio, errors), shown) = tokio::time::timeout(Duration::from_mins(1), both)
        .await
        .map_err(|_elapsed| "APRS did not end".to_owned())?;
    shown?;
    Ok((app, radio, errors))
}

#[tokio::test(start_paused = true)]
async fn a_packet_counts_once_and_shows_its_station_and_position() -> TestResult {
    let mut mock = MockTransport::new();
    expect_kiss_mode(&mut mock);
    mock.expect(SPEED, wire("W1AW>APZ001:!3515.00N/09745.00W>mobile")?);
    expect_commands_again(&mut mock);
    let script = Script(Arc::new(Mutex::new(mock)));

    let mut end = Some(RadioCommand::ExitAprs);
    let (app, radio, errors) = aprs_session(&script, |app| {
        let is_heard = !app.aprs_stations.is_empty();
        is_heard.then(|| end.take()).flatten()
    })
    .await?;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(app.aprs_mode, AprsMode::Inactive, "APRS has ended");
    assert_eq!(app.status_message.as_deref(), Some("APRS has ended."));
    let stations: Vec<_> = app
        .aprs_stations
        .iter()
        .map(StationEntry::address)
        .collect();
    assert_eq!(stations, [&"W1AW".parse()?], "the list");
    assert_eq!(app.positions.stations.len(), 1, "the map");
    let activity = app.packet_activity.ok_or("no packets")?;
    assert_eq!(activity.received, 1, "packets");
    let (latest, _) = activity.latest.ok_or("no last packet")?;
    assert_eq!(latest.to_string(), "W1AW", "the last one");

    radio.disconnect().await?;
    script.0.lock().await.assert_complete();
    Ok(())
}

/// Whatever comes, APRS goes on. It also acknowledges nothing by itself.
#[tokio::test(start_paused = true)]
async fn aprs_goes_on_after_what_it_cannot_read() -> TestResult {
    let damaged = b"\xC0\x00\xDB\x00\xC0".to_vec();
    let no_packet = b"\xC0\x00short\xC0".to_vec();
    let no_aprs = wire("W1AW-9>APZ001:!no position")?;
    let message = wire("W1AW-3>APZ001::N0CALL-7 :Hello{7")?;
    let mut mock = MockTransport::new();
    expect_kiss_mode(&mut mock);
    mock.expect(SPEED, [damaged, no_packet, no_aprs, message].concat());
    mock.expect(
        wire("N0CALL-7>APK005::W1AW-3   :Good day{1")?,
        wire("W1AW-3>APZ001::N0CALL-7 :ack1")?,
    );
    expect_commands_again(&mut mock);
    let script = Script(Arc::new(Mutex::new(mock)));

    let mut answer = Some(RadioCommand::SendAprsMessage {
        addressee: "W1AW-3".parse()?,
        text: "Good day".parse()?,
    });
    let mut lines = Vec::new();
    let (app, radio, errors) = aprs_session(&script, |app| {
        if app.status_message != lines.last().cloned() {
            lines.extend(app.status_message.clone());
        }
        match app.status_message.as_deref() {
            Some("APRS message from W1AW-3 to N0CALL-7: Hello") => answer.take(),
            Some("W1AW-3 acknowledged your message.") => Some(RadioCommand::ExitAprs),
            _ => None,
        }
    })
    .await?;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        lines,
        [
            "APRS is active. a ends it.",
            "APRS goes on, but a frame from the modem was damaged: invalid KISS escape sequence",
            "APRS goes on, but the modem sent data that is no packet: AX.25 packet too short",
            "APRS message from W1AW-3 to N0CALL-7: Hello",
            "W1AW-3 acknowledged your message.",
            "APRS has ended.",
        ]
    );
    let messages: Vec<_> = app
        .aprs_messages
        .iter()
        .map(|message| {
            let station = message.station.as_str();
            (station, message.text.as_str(), message.direction.clone())
        })
        .collect();
    let delivered = Direction::Sent {
        id: "1".parse()?,
        state: AprsMessageState::Delivered,
    };
    assert_eq!(
        messages,
        [
            ("W1AW-3", "Hello", Direction::Received),
            ("W1AW-3", "Good day", delivered)
        ],
        "the list"
    );
    let packets = app.packet_activity.ok_or("no packets")?.received;
    assert_eq!(packets, 3, "all that are packets");

    radio.disconnect().await?;
    script.0.lock().await.assert_complete();
    Ok(())
}

/// The end of KISS mode turns off the APRS that the radio does by itself.
#[tokio::test(start_paused = true)]
async fn the_end_of_aprs_names_the_mode_that_the_radio_had() -> TestResult {
    let mut mock = MockTransport::new();
    mock.pend_when_empty();
    mock.expect(b"TN\r", b"TN 1,1\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    mock.expect(b"\xC0\xFF\xC0", b"");
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,0\r", b"TN 2,0\r");
    mock.expect(SPEED, b"");
    expect_commands_again(&mut mock);
    mock.expect(b"TN 0,1\r", b"TN 0,1\r");
    let script = Script::new(mock);

    let mut end = Some(RadioCommand::ExitAprs);
    let (app, radio, errors) = aprs_session(&script, |app| {
        let is_active = app.aprs_mode == AprsMode::Active;
        is_active.then(|| end.take()).flatten()
    })
    .await?;
    assert!(errors.is_empty(), "{errors:?}");
    let line = app.status_message.ok_or("nothing is said")?;
    assert!(line.starts_with("APRS has ended."), "{line}");
    assert!(line.contains("Band B"), "the band is missing: {line}");
    assert!(
        line.contains("tnc aprs b"),
        "the way back is missing: {line}"
    );
    radio.disconnect().await?;
    script.assert_complete().await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_refuses_aprs_stays_connected() -> TestResult {
    let mut mock = MockTransport::new();
    mock.pend_when_empty();
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"TN 2,0\r", b"N\r");
    mock.expect(b"BC\r", b"BC 0\r");
    mock.expect(b"MD 0\r", b"MD 0,7\r");
    let script = Script(Arc::new(Mutex::new(mock)));
    let (app, radio, errors) = aprs_session(&script, |_app| None).await?;
    assert!(errors.is_empty(), "{errors:?}");
    assert!(app.connected, "the connection is still there");
    assert_eq!(app.aprs_mode, AprsMode::Inactive, "APRS");
    assert_eq!(
        app.status_message.as_deref(),
        Some("APRS did not start: KISS mode needs FM, and band A is in DV or DR mode")
    );
    assert!(!reconnect_required_after_mcp(&radio), "it takes commands");
    script.0.lock().await.assert_complete();
    Ok(())
}

/// A failed connection ends APRS. The program tries once to end KISS mode, and
/// otherwise searches for the radio.
#[tokio::test(start_paused = true)]
async fn a_failed_connection_ends_aprs() -> TestResult {
    for answers in [true, false] {
        let mut mock = MockTransport::new();
        expect_kiss_mode(&mut mock);
        mock.expect_eof(SPEED);
        if answers {
            mock.expect(b"ID\r", b"ID TH-D75\r");
        }
        let script = Script(Arc::new(Mutex::new(mock)));
        let (app, radio, errors) = aprs_session(&script, |_app| None).await?;
        assert!(
            matches!(errors.as_slice(), [Error::Kiss(_), Error::Kiss(_)]),
            "{errors:?}"
        );
        assert_eq!(app.aprs_mode, AprsMode::Inactive, "APRS");
        let line = app.status_message.as_deref();
        let expected = if answers {
            "APRS has ended."
        } else {
            "APRS is not active, and the radio may not take commands: \
             it did not leave KISS mode."
        };
        assert_eq!(line, Some(expected), "answers: {answers}");
        assert_eq!(app.connected, answers, "the connection");
        let is_lost = reconnect_required_after_mcp(&radio);
        assert_eq!(is_lost, !answers, "whether the program has to search");
        script.0.lock().await.assert_complete();
    }
    Ok(())
}

fn nmea() -> Result<Vec<u8>, NmeaError> {
    let gga = RawSentence::new("GPGGA,120000.00,0100.000,S,00200.000,W,1,08,1.0,12.5,M,1.0,M,,")?;
    Ok(format!("{gga}\r\nID TH-D75\r").into_bytes())
}

#[tokio::test]
async fn guarded_frequency_entry_restores_auto_info_on_success_and_refusal() -> TestResult {
    use crate::editor::Tune;
    use kenwood_thd75::types::Frequency;
    let mut mock = MockTransport::new();
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");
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
    let _identity = radio.get_serial_information().await?;
    let request = Action::Tune(Tune::Steps(Band::A, Frequency::new(145_240_000)));
    let (tune, restore) = reviewed(&mut radio, &request).await;
    restore?;
    assert_eq!(tune?, "Band A is on 145.240 MHz.", "wrong frequency");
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
    screen_of(app, 120, 34)
}

fn screen_of(app: &App, columns: u16, rows: u16) -> Result<String, Box<dyn std::error::Error>> {
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Cell;
    let mut terminal = ratatui::Terminal::new(TestBackend::new(columns, rows))?;
    let _frame = terminal.draw(|frame| crate::ui::render(app, frame))?;
    Ok(terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(Cell::symbol)
        .collect())
}

#[tokio::test(start_paused = true)]
async fn gps_and_map_are_passive_until_a_specific_fresh_beacon_is_confirmed() -> TestResult {
    use crate::app::{MainView, Pane};
    use crossterm::event::KeyCode;
    let source: Ax25Address = "W1AW-1".parse()?;
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", nmea()?);
    expect_kiss_mode(&mut mock);
    mock.expect(wire("W1AW-1>APK005:!0100.00S/00200.00W>")?, b"");
    expect_commands_again(&mut mock);
    let script = Script(Arc::new(Mutex::new(mock)));
    let mut radio = Radio::new(script.clone());
    let _id = radio.identify().await?;
    let fix = radio.live_gps_fix().ok_or("missing live fix")?;
    let mut app = App::new("test".into(), None);
    let (feedback, _rx) = mpsc::unbounded_channel();
    let (sender, mut commands) = crate::event::command_channel(feedback);
    app.cmd_tx = Some(sender);
    app.connected = true;
    app.main_view = MainView::Gps;
    app.focus = Pane::Main;
    assert!(app.update(Message::GpsFix(Some(fix))));
    let gps = screen(&app)?;
    assert!(
        gps.contains("Satellites 8") && gps.contains("-1.000000, -2.000000"),
        "{gps}"
    );
    key(&mut app, KeyCode::Char('z'));
    let map = screen(&app)?;
    assert!(
        map.contains("GPS track") && map.contains("From GPS"),
        "{map}"
    );
    key(&mut app, KeyCode::Char('z'));
    let band = TncDataBand::A;
    let kiss = radio.enter_kiss(band).await?;
    let mut station = AprsStation::new(kiss, aprs_mode::station_of(source.clone()));
    app.main_view = MainView::Aprs;
    assert!(app.update(Message::AprsStarted {
        band,
        local: source.clone(),
        own_aprs: None,
    }));
    key(&mut app, KeyCode::Char('b'));
    let review = screen(&app)?;
    assert!(
        review.contains("Y transmits it") && review.contains("W1AW-1"),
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
    let mut other = AprsStation::new(
        kiss_link::KissLink::new(MockTransport::new()),
        aprs_mode::station_of("W1AW-2".parse()?),
    );
    for (refused, what) in [
        (request.send(&mut station, band, None).await, "no position"),
        (
            request.send(&mut station, TncDataBand::B, Some(fix)).await,
            "another band",
        ),
        (
            request.send(&mut other, band, Some(fix)).await,
            "another callsign",
        ),
    ] {
        let error = refused.err().map(|error| error.to_string());
        let expected = "The position is too old or has changed. Nothing was sent.";
        assert_eq!(error.as_deref(), Some(expected), "{what}");
    }
    let _message = request
        .send(&mut station, band, Some(fix))
        .await
        .map_err(|error| error.to_string())?;
    tokio::time::advance(Duration::from_secs(10)).await;
    assert!(
        request.send(&mut station, band, Some(fix)).await.is_err(),
        "stale position transmitted"
    );
    assert!(
        request.check(&app).is_err(),
        "stale request accepted for dispatch"
    );
    let radio = station.into_port().exit().await?;
    radio.disconnect().await?;
    script.0.lock().await.assert_complete();
    Ok(())
}
