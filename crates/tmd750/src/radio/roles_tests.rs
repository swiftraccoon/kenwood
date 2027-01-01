//! Tests of the control band, the PTT band and the bands that are shown.

use tokio::time::Instant;

use super::exchange::SCAN_END;
use super::exchange_tests::{ID, assert_all_sent, connected, identified, is_not_available};
use super::programming::TRANSMISSION_POLL_INTERVAL;
use super::tnc::TNC_REST;
use super::transmit::PACKET_LIMIT;
use super::*;
use crate::types::{BandControl, BandDisplay};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A command with what the radio answers.
type Exchange = (&'static str, &'static str);

/// The radio takes these roles: the control band, and then the PTT band.
pub(super) const A_A: Exchange = ("BC 0,0", "BC 0,0\r");
pub(super) const A_B: Exchange = ("BC 0,1", "BC 0,1\r");
pub(super) const B_A: Exchange = ("BC 1,0", "BC 1,0\r");
pub(super) const B_B: Exchange = ("BC 1,1", "BC 1,1\r");

/// The radio is asked for its roles, and names these.
pub(super) const fn has(roles: Exchange) -> Exchange {
    ("BC", roles.1)
}

pub(super) const BOTH_ARE_SHOWN: Exchange = ("DL", "DL 0\r");
pub(super) const ONE_IS_SHOWN: Exchange = ("DL", "DL 1\r");
pub(super) const SHOW_BOTH: Exchange = ("DL 0", "DL 0\r");
pub(super) const SHOW_ONE: Exchange = ("DL 1", "DL 1\r");

/// The TNC is off.
const TN: Exchange = ("TN", "TN 0,0\r");
/// The beacon method is Manual, so no beacon holds a transmission.
pub(super) const PT: Exchange = ("PT", "PT 0\r");
/// The radio takes a change, so it does not transmit.
pub(super) const TAKES_CHANGES: [Exchange; 2] = [("VD", "VD 4\r"), ("VD 4", "VD 4\r")];
/// Both bands are shown for a moment. No transmission has just ended, and the
/// TNC is off before and after that.
pub(super) const SHOWS_BOTH: [Exchange; 5] =
    [TN, TAKES_CHANGES[0], TAKES_CHANGES[1], SHOW_BOTH, TN];
/// One band is shown again after that.
pub(super) const SHOWS_ONE: [Exchange; 4] = [TN, TAKES_CHANGES[0], TAKES_CHANGES[1], SHOW_ONE];

/// The radio refuses this command.
pub(super) const fn no(command: Exchange) -> Exchange {
    (command.0, "N\r")
}

const ON_BAND_A: BandControl = BandControl {
    control: Band::A,
    ptt: Band::A,
};
const PTT_ON_BAND_B: BandControl = BandControl {
    control: Band::A,
    ptt: Band::B,
};

/// The radio changes nothing when it gets the roles that it names, and those
/// can be wrong. So each role goes to the other band in between.
#[tokio::test(start_paused = true)]
async fn the_roles_are_set_whatever_the_radio_names() -> TestResult {
    // It has band A as PTT band already, and names the band of a packet.
    let still_names_b = ("BC 0,0", "BC 0,1\r");
    // The hidden band has both roles, and is shown in place of the other one.
    let takes_the_place = [&[has(B_B), TN][..], &TAKES_CHANGES, &[A_A]].concat();
    let moved = [&SHOWS_BOTH[..], &[B_B, A_A, BOTH_ARE_SHOWN], &SHOWS_ONE].concat();
    let one_named = [&[has(A_A)], &moved[..]].concat();
    let other_named = [&[has(A_B), still_names_b, ID], &moved[..]].concat();
    for (roles, display, script) in [
        (ON_BAND_A, BOTH_ARE_SHOWN, &[has(B_A), A_A][..]),
        (ON_BAND_A, BOTH_ARE_SHOWN, &[has(A_A), B_B, A_A]),
        (
            ON_BAND_A,
            BOTH_ARE_SHOWN,
            &[has(A_B), still_names_b, ID, B_B, A_A],
        ),
        (PTT_ON_BAND_B, BOTH_ARE_SHOWN, &[has(A_A), A_B]),
        (PTT_ON_BAND_B, BOTH_ARE_SHOWN, &[has(A_B), B_A, A_B]),
        (ON_BAND_A, ONE_IS_SHOWN, &takes_the_place),
        (ON_BAND_A, ONE_IS_SHOWN, &one_named),
        (ON_BAND_A, ONE_IS_SHOWN, &other_named),
    ] {
        // A packet can go out on either band before the radio is asked again.
        for named in [has(A_A), has(A_B)] {
            let script = [&[display], script, &[named]].concat();
            let mut radio = identified(&script).await?;
            radio.set_band_control(roles).await?;
            assert_all_sent(radio);
        }
    }
    Ok(())
}

