//! Channels, the VFO memory, the repeater of DR mode and a copied profile. The
//! library changes them in the memory, and the firmware works with them.

use std::time::Duration;

use kenwood_tmd750::memory::dr::{DrRoute, DrSelection};
use kenwood_tmd750::memory::repeater_list::{RepeaterList, RepeaterListKind, RepeaterMode};
use kenwood_tmd750::memory::tx_history::LinkHistory;
use kenwood_tmd750::memory::vfo::{StepSegment, VfoBand, VfoMemory};
use kenwood_tmd750::memory::{CallBand, CallChannel, CallMode, MemoryGroup};
use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::settings::Settings;
use kenwood_tmd750::types::{
    Band, BandControl, CatChannelRecord, CatMemoryChannelRecord, CurrentMemorySelector,
    DstarCallsign, Frequency, MemoryChannelAddress, OperatingMode, PhysicalChannel, Profile,
    Region, SelectableMode, ShiftDirection, StepCount, StepDirection, StepSize, StoredCallsign,
    StoredChannel, TransmitSetting, TuningMode, UrCallsign, WeatherChannel,
};
use kenwood_tmd750::{Channels, Configuration, Radio, Setting};
use tmd750_emu::radio::{Connection, EmulatedRadio, Key, Port, Transmission};

use super::card::{open, press};
use super::lists::write;
use super::support::{
    Failure, Findings, TestResult, change_settings, connect, differences, find_radio, read_memory,
    switch_on, write_memory,
};
use crate::checks::commands::BANDS;
use crate::checks::lists::repeater;
use crate::checks::records::{plain, with_fields};
use crate::checks::values::values;

/// What the library makes of a record that a command takes.
fn stored(record: &CatChannelRecord) -> Result<StoredChannel, Failure> {
    let record = CatMemoryChannelRecord::from_channel(record.clone(), false);
    Ok(StoredChannel::from_cat_record(&record)?)
}

/// Read the pages with the VFO memory of PM Off in a programming session of
/// their own.
async fn read_vfo_pages(emulated: &EmulatedRadio) -> Result<Configuration, Failure> {
    let mut radio = find_radio(emulated).await?;
    let regions = VfoMemory::regions(Profile::PmOff);
    Ok(radio.read_memory(&regions).await?)
}

/// Read the VFO memory of PM Off in a programming session of its own.
async fn read_vfo(emulated: &EmulatedRadio) -> Result<VfoMemory, Failure> {
    let memory = read_vfo_pages(emulated).await?;
    Ok(VfoMemory::read(&memory, Profile::PmOff)?)
}

/// Put a band on a memory channel.
async fn recall(
    radio: &mut Radio<Connection>,
    band: Band,
    address: MemoryChannelAddress,
) -> TestResult {
    radio.recall_channel(band, address).await?;
    Ok(())
}

/// Enter a frequency by command. The radio may round it, which the library
/// reports as an error, so the record of the band says what became of it.
async fn enter(
    radio: &mut Radio<Connection>,
    band: Band,
    hz: u32,
) -> Result<CatChannelRecord, Failure> {
    let _rounded = radio.set_frequency(band, Frequency::new(hz)?).await;
    Ok(radio.get_channel_record(band).await?)
}

/// The library and the command `ME` store the same records in the same
/// channels, and clear the same channels.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_channel_is_stored_as_the_command_stores_it() -> TestResult {
    let split = with_fields(
        &plain(146_520_000)?,
        TransmitSetting::Split(Frequency::new(146_540_000)?),
        ShiftDirection::Simplex,
        true,
    )?;
    let mut digital = plain(145_670_000)?;
    digital = with_fields(&digital, digital.transmit(), ShiftDirection::Minus, true)?;
    digital.mode = OperatingMode::Dv;
    digital.ur_call = UrCallsign::new("")?;
    let mut airband = plain(118_008_330)?;
    airband.receive_step = StepSize::Hz8330;
    airband.mode = OperatingMode::Am;

    let emulated = switch_on()?;
    let memory = read_memory(&emulated).await?;
    let mut channels = Channels::read(&memory)?;
    let regular = MemoryChannelAddress::regular(5)?;
    let limit = MemoryChannelAddress::program_scan_lower(9)?;
    for address in [regular, limit] {
        channels.set(address, plain(146_000_000)?)?;
        channels.set_name(address, "Name".parse()?);
    }
    channels.set_group(regular, MemoryGroup::new(17)?)?;
    let _memory = write(&emulated, &memory, |memory| channels.store(memory)).await?;

    let mut findings = Findings::default();
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut changed = vec![regular, limit];
    for (index, record) in (1_u8..).zip([split, digital, airband]) {
        for (address, lockout) in [
            (MemoryChannelAddress::regular(u16::from(index))?, true),
            (
                MemoryChannelAddress::regular(100 * u16::from(index))?,
                false,
            ),
            (MemoryChannelAddress::program_scan_lower(index)?, false),
            (MemoryChannelAddress::program_scan_upper(index)?, false),
        ] {
            let record = CatMemoryChannelRecord::from_channel(record.clone(), lockout);
            channels.set(address, record.clone())?;
            // What the radio has stored is compared below.
            let _returned = radio.write_memory_channel(address, record).await;
            changed.push(address);
        }
    }
    for address in [regular, limit] {
        channels.clear(address);
        let _done = findings.value(address, radio.clear_memory_channel(address).await);
    }
    drop(radio);

    let found = Channels::read(&read_memory(&emulated).await?)?;
    for address in changed {
        let (found, own) = (found.entry(address)?, channels.entry(address)?);
        // The command moves the limits for Program Scan to another group.
        let has_group = matches!(address, MemoryChannelAddress::Regular(_));
        let same = found.record() == own.record()
            && found.name() == own.name()
            && found.flag().band() == own.flag().band()
            && found.flag().scan_lockout() == own.flag().scan_lockout()
            && (!has_group || found.flag().group() == own.flag().group());
        findings.holds(same, format!("{address}: {found:?} not {own:?}"));
    }
    findings.conclude()
}

