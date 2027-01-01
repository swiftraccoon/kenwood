//! Direct tuning, GPS and the other commands with scripted radios.

use std::sync::{Arc, Mutex};

use cli_console::Signal;
use kenwood_thd75::protocol::programming::TOTAL_SIZE;
use kenwood_thd75::{MemoryImage, WritableMcpPage};
use kenwood_transport::{MockTransport, TransportError};
use nmea_codec::RawSentence;

use super::*;
use crate::programming_script::{Script, begin, exit, write};
use crate::signals::routed_signal;
use crate::signals::tests::SIGNAL_TEST_LOCK;

type TestResult = AppResult<()>;

/// What `tune` adds to an error while the journal of a change is there.
const PENDING_HINT: &str = "\nUse tune journal to review the pending change.";

/// A USB port on which every write fails.
#[derive(Debug)]
struct RecordingTransport {
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Transport for RecordingTransport {
    fn uses_usb_serial(&self) -> bool {
        true
    }

    fn write(&mut self, bytes: &[u8]) -> impl Future<Output = Result<(), TransportError>> {
        std::future::poll_fn(move |_| {
            match self.writes.lock() {
                Ok(mut writes) => writes.push(bytes.to_vec()),
                Err(_) => {
                    return std::task::Poll::Ready(Err(TransportError::Write(
                        std::io::Error::other("write record lock poisoned"),
                    )));
                }
            }
            std::task::Poll::Ready(Err(TransportError::Write(std::io::Error::other(
                "unexpected CAT write",
            ))))
        })
    }

    fn read(&mut self, _buffer: &mut [u8]) -> impl Future<Output = Result<usize, TransportError>> {
        std::future::poll_fn(|_| {
            std::task::Poll::Ready(Err(TransportError::Read(std::io::Error::other(
                "unexpected CAT read",
            ))))
        })
    }

    fn close(&mut self) -> impl Future<Output = Result<(), TransportError>> {
        std::future::ready(Ok(()))
    }
}

#[tokio::test]
async fn a_command_that_cannot_work_sends_nothing() -> TestResult {
    let writes = Arc::new(Mutex::new(Vec::new()));
    let mut radio = Radio::new(RecordingTransport {
        writes: writes.clone(),
    });
    let signals = SignalRouter::default();
    let mut saved = Journal::simulated();
    for change in [
        Tune::Restore,
        Tune::Accept,
        Tune::Direct(Band::A, Frequency::new(145_245_000)),
        Tune::Direct(Band::B, Frequency::new(145_241_000)),
        Tune::DvMcp(Frequency::new(223_030_000)),
    ] {
        let result = tune(&mut radio, change, &mut saved, &signals).await;
        let Err(CommandError::Failed(error)) = result else {
            return Err(format!("{change:?}: {result:?}").into());
        };
        let text = error.to_string();
        assert!(!text.contains(PENDING_HINT), "without a journal: {text}");
    }
    assert!(saved.reviewed.is_none(), "unexpected direct tune receipt");
    let bluetooth = EndpointInterface::Known(PcOutputInterface::Bluetooth);
    for result in [
        set(&mut radio, &Setting::Bluetooth(false), bluetooth).await,
        pairing(&mut radio, bluetooth).await,
    ] {
        let Err(CommandError::Failed(error)) = result else {
            return Err(format!("it ends its own connection: {result:?}").into());
        };
        let text = error.to_string();
        assert!(text.ends_with(" needs a USB connection."), "{text}");
    }
    let writes = writes.lock().map_err(|_| "write record lock poisoned")?;
    assert!(writes.is_empty(), "{writes:?}");
    drop(writes);
    Ok(())
}

struct UsbScript(MockTransport);

#[tokio::test]
async fn gps_fix_combines_measured_sentences_before_the_settings_reply() -> TestResult {
    let gga = RawSentence::new("GPGGA,120000,0100.000,S,00200.000,W,1,08,1.0,12.5,M,1.0,M,,")?;
    let rmc = RawSentence::new("GNRMC,120000,A,0100.000,S,00200.000,W,3.5,180,010126,,,A")?;
    let mut mock = MockTransport::new();
    mock.expect(b"GP\r", format!("{gga}\r\n{rmc}\r\nGP 1,1\r").into_bytes());
    let mut radio = Radio::new(UsbScript(mock));
    let report = gps_fix(&mut radio).await?;
    assert_eq!(
        report,
        "Latitude -1.00000, longitude -2.00000 degrees\nFix autonomous, satellites 8\nAltitude 12.5 meters, speed 3.5 knots, course 180.0 degrees true"
    );
    radio.disconnect().await?;
    Ok(())
}

#[tokio::test]
async fn gps_fix_preserves_disabled_output_and_distinguishes_void_reports() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect(b"GP\r", b"GP 1,0\r");
    let void = RawSentence::new("GPRMC,120000,V,,,,,,,010126,,,N")?;
    mock.expect(b"GP\r", format!("{void}\r\nGP 1,1\r").into_bytes());
    let mut radio = Radio::new(UsbScript(mock));
    assert_eq!(gps_fix(&mut radio).await?, "GPS: on, PC output: off");
    assert_eq!(gps_fix(&mut radio).await?, "The GPS has no position yet.");
    radio.disconnect().await?;
    Ok(())
}

