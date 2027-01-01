//! Tests of transmitting: when `TX` is sent, and that `RX` always follows.

use std::future::{pending, ready};

use kenwood_transport::MockTransport;
use tokio::time::{Instant, timeout};

use super::exchange::{SCAN_END, TUNING_LOOKS, TUNING_TIME};
use super::exchange_tests::{
    ID, IDENTITY, SILENT, Script, TYPE, assert_all_sent, connected, identified, is_not_available,
    is_rejected,
};
use super::programming::{TRANSMISSION_LIMIT, TRANSMISSION_POLL_INTERVAL};
use super::roles_tests::{
    A_A, A_B, B_A, B_B, BOTH_ARE_SHOWN as DL, ONE_IS_SHOWN, PT, SHOW_BOTH, SHOW_ONE, SHOWS_BOTH,
    SHOWS_ONE, TAKES_CHANGES, has, no,
};
use super::tnc::TNC_REST;
use super::transmit::{PACKET_BEGINNING, PACKET_LIMIT, STILL_TRANSMITS};
use super::*;
use crate::status::fixture::Bench;
use crate::types::{BeaconMethod, ResetKind, SelectableTncMode};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const GW: (&str, &str) = ("GW", "GW 0\r");
const TN: (&str, &str) = ("TN", "TN 0,0\r");
/// The beacon method is PTT.
const BY_PTT: (&str, &str) = ("PT", "PT 1\r");
const FQ: (&str, &str) = ("FQ 0", "FQ 0,0145000000\r");
const TX: (&str, &str) = ("TX", "TX 0\r");
const RX: (&str, &str) = ("RX", "RX\r");
const LEVEL: (&str, &str) = ("SQ 0", "SQ 0,7\r");
const SAME_LEVEL: (&str, &str) = ("SQ 0,7", "SQ 0,7\r");

/// The radio is ready to transmit on band A: the DV Gateway does not use it, no
/// beacon follows, both bands are shown, it has got the roles that it names
/// already, and nobody tunes it or selects a band.
const READY: [(&str, &str); 10] = [GW, has(A_A), DL, PT, B_B, A_A, has(A_A), FQ, has(A_A), FQ];

/// The radio still transmits a moment later, so it refuses the squelch level
/// that it has.
const STILL: [(&str, &str); 3] = [LEVEL, no(SAME_LEVEL), ID];

/// It transmits there, on the same frequency.
const BEGINS: [(&str, &str); 6] = [TX, has(A_A), FQ, STILL[0], STILL[1], STILL[2]];

/// The radio transmits on band B, and band A is the control band meanwhile.
const LENT: [(&str, &str); 16] = [
    has(B_B),
    DL,
    PT,
    A_A,
    B_B,
    A_B,
    has(A_B),
    FQ,
    has(A_B),
    FQ,
    TX,
    has(A_B),
    FQ,
    STILL[0],
    STILL[1],
    STILL[2],
];

/// Then band B becomes the control band again.
const GIVEN_BACK: [(&str, &str); 3] = [DL, has(A_B), B_B];

/// It does not, because the radio transmits something else.
const NOT_TAKEN_BACK: [(&str, &str); 4] = [DL, has(A_B), no(B_B), ID];

/// How often the radio is asked to take something back, while it refuses that
/// for `patience`.
fn tries_in(patience: Duration) -> Result<usize, std::num::TryFromIntError> {
    let waits = patience.as_millis() / TRANSMISSION_POLL_INTERVAL.as_millis();
    Ok(1 + usize::try_from(waits)?)
}

/// Band A is the control band during each transmission. The PTT band stays, and
/// everything else is as before after the end.
#[tokio::test(start_paused = true)]
async fn transmit_begins_and_receive_ends() -> TestResult {
    let to_a = [DL, has(A_A), B_A];
    let one_with_a = [&SHOWS_BOTH[..], &[PT, B_B, A_A, DL], &SHOWS_ONE].concat();
    let one_with_b = [&SHOWS_BOTH[..], &[PT, A_A, B_B, A_B]].concat();
    let one_again = [&[DL, B_B][..], &SHOWS_ONE].concat();
    for (band, roles, display, changes, after) in [
        (Band::A, A_A, DL, &[PT, B_B, A_A][..], &[][..]),
        (Band::A, A_B, DL, &[PT, B_B, A_A], &[]),
        (Band::A, B_A, DL, &[PT, A_B, B_A, A_A], &to_a),
        (Band::A, B_B, DL, &[PT, A_B, B_A, A_A], &to_a),
        (Band::B, A_A, DL, &[PT, B_A, A_B], &[]),
        (Band::B, A_B, DL, &[PT, B_A, A_B], &[]),
        (Band::B, B_A, DL, &[PT, A_A, B_B, A_B], &GIVEN_BACK),
        (Band::B, B_B, DL, &[PT, A_A, B_B, A_B], &GIVEN_BACK),
        // Whatever the radio names, the hidden band can be the PTT band.
        (Band::A, A_A, ONE_IS_SHOWN, &one_with_a, &[]),
        (Band::A, A_B, ONE_IS_SHOWN, &one_with_a, &[]),
        (Band::B, B_B, ONE_IS_SHOWN, &one_with_b, &one_again),
        (Band::B, B_A, ONE_IS_SHOWN, &one_with_b, &one_again),
    ] {
        let (first, during) = if band == Band::A {
            (&[GW][..], has(A_A))
        } else {
            (&[][..], has(A_B))
        };
        let mut script = [first, &[has(roles), display], changes].concat();
        script.extend([during, FQ, during, FQ, TX, during, FQ]);
        script.extend(STILL);
        script.push(("SM 0", "SM 0,0\r"));
        script.extend(IDENTITY);
        script.push(RX);
        script.extend(after);
        let mut radio = identified(&script).await?;
        radio.transmit(band).await?;
        // Neither of the two ends the transmission.
        let _level = radio.get_smeter(Band::A).await?;
        let _identity = radio.identify().await?;
        radio.receive().await?;
        assert_all_sent(radio);
    }
    Ok(())
}

/// The PTT band is band B, and the radio names band A since it has sent a
/// packet there. So the first change does not move the PTT band, and the radio
/// goes on naming band A.
#[tokio::test(start_paused = true)]
async fn the_ptt_band_that_the_radio_names_does_not_matter() -> TestResult {
    let changes = [("BC 1,1", "BC 1,0\r"), ID, A_A];
    let script = [&READY[..4], &changes, &READY[6..], &BEGINS, &[RX]];
    let mut radio = identified(&script.concat()).await?;
    radio.transmit_for(Band::A, Duration::ZERO).await?;
    assert_all_sent(radio);
    Ok(())
}

/// With the beacon method PTT, the radio transmits a beacon after `RX`. When
/// that goes out on the control band and the transmission on the other one, it
/// does not end the transmission. So the band that transmits becomes the
/// control band, too, and nothing has to be put back.
#[tokio::test(start_paused = true)]
async fn the_control_band_is_not_the_band_of_a_beacon_that_follows() -> TestResult {
    let [on_a, on_b] = ["TN 1,0\r", "TN 1,1\r"].map(|reply| [BY_PTT, ("TN", reply)]);
    for (band, tnc, roles, changes) in [
        (Band::B, on_a, A_A, &[B_B, A_A, B_B][..]),
        (Band::B, on_a, A_B, &[B_B, A_A, B_B]),
        (Band::B, on_a, B_B, &[A_A, B_B]),
        (Band::B, on_a, B_A, &[A_A, B_B]),
        (Band::A, on_b, B_B, &[A_A, B_B, A_A]),
        (Band::A, on_b, A_B, &[B_B, A_A]),
    ] {
        let (first, both, fq) = if band == Band::A {
            (&[GW][..], has(A_A), FQ)
        } else {
            (&[][..], has(B_B), ("FQ 1", "FQ 1,0440500000\r"))
        };
        let mut script = [first, &[has(roles), DL], &tnc, changes].concat();
        script.extend([both, fq, both, fq, TX, both, fq]);
        script.extend(STILL);
        script.push(RX);
        let mut radio = identified(&script).await?;
        radio.transmit_for(band, Duration::ZERO).await?;
        radio.finish().await?;
        assert_all_sent(radio);
    }
    Ok(())
}

