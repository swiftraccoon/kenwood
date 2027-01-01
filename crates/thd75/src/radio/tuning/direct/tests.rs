//! Checks the commands of a direct tune and of the way back.

use super::*;
use crate::types::PcOutputInterface;
use kenwood_transport::{MockTransport, TransportError};
use std::time::Duration;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const START: Frequency = Frequency::new(145_240_000);
const TARGET: Frequency = Frequency::new(145_245_000);
const FO_START: &[u8] =
    b"FO 1,0145240000,0003000000,0,0,0,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00\r";
const FO_TARGET: &[u8] =
    b"FO 1,0145245000,0003000000,0,0,0,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00\r";
const FQ_TARGET: &[u8] = b"FQ 1,0145245000\r";
const FQ_START: &[u8] = b"FQ 1,0145240000\r";
const AE: &[u8] = b"AE SYN00001,K01\r";

struct Script(MockTransport, PcOutputInterface);

impl Transport for Script {
    fn uses_usb_serial(&self) -> bool {
        self.1 == PcOutputInterface::Usb
    }

    fn uses_bluetooth(&self) -> bool {
        self.1 == PcOutputInterface::Bluetooth
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        self.0.write(data).await
    }

    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        self.0.read(buf).await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.0.close().await
    }

    async fn reopen(&mut self) -> Result<(), TransportError> {
        self.0.reopen().await
    }
}

fn settings(mock: &mut MockTransport, identity: &[u8]) {
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03.AZM\r");
    mock.expect(b"AE\r", identity);
    mock.expect(b"TN\r", b"TN 0,0\r");
    mock.expect(b"PT\r", b"PT 0\r");
    mock.expect(b"AI\r", b"AI 0\r");
    mock.expect(b"IO\r", b"IO 0\r");
}

fn selected(mock: &mut MockTransport, identity: &[u8]) {
    settings(mock, identity);
    mock.expect(b"DL\r", b"DL 1\r");
    selected_b(mock);
}

fn selected_b(mock: &mut MockTransport) {
    mock.expect(b"BC\r", b"BC 1\r");
    mock.expect(b"VM 0\r", b"VM 0,3\r");
}

fn vfo(mock: &mut MockTransport, short: &[u8], full: &[u8]) {
    mock.expect(b"VM 1\r", b"VM 1,0\r");
    mock.expect(b"MD 1\r", b"MD 1,0\r");
    mock.expect(b"SF 1\r", b"SF 1,0\r");
    mock.expect(b"FT\r", b"FT 0\r");
    mock.expect(b"FQ 1\r", short);
    mock.expect(b"FO 1\r", full);
}

fn snapshot(mock: &mut MockTransport, short: &[u8], full: &[u8]) {
    selected(mock, AE);
    vfo(mock, short, full);
}

fn tune(mock: &mut MockTransport) {
    snapshot(mock, FQ_START, FO_START);
    mock.expect(FQ_TARGET, FQ_TARGET);
    snapshot(mock, FQ_TARGET, FO_TARGET);
}

