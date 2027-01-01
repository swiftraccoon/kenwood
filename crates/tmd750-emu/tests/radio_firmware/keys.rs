//! The keys of the operation panel: each one does in the firmware what its name
//! says. The library reads what has changed, and the display names the list
//! that a key has opened.

use std::time::Duration;

use kenwood_tmd750::types::{Band, BandControl, OperatingMode, PowerLevel, ToneMode};
use tmd750_emu::radio::{Key, Port};
use tokio::time::sleep;

use super::card::press;
use super::support::{Findings, TestResult, connect, switch_on};

/// `[BAND SEL A]` and `[BAND SEL B]` select a band for operating and for
/// transmitting. `[PF2]` is CTRL in a new radio, which leaves the transmitting
/// band as it is.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_band_key_selects_its_band() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();
    for (key, control, ptt) in [
        (Key::SelectB, Band::B, Band::B),
        (Key::SelectA, Band::A, Band::A),
        (Key::Pf2, Band::B, Band::A),
        (Key::Pf2, Band::A, Band::A),
    ] {
        press(&emulated, key).await?;
        let roles = radio.get_band_control().await;
        findings.equal(format!("{key:?}"), roles, &BandControl { control, ptt });
    }
    findings.conclude()
}

/// `[TONE]`, `[LOW]`, and `[MODE]`, which is `[F]` and then `[KEY]`.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_key_goes_on_to_the_next_value() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();
    for expected in [
        ToneMode::Tone,
        ToneMode::Ctcss,
        ToneMode::Dcs,
        ToneMode::CrossTone,
        ToneMode::Off,
    ] {
        press(&emulated, Key::Tone).await?;
        let record = radio.get_channel_record(Band::A).await;
        let tone = record.map(|record| record.tone_mode);
        findings.equal("[TONE]", tone, &expected);
    }
    for expected in [PowerLevel::Medium, PowerLevel::Low, PowerLevel::High] {
        press(&emulated, Key::LowPower).await?;
        let power = radio.get_power_level(Band::A).await;
        findings.equal("[LOW]", power, &expected);
    }
    for expected in [OperatingMode::Dv, OperatingMode::Am, OperatingMode::Fm] {
        press(&emulated, Key::Function).await?;
        press(&emulated, Key::Names).await?;
        let mode = radio.get_operating_mode(Band::A).await;
        findings.equal("[MODE]", mode, &expected);
    }
    findings.conclude()
}

/// `[KEY]` gives the key of `[TONE]` another function with each press. After
/// the third one that is a function for GPS: it opens the stored positions.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_key_opens_the_list_of_its_function() -> TestResult {
    let emulated = switch_on()?;
    let _radio = connect(&emulated, Port::PanelUsb).await?;
    for _ in 0..3 {
        press(&emulated, Key::Names).await?;
    }
    let _before = emulated.take_display_texts()?;
    press(&emulated, Key::Tone).await?;
    sleep(Duration::from_secs(1)).await;
    let shown = emulated.take_display_texts()?;
    let is_open = shown.iter().any(|text| text == "Position Memory List");
    assert!(is_open, "{shown:?}");
    Ok(())
}
