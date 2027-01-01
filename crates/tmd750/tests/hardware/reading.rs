//! What can be read without a change. Nobody operates the radio meanwhile.

use std::sync::atomic::AtomicBool;

use kenwood_tmd750::memory::aprs_messages::AprsMessages;
use kenwood_tmd750::memory::aprs_stations::AprsStations;
use kenwood_tmd750::memory::callsign_list::CallsignList;
use kenwood_tmd750::memory::dr::DrSelection;
use kenwood_tmd750::memory::dtmf::DtmfMemories;
use kenwood_tmd750::memory::gateway_destination::GatewayDestinations;
use kenwood_tmd750::memory::mic_e::MicETypeCodeTables;
use kenwood_tmd750::memory::position::PositionMemory;
use kenwood_tmd750::memory::repeater_list::{RepeaterList, RepeaterListKind, RepeaterNames};
use kenwood_tmd750::memory::rx_history::RxHistory;
use kenwood_tmd750::memory::tx_history::{LinkHistory, TxHistory};
use kenwood_tmd750::memory::vfo::VfoMemory;
use kenwood_tmd750::memory::voice_message::VoiceMessages;
use kenwood_tmd750::memory::{AccessPointList, MyCallsignList, PairedDeviceList, StartupPicture};
use kenwood_tmd750::radio::probe::McpProbeOutcome;
use kenwood_tmd750::radio::readiness::{SystemControlHost, await_settled, verify_readiness};
use kenwood_tmd750::settings::Settings;
use kenwood_tmd750::transport::{DEFAULT_BAUD, RadioPort};
use kenwood_tmd750::types::{
    CatMemoryChannelRecord, DstarSlot, MemoryChannelAddress, StoredChannel,
};
use kenwood_tmd750::{Channels, Configuration, MemoryPart, Profile, Radio, Setting};
use kenwood_transport::Transport;

use crate::checks::commands::BANDS;
use crate::checks::one_call::regions_with;
use crate::checks::rounds::compare_commands;
use crate::checks::{Failure, Findings, TestResult};
use crate::support::{connected, turn};

/// What a command reads. It can be private, such as the serial number, so only
/// the command is shown.
#[derive(PartialEq, Eq)]
pub(crate) struct Reading {
    /// The command, and the band or the place that it asks for.
    pub(crate) command: String,
    value: String,
}

/// Every value that a command reads and that the radio does not change by
/// itself.
pub(crate) async fn readings<T: Transport>(radio: &mut Radio<T>) -> Result<Vec<Reading>, Failure> {
    let mut readings = Vec::new();
    macro_rules! read {
        ($($get:ident($($argument:expr)?)),+ $(,)?) => { $(
            let command = [stringify!($get).to_owned() $(, format!("{:?}", $argument))?];
            let command = command.join(" of ");
            let value = radio.$get($($argument)?).await;
            let value = value.map_err(|error| format!("{command}: {error}"))?;
            readings.push(Reading { command, value: format!("{value:?}") });
        )+ };
    }
    for band in BANDS {
        read!(
            get_operating_mode(band),
            get_frequency(band),
            get_channel_record(band),
            get_power_level(band),
            get_tuning_mode(band),
            get_attenuator(band),
            get_step_size(band),
            get_current_channel(band),
        );
    }
    for slot in 1..=6 {
        read!(get_dstar_callsign(DstarSlot::new(slot)?));
    }
    read!(
        get_dstar_slot(),
        get_dv_gateway_mode(),
        get_serial_information(),
        get_power_status(),
        get_am_high_cut(),
        get_band_display(),
        get_backlight_control(),
        get_my_position_selection(),
        get_packet_data_rate(),
        get_external_data_band(),
        get_external_data_rate(),
        get_beacon_method(),
        get_aprs_callsign(),
        get_tnc_mode(),
        get_vox(),
        get_vox_delay(),
        get_vox_gain(),
        get_gps_settings(),
        get_gps_sentences(),
        get_bluetooth(),
        get_memory_channel(MemoryChannelAddress::regular(0)?),
    );
    // As PTT band the radio names the band of its last transmission until it
    // starts again, and that can have been a beacon.
    let roles = radio.get_band_control().await?;
    readings.push(Reading {
        command: "the control band".to_owned(),
        value: roles.control.to_string(),
    });
    Ok(readings)
}

#[tokio::test]
#[ignore = "needs a connected TM-D750"]
async fn every_command_reads() -> TestResult {
    let _turn = turn().await;
    let mut findings = Findings::default();
    let mut radio = connected()?.connect().await?;
    let first = readings(&mut radio).await?;
    let second = readings(&mut radio).await?;
    for (first, second) in first.iter().zip(&second) {
        let what = format!("{} reads another value", first.command);
        findings.holds(first == second, what);
    }
    for band in BANDS {
        let _level = findings.value("the S-meter", radio.get_smeter(band).await);
        let _busy = findings.value("the busy state", radio.get_busy(band).await);
        let _level = findings.value("the squelch", radio.get_squelch(band).await);
        let _level = findings.value("the volume", radio.get_volume(band).await);
    }
    let _time = findings.value("the clock", radio.get_real_time_clock().await);
    let _card = findings.value("the memory card", radio.get_memory_card_ready().await);
    radio.close().await?;
    findings.conclude()
}