/// The radio tunes to a changed APRS channel and a changed weather channel, and
/// keeps the names of both, of a CALL channel and of the weather group.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn aprs_and_weather_channels_and_other_names_are_changed() -> TestResult {
    let emulated = switch_on()?;
    let memory = read_memory(&emulated).await?;
    let mut channels = Channels::read(&memory)?;
    let (aprs, noaa) = (Frequency::new(144_800_000)?, Frequency::new(162_400_000)?);
    let weather = WeatherChannel::new(3)?;
    channels.set_aprs_channel(aprs, StepSize::Hz12500)?;
    channels.set_name(PhysicalChannel::APRS, "Zürich".parse()?);
    channels.set_weather_channel(weather, noaa, StepSize::Hz5000)?;
    channels.set_weather_channel_name(weather, "Łódź".parse()?);
    channels.set_weather_lockout(weather, true)?;
    channels.set_weather_group_name("NOAA".parse()?);
    let call = CallChannel::new(CallBand::Uhf, CallMode::Dv);
    channels.set_call_channel_name(call, "Club".parse()?);
    let mut changed = memory.clone();
    channels.store(&mut changed)?;
    recall_aprs_channel(&mut changed, Band::A)?;
    let memory = write_memory(&emulated, &memory.replacements(&changed)?).await?;
    assert_eq!(Channels::read(&memory)?, channels, "after a start");

    let mut findings = Findings::default();
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let channel = radio.get_current_channel(Band::A).await;
    findings.equal("the channel", channel, &Some(CurrentMemorySelector::Aprs));
    let record = radio.get_channel_record(Band::A).await;
    let record = record.map(|record| (record.receive_frequency, record.receive_step));
    findings.equal("the APRS channel", record, &(aprs, StepSize::Hz12500));

    let entry = channels.weather_channel(weather)?;
    let reported = CatMemoryChannelRecord::from_channel(
        entry.record().ok_or("it is stored")?.cat_record()?,
        true,
    );
    let command = radio.get_memory_channel(weather).await;
    findings.equal("the weather channel", command, &Some(reported));
    radio.recall_channel(Band::B, weather).await?;
    let tuned = radio.get_frequency(Band::B).await;
    findings.equal("the weather channel in use", tuned, &noaa);
    drop(radio);
    let vfo = read_vfo(&emulated).await?;
    findings.holds(
        vfo.memory_channel(Band::A) == Some(CurrentMemorySelector::Aprs)
            && vfo.memory_channel(Band::B) == Some(CurrentMemorySelector::Weather(weather)),
        "the channels in use",
    );
    findings.conclude()
}

/// Put a band on the APRS channel, which has the slot 1101. No command does so.
fn recall_aprs_channel(memory: &mut Configuration, band: Band) -> TestResult {
    let state = match band {
        Band::A => 0x5_0150,
        Band::B => 0x5_0160,
    };
    let state = memory.bytes_mut(Region::new(state, state + 4)?)?;
    state.copy_from_slice(&[0x4D, 0x04, 0, 1]);
    Ok(())
}

/// Switch on a radio, tune a band, and store that in the APRS channel with the
/// key `[M.IN]`, which offers the channel 000. The one before it is the APRS
/// channel.
async fn store_in_aprs_channel_with_keys(
    band: Band,
    frequency: Frequency,
) -> Result<EmulatedRadio, Failure> {
    let emulated = switch_on()?;
    change_settings(&emulated, [Setting::Pf1Key.to("M.IN")?]).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let roles = BandControl {
        control: band,
        ptt: band,
    };
    radio.set_band_control(roles).await?;
    let _tuned = radio
        .set_channel_record(band, &plain(frequency.as_hz())?)
        .await?;
    drop(radio);
    press(&emulated, Key::Ok).await?;
    emulated.turn_dial(StepDirection::Down, StepCount::ONE)?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    press(&emulated, Key::Dial).await?;
    Ok(emulated)
}

/// The library stores a frequency in the APRS channel as the radio does, and
/// both bands receive on it.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_aprs_channel_is_stored_as_with_the_keys() -> TestResult {
    let mut findings = Findings::default();
    let new = Channels::read(&read_memory(&switch_on()?).await?)?;
    for (band, hz) in [
        (Band::A, 144_800_000),
        (Band::A, 223_500_000),
        (Band::B, 446_000_000),
    ] {
        let frequency = Frequency::new(hz)?;
        let emulated = store_in_aprs_channel_with_keys(band, frequency).await?;
        let memory = read_memory(&emulated).await?;
        let mut channels = new.clone();
        channels.set_aprs_channel(frequency, StepSize::Hz5000)?;
        let stored = |channels: &Channels| -> Result<_, Failure> {
            let entry = channels.entry(PhysicalChannel::APRS)?;
            let record = entry.record().ok_or("the channel is stored")?;
            Ok((
                record.receive_frequency,
                record.receive_step,
                record.mode.mode(),
                entry.flag().band(),
            ))
        };
        let (by_key, own) = (stored(&Channels::read(&memory)?)?, stored(&channels)?);
        findings.holds(by_key == own, format!("{by_key:?} not {own:?}"));

        let mut changed = memory.clone();
        channels.store(&mut changed)?;
        for band in BANDS {
            recall_aprs_channel(&mut changed, band)?;
        }
        let _memory = write_memory(&emulated, &memory.replacements(&changed)?).await?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        for band in BANDS {
            let channel = radio.get_current_channel(band).await;
            findings.equal(band, channel, &Some(CurrentMemorySelector::Aprs));
            let tuned = radio.get_frequency(band).await;
            findings.equal(band, tuned, &frequency);
        }
    }
    findings.conclude()
}

