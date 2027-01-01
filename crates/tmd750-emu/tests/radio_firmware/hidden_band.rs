//! Packets that come while the library transmits or changes the display, and
//! what the TNC does on a band that the display hides.

use std::pin::pin;
use std::time::Duration;

use ax25_codec::Ax25Packet;
use kenwood_tmd750::types::{
    BandControl, BandDisplay, BeaconMethod, Frequency, SelectableTncMode, TncMode, TncState,
};
use kenwood_tmd750::{Band, Change, Error, Radio, Setting};
use kiss_link::KissLink;
use tmd750_emu::radio::{Connection, EmulatedRadio, Key, Port, Transmission};
use tokio::time::{Instant, sleep, timeout};

use super::engine::is_refused;
use super::silence::expect_echoes;
use super::support::{Failure, Findings, TestResult, change_settings, connect, packet, switch_on};
use crate::checks::commands::BANDS;

/// A band and the other one, both ways.
const BOTH_WAYS: [[Band; 2]; 2] = [BANDS, [Band::B, Band::A]];

/// The frequency of each band in hertz.
const TUNED: [(Band, u32); 2] = [(Band::A, 144_390_000), (Band::B, 440_500_000)];

/// Switch on a radio with these settings. It can send beacons, and both bands
/// are tuned.
async fn radio_with(
    changes: impl IntoIterator<Item = Change>,
) -> Result<(EmulatedRadio, Radio<Connection>), Failure> {
    let emulated = switch_on()?;
    let beacons = [
        Setting::AprsMyCallsign.to("N0CALL-7")?,
        Setting::MyPosition.to("My Position 1")?,
        Setting::AprsBeaconMethod.to("Manual")?,
    ];
    change_settings(&emulated, beacons.into_iter().chain(changes)).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    for (band, hz) in TUNED {
        radio.set_frequency(band, Frequency::new(hz)?).await?;
    }
    Ok((emulated, radio))
}

/// Both roles for one band.
const fn both_roles(band: Band) -> BandControl {
    BandControl {
        control: band,
        ptt: band,
    }
}

/// Show one band alone, with both roles.
async fn show_alone(radio: &mut Radio<Connection>, band: Band) -> TestResult {
    radio.set_band_display(BandDisplay::Dual).await?;
    radio.set_band_control(both_roles(band)).await?;
    radio.set_band_display(BandDisplay::Single).await?;
    Ok(())
}

/// The roles of the bands, how many of them are shown, and what the TNC does.
async fn state(
    radio: &mut Radio<Connection>,
) -> Result<(BandControl, BandDisplay, TncState), Failure> {
    Ok((
        radio.get_band_control().await?,
        radio.get_band_display().await?,
        radio.get_tnc_mode().await?,
    ))
}

/// The bands on which the radio has begun to transmit since the last time. It
/// is an error when that was not on the frequency of the band.
fn bands_on_the_air(emulated: &EmulatedRadio) -> Result<Vec<Band>, Failure> {
    let sent = emulated.take_transmissions()?;
    let band_of = |sent: &Transmission| {
        if TUNED.contains(&(sent.band, sent.frequency.as_hz())) {
            Ok(sent.band)
        } else {
            Err(format!("band {} transmitted on {}", sent.band, sent.frequency).into())
        }
    };
    sent.iter().map(band_of).collect()
}