#[tokio::test(start_paused = true)]
async fn cross_range_write_is_refused_at_planning_and_command_construction() -> TestResult {
    let mut mock = MockTransport::new();
    snapshot(&mut mock, FQ_START, FO_START);
    snapshot(&mut mock, FQ_START, FO_START);
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
    let current = radio.read_direct_vfo(Band::B).await?;
    let mut expected = current.clone();
    let uhf = Frequency::new(446_000_000);
    for target in [uhf, Frequency::new(145_241_000)] {
        expected.channel.receive_frequency = target;
        let result = radio.write_direct_vfo(&current, &expected).await;
        assert!(
            matches!(result, Err(DirectTuneError::UnsupportedTarget)),
            "{result:?}"
        );
    }
    let journal = crate::recovery::test_journal()?;
    let result = radio.direct_tune_journaled(Band::B, uhf, &journal).await;
    assert!(
        matches!(
            result,
            Err(crate::recovery::RecoveryError::DirectTune(
                DirectTuneError::UnsupportedTarget
            ))
        ),
        "{result:?}"
    );
    assert!(
        journal.summary()?.is_none(),
        "rejected request created a journal"
    );
    radio.transport.0.assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn short_write_and_restore_each_verify_both_bands_displays_and_links() -> TestResult {
    for interface in [PcOutputInterface::Usb, PcOutputInterface::Bluetooth] {
        for display in [BandMode::Single, BandMode::Dual] {
            verify_round_trip(interface, display, Band::A).await?;
            verify_round_trip(interface, display, Band::B).await?;
        }
    }
    Ok(())
}

fn band_snapshot(mock: &mut MockTransport, band: Band, display: BandMode, fq: &[u8], fo: &[u8]) {
    settings(mock, AE);
    mock.expect(b"DL\r", format!("DL {}\r", display.as_raw()).into_bytes());
    match band {
        Band::A => {
            mock.expect(b"BC\r", b"BC 0\r");
            mock.expect(b"VM 1\r", b"VM 1,0\r");
            mock.expect(b"VM 0\r", b"VM 0,0\r");
            mock.expect(b"MD 0\r", b"MD 0,1\r");
            mock.expect(b"SF 0\r", b"SF 0,0\r");
            mock.expect(b"FT\r", b"FT 0\r");
            mock.expect(b"FQ 0\r", fq);
            mock.expect(b"FO 0\r", fo);
        }
        Band::B => {
            selected_b(mock);
            vfo(mock, fq, fo);
        }
    }
}

struct Reading {
    frequency: Frequency,
    short: &'static [u8],
    full: &'static [u8],
}

async fn verify_round_trip(
    interface: PcOutputInterface,
    display: BandMode,
    band: Band,
) -> TestResult {
    let (start, target, offset, shift) = match band {
        Band::A => (
            Reading {
                frequency: Frequency::new(146_900_000),
                short: b"FQ 0,0146900000\r",
                full: b"FO 0,0146900000,0005000000,0,0,1,0,0,0,0,0,0,1,0,08,08,000,0,CQCQCQ,0,00\r",
            },
            Reading {
                frequency: Frequency::new(146_905_000),
                short: b"FQ 0,0146905000\r",
                full: b"FO 0,0146905000,0005000000,0,0,1,0,0,0,0,0,0,1,0,08,08,000,0,CQCQCQ,0,00\r",
            },
            Frequency::new(5_000_000),
            ShiftDirection::Simplex,
        ),
        Band::B => (
            Reading {
                frequency: START,
                short: FQ_START,
                full: FO_START,
            },
            Reading {
                frequency: TARGET,
                short: FQ_TARGET,
                full: FO_TARGET,
            },
            Frequency::new(3_000_000),
            ShiftDirection::Minus,
        ),
    };
    let mut mock = MockTransport::new();
    band_snapshot(&mut mock, band, display, start.short, start.full);
    mock.expect(target.short, target.short);
    band_snapshot(&mut mock, band, display, target.short, target.full);
    band_snapshot(&mut mock, band, display, target.short, target.full);
    mock.expect(start.short, start.short);
    band_snapshot(&mut mock, band, display, start.short, start.full);
    let mut radio = Radio::new(Script(mock, interface));
    let receipt = radio.direct_tune(band, target.frequency).await?;
    assert_eq!(receipt.band(), band);
    assert_eq!(receipt.original().receive_frequency, start.frequency);
    assert_eq!(receipt.original().transmit_offset_or_frequency, offset);
    assert_eq!(receipt.original().shift, shift);
    assert_eq!(receipt.original().reverse, band == Band::A);
    assert_eq!(receipt.target(), target.frequency);
    assert_eq!(radio.restore_direct_tune(&receipt).await?, start.frequency);
    radio.transport.0.assert_complete();
    Ok(())
}

struct Profile {
    band: Band,
    start: u32,
    receive: StepSize,
    transmit: StepSize,
    mode: OperatingMode,
}

impl Profile {
    fn snapshot(&self, mock: &mut MockTransport, hz: u32) {
        let (band, other) = match self.band {
            Band::A => (0, 1),
            Band::B => (1, 0),
        };
        let mode = u8::from(self.mode);
        let rx = u8::from(self.receive);
        let tx = u8::from(self.transmit);
        let shift = if self.start == 145_240_000 { 2 } else { 0 };
        settings(mock, AE);
        mock.expect(b"DL\r", b"DL 1\r");
        mock.expect(b"BC\r", format!("BC {band}\r").into_bytes());
        mock.expect(
            format!("VM {other}\r").into_bytes(),
            format!("VM {other},0\r").into_bytes(),
        );
        mock.expect(
            format!("VM {band}\r").into_bytes(),
            format!("VM {band},0\r").into_bytes(),
        );
        mock.expect(
            format!("MD {band}\r").into_bytes(),
            format!("MD {band},{mode}\r").into_bytes(),
        );
        mock.expect(
            format!("SF {band}\r").into_bytes(),
            format!("SF {band},{rx:X}\r").into_bytes(),
        );
        mock.expect(b"FT\r", b"FT 0\r");
        mock.expect(
            format!("FQ {band}\r").into_bytes(),
            format!("FQ {band},{hz:010}\r").into_bytes(),
        );
        mock.expect(format!("FO {band}\r").into_bytes(),
            format!("FO {band},{hz:010},0003000000,{rx:X},{tx:X},{mode},0,0,0,0,0,0,0,{shift},08,08,000,0,CQCQCQ,0,00\r").into_bytes());
    }

    async fn round_trip(&self) -> TestResult {
        let mut mock = MockTransport::new();
        let target = self.start + self.receive.as_hz();
        let band = u8::from(self.band);
        for (before, after) in [(self.start, target), (target, self.start)] {
            self.snapshot(&mut mock, before);
            let write = format!("FQ {band},{after:010}\r").into_bytes();
            mock.expect(write.clone(), write);
            self.snapshot(&mut mock, after);
        }
        let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
        let receipt = radio.direct_tune(self.band, Frequency::new(target)).await?;
        assert_eq!(receipt.original().transmit_step, self.transmit);
        assert_eq!(
            radio.restore_direct_tune(&receipt).await?.as_hz(),
            self.start
        );
        radio.transport.0.assert_complete();
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn additional_intervals_verify_independent_receive_and_transmit_steps() -> TestResult {
    use StepSize::{Hz5000, Hz10000, Hz12500, Hz20000, Hz25000, Hz50000};
    for mode in [OperatingMode::Fm, OperatingMode::Dv] {
        for (band, start, receive, transmit) in [
            (Band::B, 145_240_000, Hz5000, Hz5000),
            (Band::B, 145_240_000, Hz10000, Hz5000),
            (Band::A, 223_000_000, Hz20000, Hz20000),
            (Band::A, 446_000_000, Hz12500, Hz25000),
            (Band::A, 446_000_000, Hz25000, Hz25000),
            (Band::B, 446_000_000, Hz5000, Hz5000),
        ] {
            Profile {
                band,
                start,
                receive,
                transmit,
                mode,
            }
            .round_trip()
            .await?;
        }
    }
    for (start, receive, transmit) in [
        (180_750_000, Hz50000, Hz50000),
        (180_750_000, Hz25000, Hz50000),
        (145_240_000, Hz20000, Hz5000),
    ] {
        Profile {
            band: Band::B,
            start,
            receive,
            transmit,
            mode: OperatingMode::Fm,
        }
        .round_trip()
        .await?;
    }
    Ok(())
}

fn page_session(mock: &mut MockTransport, mode: u8, restore: bool) -> TestResult {
    use crate::protocol::programming::{self, ACK, WritableMcpPage};
    let page = WritableMcpPage::new(7)?;
    let mut bytes = [0x5a; programming::PAGE_SIZE];
    bytes[0x38] = 7;
    bytes[0x39] = mode;
    mock.expect(programming::ENTER_PROGRAMMING, programming::ENTER_RESPONSE);
    let read = |mock: &mut MockTransport, bytes: &[u8; programming::PAGE_SIZE]| {
        mock.expect(
            &programming::build_read_command(page.page()),
            programming::build_write_command(page, bytes),
        );
        mock.expect(&[ACK], &[ACK]);
    };
    read(mock, &bytes);
    if restore && mode == 1 {
        bytes[0x39] = 0;
        mock.expect(programming::build_write_command(page, &bytes), &[ACK]);
        read(mock, &bytes);
    }
    mock.expect(&[programming::EXIT], &[ACK]);
    mock.expect_reopen(Ok(()));
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"AE\r", AE);
    Ok(())
}

const DV_223: Profile = Profile {
    band: Band::B,
    start: 223_020_000,
    receive: StepSize::Hz20000,
    transmit: StepSize::Hz20000,
    mode: OperatingMode::Dv,
};

/// All that a jump at 223 MHz reads before its first change.
fn dv_preparation(mock: &mut MockTransport, hz: u32, saved: u8) -> TestResult {
    DV_223.snapshot(mock, hz);
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03.AZM\r");
    mock.expect(b"BL\r", b"BL 3\r");
    page_session(mock, saved, false)?;
    DV_223.snapshot(mock, hz);
    Ok(())
}

fn dv_plan(mock: &mut MockTransport, saved: u8, readback: u8) -> TestResult {
    let profile = DV_223;
    dv_preparation(mock, profile.start, saved)?;
    if saved == 0 {
        mock.expect(b"MD 1,1\r", b"MD 1,1\r");
        profile.snapshot(mock, profile.start);
    }
    mock.expect(b"FQ 1,0223040000\r", b"FQ 1,0223040000\r");
    profile.snapshot(mock, 223_040_000);
    if saved == 0 {
        page_session(mock, readback, true)?;
        if readback == 1 {
            profile.snapshot(mock, 223_040_000);
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn band_b_dv_reselects_only_for_saved_fm_and_refuses_a_stale_page() -> TestResult {
    for (saved, readback) in [(0, 1), (1, 1), (0, 4)] {
        let mut mock = MockTransport::new();
        dv_plan(&mut mock, saved, readback)?;
        let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
        let result = radio.direct_tune_223(Frequency::new(223_040_000)).await;
        if readback == 4 {
            assert!(
                matches!(result, Err(DirectTuneError::ModeMemoryRecovery { .. })),
                "{result:?}"
            );
        } else {
            assert_eq!(result?.original().mode, ChannelMode::Dv, "DV retained");
        }
        radio.transport.0.assert_complete();
        radio.transport.0.assert_reopen_script_complete();
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn if_the_radio_refuses_dv_the_frequency_stays_and_no_journal_is_left() -> TestResult {
    let target = Frequency::new(223_040_000);
    for refusal in [b"N\r", b"?\r"] {
        let mut mock = MockTransport::new();
        for _attempt in 0..2 {
            dv_preparation(&mut mock, DV_223.start, 0)?;
            mock.expect(b"MD 1,1\r", refusal);
        }
        let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
        let result = radio.direct_tune_223(target).await;
        assert!(
            matches!(result, Err(DirectTuneError::DvRefused { .. })),
            "{result:?}"
        );
        let journal = crate::recovery::test_journal()?;
        let result = radio.direct_tune_223_journaled(target, &journal).await;
        assert!(
            matches!(
                result,
                Err(crate::recovery::RecoveryError::DirectTune(
                    DirectTuneError::DvRefused { .. }
                ))
            ),
            "{result:?}"
        );
        assert_eq!(journal.inspect()?, None, "nothing was changed");
        assert!(!radio.cat_recovery_required(), "a refusal is an answer");
        radio.transport.0.assert_complete();
        radio.transport.0.assert_reopen_script_complete();
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn if_the_radio_refuses_dv_the_way_back_can_be_tried_again() -> TestResult {
    use crate::recovery::{RecoveryError, RecoveryKind, RecoveryOutcome, test_journal};
    let journal = test_journal()?;
    let mut mock = MockTransport::new();
    dv_plan(&mut mock, 0, 1)?;
    dv_preparation(&mut mock, 223_040_000, 0)?;
    mock.expect(b"MD 1,1\r", b"N\r");
    dv_preparation(&mut mock, 223_040_000, 0)?;
    mock.expect(b"MD 1,1\r", b"MD 1,1\r");
    DV_223.snapshot(&mut mock, 223_040_000);
    mock.expect(b"FQ 1,0223020000\r", b"FQ 1,0223020000\r");
    DV_223.snapshot(&mut mock, DV_223.start);
    page_session(&mut mock, 1, true)?;
    DV_223.snapshot(&mut mock, DV_223.start);

    let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
    let _receipt = radio
        .direct_tune_223_journaled(Frequency::new(223_040_000), &journal)
        .await?;
    let refused = journal.recover(&mut radio).await;
    assert!(
        matches!(
            refused,
            Err(RecoveryError::DirectTune(DirectTuneError::DvRefused { .. }))
        ),
        "{refused:?}"
    );
    assert_eq!(
        journal.inspect()?,
        Some(RecoveryKind::DirectTune),
        "the old frequency is not back"
    );
    assert_eq!(
        journal.recover(&mut radio).await?,
        RecoveryOutcome::Restored,
        "the second attempt"
    );
    assert_eq!(journal.inspect()?, None, "the old frequency is back");
    radio.transport.0.assert_complete();
    radio.transport.0.assert_reopen_script_complete();
    Ok(())
}

#[tokio::test]
async fn dv_223_requires_its_own_grid_and_usb_before_io() {
    let mut radio = Radio::new(Script(MockTransport::new(), PcOutputInterface::Bluetooth));
    for target in [222_980_000, 223_010_000, 223_080_000] {
        let result = radio.direct_tune_223(Frequency::new(target)).await;
        assert!(
            matches!(result, Err(DirectTuneError::UnsupportedTarget)),
            "{result:?}"
        );
    }
    let result = radio.direct_tune_223(Frequency::new(223_000_000)).await;
    assert!(
        matches!(result, Err(DirectTuneError::ProgrammingConnectionRequired)),
        "{result:?}"
    );
    radio.transport.0.assert_complete();
}

#[tokio::test(start_paused = true)]
async fn valid_frequency_on_another_interval_or_another_grid_cannot_be_written() {
    let profile = Profile {
        band: Band::A,
        start: 446_000_000,
        receive: StepSize::Hz25000,
        transmit: StepSize::Hz25000,
        mode: OperatingMode::Fm,
    };
    for target in [223_000_000, 446_012_500] {
        let mut mock = MockTransport::new();
        profile.snapshot(&mut mock, profile.start);
        let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
        let result = radio
            .direct_tune(profile.band, Frequency::new(target))
            .await;
        assert!(
            matches!(result, Err(DirectTuneError::UnsupportedTarget)),
            "{result:?}"
        );
        radio.transport.0.assert_complete();
    }
}

#[tokio::test(start_paused = true)]
async fn same_frequency_checks_settings_without_writing() -> TestResult {
    let mut mock = MockTransport::new();
    snapshot(&mut mock, FQ_START, FO_START);
    snapshot(&mut mock, FQ_START, FO_START);
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
    let receipt = radio.direct_tune(Band::B, START).await?;
    assert_eq!(radio.restore_direct_tune(&receipt).await?, START);
    radio.transport.0.assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn band_grid_and_interface_checks_precede_any_cat_traffic() {
    let mut radio = Radio::new(MockTransport::new());
    for (band, hz) in [
        (Band::A, 145_245_000),
        (Band::A, 146_595_000),
        (Band::A, 146_902_500),
        (Band::A, 147_000_000),
        (Band::A, 446_005_000),
        (Band::A, 223_920_000),
        (Band::B, 223_020_000),
        (Band::B, 216_000_000),
        (Band::B, 447_000_000),
        (Band::B, 145_095_000),
        (Band::B, 145_240_001),
        (Band::B, 145_500_000),
    ] {
        let result = radio.direct_tune(band, Frequency::new(hz)).await;
        assert!(
            matches!(result, Err(DirectTuneError::UnsupportedTarget)),
            "{result:?}"
        );
    }
    for (band, hz) in [
        (Band::A, 146_600_000),
        (Band::A, 146_995_000),
        (Band::B, 145_100_000),
        (Band::B, 145_495_000),
        (Band::A, 222_000_000),
        (Band::A, 223_900_000),
        (Band::A, 446_012_500),
        (Band::B, 446_005_000),
        (Band::B, 180_750_000),
    ] {
        let result = radio.direct_tune(band, Frequency::new(hz)).await;
        assert!(
            matches!(result, Err(DirectTuneError::UnsupportedTransport)),
            "{result:?}"
        );
    }
    assert!(
        radio.transport.writes().is_empty(),
        "unexpected CAT traffic"
    );
    radio.transport.assert_complete();
}

#[tokio::test(start_paused = true)]
async fn wrong_firmware_active_tnc_inactive_or_memory_band_refuse_before_write() {
    let mut mock = MockTransport::new();
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03\r");
    mock.expect(b"ID\r", b"ID TH-D75\r");
    mock.expect(b"FV\r", b"FV 1.03.AZM\r");
    mock.expect(b"AE\r", AE);
    mock.expect(b"TN\r", b"TN 1,0\r");
    settings(&mut mock, AE);
    mock.expect(b"DL\r", b"DL 1\r");
    mock.expect(b"BC\r", b"BC 0\r");
    selected(&mut mock, AE);
    mock.expect(b"VM 1\r", b"VM 1,1\r");
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
    let result = radio.direct_tune(Band::B, TARGET).await;
    assert!(
        matches!(result, Err(DirectTuneError::UnsupportedRadio)),
        "{result:?}"
    );
    let result = radio.direct_tune(Band::B, TARGET).await;
    assert!(
        matches!(result, Err(DirectTuneError::IncompatibleSettings)),
        "{result:?}"
    );
    let result = radio.direct_tune(Band::B, TARGET).await;
    assert!(
        matches!(result, Err(DirectTuneError::InactiveBand)),
        "{result:?}"
    );
    let result = radio.direct_tune(Band::B, TARGET).await;
    assert!(
        matches!(result, Err(DirectTuneError::IncompatibleVfo)),
        "{result:?}"
    );
    radio.transport.0.assert_complete();
}

#[tokio::test(start_paused = true)]
async fn inconsistent_preflight_or_unexpected_shift_prevents_write() {
    let mut mock = MockTransport::new();
    snapshot(&mut mock, FQ_TARGET, FO_START);
    snapshot(
        &mut mock,
        FQ_START,
        b"FO 1,0145240000,0003000000,0,0,0,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00\r",
    );
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
    let result = radio.direct_tune(Band::B, TARGET).await;
    assert!(
        matches!(
            result,
            Err(DirectTuneError::InconsistentFrequency {
                short: TARGET,
                full: START
            })
        ),
        "{result:?}"
    );
    let result = radio.direct_tune(Band::B, TARGET).await;
    assert!(
        matches!(result, Err(DirectTuneError::IncompatibleVfo)),
        "{result:?}"
    );
    radio.transport.0.assert_complete();
}

#[tokio::test(start_paused = true)]
async fn live_frequency_interval_grid_and_step_must_match_before_writing() {
    let mut mock = MockTransport::new();
    snapshot(
        &mut mock,
        b"FQ 1,0145500000\r",
        b"FO 1,0145500000,0003000000,0,0,0,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00\r",
    );
    snapshot(
        &mut mock,
        b"FQ 1,0145242500\r",
        b"FO 1,0145242500,0003000000,0,0,0,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00\r",
    );
    snapshot(
        &mut mock,
        FQ_START,
        b"FO 1,0145240000,0003000000,0,5,0,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00\r",
    );
    selected(&mut mock, AE);
    mock.expect(b"VM 1\r", b"VM 1,0\r");
    mock.expect(b"MD 1\r", b"MD 1,0\r");
    mock.expect(b"SF 1\r", b"SF 1,1\r");
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Bluetooth));
    for field in ["interval", "grid", "transmit step", "step size"] {
        let result = radio.direct_tune(Band::B, TARGET).await;
        assert!(
            matches!(result, Err(DirectTuneError::IncompatibleVfo)),
            "{field} drift: {result:?}"
        );
    }
    radio.transport.0.assert_complete();
}

#[tokio::test(start_paused = true)]
async fn a_two_meter_profile_requires_dv_simplex_and_reverse_even_at_the_target() {
    let mut mock = MockTransport::new();
    for record in [
        b"FO 0,0146900000,0005000000,0,0,1,0,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00\r",
        b"FO 0,0146900000,0005000000,0,0,1,0,0,0,0,0,0,1,2,08,08,000,0,CQCQCQ,0,00\r",
        b"FO 0,0146900000,0005000000,0,0,0,0,0,0,0,0,0,1,0,08,08,000,0,CQCQCQ,0,00\r",
    ] {
        band_snapshot(
            &mut mock,
            Band::A,
            BandMode::Dual,
            b"FQ 0,0146900000\r",
            record,
        );
    }
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
    for field in ["reverse", "shift", "mode"] {
        let result = radio
            .direct_tune(Band::A, Frequency::new(146_900_000))
            .await;
        assert!(
            matches!(result, Err(DirectTuneError::IncompatibleVfo)),
            "{field} drift: {result:?}"
        );
    }
    radio.transport.0.assert_complete();
}

#[tokio::test(start_paused = true)]
async fn display_drift_blocks_restoration_and_fails_verification() -> TestResult {
    let mut mock = MockTransport::new();
    tune(&mut mock);
    band_snapshot(&mut mock, Band::B, BandMode::Dual, FQ_TARGET, FO_TARGET);
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Bluetooth));
    let receipt = radio.direct_tune(Band::B, TARGET).await?;
    let result = radio.restore_direct_tune(&receipt).await;
    assert!(
        matches!(result, Err(DirectTuneError::StaleReceipt)),
        "{result:?}"
    );
    radio.transport.0.assert_complete();

    let mut mock = MockTransport::new();
    snapshot(&mut mock, FQ_START, FO_START);
    mock.expect(FQ_TARGET, FQ_TARGET);
    band_snapshot(&mut mock, Band::B, BandMode::Dual, FQ_TARGET, FO_TARGET);
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Bluetooth));
    let result = radio.direct_tune(Band::B, TARGET).await;
    assert!(
        matches!(result, Err(DirectTuneError::VerificationFailed { .. })),
        "{result:?}"
    );
    radio.transport.0.assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn exact_echo_cannot_hide_an_unmoved_vfo_or_changed_opaque_bits() {
    for (short, full) in [
        (FQ_START, FO_START),
        (
            FQ_TARGET,
            b"FO 1,0145245000,0003000000,0,0,0,0,0,0,0,0,0,0,2,08,08,000,8,CQCQCQ,0,00\r",
        ),
    ] {
        let mut mock = MockTransport::new();
        snapshot(&mut mock, FQ_START, FO_START);
        mock.expect(FQ_TARGET, FQ_TARGET);
        snapshot(&mut mock, short, full);
        let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
        let result = radio.direct_tune(Band::B, TARGET).await;
        assert!(
            matches!(
                result,
                Err(DirectTuneError::VerificationFailed {
                    requested: TARGET,
                    ..
                })
            ),
            "{result:?}"
        );
        radio.transport.0.assert_complete();
    }
}

#[tokio::test(start_paused = true)]
async fn restoration_rejects_another_radio_or_changed_offset() -> TestResult {
    let mut mock = MockTransport::new();
    tune(&mut mock);
    snapshot(
        &mut mock,
        FQ_TARGET,
        b"FO 1,0145245000,0000600000,0,0,0,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00\r",
    );
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
    let receipt = radio.direct_tune(Band::B, TARGET).await?;
    let result = radio.restore_direct_tune(&receipt).await;
    assert!(
        matches!(result, Err(DirectTuneError::StaleReceipt)),
        "{result:?}"
    );
    radio.transport.0.assert_complete();

    let mut mock = MockTransport::new();
    selected(&mut mock, b"AE SYN00002,K01\r");
    vfo(&mut mock, FQ_TARGET, FO_TARGET);
    let mut other = Radio::new(Script(mock, PcOutputInterface::Usb));
    let result = other.restore_direct_tune(&receipt).await;
    assert!(
        matches!(result, Err(DirectTuneError::StaleReceipt)),
        "{result:?}"
    );
    other.transport.0.assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn wrong_band_and_frequency_echoes_cannot_complete_the_write() {
    let mut mock = MockTransport::new();
    snapshot(&mut mock, FQ_START, FO_START);
    mock.expect(FQ_TARGET, b"FQ 0,0145245000\rFQ 1,0145240000\r");
    mock.pend_when_empty();
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
    radio.set_timeout(Duration::from_millis(40));
    let result = radio.direct_tune(Band::B, TARGET).await;
    assert!(
        matches!(
            result,
            Err(DirectTuneError::Cat {
                source: Error::Timeout(_)
            })
        ),
        "{result:?}"
    );
    assert!(
        radio.cat_recovery_required(),
        "unconfirmed write must block CAT"
    );
    radio.transport.0.assert_complete();
}

#[tokio::test(start_paused = true)]
async fn rejection_ends_the_operation_without_a_retry_or_step_walk() {
    let mut mock = MockTransport::new();
    snapshot(&mut mock, FQ_START, FO_START);
    mock.expect(FQ_TARGET, b"N\r");
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
    let result = radio.direct_tune(Band::B, TARGET).await;
    assert!(
        matches!(&result, Err(DirectTuneError::Cat {
            source: Error::NotAvailableInCurrentMode { mnemonic },
        }) if mnemonic == "FQ"),
        "{result:?}"
    );
    assert!(!radio.cat_recovery_required(), "N terminates the exchange");
    radio.transport.0.assert_complete();
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_pending_write_blocks_cat_and_sends_no_rollback() {
    let mut mock = MockTransport::new();
    snapshot(&mut mock, FQ_START, FO_START);
    mock.expect_hang(FQ_TARGET);
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
    radio.set_timeout(Duration::from_secs(5));
    let result =
        tokio::time::timeout(Duration::from_secs(2), radio.direct_tune(Band::B, TARGET)).await;
    assert!(result.is_err(), "write must be pending at cancellation");
    assert!(
        radio.cat_recovery_required(),
        "interrupted write must block CAT"
    );
    assert_eq!(
        radio.transport.0.writes().last().map(Vec::as_slice),
        Some(FQ_TARGET)
    );
    radio.transport.0.assert_complete();
}

#[tokio::test(start_paused = true)]
async fn journal_reopens_after_tuning_and_checks_every_fo_field() -> TestResult {
    use crate::recovery::{
        RecoveryError, RecoveryJournal, RecoveryKind, RecoveryOutcome, test_journal,
    };
    let file = test_journal()?;
    let mut mock = MockTransport::new();
    tune(&mut mock);
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Bluetooth));
    let _receipt = radio.direct_tune_journaled(Band::B, TARGET, &file).await?;
    let blocked = radio.direct_tune_journaled(Band::B, START, &file).await;
    assert!(
        matches!(blocked, Err(RecoveryError::Pending)),
        "{blocked:?}"
    );
    radio.transport.0.assert_complete();
    let reopened = RecoveryJournal::new(file.path());
    let summary = reopened.summary()?.ok_or("no restart record")?;
    assert_eq!(summary.kind, RecoveryKind::DirectTune);
    assert_eq!(summary.tune, Some((Band::B, START, TARGET)));
    let mut mock = MockTransport::new();
    snapshot(
        &mut mock,
        FQ_TARGET,
        b"FO 1,0145245000,0003000000,0,0,0,0,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,01\r",
    );
    snapshot(&mut mock, FQ_TARGET, FO_TARGET);
    mock.expect(FQ_START, FQ_START);
    snapshot(&mut mock, FQ_START, FO_START);
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
    let stale = reopened.recover(&mut radio).await;
    assert!(
        matches!(
            stale,
            Err(RecoveryError::DirectTune(DirectTuneError::StaleReceipt))
        ),
        "{stale:?}"
    );
    assert_eq!(
        reopened.recover(&mut radio).await?,
        RecoveryOutcome::Restored
    );
    assert_eq!(reopened.inspect()?, None);
    radio.transport.0.assert_complete();
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn journal_restores_leftover_page_seven_at_original_frequency() -> TestResult {
    use crate::recovery::{RecoveryOutcome, test_journal};
    let file = test_journal()?;
    let mut mock = MockTransport::new();
    dv_plan(&mut mock, 0, 4)?;
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
    let interrupted = radio
        .direct_tune_223_journaled(Frequency::new(223_040_000), &file)
        .await;
    assert!(interrupted.is_err(), "page mismatch accepted");
    radio.transport.0.assert_complete();
    radio.transport.0.assert_reopen_script_complete();

    let mut mock = MockTransport::new();
    dv_preparation(&mut mock, DV_223.start, 1)?;
    page_session(&mut mock, 1, true)?;
    DV_223.snapshot(&mut mock, DV_223.start);
    let mut radio = Radio::new(Script(mock, PcOutputInterface::Usb));
    assert_eq!(file.recover(&mut radio).await?, RecoveryOutcome::Restored);
    assert_eq!(file.inspect()?, None);
    radio.transport.0.assert_complete();
    radio.transport.0.assert_reopen_script_complete();
    Ok(())
}