/// A beacon by PTT stays due after APRS mode has ended, and never goes out.
/// While its band is the control band, the radio does not end a transmission on
/// either band. So the other one is the control band meanwhile.
#[tokio::test(start_paused = true)]
async fn the_control_band_is_not_the_band_of_a_beacon_that_never_goes_out() -> TestResult {
    let fq = ("FQ 1", "FQ 1,0440500000\r");
    let [on_a, on_b] = [has(B_A), has(B_B)].map(|roles| {
        let begun = [roles, fq, roles, fq, TX, roles, fq];
        [&begun[..], &STILL, &[RX]].concat()
    });
    for tnc in [TN, ("TN", "TN 2,0\r")] {
        for (band, roles, changes, sent, after) in [
            (
                Band::A,
                A_A,
                &[B_B, A_A, B_A][..],
                &on_a,
                &[DL, has(B_A), A_A][..],
            ),
            (Band::A, B_A, &[A_B, B_A], &on_a, &[]),
            (Band::B, A_A, &[B_A, A_B, B_B], &on_b, &[DL, has(B_B), A_B]),
            (Band::B, B_B, &[A_A, B_B], &on_b, &[]),
        ] {
            let first = if band == Band::A { &[GW][..] } else { &[] };
            let asked = [has(roles), DL, BY_PTT, tnc];
            let mut radio = identified(&[first, &asked, changes, sent, after].concat()).await?;
            radio.transmit_for(band, Duration::ZERO).await?;
            radio.finish().await?;
            assert_all_sent(radio);
        }
    }
    Ok(())
}

/// It stays due as well when another method is selected, and no command says so
/// then. So the method from before is read first, and counts from then on.
#[tokio::test(start_paused = true)]
async fn a_beacon_by_ptt_can_be_due_after_a_change_of_the_method() -> TestResult {
    let fq = ("FQ 1", "FQ 1,0440500000\r");
    let script = [
        &[BY_PTT, ("PT 0", "PT 0\r"), PT][..],
        &[GW, has(A_A), DL, TN, B_B, A_A, B_A],
        &[has(B_A), fq, has(B_A), fq, TX, has(B_A), fq],
        &STILL,
        &[RX, DL, has(B_A), A_A],
    ]
    .concat();
    let mut radio = identified(&script).await?;
    radio.set_beacon_method(BeaconMethod::Manual).await?;
    radio.transmit_for(Band::A, Duration::ZERO).await?;
    assert_all_sent(radio);
    Ok(())
}

/// The TNC is in APRS mode on the hidden band. The radio names it as off, and
/// it goes on when both bands are shown. So it is off until one is shown again.
#[tokio::test(start_paused = true)]
async fn aprs_mode_on_the_hidden_band_is_off_while_the_other_one_transmits() -> TestResult {
    let fq = ("FQ 1", "FQ 1,0440500000\r");
    let begun = [
        &[has(B_B), ONE_IS_SHOWN][..],
        &SHOWS_BOTH[..4],
        &[ON_APRS, TNC_OFF],
        &LENT[2..],
        &[RX, DL, B_B],
    ]
    .concat();
    // Nobody tunes the radio, and no transmission has just ended.
    let looks = [
        &[TN, has(B_B), fq, has(B_B), fq][..],
        &TAKES_CHANGES,
        &[has(B_B), fq],
    ]
    .concat();
    let is_in_dv = [no(APRS_ON), ID, DL, has(B_B), ("MD 0", "MD 0,1\r")];
    for after in [
        // Nothing comes in between, so no packet can wait yet.
        &[APRS_ON, SHOW_ONE][..],
        // Someone has changed the mode of the band. APRS mode stays off then.
        &[&is_in_dv[..], &SHOWS_ONE].concat(),
    ] {
        let mut radio = identified(&[&begun[..], &looks, after].concat()).await?;
        radio.transmit_for(Band::B, Duration::ZERO).await?;
        radio.finish().await?;
        assert_all_sent(radio);
    }
    Ok(())
}

/// The same with the beacon method PTT. Band A must not be the control band
/// then, although APRS mode is off there now. So band B stays that, and is
/// shown alone again before the `TX`.
#[tokio::test(start_paused = true)]
async fn the_control_band_is_not_the_hidden_band_of_a_beacon() -> TestResult {
    let fq = ("FQ 1", "FQ 1,0440500000\r");
    let script = [
        &[has(B_B), ONE_IS_SHOWN][..],
        &SHOWS_BOTH[..4],
        &[ON_APRS, TNC_OFF, BY_PTT, TN, A_A, B_B],
        &[DL, TN, has(B_B), fq, has(B_B), fq],
        &TAKES_CHANGES,
        &[has(B_B), fq, APRS_ON, SHOW_ONE],
        &[has(B_B), fq, has(B_B), fq, TX, has(B_B), fq],
        &STILL,
        &[RX],
    ]
    .concat();
    let mut radio = identified(&script).await?;
    radio.transmit_for(Band::B, Duration::ZERO).await?;
    radio.finish().await?;
    assert_all_sent(radio);
    Ok(())
}

/// Every other radio transmits on band B with band A as the control band.
#[tokio::test(start_paused = true)]
async fn no_beacon_follows_on_the_other_band() -> TestResult {
    for tnc in [
        &[PT][..],
        &[("PT", "PT 2\r")],
        &[("PT", "PT 3\r")],
        &[BY_PTT, ("TN", "TN 1,1\r")],
        &[BY_PTT, ("TN", "TN 2,1\r")],
        &[BY_PTT, ("TN", "TN 0,1\r")],
    ] {
        let script = [&LENT[..2], tnc, &LENT[3..], &[RX], &GIVEN_BACK].concat();
        let mut radio = identified(&script).await?;
        radio.transmit_for(Band::B, Duration::ZERO).await?;
        assert_all_sent(radio);
    }
    Ok(())
}

/// After a `TX` with a hidden PTT band the radio answers nothing until it is
/// switched off.
#[tokio::test(start_paused = true)]
async fn nothing_is_transmitted_on_a_hidden_band() -> TestResult {
    for (band, roles) in [
        (Band::B, A_A),
        (Band::B, A_B),
        (Band::A, B_A),
        (Band::A, B_B),
    ] {
        let first = if band == Band::A { &[GW][..] } else { &[] };
        let script = [first, &[has(roles), ONE_IS_SHOWN]].concat();
        let mut radio = identified(&script).await?;
        let refused = radio.transmit(band).await;
        assert!(
            matches!(refused, Err(Error::BandHidden { band: named }) if named == band),
            "{refused:?}"
        );
        assert_all_sent(radio);
    }
    Ok(())
}

/// After a `TX` for a call that finds no connection to the network, the radio
/// answers nothing until it is switched off. Band B still transmits.
#[tokio::test(start_paused = true)]
async fn nothing_is_transmitted_on_the_band_of_direct_mode() -> TestResult {
    let mut radio = identified(&[("GW", "GW 1\r")]).await?;
    let refused = radio
        .transmit_for(Band::A, Duration::from_secs(1))
        .await
        .err()
        .ok_or("the radio transmits")?;
    assert!(matches!(refused, Error::DirectModeNeedsPtt), "{refused:?}");
    assert_eq!(
        refused.to_string(),
        "in Direct Mode (Menu 650) only the PTT key begins a call on band A; transmit on band \
         B, or turn the mode off"
    );
    assert_all_sent(radio);

    // A call in Terminal Mode goes to the modem.
    let terminal = ("GW", "GW 2\r");
    let script = [&[terminal], &READY[1..], &BEGINS, &[RX]].concat();
    let mut radio = identified(&script).await?;
    radio.transmit_for(Band::A, Duration::ZERO).await?;
    assert_all_sent(radio);
    Ok(())
}

/// The radio only answers `N`. A hidden band is not asked for its mode, because
/// the radio would refuse another one. It can be the PTT band.
#[tokio::test(start_paused = true)]
async fn a_refused_tnc_mode_has_a_reason() -> TestResult {
    let hidden = ("DL", "DL 1\r");
    let refused = ("TN 0,1", "N\r");
    for (roles, display, mode, expected) in [
        ("BC 0,0\r", hidden, None, "single band display hides band B"),
        ("BC 0,1\r", hidden, None, "single band display hides band B"),
        (
            "BC 1,0\r",
            hidden,
            Some("MD 1,1\r"),
            "band B has to be in FM",
        ),
        ("BC 0,0\r", DL, Some("MD 1,1\r"), "band B has to be in FM"),
    ] {
        let mut script = vec![refused, ID, refused, ID, ("BC", roles), display];
        script.extend(mode.map(|mode| ("MD 1", mode)));
        let mut radio = identified(&script).await?;
        let error = radio
            .set_tnc_mode(SelectableTncMode::Off, Band::B)
            .await
            .err()
            .ok_or("the radio has refused it")?;
        assert!(error.to_string().starts_with(expected), "{error}");
        assert_all_sent(radio);
    }
    Ok(())
}

const TNC_OFF: (&str, &str) = ("TN 0,0", "TN 0,0\r");
const APRS_ON: (&str, &str) = ("TN 1,0", "TN 1,0\r");
const ON_APRS: (&str, &str) = ("TN", "TN 1,0\r");