/// The radio sends no beacon while the band for it is hidden. A beacon that was
/// due does not go out when the library shows both bands, and the next one
/// comes after both are shown again for good.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn no_beacon_goes_out_on_a_hidden_band() -> TestResult {
    for [shown, hidden] in BOTH_WAYS {
        let (emulated, mut radio) = radio_with([
            Setting::AprsBeaconTx.to("On")?.allow_transmit(),
            Setting::AprsBeaconInterval.to("0.2 min")?,
            Setting::AprsBeaconDecay.to("Off")?,
        ])
        .await?;
        radio.set_beacon_method(BeaconMethod::Auto).await?;
        radio.set_tnc_mode(SelectableTncMode::Aprs, hidden).await?;
        sleep(Duration::from_secs(20)).await;
        assert_eq!(bands_on_the_air(&emulated)?, [hidden; 2], "both are shown");

        show_alone(&mut radio, shown).await?;
        let before = state(&mut radio).await?;
        // A beacon can have gone out before its band was hidden.
        let _before = bands_on_the_air(&emulated)?;
        for (pause, time) in [(0, 1), (11, 1), (12, 1), (13, 1), (40, 1), (0, 14)] {
            let what = format!("{time} s on band {shown} after {pause} s");
            sleep(Duration::from_secs(pause)).await;
            assert_eq!(bands_on_the_air(&emulated)?, [], "{what}, before");
            radio.transmit_for(shown, Duration::from_secs(time)).await?;
            assert_eq!(state(&mut radio).await?, before, "{what}, after");
            sleep(Duration::from_secs(1)).await;
            assert_eq!(bands_on_the_air(&emulated)?, [shown], "{what}");
        }

        radio.set_band_display(BandDisplay::Dual).await?;
        sleep(Duration::from_secs(5)).await;
        assert_eq!(bands_on_the_air(&emulated)?, [hidden], "shown again");
    }
    Ok(())
}

/// What follows APRS mode with the beacon method PTT.
#[derive(Debug, Clone, Copy)]
enum Then {
    /// The method is Manual, and APRS mode goes on.
    Manual,
    Off,
    OffForLong,
    OffAndManual,
    /// The TNC is off, and the band that transmits is shown alone.
    OffAndAlone,
    /// KISS mode for another program.
    Kiss,
}

/// Transmit when a beacon by PTT is due on `data_band`. That is the control
/// band if both are shown.
async fn transmit_with_a_beacon_due(data_band: Band) -> TestResult {
    let changes = [
        Setting::AprsBeaconTx.to("On")?.allow_transmit(),
        Setting::AprsBeaconInterval.to("0.2 min")?,
        Setting::AprsBeaconDecay.to("Off")?,
        Setting::KissInterface.to("Bluetooth")?,
    ];
    let every = [
        Then::Manual,
        Then::Off,
        Then::OffForLong,
        Then::OffAndManual,
        Then::OffAndAlone,
        Then::Kiss,
    ];
    let mut findings = Findings::default();
    for band in BANDS {
        for then in every {
            let what = format!("band {band}, APRS mode on band {data_band}, then {then:?}");
            let (emulated, mut radio) = radio_with(changes.clone()).await?;
            radio.set_beacon_method(BeaconMethod::Ptt).await?;
            let roles = BandControl {
                control: data_band,
                ptt: band,
            };
            radio.set_band_control(roles).await?;
            radio
                .set_tnc_mode(SelectableTncMode::Aprs, data_band)
                .await?;
            // The interval has to be over before the next beacon.
            sleep(Duration::from_secs(20)).await;
            if !matches!(then, Then::Manual) {
                radio
                    .set_tnc_mode(SelectableTncMode::Off, data_band)
                    .await?;
            }
            match then {
                Then::Off => {}
                Then::OffForLong => sleep(Duration::from_secs(60)).await,
                Then::OffAndAlone => show_alone(&mut radio, band).await?,
                Then::Kiss => radio.start_kiss_on_other_port(data_band).await?,
                Then::Manual | Then::OffAndManual => {
                    radio.set_beacon_method(BeaconMethod::Manual).await?;
                }
            }
            let before = state(&mut radio).await?;
            let _before = bands_on_the_air(&emulated)?;
            let done = radio.transmit_for(band, Duration::from_millis(300)).await;
            findings.holds(done.is_ok(), format!("{what}: {done:?}"));
            sleep(Duration::from_secs(3)).await;
            findings.equal(&what, emulated.is_transmitting(), &false);
            let sent = bands_on_the_air(&emulated)?;
            if matches!(then, Then::Manual) {
                // The beacon that is due still goes out.
                let is_right = sent == [band] || sent == [band, data_band];
                findings.holds(is_right, format!("{what}: {sent:?}"));
            } else {
                findings.holds(sent == [band], format!("{what}: {sent:?}"));
                findings.equal(&what, state(&mut radio).await, &before);
            }
        }
    }
    findings.conclude()
}

