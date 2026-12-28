//! Calls in an order that looks random: one after the other, dropped before
//! they are done, and by two programs at once.

use std::fmt::Debug;
use std::time::Duration;

use kenwood_tmd750::Status;
use tmd750_emu::radio::Port;

use crate::checks::random::{self, Call, Dice, settled, volumes};
use crate::checks::steps::REPEATERS;
use crate::support::{Findings, TestResult, connect, run_on};
use crate::tuning::{radio_with_repeaters, with_repeaters};

run_on!(radio_with_repeaters() => random::{
    each_call_changes_what_it_says,
});

/// What two programs have to see alike, the volumes included.
fn shown(status: &Status) -> impl PartialEq + Debug + use<> {
    (settled(status), volumes(status))
}

/// The call after a dropped one gets its own answers, so that both ports show
/// the same radio.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_dropped_call_leaves_no_answer_to_the_next() -> TestResult {
    let emulated = with_repeaters(&REPEATERS).await?;
    let mut other = connect(&emulated, Port::Bluetooth).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut dice = Dice(751);
    let mut findings = Findings::default();
    for number in 1..=200 {
        let call = Call::any(&mut dice)?;
        let limit = Duration::from_micros(dice.one_of(&[0, 1_000, 3_000, 6_000, 12_000, 40_000])?);
        let outcome = tokio::time::timeout(limit, call.make(&mut radio)).await;
        let status = radio.read_status().await.map(|status| shown(&status));
        let what = format!("call {number}, {call:?}, at most {limit:?}: {outcome:?}");
        findings.equal(what, status, &shown(&other.read_status().await?));
    }
    findings.conclude()
}

/// Two programs change the radio at the same time. Each gets the answers to its
/// own commands, so that both see the same radio.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn two_programs_at_once_get_their_own_answers() -> TestResult {
    let emulated = with_repeaters(&REPEATERS).await?;
    let mut bluetooth = connect(&emulated, Port::Bluetooth).await?;
    let mut usb = connect(&emulated, Port::PanelUsb).await?;
    let mut dice = Dice(752);
    let mut findings = Findings::default();
    for number in 1..=200 {
        let (first, second) = (Call::any(&mut dice)?, Call::any(&mut dice)?);
        let outcomes = tokio::join!(first.make(&mut usb), second.make(&mut bluetooth));
        let what = format!("{number}, {first:?} and {second:?}: {outcomes:?}");
        let (one, other) = tokio::join!(usb.read_status(), bluetooth.read_status());
        let one = one.map(|status| shown(&status));
        findings.equal(what, one, &shown(&other?));
    }
    findings.conclude()
}