impl Transport for UsbScript {
    fn uses_usb_serial(&self) -> bool {
        true
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.0.write(data).await
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        self.0.read(buf).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.0.assert_complete();
        self.0.close().await
    }
}

fn direct_settings(mock: &mut MockTransport) {
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03.AZM\r");
    mock.expect(b"AE\r", b"AE SYN00001,K01\r");
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"PT\r", b"PT 0\r");
    mock.expect(b"AI\r", b"AI 0\r");
    mock.expect(b"IO\r", b"IO 0\r");
}

fn snapshot(mock: &mut MockTransport, hz: &str) {
    direct_settings(mock);
    mock.expect(b"DL\r", b"DL 1\r");
    mock.expect(b"BC\r", b"BC 1\r");
    mock.expect(b"VM 0\r", b"VM 0,3\r");
    mock.expect(b"VM 1\r", b"VM 1,0\r");
    mock.expect(b"MD 1\r", b"MD 1,0\r");
    mock.expect(b"SF 1\r", b"SF 1,0\r");
    mock.expect(b"FT\r", b"FT 0\r");
    mock.expect(b"FQ 1\r", format!("FQ 1,{hz}\r").into_bytes());
    mock.expect(
        b"FO 1\r",
        format!("FO 1,{hz},0003000000,0,0,0,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00\r")
            .into_bytes(),
    );
}

fn change(mock: &mut MockTransport, from: &str, to: &str) {
    snapshot(mock, from);
    let frame = format!("FQ 1,{to}\r").into_bytes();
    mock.expect(frame.as_slice(), frame.as_slice());
    snapshot(mock, to);
}

/// Go to this frequency on band B at once.
const fn direct(hz: u32) -> Tune {
    Tune::Direct(Band::B, Frequency::new(hz))
}