/// The first frequency and the end of each range that band A receives.
const RANGES_A: [(u32, u32); 4] = [
    (108_000_000, 136_000_000),
    (136_000_000, 174_000_000),
    (216_000_000, 260_000_000),
    (410_000_000, 470_000_000),
];

/// The same for band B.
const RANGES_B: [(u32, u32); 6] = [
    (108_000_000, 136_000_000),
    (136_000_000, 174_000_000),
    (174_000_000, 216_000_000),
    (216_000_000, 410_000_000),
    (410_000_000, 470_000_000),
    (470_000_000, 524_000_000),
];

/// The ranges that a band receives.
const fn ranges(band: Band) -> &'static [(u32, u32)] {
    match band {
        Band::A => &RANGES_A,
        Band::B => &RANGES_B,
    }
}

/// Each band transmits where [`Band::transmits`] says, to the last step.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn each_band_transmits_where_the_library_says() -> TestResult {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let mut findings = Findings::default();
    for band in BANDS {
        for edge in [
            144_000_000,
            148_000_000,
            222_000_000,
            225_000_000,
            430_000_000,
            450_000_000,
        ] {
            for hz in [edge - 5_000, edge] {
                let _tuned = radio.set_channel_record(band, &plain(hz)?).await?;
                let _refusal = radio.transmit_for(band, Duration::from_millis(100)).await;
                let sent = emulated.take_transmissions()?;
                let frequency = Frequency::new(hz)?;
                let is_right = if band.transmits(frequency) {
                    sent == [Transmission { band, frequency }]
                } else {
                    sent.is_empty()
                };
                findings.holds(is_right, format!("band {band}, {frequency}: {sent:?}"));
            }
        }
    }
    findings.conclude()
}

/// A radio and the VFO memory that the library has read from it. Both are
/// tuned, and have to agree.
struct Compared {
    radio: Radio<Connection>,
    vfo: VfoMemory,
    findings: Findings,
}

impl Compared {
    /// Give a band a whole record. For DV and AM the command `FO` leaves the bit
    /// for narrow FM as the VFO band had it.
    async fn set(&mut self, band: Band, record: &CatChannelRecord) -> TestResult {
        let returned = self.radio.set_channel_record(band, record).await;
        self.findings.equal(record, returned, record);
        let mut own = stored(record)?;
        if matches!(record.mode, OperatingMode::Dv | OperatingMode::Am) {
            let (_, before) = self.vfo.frequency_record(band, record.receive_frequency)?;
            own.narrow_fm = before.narrow_fm;
        }
        let _tuned = self.vfo.tune(band, own)?;
        Ok(())
    }

    /// Enter a frequency.
    async fn enter(&mut self, band: Band, hz: u32) -> TestResult {
        let before = self.vfo.vfo(band).cat_record()?;
        let found = enter(&mut self.radio, band, hz).await?;
        let _tuned = self.vfo.tune_frequency(band, Frequency::new(hz)?)?;
        let own = self.vfo.vfo(band).cat_record()?;
        self.findings.holds(
            found == own,
            format!("band {band}, {hz} Hz, after {before}:\n  {found} not\n  {own}"),
        );
        Ok(())
    }
}

