//! Tests of the pages that a backup reads, and of what is left of one that
//! fails or is stopped.

use ax25_codec as _;
use checked_newtype as _;
use dstar_gateway_core as _;
use dstar_station as _;
use durable_file as _;
use encoding_rs as _;
use kenwood_card as _;
use kenwood_schema as _;
use kiss_link as _;
use kiss_tnc as _;
use mcp_d75_extract as _;
use mmdvm as _;
use nmea_codec as _;
use proptest as _;
use thiserror as _;
use tokio_serial as _;
use tracing as _;

use std::cell::Cell;
use std::future::ready;
use std::io;
use std::num::NonZeroU32;
use std::time::Duration;

use kenwood_tmd750::error::{McpError, ValidationError};
use kenwood_tmd750::protocol::mcp::{ACK, Header, NAK};
use kenwood_tmd750::radio::Progress;
use kenwood_tmd750::radio::backup::{McpBackupOutcome, McpBackupReport, McpBackupStage};
use kenwood_tmd750::radio::programming::SessionExit;
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::types::{Page, Region};
use kenwood_tmd750::{Configuration, Error, MemoryPart, Profile, Radio};
use kenwood_transport::{MockTransport, Transport, TransportError};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Where a backup does not look whether WLAN is on.
const MAIN_UNIT: Option<Interface> = Some(Interface::MainUnitUsb);

/// What the official program reads without the start-up pictures, in its order.
/// It leaves out the first byte of each profile, the key lock.
fn expected_pages() -> Result<Vec<Page>, ValidationError> {
    let mut pages = Vec::new();
    for (start, end) in [
        (8, 48),
        (56, 256),
        (256, 416),
        (480, 512),
        (512, 2048),
        (2048, 86_016),
        (150_784, 311_296),
        (314_624, 315_136),
        (320_512, 327_424),
    ] {
        pages.extend(Region::new(start, end)?.pages());
    }
    for slot in 0..6 {
        for (start, end) in [
            (327_680, 327_936),
            (327_936, 332_032),
            (332_800, 332_928),
            (333_824, 335_360),
        ] {
            pages.extend(Region::new(start + 8192 * slot, end + 8192 * slot)?.pages());
        }
    }
    Ok(pages)
}

fn identity(mock: &mut MockTransport) {
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.expect(b"FV\r", b"FV 1.02\r");
    mock.expect(b"TY\r", b"TY K,2,1\r");
}

/// Expect the two commands which show that the radio does not transmit.
fn receives(mock: &mut MockTransport) {
    mock.expect(b"SQ 0\r", b"SQ 0,7\r");
    mock.expect(b"SQ 0,7\r", b"SQ 0,7\r");
}

fn entry(mock: &mut MockTransport) {
    identity(mock);
    receives(mock);
    mock.expect(b"0M PROGRAM\r", b"0M\r");
}

fn read(mock: &mut MockTransport, page: Page, fill: u8) {
    read_data(mock, page, &vec![fill; page.len()]);
}

fn read_data(mock: &mut MockTransport, page: Page, data: &[u8]) {
    let mut reply = Header::write_request(page).to_vec();
    reply.extend_from_slice(data);
    mock.expect(&Header::read_request(page), &reply);
    mock.expect(&[ACK], &[ACK]);
}

/// Where the memory holds its layout, the profile in use, and WLAN in PM Off.
/// WLAN in each further profile is 0x2000 bytes on.
const LAYOUT: u32 = 10;
const PROFILE_IN_USE: u32 = 0x4_F009;
const WLAN: u32 = 0x5_144C;

/// Expect the pages that say whether WLAN is on, from a radio that uses PM1. It
/// is on in PM Off, and in PM1 if `is_on`.
fn looks_for_wlan(mock: &mut MockTransport, layout: u8, is_on: bool) -> TestResult {
    let mut stored = vec![(LAYOUT, layout), (PROFILE_IN_USE, 1)];
    for profile in 0..6 {
        let value = profile == 0 || (is_on && profile == 1);
        stored.push((WLAN + 0x2000 * profile, u8::from(value)));
    }
    for page in expected_pages()? {
        let region = page.region();
        let is_here = |(address, _): &&(u32, u8)| (region.start()..region.end()).contains(address);
        if let Some((address, value)) = stored.iter().find(is_here) {
            let mut data = vec![0; page.len()];
            let place = usize::try_from(address - region.start())?;
            *data.get_mut(place).ok_or("outside the page")? = *value;
            read_data(mock, page, &data);
        }
    }
    Ok(())
}