/// With the beacon method PTT, the radio goes on transmitting after `RX` when a
/// beacon is due and its band is the control band. It can still be due when
/// APRS mode or this method has ended, and the library ends every transmission.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_transmission_ends_with_a_beacon_due_on_band_a() -> TestResult {
    transmit_with_a_beacon_due(Band::A).await
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_transmission_ends_with_a_beacon_due_on_band_b() -> TestResult {
    transmit_with_a_beacon_due(Band::B).await
}

/// Someone holds the key of one band, which hides the other one. KISS mode
/// there is off then, and a packet that a program sends is lost.
///
/// The library hides no band in KISS mode. When it transmits on the band that
/// is shown, it shows the other one, too, and KISS mode goes on there. A packet
/// can begin at any time from then on, so both bands stay shown.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_hidden_band_in_kiss_mode_stays_shown_after_a_transmission() -> TestResult {
    /// The library shows both bands more than 0.1 seconds after the call.
    const LOST_BEFORE: u64 = 60;
    let packet = Ax25Packet::from_bytes(&packet(">Hello")?)?;
    let mut findings = Findings::default();
    for ([shown, hidden], key) in BOTH_WAYS.into_iter().zip([Key::SelectA, Key::SelectB]) {
        let (emulated, mut radio) = radio_with([Setting::KissInterface.to("Bluetooth")?]).await?;
        radio.start_kiss_on_other_port(hidden).await?;
        let mut kiss = KissLink::new(emulated.connect(Port::Bluetooth).await?);
        let refused = radio.set_band_display(BandDisplay::Single).await;
        assert!(matches!(refused, Err(Error::KissModeOn)), "{refused:?}");
        assert_eq!(radio.get_band_display().await?, BandDisplay::Dual);

        let mut transmissions = 0;
        let mut packets = 0;
        for later in (0..600).step_by(9) {
            // KISS mode begins anew, because the radio can have lost a packet and
            // sends no other one then.
            radio.set_tnc_mode(SelectableTncMode::Off, hidden).await?;
            radio.start_kiss_on_other_port(hidden).await?;
            sleep(Duration::from_secs(1)).await;
            emulated.hold_key(key, Duration::from_millis(1_500)).await?;
            sleep(Duration::from_secs(1)).await;
            let (roles, display, tnc) = state(&mut radio).await?;
            assert_eq!(roles.control, shown, "the key has selected the band");
            assert_eq!((display, tnc.mode), (BandDisplay::Single, TncMode::Off));
            let _before = emulated.take_transmissions()?;

            let what = format!("a packet on band {hidden} {later} ms after the call for {shown}");
            let arrival = async {
                sleep(Duration::from_millis(later)).await;
                kiss.send_packet(&packet).await
            };
            let (transmitted, written) = tokio::join!(radio.transmit_for(shown, WHOLE), arrival);
            written?;
            sleep(Duration::from_secs(2)).await;
            let sent = bands_on_the_air(&emulated)?;
            let is_right = match &transmitted {
                Ok(()) => sent.first() == Some(&shown) && sent.len() <= 2,
                Err(Error::TransmissionEnded) => sent.first() == Some(&shown),
                Err(_) => is_refused(&transmitted) && sent == [hidden],
            };
            findings.holds(is_right, format!("{what}: {transmitted:?}, {sent:?}"));
            if later < LOST_BEFORE {
                findings.holds(sent == [shown], format!("{what}, lost: {sent:?}"));
            }
            transmissions += usize::from(transmitted.is_ok());
            packets += sent.iter().filter(|band| **band == hidden).count();

            let after = state(&mut radio).await;
            let Ok((roles, display, tnc)) = after else {
                // The radio answers nothing any more.
                findings.holds(false, format!("{what}: {after:?}"));
                break;
            };
            let is_right = roles.control == shown
                && display == BandDisplay::Dual
                && tnc.mode == TncMode::Kiss
                && !emulated.is_transmitting()?;
            findings.holds(is_right, format!("{what}: {roles}, {display:?}, {tnc}"));
        }
        let what = format!("{transmissions} transmissions on {shown}, {packets} packets");
        findings.holds(transmissions > 0 && packets > 0, what);
    }
    findings.conclude()
}