#[tokio::test]
async fn tune_a_retains_the_selected_dv_band_through_restore() -> TestResult {
    let mut mock = MockTransport::new();
    for (start, target) in [("0146900000", "0146905000"), ("0146905000", "0146900000")] {
        for hz in [start, target] {
            if hz == target {
                let frame = format!("FQ 0,{target}\r").into_bytes();
                mock.expect(frame.as_slice(), frame.as_slice());
            }
            direct_settings(&mut mock);
            mock.expect(b"DL\r", b"DL 0\r");
            mock.expect(b"BC\r", b"BC 0\r");
            mock.expect(b"VM 1\r", b"VM 1,0\r");
            mock.expect(b"VM 0\r", b"VM 0,0\r");
            mock.expect(b"MD 0\r", b"MD 0,1\r");
            mock.expect(b"SF 0\r", b"SF 0,0\r");
            mock.expect(b"FT\r", b"FT 0\r");
            mock.expect(b"FQ 0\r", format!("FQ 0,{hz}\r").into_bytes());
            mock.expect(
                b"FO 0\r",
                format!("FO 0,{hz},0005000000,0,0,1,0,0,0,0,0,0,1,0,08,08,000,0,CQCQCQ,0,00\r")
                    .into_bytes(),
            );
        }
    }
    let mut radio = Radio::new(UsbScript(mock));
    let signals = SignalRouter::default();
    let mut saved = Journal::simulated();
    let target = Tune::Direct(Band::A, Frequency::new(146_905_000));
    tune(&mut radio, target, &mut saved, &signals).await?;
    let receipt = saved
        .reviewed
        .as_ref()
        .ok_or("missing Band A direct change")?;
    assert_eq!(
        receipt.tune,
        Some((
            Band::A,
            Frequency::new(146_900_000),
            Frequency::new(146_905_000)
        ))
    );
    saved.reviewed = None;
    let unseen = tune(&mut radio, Tune::Restore, &mut saved, &signals).await;
    assert!(matches!(unseen, Err(CommandError::Failed(_))), "{unseen:?}");
    tune(&mut radio, Tune::Journal, &mut saved, &signals).await?;
    tune(&mut radio, Tune::Restore, &mut saved, &signals).await?;
    assert!(
        saved.reviewed.is_none(),
        "Band A restore must consume the saved change"
    );
    assert!(!radio.cat_recovery_required(), "unexpected CAT exchange");
    radio.disconnect().await?;
    Ok(())
}

#[tokio::test]
async fn tune_requires_resolution_of_a_pending_change_and_retains_failed_restore() -> TestResult {
    let mut mock = MockTransport::new();
    change(&mut mock, "0145240000", "0145245000");
    snapshot(&mut mock, "0145245000");
    mock.expect(b"FQ 1,0145240000\r", b"N\r");
    change(&mut mock, "0145245000", "0145240000");
    let mut radio = Radio::new(UsbScript(mock));
    let signals = SignalRouter::default();
    let mut saved = Journal::simulated();
    tune(&mut radio, direct(145_245_000), &mut saved, &signals).await?;
    let first = saved
        .reviewed
        .clone()
        .ok_or("expected a saved direct change")?;
    assert_eq!(
        first.tune,
        Some((
            Band::B,
            Frequency::new(145_240_000),
            Frequency::new(145_245_000)
        ))
    );
    for change in [direct(145_245_000), direct(145_250_000), Tune::Restore] {
        let result = tune(&mut radio, change, &mut saved, &signals).await;
        let Err(CommandError::Failed(error)) = result else {
            return Err(format!("{change:?}: {result:?}").into());
        };
        let text = error.to_string();
        assert_eq!(
            text.ends_with(PENDING_HINT),
            matches!(change, Tune::Direct(..)),
            "{change:?}: {text}"
        );
        assert_eq!(
            saved.reviewed.as_ref(),
            Some(&first),
            "lost saved change after {change:?}"
        );
    }
    tune(&mut radio, Tune::Restore, &mut saved, &signals).await?;
    assert!(
        saved.reviewed.is_none(),
        "successful restore must consume the saved change"
    );
    assert!(!radio.cat_recovery_required(), "unexpected CAT exchange");
    radio.disconnect().await?;
    Ok(())
}