/// Enter frequencies with every step, and with every mode and shift, in all
/// ranges of a band.
async fn compare_entered_frequencies(band: Band, auto_offset: bool) -> TestResult {
    let emulated = switch_on()?;
    if !auto_offset {
        change_settings(&emulated, [Setting::AutoOffset.to("Off")?]).await?;
    }
    let vfo = read_vfo(&emulated).await?;
    assert_eq!(vfo.auto_repeater_offset(), auto_offset, "the setting");
    let mut compared = Compared {
        radio: connect(&emulated, Port::PanelUsb).await?,
        vfo,
        findings: Findings::default(),
    };
    for (start, _) in ranges(band) {
        for step in StepSize::ALL {
            // Only the air band has the step of 8.33 kHz.
            if step == StepSize::Hz8330 && *start != 108_000_000 {
                continue;
            }
            let on_every_step = (start + 12_000_000).next_multiple_of(300_000);
            let mut record = plain(on_every_step)?;
            (record.receive_step, record.transmit_step) = (step, step);
            compared.set(band, &record).await?;
            for above in [
                1_000, 5_490, 5_500, 7_650, 7_660, 11_750, 16_010, 24_240, 24_250, 99_999,
            ] {
                compared.enter(band, on_every_step + above).await?;
            }
        }
    }
    let modes = [
        OperatingMode::Fm,
        OperatingMode::Nfm,
        OperatingMode::Am,
        OperatingMode::Dv,
    ];
    for mode in modes {
        for (shift, reverse) in [
            (ShiftDirection::Simplex, false),
            (ShiftDirection::Plus, false),
            (ShiftDirection::Minus, true),
        ] {
            for (start, end) in ranges(band) {
                let plain = plain(start + 1_000_000)?;
                let mut record = with_fields(&plain, plain.transmit(), shift, reverse)?;
                record.mode = mode;
                compared.set(band, &record).await?;
                let first = start + 500_000;
                for hz in (first..*end).step_by(1_370_000) {
                    compared.enter(band, hz).await?;
                }
            }
        }
    }
    let Compared {
        radio,
        vfo,
        mut findings,
    } = compared;
    drop(radio);
    let found = read_vfo(&emulated).await?;
    for vfo_band in VfoBand::ALL {
        if vfo_band.band() == band {
            let kept = found.band(vfo_band).record().cat_record();
            findings.equal(vfo_band, kept, &vfo.band(vfo_band).record().cat_record()?);
        }
    }
    for segment in StepSegment::ALL {
        findings.holds(
            found.segment_step(segment) == vfo.segment_step(segment)
                && found.segment_mode(segment) == vfo.segment_mode(segment),
            format!("{segment:?}"),
        );
    }
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn band_a_is_tuned_as_by_command() -> TestResult {
    compare_entered_frequencies(Band::A, true).await
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn band_a_is_tuned_as_by_command_without_auto_offset() -> TestResult {
    compare_entered_frequencies(Band::A, false).await
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn band_b_is_tuned_as_by_command() -> TestResult {
    compare_entered_frequencies(Band::B, true).await
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn band_b_is_tuned_as_by_command_without_auto_offset() -> TestResult {
    compare_entered_frequencies(Band::B, false).await
}

/// Narrow FM from the command `FO` stays when band B is tuned, and narrow FM
/// from the command `MD` ends. `MD` with FM ends the one from `FO` too, and
/// with another mode it does not.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn narrow_fm_on_band_b_depends_on_the_command_that_selected_it() -> TestResult {
    use SelectableMode::{Am, Dv, Fm, Nfm};
    let emulated = switch_on()?;
    for (sent, selected, after) in [
        (OperatingMode::Nfm, [Nfm, Nfm], OperatingMode::Nfm),
        (OperatingMode::Nfm, [Am, Dv], OperatingMode::Nfm),
        (OperatingMode::Nfm, [Fm, Fm], OperatingMode::Fm),
        (OperatingMode::Fm, [Nfm, Nfm], OperatingMode::Fm),
    ] {
        let mut record = plain(446_000_000)?;
        record.mode = sent;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let _record = radio.set_channel_record(Band::B, &record).await?;
        for mode in selected.into_iter().chain([Nfm]) {
            radio.set_operating_mode(Band::B, mode).await?;
        }
        drop(radio);
        let vfo = read_vfo(&emulated).await?;
        let stored = vfo.vfo(Band::B);
        let what = format!("{sent}, {selected:?}");
        assert_eq!(stored.mode.mode(), OperatingMode::Nfm, "{what}");
        assert_eq!(stored.narrow_fm, after == OperatingMode::Nfm, "{what}");

        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let tuned = enter(&mut radio, Band::B, 446_100_000).await?;
        assert_eq!(tuned.mode, after, "after another frequency");
        let (_, own) = vfo.frequency_record(Band::B, Frequency::new(446_100_000)?)?;
        assert_eq!(own.cat_record()?, tuned, "the library");
    }
    Ok(())
}

/// Every byte of the VFO memory is as the radio stores it after a frequency was
/// entered, also when band B changes its mode with it.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_tuned_vfo_has_the_bytes_that_the_radio_stores() -> TestResult {
    let emulated = switch_on()?;
    let memory = read_memory(&emulated).await?;
    let mut vfo = VfoMemory::read(&memory, Profile::PmOff)?;
    // The first two VFO bands are in FM and have a segment in DV, the last one is
    // in DV and has a segment in FM.
    for (vfo_band, hz, mode) in [
        (VfoBand::B144, 150_000_000, OperatingMode::Dv),
        (VfoBand::B144, 146_000_000, OperatingMode::Fm),
        (VfoBand::B200And300, 300_000_000, OperatingMode::Dv),
        (VfoBand::B200And300, 223_500_000, OperatingMode::Fm),
        (VfoBand::B430, 460_000_000, OperatingMode::Fm),
        (VfoBand::B430, 440_000_000, OperatingMode::Dv),
    ] {
        let mut record = plain(hz)?;
        record.mode = mode;
        vfo.set_band_record(vfo_band, stored(&record)?)?;
    }
    let _memory = write(&emulated, &memory, |memory| vfo.store(memory)).await?;

    let mut findings = Findings::default();
    let mut expected = read_vfo_pages(&emulated).await?;
    for (on_a, on_b) in [
        (118_010_000, 121_000_000),
        (146_530_000, 151_000_000),
        (224_000_000, 181_000_000),
        (442_100_000, 301_000_000),
        (147_390_000, 461_000_000),
        (145_510_000, 442_100_000),
        (147_600_000, 481_000_000),
        (147_620_000, 147_000_000),
    ] {
        let mut vfo = VfoMemory::read(&expected, Profile::PmOff)?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        for (band, hz) in [(Band::A, on_a), (Band::B, on_b)] {
            let _record = enter(&mut radio, band, hz).await?;
            let _tuned = vfo.tune_frequency(band, Frequency::new(hz)?)?;
        }
        drop(radio);
        vfo.store(&mut expected)?;
        let stored = read_vfo_pages(&emulated).await?;
        for region in expected.regions() {
            let bytes = expected.bytes(region)?.iter().zip(stored.bytes(region)?);
            for (address, (own, found)) in (region.start()..).zip(bytes) {
                let what = format!("{on_a} and {on_b} Hz, {address:x}: {found:02x} not {own:02x}");
                findings.holds(own == found, what);
            }
        }
        expected = stored;
    }
    findings.conclude()
}

/// Tuning a band in the memory leaves it on its channel, until it is switched
/// to VFO mode by command or by the library.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_tuned_band_uses_the_frequency_in_vfo_mode() -> TestResult {
    let emulated = switch_on()?;
    let mut findings = Findings::default();
    let address = MemoryChannelAddress::regular(5)?;
    let record = CatMemoryChannelRecord::from_channel(plain(146_940_000)?, false);
    let entered = [Frequency::new(147_390_000)?, Frequency::new(432_100_000)?];
    for by_library in [false, true] {
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        let _record = radio.write_memory_channel(address, record.clone()).await?;
        recall(&mut radio, Band::A, address).await?;
        radio.set_tuning_mode(Band::B, TuningMode::Vfo).await?;
        let _record = enter(&mut radio, Band::B, 440_000_000).await?;
        radio.set_tuning_mode(Band::B, TuningMode::Call).await?;
        let on_channels = [
            (TuningMode::Memory, Frequency::new(146_940_000)?),
            (TuningMode::Call, radio.get_frequency(Band::B).await?),
        ];
        drop(radio);

        let memory = read_memory(&emulated).await?;
        let mut vfo = VfoMemory::read(&memory, Profile::PmOff)?;
        let read = BANDS.map(|band| (vfo.tuning_mode(band), vfo.in_use(band).receive_frequency));
        assert_eq!(read, on_channels, "what the bands use");
        assert_eq!(
            vfo.memory_channel(Band::A),
            Some(CurrentMemorySelector::Address(address)),
            "the channel of band A"
        );
        assert_eq!(
            vfo.vfo(Band::B).receive_frequency,
            Frequency::new(440_000_000)?,
            "the VFO of band B"
        );
        for ((band, frequency), (mode, _)) in BANDS.into_iter().zip(entered).zip(on_channels) {
            let tuned = vfo.tune_frequency(band, frequency)?;
            findings.holds(tuned.tuning_mode == mode, format!("{tuned:?}"));
            if by_library {
                vfo.switch_to_vfo(band);
            }
        }
        let _memory = write(&emulated, &memory, |memory| vfo.store(memory)).await?;

        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        if !by_library {
            for (band, expected) in BANDS.into_iter().zip(on_channels) {
                findings.equal("on its channel", used(&mut radio, band).await, &expected);
                radio.set_tuning_mode(band, TuningMode::Vfo).await?;
            }
        }
        for (band, frequency) in BANDS.into_iter().zip(entered) {
            let expected = (TuningMode::Vfo, frequency);
            findings.equal("in VFO mode", used(&mut radio, band).await, &expected);
        }
        drop(radio);
        let found = read_vfo(&emulated).await?;
        for band in BANDS {
            findings.holds(
                found.in_use(band) == vfo.vfo(band),
                format!("band {band}, switched by the library: {by_library}"),
            );
        }
    }
    findings.conclude()
}

/// The mode and the frequency of a band.
async fn used(
    radio: &mut Radio<Connection>,
    band: Band,
) -> Result<(TuningMode, Frequency), kenwood_tmd750::Error> {
    let mode = radio.get_tuning_mode(band).await?;
    Ok((mode, radio.get_frequency(band).await?))
}

/// A band in CALL mode takes the CALL channel of the VFO band that its VFO is
/// tuned to in the memory. Where there is none, it goes to VFO mode.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_tuned_band_in_call_mode_takes_the_call_channel_of_the_vfo_band() -> TestResult {
    let emulated = switch_on()?;
    let mut findings = Findings::default();
    for (on_a, call_a, on_b, call_b) in [
        (120_000_000, None, 120_000_000, None),
        (
            147_000_000,
            Some(CallBand::Vhf),
            147_000_000,
            Some(CallBand::Vhf),
        ),
        (224_000_000, Some(CallBand::Band220), 180_000_000, None),
        (
            442_000_000,
            Some(CallBand::Uhf),
            300_000_000,
            Some(CallBand::Band220),
        ),
        (
            147_000_000,
            Some(CallBand::Vhf),
            442_000_000,
            Some(CallBand::Uhf),
        ),
        (442_000_000, Some(CallBand::Uhf), 480_000_000, None),
    ] {
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        for band in BANDS {
            radio.set_tuning_mode(band, TuningMode::Vfo).await?;
            let _record = enter(&mut radio, band, 146_000_000).await?;
            radio.set_tuning_mode(band, TuningMode::Call).await?;
        }
        drop(radio);
        let memory = read_memory(&emulated).await?;
        let channels = Channels::read(&memory)?;
        let mut expected = Vec::new();
        let mut vfo = VfoMemory::read(&memory, Profile::PmOff)?;
        for (band, hz, call) in [(Band::A, on_a, call_a), (Band::B, on_b, call_b)] {
            let tuned = vfo.tune_frequency(band, Frequency::new(hz)?)?;
            findings.holds(tuned.tuning_mode == TuningMode::Call, format!("{tuned:?}"));
            expected.push(match call {
                Some(call) => {
                    let entry = channels.call_channel(CallChannel::new(call, CallMode::Fm))?;
                    let record = entry.record().ok_or("a CALL channel is empty")?;
                    (TuningMode::Call, record.receive_frequency)
                }
                None => (TuningMode::Vfo, vfo.vfo(band).receive_frequency),
            });
        }
        let mut changed = memory.clone();
        vfo.store(&mut changed)?;
        let _memory = write_memory(&emulated, &memory.replacements(&changed)?).await?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        for ((band, hz), expected) in [(Band::A, on_a), (Band::B, on_b)].into_iter().zip(expected) {
            let what = format!("band {band} on {hz} Hz");
            findings.equal(what, used(&mut radio, band).await, &expected);
        }
    }
    findings.conclude()
}

