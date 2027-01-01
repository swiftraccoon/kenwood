//! VFO records and memory channels, with every field over its whole range.

use kenwood_tmd750::types::Band;
use tmd750_emu::radio::Port;

use super::support::{Findings, TestResult, connect, new_radio, read_memory, run_on, switch_on};
use crate::checks::records;

run_on!(new_radio() => records::{
    a_record_is_exact_after_every_other_range,
    program_scan_channels_are_written,
});

async fn check_vfo_records(band: Band) -> TestResult {
    let mut radio = new_radio().await?;
    let mut findings = Findings::default();
    records::a_vfo_takes_every_record(&mut radio, band, &mut findings).await?;
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn band_a_takes_every_vfo_record() -> TestResult {
    check_vfo_records(Band::A).await
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn band_b_takes_every_vfo_record() -> TestResult {
    check_vfo_records(Band::B).await
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn memory_channels_hold_every_record() -> TestResult {
    let emulated = switch_on()?;
    let mut findings = Findings::default();
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let stored = records::channels_hold_every_record(&mut radio, &mut findings).await?;
    drop(radio);
    let memory = read_memory(&emulated).await?;
    stored.compare(&memory, &mut findings)?;
    findings.conclude()
}