/// A radio that transmits refuses to turn the TNC off. The band is shown and in
/// FM, so nothing else is the reason. The first refusal can be the end of a
/// scan.
const BUSY_WITH_THE_TNC: [(&str, &str); 7] = [
    no(TNC_OFF),
    ID,
    no(TNC_OFF),
    ID,
    has(A_A),
    DL,
    ("MD 0", "MD 0,0\r"),
];

/// APRS mode begins on band A: nobody tunes that, no transmission has just
/// ended, and nobody tunes it still.
const APRS_BEGINS: [(&str, &str); 11] = [
    TNC_OFF,
    TN,
    has(A_A),
    FQ,
    has(A_A),
    FQ,
    TAKES_CHANGES[0],
    TAKES_CHANGES[1],
    has(A_A),
    FQ,
    APRS_ON,
];

/// The radio transmits a packet when the TNC is to be turned off, and takes
/// that after its end. A transmission that lasts for longer than a packet is an
/// error.
#[tokio::test(start_paused = true)]
async fn a_change_of_the_tnc_waits_for_the_end_of_a_packet() -> TestResult {
    const ROUND: Duration = SCAN_END.saturating_add(TRANSMISSION_POLL_INTERVAL);
    let script = [&BUSY_WITH_THE_TNC[..], &BUSY_WITH_THE_TNC, &[TNC_OFF, TN]].concat();
    let mut radio = identified(&script).await?;
    let started = Instant::now();
    radio.set_tnc_mode(SelectableTncMode::Off, Band::A).await?;
    assert_eq!(started.elapsed(), 2 * ROUND);
    assert_all_sent(radio);

    let bench = Bench::new();
    for (command, reply) in [no(TNC_OFF), ("MD 0", "MD 0,0\r")] {
        bench.show(command, [reply.trim_end()]);
    }
    let started = Instant::now();
    let mut radio = bench.connect();
    let refused = radio.set_tnc_mode(SelectableTncMode::Off, Band::A).await;
    assert!(is_not_available(&refused), "{refused:?}");
    let lasted = started.elapsed();
    assert!(
        (PACKET_LIMIT..PACKET_LIMIT + 2 * ROUND).contains(&lasted),
        "{lasted:?}"
    );
    Ok(())
}

/// Without the pause, a packet right after a transmission on the other band
/// would go out on the frequency of that.
#[tokio::test(start_paused = true)]
async fn the_tnc_is_off_for_a_while_before_aprs_mode_begins() -> TestResult {
    let bench = Bench::new();
    bench.show("TN", ["TN 2,1", "TN 0,0", "TN 1,0"]);
    for (command, reply) in APRS_BEGINS {
        if command != TN.0 {
            bench.show(command, [reply.trim_end()]);
        }
    }
    let mut radio = bench.connect();
    radio.set_tnc_mode(SelectableTncMode::Aprs, Band::A).await?;

    let heard = bench.heard_at();
    let time_of = |command: &str| {
        let mut sent = heard.iter().filter(|(_, heard)| heard == command);
        sent.next().map(|(time, _)| *time)
    };
    let off = time_of(TNC_OFF.0).ok_or("the TNC was not turned off")?;
    let on = time_of(APRS_ON.0).ok_or("APRS mode was not turned on")?;
    assert!(on >= off + TNC_REST, "{heard:?}");
    Ok(())
}

/// Nothing is turned off for an APRS mode that is on already.
#[tokio::test(start_paused = true)]
async fn aprs_mode_that_is_on_stays_on() -> TestResult {
    let mut radio = identified(&[ON_APRS]).await?;
    radio.set_tnc_mode(SelectableTncMode::Aprs, Band::A).await?;
    assert_all_sent(radio);
    Ok(())
}

/// A transmission can begin while the TNC is off, and the pause has to follow
/// its end. So APRS mode is not asked for a second time without another one,
/// and not a third time at all.
#[tokio::test(start_paused = true)]
async fn aprs_mode_that_is_refused_begins_once_more() -> TestResult {
    let refused = [&[no(APRS_ON)], &BUSY_WITH_THE_TNC[3..]].concat();
    let first = [&APRS_BEGINS[..10], &refused].concat();
    // Nobody has tuned the radio since the last look, so one more is enough.
    let again = &[&APRS_BEGINS[..4], &APRS_BEGINS[6..10]].concat()[..];
    let on_band_b = ("TN", "TN 2,1\r");
    // The last look before it can find the transmission, too.
    let seen = [&APRS_BEGINS[..7], &[no(TAKES_CHANGES[1]), ID]].concat();
    for first in [&first, &seen] {
        let script = [&[on_band_b][..], first, again, &[APRS_ON, ON_APRS]].concat();
        let mut radio = identified(&script).await?;
        radio.set_tnc_mode(SelectableTncMode::Aprs, Band::A).await?;
        assert_all_sent(radio);
    }

    for (before, has_changed) in [(on_band_b, true), (TN, false)] {
        let script = [&[before][..], &first, again, &refused].concat();
        let mut radio = identified(&script).await?;
        let result = radio.set_tnc_mode(SelectableTncMode::Aprs, Band::A).await;
        let is_named = matches!(result, Err(Error::TncChanged { .. }));
        assert_eq!(is_named, has_changed, "{result:?}");
        let result = match result {
            Err(Error::TncChanged {
                before,
                now,
                reason,
            }) => {
                let states = [before, now].map(|tnc| tnc.to_string());
                assert_eq!(states, ["KISS on band B", "off on band A"]);
                Err(*reason)
            }
            result => result,
        };
        assert!(is_not_available(&result), "{result:?}");
        assert_all_sent(radio);
    }
    Ok(())
}

/// Someone turns the dial. `TX` follows as soon as that has been at rest.
#[tokio::test(start_paused = true)]
async fn a_transmission_begins_when_nobody_tunes_the_radio_any_more() -> TestResult {
    let turned = ("FQ 0", "FQ 0,0145005000\r");
    let looks = [has(A_A), turned, has(A_A), turned, TX, has(A_A), turned];
    let script = [&READY[..8], &looks, &STILL, &[RX]].concat();
    let mut radio = identified(&script).await?;
    let started = Instant::now();
    radio.transmit_for(Band::A, Duration::ZERO).await?;
    assert_eq!(started.elapsed(), 2 * TUNING_TIME + STILL_TRANSMITS);
    assert_all_sent(radio);
    Ok(())
}

/// Someone goes on turning the dial. The radio gets its control band back at
/// once, and then has nothing left to do.
#[tokio::test(start_paused = true)]
async fn nothing_is_transmitted_while_someone_tunes_the_radio() -> TestResult {
    let clicks = (0..TUNING_LOOKS).map(|look| format!("FQ 0,{:010}\r", 145_000_000 + 5_000 * look));
    let clicks: Vec<_> = clicks.collect();
    let mut script = LENT[..6].to_vec();
    script.extend(
        clicks
            .iter()
            .flat_map(|click| [has(A_B), ("FQ 0", click.as_str())]),
    );
    script.extend(GIVEN_BACK);
    script.push(GW);
    let mut radio = identified(&script).await?;
    let started = Instant::now();
    let refused = radio
        .transmit(Band::B)
        .await
        .err()
        .ok_or("the radio transmits")?;
    assert!(matches!(refused, Error::BeingTuned), "{refused:?}");
    assert_eq!(started.elapsed(), TUNING_LOOKS * TUNING_TIME);
    assert_eq!(
        refused.to_string(),
        "someone tunes the radio or selects a band, so it was not told to transmit; try again \
         when nobody uses it"
    );
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);
    Ok(())
}

/// Someone selects a band before the `TX`, which gives that both roles. It
/// stays selected, and the radio does not transmit.
#[tokio::test(start_paused = true)]
async fn nothing_is_transmitted_when_someone_selects_another_band() -> TestResult {
    let fq = ("FQ 1", "FQ 1,0440500000\r");
    let selected = [has(B_B), fq, has(B_B), fq];
    for (band, script) in [
        (Band::A, &[&READY[..6], &selected].concat()),
        (Band::A, &[&READY[..8], &selected].concat()),
        // Band B was to become the control band again, and is that already.
        (Band::B, &[&LENT[..6], &selected, &[DL, has(B_B)]].concat()),
        (Band::B, &[&LENT[..8], &selected, &[DL, has(B_B)]].concat()),
    ] {
        let mut radio = identified(&[&script[..], &[GW]].concat()).await?;
        let refused = radio.transmit(band).await;
        assert!(matches!(refused, Err(Error::BeingTuned)), "{refused:?}");
        assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
        assert_all_sent(radio);
    }

    // Someone shows band A alone, which gives that both roles.
    let alone = [ONE_IS_SHOWN, has(A_A), ONE_IS_SHOWN];
    let mut radio = identified(&[&LENT[..6], &READY[6..], &alone, &[GW]].concat()).await?;
    let refused = radio.transmit(Band::B).await;
    assert!(
        matches!(refused, Err(Error::BandHidden { band: Band::B })),
        "{refused:?}"
    );
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);
    Ok(())
}