/// The repeater, the destination and the route of DR mode are those that the
/// library puts into the memory.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_memory_selects_the_repeater_of_dr_mode() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let repeaters = RepeaterList::from_records(
        RepeaterListKind::Repeater,
        vec![
            repeater("Newington", "W1AW   C", 145_250_000)?,
            repeater("Hartford", "W1AW   B", 444_150_000)?,
        ],
    )?;
    let hotspots = RepeaterList::from_records(
        RepeaterListKind::Hotspot,
        vec![
            repeater("At home", "W1AW   D", 438_800_000)?,
            repeater("On the road", "W1AW   A", 146_000_000)?,
        ],
    )?;
    let [newington, hartford, on_road] =
        ['C', 'B', 'A'].map(|module| DstarCallsign::with_module("W1AW", module));
    let (newington, hartford, on_road) = (newington?, hartford?, on_road?);
    let link = StoredCallsign::new("REF030CL")?;

    // Band A goes to DR mode. Band B stays in VFO mode, and is ready for it.
    let mut radio = find_radio(&emulated).await?;
    let report = radio
        .change_memory(files.path().join("before.d750"), move |memory| {
            repeaters.store(memory)?;
            hotspots.store(memory)?;
            let on_a = DrSelection::find(memory, RepeaterListKind::Repeater, hartford)?;
            let on_a = on_a.through_gateway(link);
            on_a.activate(memory, Profile::PmOff, Band::A)?;
            let on_b = DrSelection::find(memory, RepeaterListKind::Hotspot, on_road)?;
            on_b.store(memory, Profile::PmOff, Band::B)?;
            Ok([(Band::A, on_a), (Band::B, on_b)])
        })
        .await?;
    let selections = *report.value();
    let mut control = radio.connect().await?;
    let modes = [
        control.get_tuning_mode(Band::A).await?,
        control.get_tuning_mode(Band::B).await?,
    ];
    assert_eq!(modes, [TuningMode::DStarRepeater, TuningMode::Vfo], "modes");
    control
        .set_tuning_mode(Band::B, TuningMode::DStarRepeater)
        .await?;
    drop(control);
    let mut findings = Findings::default();
    check_selections(&emulated, selections, &mut findings).await?;

    // The bands stay in DR mode, and get each of the four routes.
    for routes in [
        [
            DrRoute::IntraZone(newington.into()),
            DrRoute::DirectInput(link),
        ],
        [DrRoute::Repeater, DrRoute::InterZone],
    ] {
        let mut changed = selections;
        for ((_band, selection), route) in changed.iter_mut().zip(routes) {
            selection.destination = StoredCallsign::ECHO_TEST;
            selection.route = route;
        }
        let _report = radio
            .change_memory(files.path().join("next.d750"), move |memory| {
                for (band, selection) in changed {
                    selection.store(memory, Profile::PmOff, band)?;
                }
                Ok(())
            })
            .await?;
        std::fs::remove_file(files.path().join("next.d750"))?;
        check_selections(&emulated, changed, &mut findings).await?;
    }

    findings.conclude()
}