#[tokio::test]
async fn tune_steps_by_default_and_accepts_existing_journal_before_another_direct_write()
-> TestResult {
    let mut mock = MockTransport::new();
    change(&mut mock, "0145240000", "0145245000");
    mock.expect(b"BC\r", b"BC 1\r");
    mock.expect(b"VM 1\r", b"VM 1,0\r");
    mock.expect(b"FQ 1\r", b"FQ 1,0145245000\r");
    mock.expect(b"SF 1\r", b"SF 1,0\r");
    mock.expect(b"UP\r", b"UP\r");
    mock.expect(b"FQ 1\r", b"FQ 1,0145250000\r");
    change(&mut mock, "0145250000", "0145255000");
    let mut radio = Radio::new(UsbScript(mock));
    let signals = SignalRouter::default();
    let mut saved = Journal::simulated();
    tune(&mut radio, direct(145_245_000), &mut saved, &signals).await?;
    let steps = Tune::Steps(Band::B, Frequency::new(145_250_000));
    tune(&mut radio, steps, &mut saved, &signals).await?;
    let first = saved
        .reviewed
        .as_ref()
        .ok_or("stepping cleared the direct change")?;
    assert_eq!(
        first.tune.map(|tune| tune.2),
        Some(Frequency::new(145_245_000))
    );
    tune(&mut radio, Tune::Accept, &mut saved, &signals).await?;
    tune(&mut radio, direct(145_255_000), &mut saved, &signals).await?;
    let latest = saved
        .reviewed
        .as_ref()
        .ok_or("expected a new saved change")?;
    assert_eq!(
        latest.tune,
        Some((
            Band::B,
            Frequency::new(145_250_000),
            Frequency::new(145_255_000)
        ))
    );
    tune(&mut radio, Tune::Accept, &mut saved, &signals).await?;
    assert!(!radio.cat_recovery_required(), "unexpected CAT exchange");
    radio.disconnect().await?;
    Ok(())
}

/// The radio falls silent when it gets the new frequency, and a signal comes
/// before the library gives up. Without the guard, the signal would end this
/// test process.
#[tokio::test(start_paused = true)]
async fn a_signal_waits_until_a_change_at_once_has_ended() -> TestResult {
    let _test_lock = SIGNAL_TEST_LOCK.lock().await;
    for change_first in [false, true] {
        *routed_signal() = None;
        let mut mock = MockTransport::new();
        let signals = SignalRouter::default();
        let mut saved = Journal::simulated();
        let next = if change_first {
            change(&mut mock, "0145240000", "0145245000");
            snapshot(&mut mock, "0145245000");
            mock.expect_hang(b"FQ 1,0145240000\r");
            Tune::Restore
        } else {
            snapshot(&mut mock, "0145240000");
            mock.expect_hang(b"FQ 1,0145245000\r");
            direct(145_245_000)
        };
        let mut radio = Radio::new(UsbScript(mock));
        if change_first {
            tune(&mut radio, direct(145_245_000), &mut saved, &signals).await?;
        }
        let (result, ()) = tokio::join!(tune(&mut radio, next, &mut saved, &signals), async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            signals.route(Signal::Terminate);
        });
        let routed = routed_signal().take();
        let Err(CommandError::SessionEnds(error)) = result else {
            return Err(format!("{next:?}: {result:?}").into());
        };
        let error = error.to_string();
        assert!(
            error.contains("\nLook at the radio before you connect again. See help recovery."),
            "{next:?}: {error}"
        );
        assert!(
            error.ends_with("; then another error followed: termination signal received"),
            "{next:?}: {error}"
        );
        assert_eq!(routed, Some(Signal::Terminate), "{next:?}");
        let file = saved.file(RecoveryKind::DirectTune)?;
        assert!(
            file.path().exists(),
            "{next:?}: the journal is needed later"
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn fm_changes_the_byte_of_menu_700_and_no_other() -> TestResult {
    let page = WritableMcpPage::new(0x0010)?;
    let before = vec![0xA5; TOTAL_SIZE];
    for (on, stored) in [(true, 1), (false, 0)] {
        let mut after = before.clone();
        *after.get_mut(0x1040).ok_or("no such address")? = stored;
        let mut mock = MockTransport::new();
        begin(&mut mock, &MemoryImage::from_raw(before.clone())?, &[page])?;
        write(&mut mock, &MemoryImage::from_raw(after)?, &[page])?;
        exit(&mut mock);
        let (script, mut radio) = Script::radio(mock);
        set_fm_radio(&mut radio, on, &SignalRouter::default()).await?;
        script.complete().await;
    }
    Ok(())
}