fn script(pages: &[Page]) -> MockTransport {
    let mut mock = MockTransport::new();
    entry(&mut mock);
    reads_and_ends(&mut mock, pages);
    mock
}

fn reads_and_ends(mock: &mut MockTransport, pages: &[Page]) {
    for page in pages {
        read(mock, *page, 0x42);
    }
    mock.expect(b"E", &[ACK]);
}

#[derive(Debug)]
struct DepartingEndpoint {
    mock: MockTransport,
    exited: bool,
    baud_changes: Vec<u32>,
    post_exit_baud_changes: usize,
}

impl DepartingEndpoint {
    const fn new(mock: MockTransport) -> Self {
        Self {
            mock,
            exited: false,
            baud_changes: Vec::new(),
            post_exit_baud_changes: 0,
        }
    }
}

impl Transport for DepartingEndpoint {
    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.mock.write(data).await?;
        if data == b"E" {
            self.exited = true;
        }
        Ok(())
    }

    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, TransportError> {
        self.mock.read(buffer).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.mock.close().await
    }

    fn set_baud_rate(&mut self, baud: NonZeroU32) -> Result<(), TransportError> {
        if self.exited {
            self.post_exit_baud_changes += 1;
            return Err(TransportError::Disconnected(io::Error::new(
                io::ErrorKind::NotConnected,
                "USB handle departed after E",
            )));
        }
        self.baud_changes.push(baud.get());
        self.mock.set_baud_rate(baud)
    }
}

async fn assert_protocol_is_blocked(radio: &mut Radio<DepartingEndpoint>) {
    let result = radio.identify().await;
    assert!(
        matches!(
            result,
            Err(Error::Mcp(
                McpError::RecoveryRequired | McpError::ConnectionRetired
            ))
        ),
        "CAT must not touch the uncertain or retired handle: {result:?}"
    );
    {
        let result = radio.enter_mcp().await;
        assert!(
            matches!(
                result,
                Err(Error::Mcp(
                    McpError::RecoveryRequired | McpError::ConnectionRetired
                ))
            ),
            "entry must not touch the uncertain or retired handle: {result:?}"
        );
    }
    let result = radio.mcp_session();
    assert!(
        matches!(
            result,
            Err(Error::Mcp(
                McpError::RecoveryRequired | McpError::ConnectionRetired
            ))
        ),
        "an uncertain or retired handle is not an idle MCP session: {result:?}"
    );
}

fn assert_detached(transport: &DepartingEndpoint, pages: usize) {
    assert_eq!(transport.baud_changes, [9600], "only entry configures baud");
    assert_eq!(
        transport.post_exit_baud_changes, 0,
        "exit must not touch a departed handle"
    );
    assert_eq!(
        transport.mock.writes().len(),
        7 + 2 * pages,
        "only identity, squelch, entry, page reads/ACKs, and exit are permitted"
    );
    assert_eq!(
        transport.mock.writes().last().map(Vec::as_slice),
        Some(b"E".as_slice()),
        "E must be the last protocol request"
    );
    assert!(
        transport
            .mock
            .writes()
            .iter()
            .all(|write| !matches!(write.first(), Some(b'W' | b'Z'))),
        "backup must never write or fill memory"
    );
    transport.mock.assert_complete();
}

fn assert_data(report: &McpBackupReport, pages: &[Page]) {
    assert_eq!(
        report.segments.len(),
        pages.len(),
        "retain every fully acknowledged page, and only those pages"
    );
    for (segment, page) in report.segments.iter().zip(pages) {
        assert_eq!(
            segment.page, *page,
            "page order and exact boundaries must match"
        );
        assert_eq!(
            segment.data,
            vec![0x42; page.len()],
            "retain the original page payload"
        );
    }
}