/// For the radio, a link that the library stored is one from its own menu: when
/// PTT asks for it, the reflector goes into the list of the last ones.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_link_in_dr_mode_is_one_of_the_last_reflectors() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let hartford = repeater("Hartford", "W1AW   B", 444_150_000)?;
    let repeaters = RepeaterList::from_records(RepeaterListKind::Repeater, vec![hartford])?;
    let link = StoredCallsign::new("REF030CL")?;
    let mut radio = find_radio(&emulated).await?;
    let _report = radio
        .change_memory(files.path().join("before.d750"), move |memory| {
            repeaters.store(memory)?;
            memory.change_settings([Setting::DvMyCallsign1.to("K1ZZ")?])?;
            let hartford = DstarCallsign::with_module("W1AW", 'B')?;
            let selection = DrSelection::find(memory, RepeaterListKind::Repeater, hartford)?;
            let selection = selection.through_gateway(link);
            Ok(selection.activate(memory, Profile::PmOff, Band::A)?)
        })
        .await?;
    let mut control = radio.connect().await?;
    control
        .transmit_for(Band::A, Duration::from_millis(500))
        .await?;
    drop(control);
    let memory = radio.read_memory(&LinkHistory::regions()).await?;
    let links = LinkHistory::read(&memory)?;
    assert!(links.iter().eq([link]), "{links:?}");
    Ok(())
}