/// As PTT band, the radio names the band of a packet that has just gone out.
/// Another program can have set that band as well, so it gets the roles again.
#[tokio::test(start_paused = true)]
async fn a_packet_before_the_transmission_makes_no_difference() -> TestResult {
    let packet = [has(A_B), FQ, has(A_B), FQ];
    let again = [has(A_B), DL, PT, B_B, A_A];
    for packets in [1, 2] {
        let rounds = [&packet[..], &again].concat().repeat(packets);
        let script = [&READY[..6], &rounds, &READY[6..], &BEGINS, &[RX]].concat();
        let mut radio = identified(&script).await?;
        radio.transmit_for(Band::A, Duration::ZERO).await?;
        assert_all_sent(radio);
    }

    // Band B becomes the control band again after each round, and the radio goes on
    // naming the band of the packet.
    let still_names_a = ("BC 1,1", "BC 1,0\r");
    let packet = [has(A_A), FQ, has(A_A), FQ, DL, has(A_A), still_names_a, ID];
    let again = [has(B_A), DL, PT, A_A, B_B, A_B];
    let endless = [&LENT[..6], &packet, &again, &packet, &again, &packet].concat();
    let mut radio = identified(&[&endless[..], &[GW]].concat()).await?;
    let refused = radio.transmit(Band::B).await;
    assert!(matches!(refused, Err(Error::BeingTuned)), "{refused:?}");
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);
    Ok(())
}

/// Someone tunes the radio or selects a band just before the `TX`. The radio
/// receives again at once.
#[tokio::test(start_paused = true)]
async fn a_transmission_on_another_band_or_frequency_ends_at_once() -> TestResult {
    let turned = ("FQ 0", "FQ 0,0145005000\r");
    let on_band_b = [has(B_B), ("FQ 1", "FQ 1,0440500000\r")];
    for (band, begins, put_back) in [
        (Band::A, &[TX, has(A_A), turned][..], &[][..]),
        (Band::A, &[TX, has(A_B), FQ], &[]),
        (Band::A, &[&[TX], &on_band_b[..]].concat(), &[]),
        (Band::B, &[TX, has(A_A), FQ], &GIVEN_BACK),
        (Band::B, &[&[TX], &on_band_b[..]].concat(), &[DL, has(B_B)]),
    ] {
        let first = if band == Band::A {
            &READY[..]
        } else {
            &LENT[..10]
        };
        let script = [first, begins, &[RX], put_back, &[GW]].concat();
        let mut radio = identified(&script).await?;
        let started = Instant::now();
        let elsewhere = radio.transmit_until(band, pending()).await;
        assert!(
            matches!(elsewhere, Err(Error::TransmittedElsewhere)),
            "{elsewhere:?}"
        );
        assert_eq!(started.elapsed(), TUNING_TIME + PACKET_BEGINNING);
        assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
        assert_all_sent(radio);
    }

    // The control band does not transmit, so everybody may tune it.
    let begins = [TX, has(A_B), turned];
    let script = [&LENT[..10], &begins, &STILL, &[RX], &GIVEN_BACK].concat();
    let mut radio = identified(&script).await?;
    radio.transmit_for(Band::B, Duration::ZERO).await?;
    assert_all_sent(radio);
    Ok(())
}

/// The radio got a packet just before the `TX`. So it soon ends the
/// transmission, and takes its squelch level until it sends the packet.
#[tokio::test(start_paused = true)]
async fn a_transmission_that_a_packet_ends_is_an_error() -> TestResult {
    let on_a = [&READY[..], &BEGINS[..3]].concat();
    for (band, begun, put_back) in [
        (Band::A, &on_a[..], &[][..]),
        (Band::B, &LENT[..13], &GIVEN_BACK),
    ] {
        let script = [begun, &[LEVEL, SAME_LEVEL, RX], put_back, &[GW]].concat();
        let mut radio = identified(&script).await?;
        let started = Instant::now();
        let ended = radio.transmit_until(band, pending()).await;
        assert!(matches!(ended, Err(Error::TransmissionEnded)), "{ended:?}");
        assert_eq!(
            started.elapsed(),
            TUNING_TIME + STILL_TRANSMITS + PACKET_BEGINNING
        );
        assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
        assert_all_sent(radio);
    }
    Ok(())
}

/// The radio prepares the packet after such a transmission, and falls silent
/// when its band is hidden at that moment. This also holds when the call is
/// dropped, at any moment, before it knows of the packet.
#[tokio::test(start_paused = true)]
async fn nothing_changes_while_the_radio_prepares_a_packet() -> TestResult {
    let mut has_transmitted = 0;
    for moment in (0..400).step_by(5).map(Duration::from_millis) {
        let bench = Bench::new();
        bench.show("BC", ["BC 1,1", "BC 0,1"]);
        for (command, reply) in [A_A, A_B, B_B, DL, PT, TN, FQ, TX, LEVEL, SAME_LEVEL, RX] {
            bench.show(command, [reply.trim_end()]);
        }
        let mut radio = bench.connect();
        // Dropped, or ended by the packet.
        let _ended = timeout(moment, radio.transmit_until(Band::B, pending())).await;
        let _mode = radio.get_dv_gateway_mode().await?;

        let heard = bench.heard_at();
        let Some(last) = heard.iter().rposition(|(_, command)| command == "RX") else {
            continue;
        };
        let [(ended, _), (next, _), ..] = heard.split_at(last).1 else {
            return Err(format!("nothing follows RX: {heard:?}").into());
        };
        assert!(*next >= *ended + PACKET_BEGINNING, "{moment:?}: {heard:?}");
        has_transmitted += 1;
    }
    assert!(has_transmitted > 10, "only {has_transmitted} times");
    Ok(())
}

/// The radio takes no other roles while it scans on either band, while it
/// transmits for someone else, and while it stays on a busy priority channel.
/// It has everything as before then.
#[tokio::test(start_paused = true)]
async fn nothing_is_transmitted_when_the_radio_takes_no_change() -> TestResult {
    let begun = [GW, has(A_A), ONE_IS_SHOWN];
    let one = [&begun[..], &SHOWS_BOTH[..3]].concat();
    let both = [&one[..], &[SHOW_BOTH, TN, PT]].concat();
    let not_yet = [DL, has(B_B), no(A_A), ID];
    let not_paused = [SHOW_BOTH, ("TN", "TN 1,1\r"), ("TN 0,1", "N\r"), ID];
    for (band, asked, put_back) in [
        (
            Band::A,
            &[&READY[..4], &[no(B_B), ID]].concat()[..],
            &[][..],
        ),
        (
            Band::A,
            &[&READY[..5], &[no(A_A), ID]].concat(),
            &[DL, has(B_B), A_A],
        ),
        (Band::B, &[&LENT[..5], &[no(A_B), ID]].concat(), &[]),
        (
            Band::A,
            &[&begun[..], &SHOWS_BOTH[..2], &[no(TAKES_CHANGES[1]), ID]].concat(),
            &[],
        ),
        (Band::A, &[&one[..], &[no(SHOW_BOTH), ID]].concat(), &[]),
        (
            Band::A,
            &[&both[..], &[no(B_B), ID]].concat(),
            &[&[DL][..], &SHOWS_ONE].concat(),
        ),
        (
            Band::A,
            &[&both[..], &[B_B, no(A_A), ID]].concat(),
            &[&[DL, A_A][..], &SHOWS_ONE].concat(),
        ),
        // It does not pause APRS mode, which someone else turns off then. So it
        // stays off.
        (
            Band::A,
            &[&one[..], &not_paused].concat(),
            &[&[DL, ("TN", "TN 0,1\r")][..], &SHOWS_ONE[1..]].concat(),
        ),
        // It goes on refusing them for a while.
        (
            Band::A,
            &[&READY[..5], &[no(A_A), ID]].concat(),
            &[&not_yet[..], &not_yet, &[DL, has(B_B), A_A]].concat(),
        ),
    ] {
        let mut radio = identified(&[asked, put_back, &[GW]].concat()).await?;
        let refused = radio.transmit(band).await;
        assert!(is_not_available(&refused), "{refused:?}");
        assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
        assert_all_sent(radio);
    }
    Ok(())
}