/// Besides its pages, a backup asks only what the radio is and whether it
/// transmits.
#[tokio::test]
async fn complete_backup_reads_its_exact_regions_and_retires_the_handle() -> TestResult {
    let pages = expected_pages()?;
    assert_eq!(pages.len(), 1138);
    assert_eq!(pages.iter().map(|page| page.len()).sum::<usize>(), 289_968);
    let mut radio = Radio::new(DepartingEndpoint::new(script(&pages)));
    let mut progress = Vec::new();
    let report = radio
        .backup_mcp_until_exit(
            MAIN_UNIT,
            || false,
            |value| {
                progress.push(value);
                ready(())
            },
        )
        .await;
    assert!(
        matches!(report.outcome, McpBackupOutcome::AwaitingCatVerification),
        "unexpected outcome: {:?}",
        report.outcome
    );
    assert!(report.has_complete_configuration());
    assert_eq!(report.exit, SessionExit::Acknowledged);
    assert_eq!(report.entry_reply.as_deref(), Some(b"0M".as_slice()));
    assert_eq!(
        report
            .identity
            .as_ref()
            .map(|identity| identity.firmware.as_str()),
        Some("1.02")
    );
    assert_data(&report, &pages);
    assert_eq!(
        progress,
        (1..=pages.len())
            .map(|done| Progress {
                done,
                total: pages.len()
            })
            .collect::<Vec<_>>()
    );
    assert_protocol_is_blocked(&mut radio).await;
    assert_detached(&radio.into_transport(), pages.len());
    Ok(())
}

/// The pages of regions that begin and end at these addresses.
fn pages_of(regions: &[(u32, u32)]) -> Result<Vec<Page>, Box<dyn std::error::Error>> {
    let mut pages = Vec::new();
    for (start, end) in regions {
        pages.extend(Region::new(*start, *end)?.pages());
    }
    Ok(pages)
}

#[tokio::test]
async fn a_backup_reads_its_parts_after_the_standard_pages() -> TestResult {
    let standard = expected_pages()?;
    let position = pages_of(&[(311_296, 314_624), (315_136, 315_392)])?;
    let networks = pages_of(&[(0x5_1480, 0x5_1800)])?;
    let first_picture = pages_of(&[(393_216, 546_816)])?;
    let last_picture = pages_of(&[(1_673_216, 1_826_816)])?;
    assert_eq!((position.len(), last_picture.len()), (14, 600));
    let (memory, wifi) = (MemoryPart::PositionMemory, MemoryPart::AccessPoints);
    let [first, .., last] = Profile::ALL.map(MemoryPart::StartupPicture);
    for parts in [
        [memory].as_slice(),
        &[wifi],
        &[last],
        // Each once, and in the order of `MemoryPart::ALL`.
        &[last, first, memory, wifi, last],
    ] {
        let mut all = standard.clone();
        let places = [
            (wifi, &networks),
            (memory, &position),
            (first, &first_picture),
            (last, &last_picture),
        ];
        for (part, pages) in places {
            all.extend(pages.iter().filter(|_| parts.contains(&part)));
        }
        let mut mock = MockTransport::new();
        entry(&mut mock);
        let looked_at = if parts.contains(&first) || parts.contains(&last) {
            looks_for_wlan(&mut mock, 0, false)?;
            // The layout, the profile in use, and WLAN in each of the six.
            8
        } else {
            0
        };
        reads_and_ends(&mut mock, &all);
        let mut radio = Radio::new(DepartingEndpoint::new(mock));
        let mut progress = Vec::new();
        let report = radio
            .backup_mcp_with_parts_until_exit(
                MAIN_UNIT,
                parts,
                || false,
                |value| {
                    progress.push(value);
                    ready(())
                },
            )
            .await;
        assert!(
            matches!(report.outcome, McpBackupOutcome::AwaitingCatVerification),
            "unexpected outcome: {:?}",
            report.outcome
        );
        assert!(report.has_complete_configuration(), "{parts:?}");
        assert_data(&report, &standard);
        for (part, pages) in places {
            let read: Vec<Page> = report.pages_of(part).map(|segment| segment.page).collect();
            let asked_for = parts.contains(&part);
            assert_eq!(report.has_complete(part), asked_for, "{part:?}");
            assert_eq!(read, if asked_for { pages.as_slice() } else { &[] });
        }
        let configuration = Configuration::from_backup(&report)?;
        let mut in_order = all.clone();
        in_order.sort_by_key(|page| page.address());
        assert!(
            configuration.pages().map(|(page, _)| page).eq(in_order),
            "a configuration has the pages that the backup read"
        );
        assert_eq!(
            progress.last(),
            Some(&Progress {
                done: all.len(),
                total: all.len()
            })
        );
        assert_detached(&radio.into_transport(), looked_at + all.len());
    }
    Ok(())
}