/// A `TX` on a hidden band ends all answers.
#[tokio::test(start_paused = true)]
async fn a_hidden_band_does_not_become_the_ptt_band() -> TestResult {
    for (control, ptt) in [(Band::A, Band::B), (Band::B, Band::A)] {
        let mut radio = identified(&[ONE_IS_SHOWN]).await?;
        let set = radio.set_band_control(BandControl { control, ptt }).await;
        assert!(
            matches!(set, Err(Error::BandHidden { band }) if band == ptt),
            "{set:?}"
        );
        assert_all_sent(radio);
    }
    Ok(())
}

/// The control band is always named right, and the PTT band when it has just
/// changed.
#[tokio::test(start_paused = true)]
async fn other_roles_than_those_that_were_set_are_an_error() -> TestResult {
    let named = [BOTH_ARE_SHOWN, has(A_A), B_B];
    for script in [
        &[BOTH_ARE_SHOWN, has(B_B), ("BC 0,0", "BC 1,0\r"), ID][..],
        &[BOTH_ARE_SHOWN, has(B_B), A_A, has(B_A)],
        &[&named[..], &[("BC 0,0", "BC 0,1\r"), ID]].concat(),
    ] {
        let mut radio = identified(script).await?;
        let set = radio.set_band_control(ON_BAND_A).await;
        assert!(
            matches!(
                set,
                Err(Error::Protocol(
                    ProtocolError::EchoMismatch { .. } | ProtocolError::ReadbackMismatch { .. }
                ))
            ),
            "{set:?}"
        );
        assert_all_sent(radio);
    }
    Ok(())
}

/// The first change that the radio refuses ends the scan. Then it takes all of
/// them.
#[tokio::test(start_paused = true)]
async fn the_roles_are_set_after_a_scan() -> TestResult {
    for script in [
        &[
            BOTH_ARE_SHOWN,
            has(A_B),
            no(A_A),
            ID,
            BOTH_ARE_SHOWN,
            has(A_B),
            A_A,
            has(A_A),
        ][..],
        &[
            BOTH_ARE_SHOWN,
            has(A_A),
            B_B,
            no(A_A),
            ID,
            // The other band does not stay the control band.
            BOTH_ARE_SHOWN,
            has(B_B),
            A_A,
            BOTH_ARE_SHOWN,
            has(A_A),
            B_B,
            A_A,
            has(A_A),
        ],
    ] {
        let mut radio = identified(script).await?;
        let started = Instant::now();
        radio.set_band_control(ON_BAND_A).await?;
        assert_eq!(started.elapsed(), SCAN_END);
        assert_all_sent(radio);
    }

    let refused = [BOTH_ARE_SHOWN, has(A_B), no(A_A), ID].repeat(2);
    let mut radio = identified(&[&refused[..], &[("GW", "GW 0\r")]].concat()).await?;
    let set = radio.set_band_control(ON_BAND_A).await;
    assert!(is_not_available(&set), "{set:?}");
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);
    Ok(())
}

