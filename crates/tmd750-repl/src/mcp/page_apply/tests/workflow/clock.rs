//! A change that the operation panel could undo while it sets up its clock.

use kenwood_tmd750::radio::programming::{CLOCK_SETUP_TIME, KEEP_ALIVE_INTERVAL};
use tokio::time::Instant;

use super::*;

/// The page with NTP Auto Correction of PM Off, which is On and is turned off.
pub(super) fn turned_off() -> Result<Pages, TestError> {
    let page = Page::new(Address::new(0x05_1800)?, 256)?;
    let mut expected = vec![0; 256];
    *expected.get_mut(7).ok_or("no such byte")? = 1;
    let replacements = vec![PageReplacement::new(page, &expected, &[0; 256])?];
    let identity = identity()?;
    Ok(Pages {
        identity,
        replacements,
    })
}

/// Script a radio in programming mode that says which profile it uses, and
/// which clock settings each of the six has.
fn asked_for_the_clock(pages: &Pages) -> Result<MockTransport, TestError> {
    let mut mock = entry_script(b"GW 0\r");
    let clocks = (0..6).flat_map(|profile| [0x05_0500, 0x05_1800].map(|it| it + 0x2000 * profile));
    for address in std::iter::once(0x04_F000).chain(clocks) {
        let page = Page::new(Address::new(address)?, 256)?;
        let mut changed = pages.replacements.iter();
        let changed = changed.find(|replacement| replacement.page() == page);
        let held = changed.map_or(&[0; 256][..], PageReplacement::expected);
        read(&mut mock, page, held);
    }
    Ok(mock)
}

#[tokio::test(start_paused = true)]
async fn a_change_waits_until_the_panel_can_no_longer_undo_it() -> TestResult {
    // The page that the library reads to keep the session alive.
    let small = Page::new(Address::new(480)?, 32)?;
    let kept_alive = CLOCK_SETUP_TIME.as_millis() / KEEP_ALIVE_INTERVAL.as_millis();
    for is_cancelled in [false, true] {
        let pages = turned_off()?;
        let mut script = asked_for_the_clock(&pages)?;
        for _ in 0..if is_cancelled { 1 } else { kept_alive } {
            read(&mut script, small, &[0; 32]);
        }
        for replacement in pages.replacements.iter().filter(|_| !is_cancelled) {
            read(&mut script, replacement.page(), replacement.expected());
            write(&mut script, replacement);
        }
        script.expect(b"E", &[ACK]);
        let fresh = fresh_script(b"FV 1.02\r", b"GW 0\r");
        let mut harness = Harness::with_pages(pages, endpoint(), vec![fresh])?;
        let cancellation = (
            Header::read_request(small).to_vec(),
            Arc::clone(&harness.cancelled),
        );
        let connection = harness.connection(0)?;
        connection.mock = script;
        connection.cancellation = is_cancelled.then_some(cancellation);
        let begun = Instant::now();
        let result = harness.run().await?;
        let has_waited = begun.elapsed() >= CLOCK_SETUP_TIME;
        assert_eq!(has_waited, !is_cancelled, "{result:?}");
        assert_eq!(result.succeeded(), !is_cancelled, "{result:?}");
        assert!(
            matches!(result.exit, ExitDisposition::Acknowledged),
            "{result:?}"
        );
        assert_eq!(result.verified_pages.len(), usize::from(!is_cancelled));
        if is_cancelled {
            assert_eq!(
                result.closing(PlanKind::Settings, Path::new("run")),
                "settings update incomplete; nothing was written. Inspect run"
            );
            assert_eq!(
                result.operation_error.map(|error| error.to_string()),
                Some("settings update cancelled before write intent".to_owned())
            );
        }
        assert_released(&harness.events()?, if is_cancelled { 1 } else { 2 });
    }
    Ok(())
}