/// The radio sends a packet right after the end. That is over soon.
#[tokio::test(start_paused = true)]
async fn receive_waits_until_the_radio_takes_the_control_band_back() -> TestResult {
    let refused = NOT_TAKEN_BACK.repeat(3);
    let script = [&LENT[..], &[RX], &refused, &GIVEN_BACK].concat();
    let mut radio = identified(&script).await?;
    radio.transmit(Band::B).await?;
    let started = Instant::now();
    radio.receive().await?;
    assert_eq!(started.elapsed(), 3 * TRANSMISSION_POLL_INTERVAL);
    assert_all_sent(radio);
    Ok(())
}

/// The radio goes on transmitting something else after the end, for longer than
/// a packet takes.
#[tokio::test(start_paused = true)]
async fn what_the_radio_refuses_at_the_end_is_put_back_later() -> TestResult {
    let level = ("SM 0", "SM 0,0\r");
    let refused = NOT_TAKEN_BACK.repeat(tries_in(PACKET_LIMIT)?);
    let ended = [&LENT[..], &[RX], &refused].concat();

    let next = [&NOT_TAKEN_BACK[..], &[level], &GIVEN_BACK, &[level, level]].concat();
    let mut radio = identified(&[&ended[..], &next].concat()).await?;
    radio.transmit(Band::B).await?;
    let started = Instant::now();
    radio.receive().await?;
    assert_eq!(started.elapsed(), PACKET_LIMIT);
    for _reading in 0..3 {
        let _level = radio.get_smeter(Band::A).await?;
    }
    // A method tries once.
    assert_eq!(started.elapsed(), PACKET_LIMIT);
    assert_all_sent(radio);

    // No method follows when the connection is closed, so that waits.
    let later = [&NOT_TAKEN_BACK.repeat(2)[..], &GIVEN_BACK].concat();
    let mut radio = identified(&[&ended[..], &later].concat()).await?;
    radio.transmit_for(Band::B, Duration::ZERO).await?;
    let started = Instant::now();
    radio.close().await?;
    assert_eq!(started.elapsed(), 2 * TRANSMISSION_POLL_INTERVAL);
    Ok(())
}

/// The radio goes on transmitting something else for a long time.
#[tokio::test(start_paused = true)]
async fn closing_does_not_wait_forever() -> TestResult {
    let tries = tries_in(PACKET_LIMIT)? + tries_in(TRANSMISSION_LIMIT)?;
    let script = [&LENT[..], &[RX], &NOT_TAKEN_BACK.repeat(tries)].concat();
    let mut radio = identified(&script).await?;
    radio.transmit_for(Band::B, Duration::ZERO).await?;
    let started = Instant::now();
    let closed = radio.close().await;
    assert!(is_not_available(&closed), "{closed:?}");
    assert_eq!(started.elapsed(), TRANSMISSION_LIMIT);
    Ok(())
}

/// The radio goes on transmitting, and takes no change meanwhile.
#[tokio::test(start_paused = true)]
async fn closing_leaves_a_transmission_alone_that_was_only_begun() -> TestResult {
    let mut radio = identified(&LENT).await?;
    radio.transmit(Band::B).await?;
    let started = Instant::now();
    // The script has nothing more, so a command would fail.
    radio.finish().await?;
    radio.close().await?;
    assert_eq!(started.elapsed(), Duration::ZERO);
    Ok(())
}

/// Someone selects a band or shows one of them alone, while the radio transmits
/// or a packet follows. That stays.
#[tokio::test(start_paused = true)]
async fn what_someone_has_selected_meanwhile_is_left_alone() -> TestResult {
    let one_was_shown = [&[has(B_B), ONE_IS_SHOWN][..], &SHOWS_BOTH, &LENT[2..]].concat();
    for (begun, after) in [
        (&LENT[..], &[ONE_IS_SHOWN][..]),
        (&LENT, &[DL, has(B_B)]),
        (&LENT, &[DL, has(B_A)]),
        (&LENT, &[&NOT_TAKEN_BACK[..], &[ONE_IS_SHOWN]].concat()),
        (&LENT, &[&NOT_TAKEN_BACK[..], &[DL, has(B_B)]].concat()),
        (&one_was_shown, &[ONE_IS_SHOWN]),
    ] {
        let script = [begun, &[RX], after, &[("SM 0", "SM 0,0\r")]].concat();
        let mut radio = identified(&script).await?;
        radio.transmit_for(Band::B, Duration::ZERO).await?;
        let _level = radio.get_smeter(Band::A).await?;
        radio.finish().await?;
        assert_all_sent(radio);
    }
    Ok(())
}