/// The library understands all that the memory holds, and the commands read the
/// same.
#[tokio::test]
#[ignore = "needs a connected TM-D750"]
async fn the_memory_is_read() -> TestResult {
    let _turn = turn().await;
    let mut findings = Findings::default();
    let mut tm_d750 = connected()?;
    let memory = tm_d750.read_memory(&regions_with(&MemoryPart::ALL)).await?;
    findings.holds(memory.parts() == MemoryPart::ALL, "a part is missing");
    everything_is_known("the radio", &memory, &mut findings)?;

    let mut radio = tm_d750.connect().await?;
    let settings = Settings::new(memory.clone())?;
    compare_commands(&mut radio, 0, &settings, &mut findings).await;
    let channels = Channels::read(&memory)?;
    for number in 0..1000 {
        let address = MemoryChannelAddress::regular(number)?;
        let entry = channels.entry(address)?;
        let lockout = entry.flag().scan_lockout();
        let stored = entry.record().map(StoredChannel::cat_record).transpose()?;
        let stored = stored.map(|record| CatMemoryChannelRecord::from_channel(record, lockout));
        let read = radio.get_memory_channel(address).await?;
        let what = format!("channel {address} is another one by command");
        findings.holds(read == stored, what);
    }
    radio.close().await?;
    findings.conclude()
}

/// Every setting in `memory` has a value that the library knows, and every list
/// in it can be read, with all its entries. `name` says whose memory it is.
pub(crate) fn everything_is_known(
    name: &str,
    memory: &Configuration,
    findings: &mut Findings,
) -> TestResult {
    let settings = Settings::new(memory.clone())?;
    for setting in Setting::ALL.iter().copied() {
        for profile in Profile::ALL {
            let is_known = settings.get_in(setting, profile).is_recognized();
            let what = format!("{name}: {setting} in {profile} has an unknown value");
            findings.holds(is_known, what);
        }
    }

    macro_rules! readable {
        ($($list:ident($($argument:expr)?)),+ $(,)?) => { $(
            let list = $list::read(memory $(, $argument)?)?;
            for entry in list.unreadable() {
                let list = stringify!($list);
                findings.holds(false, format!("{name}: {list}: {entry}"));
            }
        )+ };
    }
    readable!(
        CallsignList(),
        DtmfMemories(),
        MicETypeCodeTables(),
        RepeaterList(RepeaterListKind::Repeater),
        RepeaterList(RepeaterListKind::Hotspot),
        VoiceMessages(),
    );
    let _channels = Channels::read(memory)?;
    let _names = RepeaterNames::read(memory)?;
    for profile in Profile::ALL {
        readable!(MyCallsignList(profile));
        let _destinations = GatewayDestinations::read(memory, profile)?;
        let _vfo = VfoMemory::read(memory, profile)?;
        for band in BANDS {
            let _repeater = DrSelection::read(memory, profile, band)?;
        }
    }
    for part in memory.parts() {
        match part {
            MemoryPart::AccessPoints => {
                readable!(AccessPointList());
            }
            MemoryPart::PairedDevices => {
                let _devices = PairedDeviceList::read(memory)?;
            }
            MemoryPart::PositionMemory => {
                readable!(PositionMemory());
            }
            MemoryPart::StartupPicture(profile) => {
                let _picture = StartupPicture::read(memory, profile)?;
            }
            MemoryPart::ReceivedLists => {
                readable!(AprsMessages(), AprsStations());
                let _received = RxHistory::read(memory)?;
                let _sent = TxHistory::read(memory)?;
                let _linked = LinkHistory::read(memory)?;
            }
        }
    }
    Ok(())
}

/// The smallest programming session, without
/// [`TmD750`](kenwood_tmd750::TmD750).
#[tokio::test]
#[ignore = "needs a connected TM-D750"]
async fn the_radio_returns_after_a_probe() -> TestResult {
    let _turn = turn().await;
    let endpoint = connected()?.endpoint().clone();
    let cancelled = AtomicBool::new(false);
    let mut host = SystemControlHost::new();
    if let Some(port) = endpoint.serial() {
        let settled = await_settled(&mut host, port, &cancelled).await;
        assert!(settled.settled(), "the port comes and goes: {settled:?}");
    }

    let mut radio = Radio::new(RadioPort::connect(&endpoint, DEFAULT_BAUD).await?);
    let identity = radio.identify().await?;
    let probe = radio.probe_mcp(|| false).await;
    radio.into_transport().close().await?;
    assert!(
        matches!(probe.outcome, McpProbeOutcome::AwaitingCatVerification),
        "{:?}",
        probe.outcome
    );
    assert_eq!(probe.identity.as_ref(), Some(&identity), "the same radio");

    let returned = verify_readiness(
        &mut host,
        &endpoint,
        DEFAULT_BAUD,
        &identity,
        None,
        &cancelled,
    )
    .await;
    assert!(
        returned.succeeded() && returned.released(),
        "the radio did not return: {returned:?}"
    );
    Ok(())
}
