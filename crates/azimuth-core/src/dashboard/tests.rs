//! The dashboard against a radio with prepared answers.

use super::*;
use crate::script::Script;
use kenwood_transport::MockTransport;
use nmea_codec::RawSentence;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn setup(auto: bool) -> MockTransport {
    let mut mock = MockTransport::new();
    mock.pend_when_empty();
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    mock.expect(b"AI\r", if auto { b"AI 1\r" } else { b"AI 0\r" });
    mock
}

fn status(mock: &mut MockTransport, last_reply: &[u8]) {
    mock.expect(b"FQ 0\r", b"FQ 0,0146900000\r");
    mock.expect(b"MD 0\r", b"MD 0,1\r");
    mock.expect(b"SQ 0\r", b"SQ 0,03\r");
    mock.expect(b"FQ 1\r", b"FQ 1,0145240000\r");
    mock.expect(b"MD 1\r", b"MD 1,0\r");
    mock.expect(b"SQ 1\r", b"SQ 1,05\r");
    mock.expect(b"BC\r", b"BC 1\r");
    mock.expect(b"DL\r", b"DL 0\r");
    mock.expect(b"BL\r", b"BL 4\r");
    mock.expect(b"GP\r", b"GP 1,0\r");
    mock.expect(b"MS\r", b"MS 0\r");
    mock.expect(b"TN\r", b"TN 1,1\r");
    mock.expect(b"PT\r", last_reply);
}

pub(crate) fn until_stopped() -> MockTransport {
    let mut mock = setup(false);
    mock.expect(b"AI 1\r", b"AI 1\r");
    status(&mut mock, b"PT 0\r");
    mock.expect(b"AI 0\r", b"AI 0\r");
    mock
}

async fn first_snapshot(
    mut mock: MockTransport,
) -> Result<DashboardSnapshot, Box<dyn std::error::Error>> {
    let session = DashboardSession::new();
    session.claim()?;
    assert!(session.claim().is_err());
    assert!(session.snapshot().is_none());
    let mut updates = session.latest.subscribe();
    {
        let mut radio = Radio::new(Script(&mut mock));
        let observe = session.run(&mut radio);
        tokio::pin!(observe);
        tokio::select! {
            result = &mut observe => {
                result?;
                return Err("monitor stopped without a reading".into());
            }
            update = updates.wait_for(Option::is_some) => drop(update?),
            () = tokio::time::sleep(Duration::from_secs(3)) => return Err("dashboard stalled".into()),
        }
        session.stop();
        observe.await?;
    }
    mock.assert_complete();
    Ok(session.snapshot().ok_or("missing final reading")?)
}