/// The radio has not answered when the control band was to be put back. A
/// program that goes on can call any method, and one that ends this.
#[tokio::test(start_paused = true)]
async fn finish_puts_back_what_was_not_answered() -> TestResult {
    let unanswered = [&LENT[..], &[RX, DL, has(A_B), ("BC 1,1", "")], &SILENT].concat();
    for then in [
        &[&[ID][..], &GIVEN_BACK].concat()[..],
        // The radio has carried it out.
        &[ID, DL, has(B_B)],
    ] {
        let mut radio = identified(&[&unanswered[..], then].concat()).await?;
        let failed = radio.transmit_for(Band::B, Duration::ZERO).await;
        assert!(matches!(failed, Err(Error::Timeout { .. })), "{failed:?}");
        radio.finish().await?;
        radio.finish().await?;
        assert_all_sent(radio);
    }

    let mut radio = identified(&[&unanswered[..], &SILENT].concat()).await?;
    let failed = radio.transmit_for(Band::B, Duration::ZERO).await;
    assert!(matches!(failed, Err(Error::Timeout { .. })), "{failed:?}");
    let silent = radio.close().await;
    assert!(matches!(silent, Err(Error::Timeout { .. })), "{silent:?}");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn nothing_is_transmitted_with_unknown_firmware() -> TestResult {
    let mut radio = connected(&[ID, ("FV", "FV 1.00\r"), ("TY", "TY K,2,1\r")]);
    let refused = radio.transmit(Band::A).await;
    assert!(
        matches!(refused, Err(Error::UnsupportedWriteTarget { .. })),
        "{refused:?}"
    );
    assert_all_sent(radio);
    Ok(())
}

/// The changes that find out whether the radio transmits: each sends back what
/// the radio has just answered.
const CHANGES: [[(&str, &str); 2]; 3] = [
    [LEVEL, SAME_LEVEL],
    [("VD", "VD 2\r"), ("VD 2", "VD 2\r")],
    [("GP", "GP 1,0\r"), ("GP 1,0", "GP 1,0\r")],
];

/// The radio refuses such a change, and once more after a moment.
const fn refuses(change: [(&'static str, &'static str); 2]) -> [(&'static str, &'static str); 5] {
    let [reading, change] = change;
    [reading, no(change), ID, no(change), ID]
}

/// The radio refuses all of them.
fn refuses_every_change() -> Vec<(&'static str, &'static str)> {
    CHANGES.map(refuses).concat()
}

/// While the radio transmits, it names the band as its PTT band. A call over
/// the gateway is one on band A.
#[tokio::test(start_paused = true)]
async fn the_band_that_transmits_is_the_one_that_the_radio_names() -> TestResult {
    let [direct, terminal] = ["GW 1\r", "GW 2\r"].map(|reply| ("GW", reply));
    for (gateway, roles, band) in [
        (GW, A_A, Some(Band::A)),
        (GW, B_A, Some(Band::A)),
        (GW, A_B, Some(Band::B)),
        (GW, B_B, Some(Band::B)),
        (direct, A_A, None),
        (terminal, B_A, None),
        (direct, B_B, Some(Band::B)),
        (terminal, A_B, Some(Band::B)),
    ] {
        let times = if gateway == GW || band.is_none() {
            1
        } else {
            2
        };
        let names = [has(roles)].repeat(times);
        let script = [&refuses_every_change()[..], &[gateway], &names].concat();
        let mut radio = identified(&script).await?;
        assert_eq!(radio.transmitting_band().await?, band, "{gateway:?}");
        assert_all_sent(radio);
    }
    Ok(())
}

/// A radio that takes one of the changes does not transmit. It can refuse the
/// others for other reasons.
#[tokio::test(start_paused = true)]
async fn a_radio_that_takes_a_change_transmits_on_no_band() -> TestResult {
    for refused in 0..CHANGES.len() {
        let (before, taken) = CHANGES.split_at(refused);
        let mut script = before
            .iter()
            .copied()
            .map(refuses)
            .collect::<Vec<_>>()
            .concat();
        script.extend(taken.first().into_iter().flatten());
        let mut radio = identified(&script).await?;
        assert_eq!(radio.transmitting_band().await?, None, "{refused} refused");
        assert_all_sent(radio);
    }
    Ok(())
}

/// It leaves a transmission of this program alone. When the time-out timer has
/// ended one, the next method puts back what that had changed.
#[tokio::test(start_paused = true)]
async fn a_transmission_goes_on_until_the_timer_has_ended_it() -> TestResult {
    let level = ("SM 0", "SM 0,0\r");
    let goes_on = [&refuses_every_change()[..], &[GW, has(A_B)]].concat();
    let has_ended = [&CHANGES[0][..], &GIVEN_BACK, &[level]].concat();
    let script = [&LENT[..], &goes_on, &goes_on, &has_ended].concat();
    let mut radio = identified(&script).await?;
    radio.transmit(Band::B).await?;
    assert_eq!(radio.transmitting_band().await?, Some(Band::B));
    assert_eq!(radio.transmitting_band().await?, Some(Band::B));
    assert_eq!(radio.transmitting_band().await?, None);
    let _level = radio.get_smeter(Band::A).await?;
    assert_all_sent(radio);
    Ok(())
}

/// How long [`slow`] takes for every answer.
const DELAY: Duration = Duration::from_millis(200);

/// A radio that can transmit on band A.
fn slow() -> Bench {
    let bench = Bench::new();
    bench.deliver(DELAY, usize::MAX);
    for (command, reply) in [&READY[..], &BEGINS, &[RX]].concat() {
        bench.show(command, [reply.trim_end()]);
    }
    bench
}

/// When the radio got `TX` and `RX`.
fn transmitted(bench: &Bench) -> Option<(Duration, Duration)> {
    let heard = bench.heard_at();
    let time_of = |command: &str| {
        let mut sent = heard.iter().filter(|(_, heard)| heard == command);
        sent.next().map(|(time, _)| *time)
    };
    Some((time_of("TX")?, time_of("RX")?))
}

/// The time that the commands before `TX` take does not count, and those that
/// follow it are a part of the transmission.
#[tokio::test(start_paused = true)]
async fn transmit_for_lasts_as_long_as_it_says() -> TestResult {
    let looks = 5 * DELAY;
    for (duration, lasts) in [(1_100, 1_100), (1_000, 1_000), (100, 1_000), (0, 1_000)] {
        let bench = slow();
        let duration = Duration::from_millis(duration);
        bench.connect().transmit_for(Band::A, duration).await?;
        let (began, ended) = transmitted(&bench).ok_or("nothing was transmitted")?;
        assert_eq!(ended, began + DELAY + Duration::from_millis(lasts));
        assert!(ended >= began + DELAY + looks, "without a look");
    }
    Ok(())
}

/// The checks take time that does not count for a time limit in the stop.
#[tokio::test(start_paused = true)]
async fn stop_is_first_asked_right_before_the_transmission() -> TestResult {
    let bench = slow();
    let started = Instant::now();
    let mut asked = None;
    let stop = async {
        asked = Some(started.elapsed());
        tokio::time::sleep(9 * DELAY).await;
    };
    let time = bench.connect().transmit_until(Band::A, stop).await?;
    let (began, ended) = transmitted(&bench).ok_or("nothing was transmitted")?;
    assert_eq!(asked, Some(began));
    assert_eq!(ended, began + 9 * DELAY);
    assert_eq!(time, Some(8 * DELAY), "from the answer to TX");
    Ok(())
}

/// The checks take some time, and the stop comes meanwhile. The radio does not
/// transmit then, and gets everything back that was changed for that. An
/// earlier transmission ends, too.
#[tokio::test(start_paused = true)]
async fn a_stop_during_the_checks_keeps_the_radio_off_the_air() -> TestResult {
    let shows_both = [&[has(B_B), ONE_IS_SHOWN][..], &SHOWS_BOTH, &LENT[2..10]].concat();
    let shows_one = [&[DL, B_B][..], &SHOWS_ONE].concat();
    for (band, checks, after) in [
        (Band::A, &READY[..], &[][..]),
        (Band::B, &LENT[..10], &GIVEN_BACK),
        (Band::B, &shows_both, &shows_one),
    ] {
        let mut radio = identified(&[checks, after, &[GW]].concat()).await?;
        let stop = tokio::time::sleep(Duration::from_millis(1));
        let time = radio.transmit_until(band, stop).await?;
        assert_eq!(time, None);
        assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
        assert_all_sent(radio);
    }

    let begun = [&READY[..], &BEGINS].concat();
    let mut radio = identified(&[&begun[..], &READY, &[RX, GW]].concat()).await?;
    radio.transmit(Band::A).await?;
    let time = radio.transmit_until(Band::A, ready(())).await?;
    assert_eq!(time, None);
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);
    Ok(())
}

/// The radio does not transmit, but `RX` makes sure of it.
#[tokio::test(start_paused = true)]
async fn receive_follows_a_refused_transmit_at_once() -> TestResult {
    let script = [
        &READY[..],
        &[("TX", "N\r"), ID, RX],
        &READY,
        &[("TX", "?\r"), ID, RX],
        &[GW],
    ]
    .concat();
    let mut radio = identified(&script).await?;
    let refused = timeout(
        Duration::from_secs(1),
        radio.transmit_until(Band::A, pending()),
    )
    .await?;
    assert!(is_not_available(&refused), "{refused:?}");
    let refused = radio.transmit(Band::A).await;
    assert!(is_rejected(&refused), "{refused:?}");
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);
    Ok(())
}

/// The radio still transmits for the first call and takes no change, and `TX`
/// is not sent again.
#[tokio::test(start_paused = true)]
async fn an_error_before_transmit_ends_an_earlier_transmission() -> TestResult {
    let refused = [has(A_A), DL, PT, no(B_A), ID];
    let unanswered = [&[("GW", "")], &SILENT[..]].concat();
    for (band, answers) in [(Band::B, &refused[..]), (Band::A, &unanswered)] {
        // After the end there is nothing to end any more.
        let then = [RX, GW, has(A_A), ONE_IS_SHOWN];
        let mut radio = identified(&[&READY[..], &BEGINS, answers, &then].concat()).await?;
        radio.transmit(Band::A).await?;
        let again = radio.transmit(band).await;
        assert!(
            if band == Band::B {
                is_not_available(&again)
            } else {
                matches!(again, Err(Error::Timeout { .. }))
            },
            "{again:?}"
        );
        assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
        let other = radio.transmit_until(Band::B, pending()).await;
        assert!(matches!(other, Err(Error::BandHidden { .. })), "{other:?}");
        assert_all_sent(radio);
    }

    let lost = [&[("RX", "")], &SILENT[..], &[RX, GW]].concat();
    let mut radio = identified(&[&READY[..], &BEGINS, &refused, &lost].concat()).await?;
    radio.transmit(Band::A).await?;
    let again = radio.transmit(Band::B).await;
    let Err(Error::ReleaseUnconfirmed { transmit, .. }) = again else {
        return Err(format!("expected ReleaseUnconfirmed, got {again:?}").into());
    };
    let reason = transmit.ok_or("nothing says why it was to end")?;
    assert!(
        matches!(
            *reason,
            Error::Protocol(ProtocolError::NotAvailable {
                command: CommandName::Bc
            })
        ),
        "{reason:?}"
    );
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);
    Ok(())
}

/// The control band of before is put back before anything else, so a second
/// call that is refused ends the first one, too.
#[tokio::test(start_paused = true)]
async fn a_second_transmission_ends_one_that_has_changed_the_control_band() -> TestResult {
    let second = [&NOT_TAKEN_BACK[..], &[RX], &GIVEN_BACK, &[GW]].concat();
    let mut radio = identified(&[&LENT[..], &second].concat()).await?;
    radio.transmit(Band::B).await?;
    let again = radio.transmit(Band::B).await;
    assert!(is_not_available(&again), "{again:?}");
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);

    // The time-out timer has ended the first one.
    let script = [&LENT[..], &GIVEN_BACK, &LENT, &[RX], &GIVEN_BACK].concat();
    let mut radio = identified(&script).await?;
    radio.transmit(Band::B).await?;
    radio.transmit_for(Band::B, Duration::ZERO).await?;
    assert_all_sent(radio);
    Ok(())
}