/// The radio refuses the second change each time, for example because it scans
/// again. The other band does not stay the control band then: the radio is
/// asked for a while, and by the next method after that.
#[tokio::test(start_paused = true)]
async fn a_lent_control_band_is_put_back_after_a_refusal() -> TestResult {
    let lent = [has(A_A), B_B, no(A_A), ID];
    let put_back = [BOTH_ARE_SHOWN, has(B_B), A_A];
    let waits = PACKET_LIMIT.as_millis() / TRANSMISSION_POLL_INTERVAL.as_millis();
    let refused = [BOTH_ARE_SHOWN, has(B_B), no(A_A), ID].repeat(1 + usize::try_from(waits)?);
    for (goes_on, takes) in [(&[][..], Duration::ZERO), (&refused, PACKET_LIMIT)] {
        for changes_display in [true, false] {
            // Only a change of the display waits for packets.
            let (first, rests) = if changes_display {
                (
                    [&[BOTH_ARE_SHOWN][..], &SHOWS_ONE[..3]].concat(),
                    2 * TNC_REST,
                )
            } else {
                (vec![BOTH_ARE_SHOWN], Duration::ZERO)
            };
            let lent = [&first[..], &lent].concat();
            let tries = [&lent[..], &put_back, &lent, goes_on, &put_back].concat();
            let script = [&tries[..], &[("GW", "GW 0\r")]].concat();
            let mut radio = identified(&script).await?;
            let started = Instant::now();
            let set = if changes_display {
                radio.set_band_display(BandDisplay::Single).await
            } else {
                radio.set_band_control(ON_BAND_A).await
            };
            assert!(is_not_available(&set), "{set:?}");
            assert_eq!(started.elapsed(), SCAN_END + rests + takes);
            assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
            assert_all_sent(radio);
        }
    }
    Ok(())
}

/// With one band shown, the radio makes the control band the PTT band, unless
/// it names that already. Then it can leave the hidden band the PTT band, and a
/// `TX` ends all answers.
#[tokio::test(start_paused = true)]
async fn the_band_that_is_shown_alone_becomes_the_ptt_band() -> TestResult {
    // Nothing comes between the look at the roles and the change of the display.
    let no_packet = [&[BOTH_ARE_SHOWN][..], &SHOWS_ONE[..3]].concat();
    let named_a = [&no_packet[..], &[has(A_A), B_B, A_A, SHOW_ONE]].concat();
    // The first look or the second change is refused, and that ends the scan.
    let scans = [
        BOTH_ARE_SHOWN,
        TN,
        TAKES_CHANGES[0],
        no(TAKES_CHANGES[1]),
        ID,
    ];
    let scans_later = [
        &no_packet[..],
        &[has(A_A), B_B, no(A_A), ID],
        // The other band does not stay the control band.
        &[BOTH_ARE_SHOWN, has(B_B), A_A],
    ];
    for (display, changes, after) in [
        (BandDisplay::Single, &named_a[..], ONE_IS_SHOWN),
        (
            BandDisplay::Single,
            &[&no_packet[..], &[has(B_A), SHOW_ONE]].concat(),
            ONE_IS_SHOWN,
        ),
        (BandDisplay::Single, &[ONE_IS_SHOWN], ONE_IS_SHOWN),
        (
            BandDisplay::Dual,
            &[&[ONE_IS_SHOWN][..], &SHOWS_BOTH[..4]].concat(),
            BOTH_ARE_SHOWN,
        ),
        (BandDisplay::Dual, &[BOTH_ARE_SHOWN], BOTH_ARE_SHOWN),
        (
            BandDisplay::Single,
            &[&scans[..], &named_a].concat(),
            ONE_IS_SHOWN,
        ),
        (
            BandDisplay::Single,
            &[&scans_later.concat()[..], &named_a].concat(),
            ONE_IS_SHOWN,
        ),
    ] {
        let mut radio = identified(&[changes, &[after]].concat()).await?;
        radio.set_band_display(display).await?;
        assert_all_sent(radio);
    }
    Ok(())
}

/// Nothing is sent to a radio with other firmware.
#[tokio::test(start_paused = true)]
async fn the_roles_of_a_radio_with_other_firmware_stay() -> TestResult {
    let unknown = [ID, ("FV", "FV 1.00\r"), ("TY", "TY K,2,1\r")];
    let mut radio = connected(&unknown);
    let roles = radio.set_band_control(ON_BAND_A).await;
    let display = radio.set_band_display(BandDisplay::Single).await;
    for refused in [roles, display] {
        assert!(
            matches!(refused, Err(Error::UnsupportedWriteTarget { .. })),
            "{refused:?}"
        );
    }
    assert_all_sent(radio);
    Ok(())
}