/// A beacon waits for a busy band, which becomes free before the display
/// changes or just then. The radio goes on answering, and the band that is
/// shown alone becomes the PTT band, although the radio has just named the band
/// of the beacon.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_beacon_that_waits_meets_a_change_of_the_display() -> TestResult {
    let mut findings = Findings::default();
    let mut beacons = 0;
    let mut rounds = 0;
    for [data_band, other] in BOTH_WAYS {
        let (emulated, mut radio) = radio_with([]).await?;
        let mut port = emulated.connect(Port::Bluetooth).await?;
        radio
            .set_tnc_mode(SelectableTncMode::Aprs, data_band)
            .await?;
        let [open, closed] = [0, 5].map(|level| format!("SQ {},{level}", u8::from(data_band)));
        for free in (0..1_800).step_by(75) {
            // The roles before, which leave the PTT band to be moved.
            let [control, ptt] = if free % 150 == 0 {
                [data_band, other]
            } else {
                [other, data_band]
            };
            let what = format!("TNC on band {data_band}, free after {free} ms, {control} alone");
            radio.set_band_display(BandDisplay::Dual).await?;
            radio.set_band_control(BandControl { control, ptt }).await?;
            sleep(Duration::from_secs(2)).await;
            let late = bands_on_the_air(&emulated)?;
            findings.holds(late.is_empty(), format!("{what}: {late:?} before"));

            expect_echoes(&mut port, &[&open, "BE"]).await?;
            let becomes_free = async {
                sleep(Duration::from_millis(free)).await;
                expect_echoes(&mut port, &[&closed]).await
            };
            let hides = radio.set_band_display(BandDisplay::Single);
            let (hidden, taken) = tokio::join!(hides, becomes_free);
            taken?;
            findings.holds(hidden.is_ok(), format!("{what}: {hidden:?}"));
            // A radio with the hidden band as PTT band would stop answering here.
            let sent = radio.transmit_for(control, MOMENT).await;
            findings.holds(sent.is_ok(), format!("{what}, then: {sent:?}"));
            sleep(Duration::from_secs(1)).await;
            let mut sent = bands_on_the_air(&emulated)?;
            rounds += 1;
            beacons += sent.len().saturating_sub(1);
            let mut possible = vec![control];
            if sent.len() == 2 {
                possible.push(data_band);
            }
            sent.sort_by_key(|band| u8::from(*band));
            possible.sort_by_key(|band| u8::from(*band));
            findings.holds(sent == possible, format!("{what}: {sent:?}"));
        }
    }
    let is_mixed = 0 < beacons && beacons < rounds;
    findings.holds(is_mixed, format!("{beacons} beacons in {rounds} rounds"));
    findings.conclude()
}

/// How the TNC goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// APRS mode begins.
    Aprs,
    /// KISS mode begins.
    Kiss,
    /// Both bands are shown again, and APRS mode was on.
    IsShown,
    /// Its band takes the place of the only one that is shown.
    TakesThePlace,
}