/// The `?` was for a line of another program, or the radio has carried out `TX`
/// twice and refused it once. It does transmit.
#[tokio::test(start_paused = true)]
async fn a_refusal_in_front_of_the_answer_does_not_leave_the_radio_transmitting() -> TestResult {
    // The answer to the `ID` comes late, so `TY` follows the next refusal.
    let still = [LEVEL, no(SAME_LEVEL), TYPE];
    for refusal in ["?\r", "N\r"] {
        let answers = [("TX", refusal), ("ID", "TX 0\rID TM-D750\r")];
        let script = [&READY[..], &answers, &BEGINS[1..3], &still, &[RX]].concat();
        let mut radio = identified(&script).await?;
        radio.transmit_for(Band::A, Duration::ZERO).await?;
        assert_all_sent(radio);
    }
    Ok(())
}

/// The radio answers nothing, or only what follows `TX`, or a band that it does
/// not have.
#[tokio::test(start_paused = true)]
async fn receive_follows_a_transmit_whose_answer_is_unknown() -> TestResult {
    let lost = ("TX", "");
    for answers in [
        &[&[lost], &SILENT[..]].concat()[..],
        &[lost, ID, TYPE],
        &[("TX", "TX 2\r")],
    ] {
        let script = [&READY[..], answers, &[RX, GW]].concat();
        let mut radio = identified(&script).await?;
        let result = radio.transmit_until(Band::A, pending()).await;
        assert!(
            matches!(
                result,
                Err(Error::Timeout {
                    operation: TimeoutOperation::Command(CommandName::Tx),
                    ..
                } | Error::Protocol(ProtocolError::FieldParse { .. }))
            ),
            "{result:?}"
        );
        assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
        assert_all_sent(radio);
    }
    Ok(())
}

/// In DV and DR the radio waits for the end of the call before it answers `RX`,
/// and for seven seconds at most.
#[tokio::test(start_paused = true)]
async fn the_answer_to_receive_has_more_time_than_others() -> TestResult {
    for (delay, answered) in [(7900, true), (8100, false)] {
        let answered_later = [("RX", ""), ID, ID, ID];
        let mut radio = identified(&[&READY[..], &BEGINS, &answered_later].concat()).await?;
        radio.set_timeout(Duration::from_millis(100));
        radio.transmit(Band::A).await?;
        radio
            .transport
            .queue_read_delayed(b"RX\r", Duration::from_millis(delay));
        let result = radio.receive().await;
        if answered {
            result?;
        } else {
            assert!(
                matches!(
                    result,
                    Err(Error::Timeout {
                        operation: TimeoutOperation::Command(CommandName::Rx),
                        timeout: RELEASE_TIMEOUT,
                    })
                ),
                "{result:?}"
            );
        }
        assert_all_sent(radio);
    }
    Ok(())
}

/// Just after another program has changed the volume, the radio can put `RX`
/// aside and go on transmitting. It carries that out with the next command.
#[tokio::test(start_paused = true)]
async fn a_receive_that_was_put_aside_ends_the_transmission_soon() -> TestResult {
    for after_it in [
        &[("ID", "RX\rID TM-D750\r")][..],
        // Its answer went to the port of the other program.
        &[ID, RX],
    ] {
        let script = [&READY[..], &BEGINS, &[("RX", "")], after_it].concat();
        let mut radio = identified(&script).await?;
        radio.transmit(Band::A).await?;
        let started = Instant::now();
        radio.receive().await?;
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "{:?}",
            started.elapsed()
        );
        assert_all_sent(radio);
    }
    Ok(())
}

/// Only this error says that the radio may transmit, and then the next method
/// tries once to end that, before anything else. So does one that is to begin
/// another transmission.
#[tokio::test(start_paused = true)]
async fn an_unanswered_receive_is_sent_again_by_the_next_method() -> TestResult {
    let lost = ("RX", "");
    let unconfirmed = [&BEGINS[..], &[lost], &SILENT].concat();
    let unanswered = [&[("TX", "")], &SILENT[..], &[lost]].concat();
    for (answers, is_transmitting, transmits_again) in [
        (&unconfirmed, true, false),
        (&unconfirmed, true, true),
        (&unanswered, false, false),
        (&unanswered, false, true),
    ] {
        let then = [lost, RX, GW];
        let mut radio = identified(&[&READY[..], answers, &then].concat()).await?;
        let first = radio.transmit_for(Band::A, Duration::ZERO).await;
        let Err(Error::ReleaseUnconfirmed { transmit, .. }) = &first else {
            return Err(format!("expected ReleaseUnconfirmed, got {first:?}").into());
        };
        assert_eq!(transmit.is_none(), is_transmitting, "{first:?}");
        let before = radio.transport.writes().len();
        let second = if transmits_again {
            radio.transmit(Band::A).await
        } else {
            radio.get_dv_gateway_mode().await.map(|_mode| ())
        };
        assert!(
            matches!(
                second,
                Err(Error::ReleaseUnconfirmed { transmit: None, .. })
            ),
            "{second:?}"
        );
        assert_eq!(radio.transport.writes().len(), before + 1, "{second:?}");
        assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
        assert_all_sent(radio);
    }
    Ok(())
}

/// The program has begun the transmission with a call of its own.
#[tokio::test(start_paused = true)]
async fn a_dropped_or_unanswered_receive_is_sent_by_the_next_method() -> TestResult {
    let script = [&READY[..], &BEGINS, &[RX, ("SM 0", "SM 0,0\r")]].concat();
    let mut radio = identified(&script).await?;
    radio.transmit(Band::A).await?;
    let before = radio.transport.writes().len();
    let dropped = timeout(Duration::ZERO, radio.receive()).await;
    assert!(dropped.is_err(), "{dropped:?}");
    assert_eq!(radio.transport.writes().len(), before, "too early");
    let _level = radio.get_smeter(Band::A).await?;
    assert_all_sent(radio);

    let lost = [&[("RX", "")], &SILENT[..], &[RX], IDENTITY].concat();
    let mut radio = identified(&[&READY[..], &BEGINS, &lost].concat()).await?;
    radio.transmit(Band::A).await?;
    let unanswered = radio.receive().await;
    assert!(
        matches!(unanswered, Err(Error::Timeout { .. })),
        "{unanswered:?}"
    );
    let _identity = radio.identify().await?;
    assert_all_sent(radio);
    Ok(())
}

/// `RX` is refused together with what a stopped program has left at the port.
#[tokio::test(start_paused = true)]
async fn a_refused_receive_is_sent_again_once() -> TestResult {
    let mut radio = connected(&[
        ("RX", "?\r"),
        ID,
        RX,
        ("RX", "N\r"),
        ID,
        RX,
        ("RX", "N\r"),
        ID,
        ("RX", "N\r"),
        ID,
    ]);
    radio.receive().await?;
    radio.receive().await?;
    let refused = radio.receive().await;
    assert!(is_not_available(&refused), "{refused:?}");
    assert_all_sent(radio);
    Ok(())
}

/// Until a dropped transmission has begun, and a little longer.
const BEGUN: Duration = Duration::from_millis(200);

/// Transmit on band A until something that never happens, and drop the future
/// after [`BEGUN`]. The radio answers with `begins` until then.
async fn drop_a_transmission(
    begins: Script<'_>,
    then: Script<'_>,
) -> Result<Radio<MockTransport>, Box<dyn std::error::Error>> {
    let mut radio = identified(&[&READY[..], begins, then].concat()).await?;
    let dropped = timeout(BEGUN, radio.transmit_until(Band::A, pending())).await;
    assert!(dropped.is_err(), "{dropped:?}");
    Ok(radio)
}

#[tokio::test(start_paused = true)]
async fn the_next_method_ends_a_dropped_transmission() -> TestResult {
    let mut radio = drop_a_transmission(&BEGINS, &[RX, ("SM 0", "SM 0,0\r")]).await?;
    let _level = radio.get_smeter(Band::A).await?;
    assert_all_sent(radio);

    let mut radio = drop_a_transmission(&BEGINS, &[&[RX], IDENTITY].concat()).await?;
    let _identity = radio.identify().await?;
    assert_all_sent(radio);

    let mut radio = drop_a_transmission(&BEGINS, &[RX]).await?;
    radio.receive().await?;
    assert_all_sent(radio);

    let again = [&[RX], &READY[..], &BEGINS].concat();
    let mut radio = drop_a_transmission(&BEGINS, &again).await?;
    radio.transmit(Band::A).await?;
    assert_all_sent(radio);

    // Also one that has something to return without asking the radio.
    let position = "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47\r\nTX 0\r";
    let begins = [&[("TX", position)], &BEGINS[1..]].concat();
    let mut radio = drop_a_transmission(&begins, &[RX]).await?;
    let _position = radio.next_output().await?;
    assert_all_sent(radio);

    // The end of KISS mode takes longer, so this comes before it.
    let mut radio = drop_a_transmission(&BEGINS, &[RX]).await?;
    radio.transport.expect(b"\xC0\xFF\xC0", b"");
    for (command, reply) in [("RX", "?\r"), ID, RX, ("TN", "TN 0,1\r")] {
        let command = format!("{command}\r").into_bytes();
        radio.transport.expect(command, reply.as_bytes());
    }
    radio.end_kiss().await?;
    assert_all_sent(radio);

    // Closing the connection does it too, and says so when it does not work.
    let mut radio = drop_a_transmission(&BEGINS, &[RX]).await?;
    radio.finish().await?;
    assert_all_sent(radio);
    let radio = drop_a_transmission(&BEGINS, &[RX]).await?;
    radio.close().await?;
    let radio = drop_a_transmission(&BEGINS, &[&[("RX", "")], &SILENT[..]].concat()).await?;
    let closed = radio.close().await;
    assert!(
        matches!(closed, Err(Error::ReleaseUnconfirmed { .. })),
        "{closed:?}"
    );
    Ok(())
}