/// The radio takes the first repeater of the list when the selected slot has
/// none, and when it has an analog one.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn dr_mode_falls_back_to_the_first_repeater() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let first = Frequency::new(145_250_000)?;
    let repeaters = RepeaterList::from_records(
        RepeaterListKind::Repeater,
        vec![
            repeater("Newington", "W1AW   C", first.as_hz())?,
            repeater("Hartford", "W1AW   B", 444_150_000)?,
        ],
    )?;
    let hartford = DstarCallsign::with_module("W1AW", 'B')?;
    let nothing = |memory: &Configuration, why| {
        let selection = DrSelection::read(memory, Profile::PmOff, Band::A)?;
        assert_eq!(selection, None, "{why}");
        Ok(())
    };

    let mut findings = Findings::default();
    let mut radio = find_radio(&emulated).await?;
    let _report = radio
        .change_memory(files.path().join("none.d750"), move |memory| {
            repeaters.store(memory)?;
            let on_a = DrSelection::find(memory, RepeaterListKind::Repeater, hartford)?;
            on_a.activate(memory, Profile::PmOff, Band::A)?;
            memory
                .bytes_mut(Region::new(0x5_01B6, 0x5_01B8)?)?
                .copy_from_slice(&[0xFF; 2]);
            nothing(memory, "no slot has this number")
        })
        .await?;
    let mut control = radio.connect().await?;
    let frequency = control.get_frequency(Band::A).await;
    findings.equal("without a selection", frequency, &first);
    drop(control);

    let _report = radio
        .change_memory(files.path().join("analog.d750"), move |memory| {
            let on_a = DrSelection::find(memory, RepeaterListKind::Repeater, hartford)?;
            on_a.activate(memory, Profile::PmOff, Band::A)?;
            let mut list = RepeaterList::read(memory, RepeaterListKind::Repeater)?;
            list.get_mut(on_a.entry)
                .ok_or("the repeater in Hartford")?
                .set_mode(RepeaterMode::Fm);
            list.store(memory)?;
            nothing(memory, "an analog repeater")
        })
        .await?;
    let mut control = radio.connect().await?;
    let frequency = control.get_frequency(Band::A).await;
    findings.equal("with an analog repeater", frequency, &first);
    findings.conclude()
}

/// Compare what the bands use with these selections: the record by command, and
/// every byte in the memory.
async fn check_selections(
    emulated: &EmulatedRadio,
    selections: [(Band, DrSelection); 2],
    findings: &mut Findings,
) -> TestResult {
    let mut radio = find_radio(emulated).await?;
    let memory = radio
        .read_memory(&DrSelection::regions(Profile::PmOff))
        .await?;
    let vfo = read_vfo(emulated).await?;
    let mut control = radio.connect().await?;
    for (band, selection) in selections {
        let channel = selection.channel(&memory)?;
        let what = format!("{selection:?} on band {band}");
        let read = DrSelection::read(&memory, Profile::PmOff, band);
        findings.equal(&what, read, &Some(selection));
        findings.holds(
            *vfo.in_use(band) == channel,
            format!("{what}: {:?} not {channel:?}", vfo.in_use(band)),
        );
        let reported = control.get_channel_record(band).await;
        findings.equal(&what, reported, &channel.cat_record()?);
    }
    Ok(())
}

/// A copy of the profile in use has its settings and its frequencies, but keeps
/// its own name and its Power-on Message.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_copied_profile_is_used_like_the_first() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let mut control = radio.connect().await?;
    let entered = [Frequency::new(147_390_000)?, Frequency::new(442_100_000)?];
    for (band, frequency) in BANDS.into_iter().zip(entered) {
        control.set_frequency(band, frequency).await?;
    }
    drop(control);
    let own = [Setting::Profile3Name, Setting::PowerOnMessage];
    let before = radio.read_settings().await?;
    let _report = radio
        .change_memory(files.path().join("before.d750"), |memory| {
            memory.change_settings([
                Setting::Beep.to("Off")?,
                Setting::AutoOffset.to("Off")?,
                Setting::ActiveProfile.to("PM3")?,
            ])?;
            Ok(())
        })
        .await?;
    let _report = radio
        .change_memory(files.path().join("copy.d750"), |memory| {
            memory.copy_profile(Profile::PmOff, Profile::Pm3)?;
            Ok(())
        })
        .await?;

    let settings = radio.read_settings().await?;
    assert_eq!(settings.active_profile(), Profile::Pm3, "the profile");
    for setting in Setting::ALL {
        let present = settings.get_in(*setting, Profile::Pm3);
        let expected = if own.contains(setting) {
            before.get_in(*setting, Profile::Pm3)
        } else if setting.is_per_profile() {
            settings.get_in(*setting, Profile::PmOff)
        } else {
            continue;
        };
        assert_eq!(present, expected, "{setting}");
    }
    let mut control = radio.connect().await?;
    for (band, frequency) in BANDS.into_iter().zip(entered) {
        assert_eq!(control.get_frequency(band).await?, frequency, "band {band}");
    }
    Ok(())
}

/// `PM.IN` at the radio stores the same bytes as a copy in the library,
/// whatever the two profiles held before.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_radio_copies_a_profile_like_the_library() -> TestResult {
    let emulated = switch_on()?;
    let new = read_memory(&emulated).await?;
    let mut memory = new.clone();
    // Another value for each setting that takes one without a permission. Nobody
    // can press `PM.IN` while the keys are locked.
    let mut different = 0;
    for setting in Setting::ALL.iter().copied() {
        if !setting.is_per_profile() || setting == Setting::KeyLock {
            continue;
        }
        let present = Settings::new(memory.clone())?;
        let present = present.get_in(setting, Profile::PmOff);
        for value in values(setting).into_iter().rev() {
            let Ok(change) = setting.to(&value) else {
                continue;
            };
            let mut next = memory.clone();
            if present != value.as_str()
                && next
                    .change_settings([change.in_profile(Profile::PmOff)])
                    .is_ok()
            {
                memory = next;
                different += 1;
                break;
            }
        }
    }
    assert!(different > 300, "only {different} settings are different");
    memory.change_settings([
        Setting::PowerOnMessage.to("MINE")?.in_profile(Profile::Pm1),
        Setting::PmAutoStore.to("On")?.in_profile(Profile::Pm1),
        Setting::KeyLock.to("On")?.in_profile(Profile::Pm1),
    ])?;
    let mut expected = write_memory(&emulated, &new.replacements(&memory)?).await?;
    expected.copy_profile(Profile::PmOff, Profile::Pm1)?;

    tokio::time::sleep(Duration::from_secs(3)).await;
    // `PM.IN`, and there the key for PM1.
    for key in [Key::Function, Key::Pm, Key::Tone] {
        press(&emulated, key).await?;
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    let stored = read_memory(&emulated).await?;
    assert_eq!(differences(&expected, &stored)?, [""; 0]);
    Ok(())
}