/// An earlier program can leave the port in KISS mode, where nothing answers.
#[tokio::test(start_paused = true)]
async fn a_backup_ends_the_kiss_mode_that_was_left_on() -> TestResult {
    let mut mock = MockTransport::new();
    mock.expect_hang(b"ID\r");
    mock.expect_hang(b"ID\r");
    mock.expect_hang(&[0xC0, 0xFF, 0xC0]);
    identity(&mut mock);
    let mut radio = Radio::new(mock);
    let mut asked = 0;
    let report = radio
        .backup_mcp_until_exit(
            MAIN_UNIT,
            || {
                asked += 1;
                asked > 1
            },
            |_| ready(()),
        )
        .await;
    assert!(report.identity.is_some(), "{report:?}");
    assert_eq!(report.exit, SessionExit::NotEntered, "stopped before it");
    radio.into_transport().assert_complete();
    Ok(())
}

/// WLAN counts in the profile in use. With it on, nothing more is read where a
/// crash of the operation panel would end the backup. The panel keeps the
/// start-up pictures, so that is at every port with one of them.
#[tokio::test]
async fn a_backup_reads_nothing_with_wlan_on() -> TestResult {
    let picture = [MemoryPart::StartupPicture(Profile::Pm3)];
    for (interface, parts) in [
        (Some(Interface::PanelUsb), [].as_slice()),
        (Some(Interface::Bluetooth), &[]),
        (None, &[]),
        (MAIN_UNIT, &picture),
    ] {
        let mut mock = MockTransport::new();
        entry(&mut mock);
        looks_for_wlan(&mut mock, 0, true)?;
        mock.expect(b"E", &[ACK]);
        let mut radio = Radio::new(mock);
        let report = radio
            .backup_mcp_with_parts_until_exit(interface, parts, || false, |_| async {})
            .await;
        assert!(
            matches!(report.outcome, McpBackupOutcome::WlanOn(Profile::Pm1)),
            "{interface:?}: {:?}",
            report.outcome
        );
        assert_eq!(report.exit, SessionExit::Acknowledged);
        assert!(report.segments.is_empty(), "{interface:?}");
        radio.into_transport().assert_complete();
    }
    Ok(())
}

/// So does one of a memory whose layout nobody knows, wherever WLAN is there.
#[tokio::test]
async fn a_backup_goes_on_with_wlan_off() -> TestResult {
    let pages = expected_pages()?;
    for interface in [Some(Interface::PanelUsb), Some(Interface::Bluetooth)] {
        for (layout, is_on) in [(0, false), (1, true)] {
            let mut mock = MockTransport::new();
            entry(&mut mock);
            looks_for_wlan(&mut mock, layout, is_on)?;
            reads_and_ends(&mut mock, &pages);
            let mut radio = Radio::new(mock);
            let report = radio
                .backup_mcp_until_exit(interface, || false, |_| async {})
                .await;
            assert!(report.has_complete_configuration(), "{:?}", report.outcome);
            assert_data(&report, &pages);
            radio.into_transport().assert_complete();
        }
    }
    Ok(())
}