/// The radio had not answered `TX` yet. Its answer comes before that to `RX`.
#[tokio::test(start_paused = true)]
async fn a_transmission_that_was_dropped_early_is_ended_too() -> TestResult {
    let answers = ("RX", "TX 0\rRX\r");
    let mut radio = drop_a_transmission(&[("TX", "")], &[answers, GW]).await?;
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);

    // Dropped before `TX` was sent, there is nothing to end.
    let mut radio = identified(&[("BC", "")]).await?;
    radio.transport.queue_read_delayed(b"BC 1,1\r", 2 * BEGUN);
    radio.transport.expect(b"GW\r", b"GW 0\r");
    let dropped = timeout(BEGUN, radio.transmit_until(Band::B, pending())).await;
    assert!(dropped.is_err(), "{dropped:?}");
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);
    Ok(())
}

/// The next method waits for the reply to the last change, and puts back what
/// was changed until then.
#[tokio::test(start_paused = true)]
async fn a_change_whose_answer_was_not_awaited_is_put_back() -> TestResult {
    let commands = |script: Script<'_>| {
        let commands = script.iter().map(|(command, _reply)| (*command).to_owned());
        commands.collect::<Vec<_>>()
    };
    let one = [&[DL][..], &SHOWS_ONE].concat();
    let one_with_b = [&[DL, B_B][..], &SHOWS_ONE].concat();
    for (sent, put_back) in [
        (&[SHOW_BOTH][..], &one),
        (&[SHOW_BOTH, TN], &one),
        (&[SHOW_BOTH, TN, PT], &one),
        (&[SHOW_BOTH, TN, PT, A_A], &one_with_b),
        (&[SHOW_BOTH, TN, PT, A_A, B_B], &one_with_b),
        (&[SHOW_BOTH, TN, PT, A_A, B_B, A_B], &one_with_b),
    ] {
        let bench = Bench::new();
        for (command, reply) in [has(B_B), ONE_IS_SHOWN, TN, PT, A_A, B_B, A_B] {
            bench.show(command, [reply.trim_end()]);
        }
        for (command, reply) in TAKES_CHANGES {
            bench.show(command, [reply.trim_end()]);
        }
        let mut radio = bench.connect();
        let _identity = radio.identify().await?;
        let _asked = bench.heard();

        let sent = [&[has(B_B), ONE_IS_SHOWN][..], &SHOWS_BOTH[..3], sent].concat();
        bench.deliver(DELAY, usize::MAX);
        let before_the_last = TNC_REST + DELAY * u32::try_from(sent.len() - 1)?;
        let transmits = radio.transmit_until(Band::B, pending());
        let dropped = timeout(before_the_last + DELAY / 2, transmits).await;
        assert!(dropped.is_err(), "{dropped:?}");
        assert_eq!(bench.heard(), commands(&sent));
        assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
        assert_eq!(bench.heard(), commands(&[&put_back[..], &[GW]].concat()));
    }
    Ok(())
}

/// The second one was dropped before its `TX`, and the first one still goes on.
#[tokio::test(start_paused = true)]
async fn a_second_transmission_that_is_dropped_ends_the_first_one() -> TestResult {
    let dropped = [("GW", ""), RX, ("SM 0", "SM 0,0\r")];
    let mut radio = identified(&[&READY[..], &BEGINS, &dropped].concat()).await?;
    radio.transmit(Band::A).await?;
    let dropped = timeout(BEGUN, radio.transmit_until(Band::A, pending())).await;
    assert!(dropped.is_err(), "{dropped:?}");
    let _level = radio.get_smeter(Band::A).await?;
    assert_all_sent(radio);
    Ok(())
}

/// The radio starts again after a reset and after the end of a session of
/// another connection, which ends its transmission. The connection takes no
/// command any more that could put something back.
#[tokio::test(start_paused = true)]
async fn after_a_start_of_the_radio_there_is_nothing_to_end() -> TestResult {
    let mut radio = identified(&[&READY[..], &BEGINS].concat()).await?;
    radio.transport.expect_eof(b"SR 0\r");
    radio.transmit(Band::A).await?;
    radio.reset(ResetKind::Vfo).await?;
    let refused = radio.transmit(Band::A).await;
    assert!(
        matches!(refused, Err(Error::Mcp(McpError::ConnectionRetired))),
        "{refused:?}"
    );
    radio.close().await?;

    let mut radio = drop_a_transmission(&BEGINS, &[]).await?;
    radio.transport.expect(b"E\r", b"\x06");
    radio.end_lost_session().await?;
    radio.close().await?;

    let refused = NOT_TAKEN_BACK.repeat(tries_in(PACKET_LIMIT)? + 1);
    let mut radio = identified(&[&LENT[..], &[RX], &refused].concat()).await?;
    radio.transport.expect_eof(b"SR 0\r");
    radio.transmit_for(Band::B, Duration::ZERO).await?;
    radio.reset(ResetKind::Vfo).await?;
    radio.close().await?;
    Ok(())
}

/// Programming mode only begins when the radio does not transmit, so its
/// time-out timer has ended the transmission. A call that is refused after that
/// mode leaves nothing to do either.
#[tokio::test(start_paused = true)]
async fn after_programming_mode_there_is_nothing_to_end() -> TestResult {
    // Programming mode reads the control band, so that is put back before.
    let begun_on_a = [&READY[..], &BEGINS].concat();
    for (band, begun, put_back) in [
        (Band::A, &begun_on_a[..], &[][..]),
        (Band::B, &LENT, &GIVEN_BACK),
    ] {
        let ended = [LEVEL, SAME_LEVEL];
        let entry = [("0M PROGRAM", "0M\r")];
        let mut radio = identified(&[begun, &ended, put_back, &entry].concat()).await?;
        radio.transport.expect(b"E", b"\x06");
        radio.transmit(band).await?;
        radio.enter_mcp().await?.exit().await?;
        for refused in [radio.transmit(band).await, radio.receive().await] {
            assert!(
                matches!(refused, Err(Error::Mcp(McpError::ConnectionRetired))),
                "{refused:?}"
            );
        }
        radio.close().await?;
    }
    Ok(())
}

/// The radio takes its squelch level, so it does not transmit. It refuses the
/// control band all the same, as it does while it stays on a busy priority
/// channel.
#[tokio::test(start_paused = true)]
async fn programming_mode_waits_until_the_control_band_is_back() -> TestResult {
    let begun = [&LENT[..], &[LEVEL, SAME_LEVEL], &NOT_TAKEN_BACK].concat();

    let entry = [
        &GIVEN_BACK[..],
        &[LEVEL, SAME_LEVEL, ("0M PROGRAM", "0M\r")],
    ]
    .concat();
    let mut radio = identified(&[&begun[..], &entry].concat()).await?;
    radio.transmit(Band::B).await?;
    let started = Instant::now();
    assert!(radio.enter_mcp().await?.is_ready());
    assert_eq!(started.elapsed(), TRANSMISSION_POLL_INTERVAL);
    assert_all_sent(radio);

    // It goes on refusing that for too long.
    let look = [
        &NOT_TAKEN_BACK[..],
        &[LEVEL],
        &NOT_TAKEN_BACK,
        &[SAME_LEVEL],
        &NOT_TAKEN_BACK,
    ];
    let looks = look.concat().repeat(tries_in(TRANSMISSION_LIMIT)? - 1);
    let mut radio = identified(&[&begun[..], &looks].concat()).await?;
    radio.transmit(Band::B).await?;
    let started = Instant::now();
    let refused = radio.enter_mcp().await.map(drop);
    assert!(is_not_available(&refused), "{refused:?}");
    assert_eq!(started.elapsed(), TRANSMISSION_LIMIT);
    assert!(!radio.may_be_in_programming_mode(), "it was not asked to");
    assert_all_sent(radio);
    Ok(())
}