/// Someone lets go of `[PTT]` on the other band just before the TNC goes on, or
/// just after that. The next packet goes out on the frequency of its own band,
/// and ends.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_packet_ends_after_someone_has_let_go_of_ptt() -> TestResult {
    /// How long the key is held. The library is called meanwhile.
    const HELD: Duration = Duration::from_millis(300);
    let packet = Ax25Packet::from_bytes(&packet(">Hello")?)?;
    let [pressed, data_band] = BANDS;
    let mut findings = Findings::default();
    for way in [Way::Aprs, Way::Kiss, Way::IsShown, Way::TakesThePlace] {
        let (emulated, mut radio) = radio_with([Setting::KissInterface.to("Bluetooth")?]).await?;
        let mut kiss = KissLink::new(emulated.connect(Port::Bluetooth).await?);
        let mut has_gone_on = 0;
        for later in (0..260).step_by(17) {
            let what = format!("{way:?}, let go {later} ms after the call");
            radio.set_band_display(BandDisplay::Dual).await?;
            radio
                .set_tnc_mode(SelectableTncMode::Off, data_band)
                .await?;
            radio.set_band_control(both_roles(pressed)).await?;
            if matches!(way, Way::IsShown | Way::TakesThePlace) {
                radio
                    .set_tnc_mode(SelectableTncMode::Aprs, data_band)
                    .await?;
                radio.set_band_display(BandDisplay::Single).await?;
            }
            sleep(Duration::from_millis(500)).await;
            let _before = emulated.take_transmissions()?;
            let turns_on = async {
                sleep(HELD.saturating_sub(Duration::from_millis(later))).await;
                match way {
                    Way::Aprs => radio.set_tnc_mode(SelectableTncMode::Aprs, data_band).await,
                    Way::Kiss => radio.start_kiss_on_other_port(data_band).await,
                    Way::IsShown => radio.set_band_display(BandDisplay::Dual).await,
                    Way::TakesThePlace => radio.set_band_control(both_roles(data_band)).await,
                }
            };
            let (held, turned_on) = tokio::join!(emulated.hold_key(Key::Ptt, HELD), turns_on);
            held?;
            let mut expected = vec![pressed];
            if turned_on.is_ok() {
                has_gone_on += 1;
                expected.push(data_band);
                if way == Way::Kiss {
                    kiss.send_packet(&packet).await?;
                } else {
                    let sent = radio.send_aprs_beacon().await;
                    findings.holds(sent.is_ok(), format!("{what}: {sent:?}"));
                }
            }
            sleep(Duration::from_secs(2)).await;
            let sent = bands_on_the_air(&emulated).unwrap_or_else(|error| {
                findings.holds(false, format!("{what}: {error}"));
                Vec::new()
            });
            let is_right = sent == expected && !emulated.is_transmitting()?;
            findings.holds(is_right, format!("{what}: {turned_on:?}, {sent:?}"));
            if !is_right {
                // The radio may take no change any more.
                break;
            }
        }
        findings.holds(has_gone_on > 0, format!("{way:?}: the TNC never went on"));
    }
    findings.conclude()
}

/// How long the library transmits when it meets a packet. The packet is on the
/// air for a shorter time.
const WHOLE: Duration = Duration::from_millis(500);

/// A transmission that ends for a packet is shorter than this. The packet is on
/// the air for a longer time.
const MOMENT: Duration = Duration::from_millis(100);

/// What the radio has transmitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sent {
    /// The transmission of the library, for as long as it was to be.
    Whole,
    /// The beginning of that.
    Beginning,
    /// The packet.
    Packet,
}

/// Do something. Return what comes of it, and on which bands the radio has
/// transmitted meanwhile, for how long each time.
async fn watched<R>(
    emulated: &EmulatedRadio,
    task: impl Future<Output = R>,
) -> Result<(R, Vec<(Band, Duration)>), Failure> {
    let mut task = pin!(task);
    let mut sent: Vec<(Band, Duration)> = Vec::new();
    loop {
        let since = Instant::now();
        let ended = timeout(Duration::from_millis(1), &mut task).await;
        if emulated.is_transmitting()?
            && let Some((_band, time)) = sent.last_mut()
        {
            *time += since.elapsed();
        }
        let begun = bands_on_the_air(emulated)?;
        sent.extend(begun.into_iter().map(|band| (band, Duration::ZERO)));
        if let Ok(ended) = ended {
            return Ok((ended, sent));
        }
    }
}

/// How long it takes from the call until the transmitter is on, when nothing
/// else happens.
async fn time_until_on(
    emulated: &EmulatedRadio,
    radio: &mut Radio<Connection>,
    band: Band,
) -> Result<Duration, Failure> {
    let begun = Instant::now();
    let turned_on = async {
        while !emulated.is_transmitting()? {
            sleep(Duration::from_millis(1)).await;
        }
        Ok::<_, Failure>(begun.elapsed())
    };
    let (transmitted, turned_on) = tokio::join!(radio.transmit_for(band, WHOLE), turned_on);
    transmitted?;
    turned_on
}