/// By the User Manual no PM channel holds the microphone sensitivity (Menu
/// 112). Each profile has its own, which the menu of the radio reads and
/// changes.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn each_profile_has_a_microphone_sensitivity() -> TestResult {
    let emulated = switch_on()?;
    let sensitivity = Setting::MicSensitivity;
    let mut expected = ["Medium"; 6];
    for (profile, chosen, next) in [
        (Profile::PmOff, "High", "Medium"),
        (Profile::Pm1, "Medium", "Low"),
    ] {
        let place = usize::from(profile.index());
        change_settings(
            &emulated,
            [
                Setting::ActiveProfile.to(profile)?,
                sensitivity.to(chosen)?.in_profile(profile),
            ],
        )
        .await?;
        open(&emulated, &[Key::Digit1, Key::Digit1, Key::Digit2]).await?;
        emulated.turn_dial(StepDirection::Up, StepCount::ONE)?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        press(&emulated, Key::Dial).await?;
        let settings = find_radio(&emulated).await?.read_settings().await?;
        let found = Profile::ALL.map(|profile| settings.get_in(sensitivity, profile).to_string());
        *expected.get_mut(place).ok_or("a profile")? = next;
        assert_eq!(found, expected, "changed in {profile}");
    }
    Ok(())
}

/// The bytes of a profile that the radio itself changes while it is in use, at
/// their addresses in PM Off: both squelch levels, and five without a known
/// meaning. The last ones are the slots of the hotspots.
const CHANGED_IN_USE: [u32; 7] = [
    0x5_015B, 0x5_016B, 0x5_0197, 0x5_01B1, 0x5_01BA, 0x5_01BB, 0x5_01BD,
];

/// The bytes of `profile`, without those that the radio itself changes.
fn lasting(memory: &Configuration, profile: Profile) -> Result<Vec<(u32, u8)>, Failure> {
    let mut lasting = Vec::new();
    for region in regions::profile_menu(profile) {
        let addresses = region.start() - profile.offset()..;
        let bytes = memory.bytes(region)?.iter().copied();
        lasting.extend(
            addresses
                .zip(bytes)
                .filter(|(address, _)| !CHANGED_IN_USE.contains(address)),
        );
    }
    Ok(lasting)
}

/// A profile that was reset has each byte that it has in a new radio, whatever
/// it held before, and the radio works with it.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_reset_profile_is_that_of_a_new_radio() -> TestResult {
    let files = tempfile::tempdir()?;
    let emulated = switch_on()?;
    let mut radio = find_radio(&emulated).await?;
    let new = radio.read_memory(&regions::menu_regions()).await?;
    let mut findings = Findings::default();
    // Auto PM Store is no setting of PM Off, so a reset leaves its byte there
    // alone.
    let kept = Region::new(0x5_1418, 0x5_1419)?;
    for profile in Profile::ALL {
        let mut reset = new.clone();
        for region in regions::profile_menu(profile) {
            reset.bytes_mut(region)?.fill(0x42);
        }
        if profile == Profile::PmOff {
            reset.bytes_mut(kept)?.copy_from_slice(new.bytes(kept)?);
        }
        reset.reset_profile(profile)?;
        for ((address, held), (_, wanted)) in lasting(&reset, profile)?
            .into_iter()
            .zip(lasting(&new, profile)?)
        {
            findings.holds(
                held == wanted,
                format!("{profile}: {address:#x} is {held:#04x}, not {wanted:#04x}"),
            );
        }
    }

    let _report = radio
        .change_memory(files.path().join("before.d750"), |memory| {
            memory.change_settings([
                Setting::ActiveProfile.to("PM3")?,
                Setting::Profile3Name.to("CAR")?,
                Setting::Beep.to("Off")?.in_profile(Profile::Pm3),
                Setting::PowerOnMessage.to("HI")?.in_profile(Profile::Pm3),
            ])?;
            Ok(())
        })
        .await?;
    let mut control = radio.connect().await?;
    control
        .set_frequency(Band::A, Frequency::new(147_390_000)?)
        .await?;
    drop(control);
    let report = radio
        .change_memory(files.path().join("changed.d750"), |memory| {
            memory.reset_profile(Profile::Pm3)?;
            Ok(())
        })
        .await?;
    findings.holds(report.memory_changed(), "the frequency was stored");

    let mut control = radio.connect().await?;
    for (band, frequency) in BANDS.into_iter().zip([144_000_000, 440_000_000]) {
        let held = control.get_frequency(band).await;
        findings.equal(format!("band {band}"), held, &Frequency::new(frequency)?);
    }
    drop(control);
    let after = radio.read_memory(&regions::menu_regions()).await?;
    findings.holds(
        lasting(&after, Profile::Pm3)? == lasting(&new, Profile::Pm3)?,
        "PM3 is as in a new radio",
    );
    let settings = radio.read_settings().await?;
    findings.holds(settings.active_profile() == Profile::Pm3, "PM3 is in use");
    findings.holds(
        settings.get(Setting::Profile3Name) == "CAR",
        "PM3 keeps its name",
    );
    findings.conclude()
}