/// WLAN stays the reason, whether programming mode then ends at another port or
/// not at all.
#[tokio::test(start_paused = true)]
async fn an_exit_that_fails_does_not_hide_that_wlan_is_on() -> TestResult {
    let mut mock = MockTransport::new();
    entry(&mut mock);
    looks_for_wlan(&mut mock, 0, true)?;
    for _ in 0..3 {
        mock.expect_hang(b"E");
        mock.expect(&[ACK], &[NAK]);
    }
    let mut radio = Radio::new(mock);
    let mut report = radio
        .backup_mcp_until_exit(Some(Interface::PanelUsb), || false, |_| async {})
        .await;
    for exit in [SessionExit::NotAcknowledged, SessionExit::Acknowledged] {
        assert_eq!(report.exit, exit);
        assert!(
            matches!(report.outcome, McpBackupOutcome::WlanOn(Profile::Pm1)),
            "{:?}",
            report.outcome
        );
        report.mark_ended_elsewhere();
    }
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn a_backup_fails_when_the_radio_does_not_say_whether_wlan_is_on() -> TestResult {
    let page = *expected_pages()?.first().ok_or("first page missing")?;
    let mut mock = MockTransport::new();
    entry(&mut mock);
    for _ in 0..2 {
        mock.expect(&Header::read_request(page), &[NAK]);
        mock.expect(&[ACK], &[NAK]);
    }
    mock.expect(b"E", &[ACK]);
    let mut radio = Radio::new(mock);
    let report = radio
        .backup_mcp_until_exit(Some(Interface::PanelUsb), || false, |_| async {})
        .await;
    assert!(
        matches!(
            report.outcome,
            McpBackupOutcome::Failed {
                stage: McpBackupStage::Wlan,
                error: Error::Mcp(McpError::Refused { .. })
            }
        ),
        "{:?}",
        report.outcome
    );
    assert_eq!(report.exit, SessionExit::Acknowledged);
    radio.into_transport().assert_complete();
    Ok(())
}

#[tokio::test]
async fn cancellation_at_a_page_boundary_preserves_progress_and_exits() -> TestResult {
    let pages = expected_pages()?.into_iter().take(2).collect::<Vec<_>>();
    let mut radio = Radio::new(DepartingEndpoint::new(script(&pages)));
    let completed = Cell::new(0);
    let report = radio
        .backup_mcp_until_exit(
            MAIN_UNIT,
            || completed.get() >= 2,
            |value| {
                completed.set(value.done);
                ready(())
            },
        )
        .await;
    assert!(matches!(report.outcome, McpBackupOutcome::Cancelled));
    assert!(!report.has_complete_configuration());
    assert_eq!(report.exit, SessionExit::Acknowledged);
    assert_data(&report, &pages);
    assert_protocol_is_blocked(&mut radio).await;
    assert_detached(&radio.into_transport(), 2);
    Ok(())
}

#[tokio::test]
async fn cancellation_before_identity_or_entry_never_enters_programming() -> TestResult {
    for after_identity in [false, true] {
        let mut mock = MockTransport::new();
        if after_identity {
            identity(&mut mock);
            receives(&mut mock);
        }
        let mut radio = Radio::new(mock);
        let mut checks = 0;
        let mut progress = Vec::new();
        let report = radio
            .backup_mcp_until_exit(
                MAIN_UNIT,
                || {
                    checks += 1;
                    !after_identity || checks >= 2
                },
                |value| {
                    progress.push(value);
                    ready(())
                },
            )
            .await;
        assert!(matches!(report.outcome, McpBackupOutcome::Cancelled));
        assert_eq!(report.exit, SessionExit::NotEntered);
        assert_eq!(report.identity.is_some(), after_identity);
        assert!(report.entry_reply.is_none());
        assert_eq!(report.segments, []);
        assert_eq!(progress, []);
        let transport = radio.into_transport();
        assert_eq!(transport.writes().len(), if after_identity { 5 } else { 0 });
        transport.assert_complete();
    }
    Ok(())
}

/// Twice the radio refuses the sixth page, or it falls silent there.
#[tokio::test(start_paused = true)]
async fn a_page_that_fails_keeps_those_before_it() -> TestResult {
    let pages = expected_pages()?.into_iter().take(6).collect::<Vec<_>>();
    let failed_page = *pages.last().ok_or("failed page missing")?;
    let completed = pages.iter().copied().take(5).collect::<Vec<_>>();
    for silent in [false, true] {
        let mut mock = MockTransport::new();
        entry(&mut mock);
        for page in &completed {
            read(&mut mock, *page, 0x42);
        }
        let request = Header::read_request(failed_page);
        if silent {
            // It gets lone ACKs for a while, and the exit then.
            mock.expect_hang(&request);
            mock.expect_hang(b"E");
            mock.expect_any_write();
            mock.pend_when_empty();
        } else {
            for _ in 0..2 {
                mock.expect(&request, &[NAK]);
                mock.expect(&[ACK], &[NAK]);
            }
            mock.expect(b"E", &[ACK]);
        }
        let mut radio = Radio::new(DepartingEndpoint::new(mock));
        let mut progress = Vec::new();
        let report = radio
            .backup_mcp_until_exit(
                MAIN_UNIT,
                || false,
                |value| {
                    progress.push(value);
                    ready(())
                },
            )
            .await;
        let McpBackupOutcome::Failed {
            stage: McpBackupStage::Read { page },
            error,
        } = &report.outcome
        else {
            return Err(format!("the page failed: {:?}", report.outcome).into());
        };
        assert_eq!(*page, failed_page);
        let expected = if silent {
            assert!(matches!(error, Error::Timeout { .. }), "{error:?}");
            SessionExit::RecoveryRequired
        } else {
            let refused = matches!(error, Error::Mcp(McpError::Refused { .. }));
            assert!(refused, "{error:?}");
            SessionExit::Acknowledged
        };
        assert_eq!(report.exit, expected);
        assert!(!report.has_complete_configuration());
        assert_data(&report, &completed);
        assert_eq!(progress.len(), 5);
        assert_protocol_is_blocked(&mut radio).await;
        radio.into_transport().mock.assert_complete();
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn rejected_entry_keeps_identity_and_sends_no_page_or_exit() -> TestResult {
    let mut mock = MockTransport::new();
    identity(&mut mock);
    receives(&mut mock);
    mock.expect(b"0M PROGRAM\r", b"N\r");
    mock.expect(b"ID\r", b"ID TM-D750\r");
    mock.pend_when_empty();
    let mut radio = Radio::new(DepartingEndpoint::new(mock));
    let report = radio
        .backup_mcp_until_exit(MAIN_UNIT, || false, |_| async {})
        .await;
    assert!(matches!(
        report.outcome,
        McpBackupOutcome::Failed {
            stage: McpBackupStage::Entry,
            ..
        }
    ));
    assert!(report.identity.is_some());
    assert!(report.entry_reply.is_none());
    assert_eq!(report.segments, []);
    assert_eq!(
        report.exit,
        SessionExit::NotEntered,
        "it goes on taking commands"
    );
    let transport = radio.into_transport();
    assert_eq!(transport.mock.writes().len(), 7);
    transport.mock.assert_complete();
    Ok(())
}

/// Nothing shows whether the request for programming mode has arrived.
#[tokio::test(start_paused = true)]
async fn a_radio_that_may_have_entered_has_to_be_turned_off() -> TestResult {
    let mut mock = MockTransport::new();
    identity(&mut mock);
    receives(&mut mock);
    mock.expect_eof(b"0M PROGRAM\r");
    let mut radio = Radio::new(DepartingEndpoint::new(mock));
    let report = radio
        .backup_mcp_until_exit(MAIN_UNIT, || false, |_| async {})
        .await;
    assert!(
        matches!(
            report.outcome,
            McpBackupOutcome::Failed {
                stage: McpBackupStage::Entry,
                error: Error::Transport(_),
            }
        ),
        "{report:?}"
    );
    assert_eq!(report.exit, SessionExit::RecoveryRequired);
    radio.into_transport().mock.assert_complete();
    Ok(())
}

/// The radio goes on waiting for a request, however often the end is sent.
#[tokio::test(start_paused = true)]
async fn failed_exit_overrides_cancellation_but_keeps_page_evidence() -> TestResult {
    let page = *expected_pages()?.first().ok_or("first page missing")?;
    let mut mock = MockTransport::new();
    entry(&mut mock);
    read(&mut mock, page, 0x42);
    for _ in 0..3 {
        mock.expect_hang(b"E");
        mock.expect(&[ACK], &[NAK]);
    }
    let mut radio = Radio::new(DepartingEndpoint::new(mock));
    let completed = Cell::new(false);
    let report = radio
        .backup_mcp_until_exit(
            MAIN_UNIT,
            || completed.get(),
            |_| {
                completed.set(true);
                ready(())
            },
        )
        .await;
    assert!(matches!(
        report.outcome,
        McpBackupOutcome::Failed {
            stage: McpBackupStage::Exit { was_stopped: true },
            ..
        }
    ));
    assert_eq!(report.exit, SessionExit::NotAcknowledged);
    assert!(!report.has_complete_configuration());
    assert_data(&report, &[page]);
    radio.into_transport().mock.assert_complete();
    Ok(())
}

/// The cable is pulled after the last page, before it, or when the caller has
/// stopped the backup there. Then the radio confirms the end at its other port.
#[tokio::test]
async fn a_backup_that_ended_elsewhere_is_complete_if_no_page_is_missing() -> TestResult {
    let pages = expected_pages()?;
    let last = *pages.last().ok_or("last page missing")?;
    for (missing, stage) in [
        (0, McpBackupStage::Exit { was_stopped: false }),
        (1, McpBackupStage::Read { page: last }),
        (1, McpBackupStage::Exit { was_stopped: true }),
    ] {
        let is_stopped = stage == McpBackupStage::Exit { was_stopped: true };
        let before = pages.len() - missing;
        let mut mock = MockTransport::new();
        entry(&mut mock);
        for page in pages.iter().take(before) {
            read(&mut mock, *page, 0x42);
        }
        // Whatever is written now fails, because the script is over.
        let mut radio = Radio::new(DepartingEndpoint::new(mock));
        let done = Cell::new(0);
        let mut report = radio
            .backup_mcp_until_exit(
                MAIN_UNIT,
                || is_stopped && done.get() == before,
                |progress| {
                    done.set(progress.done);
                    ready(())
                },
            )
            .await;
        assert!(radio.has_lost_a_session(), "{stage:?}");
        let McpBackupOutcome::Failed { stage: failed, .. } = report.outcome else {
            return Err(format!("{stage:?}: {:?}", report.outcome).into());
        };
        assert_eq!(failed, stage);
        assert!(!report.has_complete_configuration(), "{stage:?}");

        report.mark_ended_elsewhere();
        assert_eq!(report.exit, SessionExit::Acknowledged);
        let is_complete = report.has_complete_configuration();
        assert_eq!(is_complete, missing == 0, "{stage:?}");
        let is_right = match stage {
            McpBackupStage::Exit { was_stopped: true } => {
                matches!(report.outcome, McpBackupOutcome::Cancelled)
            }
            McpBackupStage::Exit { was_stopped: false } => {
                matches!(report.outcome, McpBackupOutcome::AwaitingCatVerification)
            }
            _ => matches!(report.outcome, McpBackupOutcome::Failed { .. }),
        };
        assert!(is_right, "{stage:?}: {:?}", report.outcome);
        radio.into_transport().mock.assert_complete();
    }
    Ok(())
}

#[tokio::test]
async fn dropping_a_mid_page_backup_blocks_all_subsequent_protocol_traffic() -> TestResult {
    let page = *expected_pages()?.first().ok_or("first page missing")?;
    let mut mock = MockTransport::new();
    entry(&mut mock);
    mock.expect_hang(&Header::read_request(page));
    let mut radio = Radio::new(DepartingEndpoint::new(mock));
    let result = tokio::time::timeout(
        Duration::from_millis(5),
        radio.backup_mcp_until_exit(MAIN_UNIT, || false, |_| async {}),
    )
    .await;
    assert!(
        result.is_err(),
        "the caller must drop an in-flight page, not receive a normal report"
    );
    assert_protocol_is_blocked(&mut radio).await;
    let transport = radio.into_transport();
    assert_eq!(transport.mock.writes().len(), 7);
    assert_eq!(
        transport.mock.writes().last().map(Vec::as_slice),
        Some(Header::read_request(page).as_slice())
    );
    transport.mock.assert_complete();
    Ok(())
}

#[tokio::test]
async fn completeness_checks_all_page_and_lifecycle_evidence() -> TestResult {
    let pages = expected_pages()?;
    let mut radio = Radio::new(DepartingEndpoint::new(script(&pages)));
    let mut report = radio
        .backup_mcp_until_exit(MAIN_UNIT, || false, |_| async {})
        .await;
    assert!(report.has_complete_configuration());
    let identity = report.identity.take();
    assert!(!report.has_complete_configuration());
    report.identity = identity;
    report.entry_reply = Some(b"unexpected".to_vec());
    assert!(!report.has_complete_configuration());
    report.entry_reply = Some(b"0M".to_vec());
    report.exit = SessionExit::NotAcknowledged;
    assert!(!report.has_complete_configuration());
    report.exit = SessionExit::Acknowledged;
    report.outcome = McpBackupOutcome::Cancelled;
    assert!(!report.has_complete_configuration());
    report.outcome = McpBackupOutcome::AwaitingCatVerification;
    let segment = report.segments.pop().ok_or("last segment missing")?;
    assert!(!report.has_complete_configuration());
    report.segments.push(segment.clone());
    report.segments.push(segment);
    assert!(!report.has_complete_configuration());
    let _extra = report.segments.pop();
    report.segments.reverse();
    assert!(!report.has_complete_configuration());
    report.segments.reverse();
    let first = report.segments.first_mut().ok_or("first segment missing")?;
    let byte = first.data.pop().ok_or("first payload empty")?;
    assert!(!report.has_complete_configuration());
    report
        .segments
        .first_mut()
        .ok_or("first segment missing")?
        .data
        .push(byte);
    assert!(report.has_complete_configuration());
    assert_detached(&radio.into_transport(), pages.len());
    Ok(())
}