/// Transmit on `band` again and again, and let another program send a packet on
/// `data_band` at another moment each time, most often about when the
/// transmitter goes on.
///
/// The call returns `Ok` when the radio has transmitted on `band` for the whole
/// time, and only then. It says whether the radio has not transmitted for it,
/// or has begun to and then stopped for the packet. The transmitter is off
/// after it, and the control band is as before.
async fn meet_a_packet(findings: &mut Findings, data_band: Band, band: Band) -> TestResult {
    /// The first packet comes this long before the transmitter goes on.
    const BEFORE: Duration = Duration::from_millis(150);
    let packet = Ax25Packet::from_bytes(&packet(">Hello")?)?;
    let (emulated, mut radio) = radio_with([Setting::KissInterface.to("Bluetooth")?]).await?;
    let mut kiss = KissLink::new(emulated.connect(Port::Bluetooth).await?);
    let turned_on = time_until_on(&emulated, &mut radio, band).await?;
    let first = turned_on.saturating_sub(BEFORE);
    let mut packets_first = 0;
    let mut transmissions = 0;
    for later in (0..100)
        .step_by(25)
        .chain((100..180).step_by(6))
        .chain([200, 300])
    {
        let moment = first + Duration::from_millis(later);
        let what = format!(
            "a packet on {data_band} {} ms after the call for {band}, which transmits after {} ms",
            moment.as_millis(),
            turned_on.as_millis(),
        );
        // KISS mode begins anew, because the radio can have lost a packet and
        // sends no other one then.
        radio
            .set_tnc_mode(SelectableTncMode::Off, data_band)
            .await?;
        radio.start_kiss_on_other_port(data_band).await?;
        sleep(Duration::from_secs(1)).await;
        let _before = emulated.take_transmissions()?;
        let (before, ..) = state(&mut radio).await?;

        let arrival = async {
            sleep(moment).await;
            kiss.send_packet(&packet).await
        };
        let meet = async {
            let both = tokio::join!(radio.transmit_for(band, WHOLE), arrival);
            // For a packet that has waited for the end.
            sleep(Duration::from_secs(1)).await;
            both
        };
        let ((transmitted, written), sent) = watched(&emulated, meet).await?;
        written?;
        let kinds: Vec<_> = sent
            .iter()
            .map(|(on, time)| match *time {
                time if *on == band && time >= WHOLE * 9 / 10 => Sent::Whole,
                time if *on == band && time < MOMENT => Sent::Beginning,
                _ => Sent::Packet,
            })
            .collect();
        let is_right = match &transmitted {
            Ok(()) => {
                transmissions += 1;
                let packets = kinds.iter().filter(|kind| **kind == Sent::Packet).count();
                kinds.contains(&Sent::Whole) && kinds.len() == 1 + packets && packets <= 1
            }
            // The packet can come later than that, or never.
            Err(Error::TransmissionEnded) => matches!(
                kinds.as_slice(),
                [Sent::Beginning] | [Sent::Beginning, Sent::Packet]
            ),
            Err(_) => {
                packets_first += 1;
                is_refused(&transmitted) && kinds == [Sent::Packet]
            }
        };
        findings.holds(is_right, format!("{what}: {transmitted:?}, {sent:?}"));
        if emulated.is_transmitting()? {
            // The radio takes no change any more.
            findings.holds(false, format!("{what}: the transmitter stays on"));
            return Ok(());
        }
        let is_elsewhere = sent
            .iter()
            .zip(&kinds)
            .any(|((on, _time), kind)| *kind == Sent::Packet && *on != data_band);
        findings.holds(!is_elsewhere, format!("{what}: a packet, {sent:?}"));
        let after = state(&mut radio).await;
        let Ok((roles, shown, _tnc)) = &after else {
            // The radio answers nothing any more.
            findings.holds(false, format!("{what}: {after:?}"));
            return Ok(());
        };
        let is_as_before = (roles.control, *shown) == (before.control, BandDisplay::Dual);
        findings.holds(is_as_before, format!("{what}: {roles}, {shown:?}"));
    }
    let what = format!("packets on {data_band}, the call for {band}");
    findings.holds(packets_first > 0, format!("{what}: no packet came first"));
    findings.holds(
        transmissions > 0,
        format!("{what}: every packet came first"),
    );
    Ok(())
}

/// Do so for these pairs of the band with the packets and the other one.
async fn meet_packets(pairs: [[Band; 2]; 2]) -> TestResult {
    let mut findings = Findings::default();
    for [data_band, band] in pairs {
        meet_a_packet(&mut findings, data_band, band).await?;
    }
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_packet_on_the_other_band_meets_a_transmission() -> TestResult {
    meet_packets(BOTH_WAYS).await
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_packet_on_the_same_band_meets_a_transmission() -> TestResult {
    meet_packets(BANDS.map(|band| [band; 2])).await
}
