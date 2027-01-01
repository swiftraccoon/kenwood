//! A scan, a channel from DR mode, and D-STAR data mode. No command starts the
//! scan or stores that channel, and only the keys show data mode as it is used.

use kenwood_tmd750::error::ProtocolError;
use kenwood_tmd750::radio::readiness::ControlHost;
use kenwood_tmd750::transport::Interface;
use kenwood_tmd750::types::{MemoryChannelAddress, StepCount, StepDirection, TuningMode};
use kenwood_tmd750::{Band, Configuration, Error, Setting};

use super::person::{Guide, Person, Sitting, fill};
use super::person_parts::Part;
use super::person_steps::Step;
use super::{Failure, TestResult, tasks};

/// The channel for the repeater.
const CHANNEL: u16 = 0;

/// Make the lists, with repeaters for DR mode. In data mode the port of Menu
/// 985 takes no commands, so that is `free_port`.
fn store(memory: &mut Configuration, free_port: Interface) -> TestResult {
    fill(memory)?;
    memory.change_settings([Setting::DvInterface.to(free_port)?])?;
    Ok(())
}

/// The first change of a program ends a scan, and the radio takes the second; a
/// channel gets the repeater of DR mode; the library sees data mode go on and
/// off.
pub(crate) async fn the_modes_are_followed<H: ControlHost, P: Person>(
    sitting: &mut Sitting<'_, H>,
    guide: &mut Guide<'_, P>,
) {
    let free_port = sitting.free_port;
    let set_up = async || sitting.change(move |memory| store(memory, free_port)).await;
    if guide.prepares(set_up).await.is_none() {
        return;
    }

    let end_a_scan = async |guide: &mut Guide<'_, P>| {
        let mut radio = sitting.connect().await?;
        tasks::prepare(&mut radio).await?;
        guide.asks(&Step::StartScan).await?;
        // The library sends any other change again by itself.
        let mut step = async || {
            let count = StepCount::new(1)?;
            Ok::<_, Failure>(radio.step(Band::A, StepDirection::Up, count).await)
        };
        let first = step().await?;
        guide.holds(
            matches!(
                first,
                Err(Error::Protocol(ProtocolError::NotAvailable { .. }))
            ),
            format!("the first change: {first:?}"),
        );
        let second = step().await?;
        guide.holds(second.is_ok(), format!("the second change: {second:?}"));
        radio.close().await?;
        Ok(())
    };
    guide.part(Part::Scan, end_a_scan).await;

    let store_the_repeater = async |guide: &mut Guide<'_, P>| {
        let channel = MemoryChannelAddress::regular(CHANNEL)?;
        let mut radio = sitting.connect().await?;
        tasks::prepare(&mut radio).await?;
        radio.clear_memory_channel(channel).await?;
        let dr_mode = TuningMode::DStarRepeater;
        radio.set_tuning_mode(Band::A, dr_mode).await?;
        let in_use = radio.get_channel_record(Band::A).await?;
        guide.asks(&Step::StoreRepeater(CHANNEL)).await?;
        let stored = radio.get_memory_channel(channel).await?;
        match stored.map(|stored| stored.channel) {
            None => guide.holds(false, format!("channel {CHANNEL} is empty")),
            Some(stored) => guide.holds(
                stored == in_use,
                format!("the channel has {stored:?}, and the band {in_use:?}"),
            ),
        }
        tasks::prepare(&mut radio).await?;
        radio.close().await?;
        Ok(())
    };
    guide.part(Part::DrChannel, store_the_repeater).await;

    let switch_data_mode = async |guide: &mut Guide<'_, P>| {
        let mut radio = sitting.connect().await?;
        let dr_mode = TuningMode::DStarRepeater;
        radio.set_tuning_mode(Band::A, dr_mode).await?;
        radio.close().await?;
        for (step, expected) in [(Step::DataModeOn, "On"), (Step::DataModeOff, "Off")] {
            guide.asks(&step).await?;
            let radio = sitting.radio().await?;
            let mode = radio.read_setting(Setting::DvDataMode).await?;
            guide.holds(
                mode == expected,
                format!("data mode is {mode}, not {expected}"),
            );
        }
        Ok(())
    };
    guide.part(Part::DataMode, switch_data_mode).await;
}