#[tokio::test]
async fn stop_waits_for_the_answer_and_skips_the_other_reads() -> TestResult {
    let session = DashboardSession::new();
    let mut mock = MockTransport::new();
    mock.expect(b"FQ 0\r", b"FQ 0,0146900000\r");
    let mut radio = Radio::new(Script(&mut mock));
    let subscription = radio.monitor().pause();
    let answer = session
        .query(async {
            session.stop();
            radio.get_frequency(Band::A).await
        })
        .await?;
    assert_eq!(answer.map(Frequency::as_hz), Some(146_900_000));
    let skipped = Observation::read(&mut radio, &subscription, &session).await?;
    assert_eq!(skipped.battery, None);
    mock.assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_position_of_the_radio_arrives_without_a_write() -> TestResult {
    let mut mock = setup(true);
    let gga = RawSentence::new("GPGGA,120000.00,0100.000,S,00200.000,W,1,08,1.0,12.5,M,1.0,M,,")?;
    let reply = format!("PT 0\r{gga}\r\n");
    status(&mut mock, reply.as_bytes());
    let session = DashboardSession::new();
    let mut fixes = session.position.subscribe();
    assert!(session.position().is_none());
    {
        let mut radio = Radio::new(Script(&mut mock));
        let observe = session.run(&mut radio);
        tokio::pin!(observe);
        tokio::select! {
            result = &mut observe => {
                result?;
                return Err("monitor stopped".into());
            }
            update = fixes.wait_for(Option::is_some) => drop(update?),
            () = tokio::time::sleep(Duration::from_secs(3)) => return Err("no fix".into()),
        }
        let fix = session.position().ok_or("missing fix")?;
        assert_eq!(session.snapshot().ok_or("missing snapshot")?.gps_reports, 1);
        assert_eq!((fix.satellites, fix.quality), (Some(8), Some(1)));
        assert_eq!(fix.altitude_meters, Some(12.5));
        assert!((fix.latitude + 1.0).abs() < f64::EPSILON);
        assert!((fix.longitude + 2.0).abs() < f64::EPSILON);
        session.stop();
        observe.await?;
    }
    assert!(session.position().is_none());
    mock.assert_complete();
    Ok(())
}

#[tokio::test]
async fn the_meter_is_read_once_when_squelch_opens_and_ai_is_put_back() -> TestResult {
    let mut mock = setup(false);
    mock.expect(b"AI 1\r", b"BY 0,0\rBY 1,1\rFQ 0,0146825000\rAI 1\r");
    status(&mut mock, b"FQ 1,0145245000\rBY 1,1\rSQ 0,02\rPT 0\r");
    mock.expect(b"SM 1\r", b"SM 1,0003\r");
    mock.expect(b"AI 0\r", b"AI 0\r");

    let snapshot = first_snapshot(mock).await?;
    assert!(snapshot.temporary_ai);
    assert_eq!(snapshot.band_a.frequency_hz, Some(146_900_000));
    assert_eq!(snapshot.band_b.frequency_hz, Some(145_245_000));
    assert_eq!(snapshot.band_a.busy, Some(false));
    assert_eq!(snapshot.band_a.meter.as_deref(), Some("S0"));
    assert_eq!(snapshot.band_a.squelch, Some(2));
    assert_eq!(snapshot.band_b.squelch, Some(5));
    assert_eq!(snapshot.band_b.busy, Some(true));
    assert_eq!(snapshot.band_b.meter.as_deref(), Some("S5"));
    assert_eq!(snapshot.band_b.mode.as_deref(), Some("FM"));
    assert_eq!(snapshot.selected, Some(VfoBand::B));
    assert_eq!(snapshot.battery.as_deref(), Some("Charging"));
    assert_eq!(snapshot.gps_enabled, Some(true));
    assert_eq!(snapshot.gps_output, Some(false));
    assert_eq!(snapshot.position_source.as_deref(), Some("GPS"));
    assert!(snapshot.packet_mode.is_some());
    assert!(snapshot.beacon.is_some());
    assert_eq!(snapshot.refreshes, 1);
    assert_eq!(snapshot.notifications, 7);
    assert_eq!(snapshot.exchanges, 17);
    assert_eq!(snapshot.errors, 0);
    assert!(snapshot.last_latency_us.is_some());
    Ok(())
}

#[tokio::test]
async fn a_closed_squelch_has_no_meter_reading() -> TestResult {
    let mut mock = setup(true);
    status(&mut mock, b"BY 1,1\rBY 1,0\rN\r");
    let snapshot = first_snapshot(mock).await?;
    assert!(!snapshot.temporary_ai);
    assert_eq!(snapshot.beacon, None);
    assert_eq!(snapshot.band_a.busy, None);
    assert_eq!(snapshot.band_a.meter, None);
    assert_eq!(snapshot.band_b.busy, Some(false));
    assert_eq!(snapshot.band_b.meter.as_deref(), Some("S0"));
    Ok(())
}

#[tokio::test]
async fn a_refused_meter_reading_is_not_repeated() -> TestResult {
    let mut mock = setup(true);
    status(&mut mock, b"BY 1,1\rPT 0\r");
    mock.expect(b"SM 1\r", b"N\r");
    let snapshot = first_snapshot(mock).await?;
    assert_eq!(snapshot.band_b.busy, Some(true));
    assert_eq!(snapshot.band_b.meter, None);
    assert_eq!(snapshot.errors, 1);
    Ok(())
}

#[tokio::test]
async fn squelch_that_closes_during_the_reading_wins() -> TestResult {
    let mut mock = setup(true);
    status(&mut mock, b"BY 0,1\rPT 0\r");
    mock.expect(b"SM 0\r", b"BY 0,0\rSM 0,0004\r");
    let snapshot = first_snapshot(mock).await?;
    assert_eq!(snapshot.band_a.busy, Some(false));
    assert_eq!(snapshot.band_a.meter.as_deref(), Some("S0"));
    Ok(())
}

#[tokio::test]
async fn a_failed_start_puts_ai_back_once() {
    for restored in [false, true] {
        let mut mock = setup(false);
        mock.expect(b"AI 1\r", b"?\r");
        mock.expect(
            b"AI 0\r",
            if restored {
                b"AI 0\r".as_slice()
            } else {
                b"?\r"
            },
        );
        let result = DashboardSession::new()
            .run(&mut Radio::new(Script(&mut mock)))
            .await;
        if restored {
            assert!(
                matches!(result, Err(AutomationError::Dashboard { .. })),
                "{result:?}"
            );
        } else {
            assert!(
                matches!(result, Err(AutomationError::AutomationRestoration { .. })),
                "{result:?}"
            );
        }
        mock.assert_complete();
    }
}
