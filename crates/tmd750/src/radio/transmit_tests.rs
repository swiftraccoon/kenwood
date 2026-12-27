//! Tests of transmitting: when `TX` is sent, and that `RX` always follows.

use std::future::{pending, ready};

use kenwood_transport::MockTransport;
use tokio::time::{Instant, timeout};

use super::exchange::TUNING_TIME;
use super::exchange_tests::{
    ID, IDENTITY, SILENT, Script, TYPE, assert_all_sent, connected, identified, is_not_available,
    is_rejected,
};
use super::*;
use crate::status::fixture::Bench;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const BC: (&str, &str) = ("BC", "BC 0,0\r");
const DL: (&str, &str) = ("DL", "DL 0\r");
const FQ: (&str, &str) = ("FQ 0", "FQ 0,0145000000\r");
/// The radio is ready to transmit on band A: nobody tunes it, band A is the
/// control and PTT band, and both bands are shown.
const READY: [(&str, &str); 7] = [BC, FQ, FQ, BC, DL, BC, FQ];
/// The same after another transmission.
const READY_AGAIN: [(&str, &str); 6] = [BC, FQ, BC, DL, BC, FQ];

const TX: (&str, &str) = ("TX", "TX 0\r");
const RX: (&str, &str) = ("RX", "RX\r");

/// What a radio with these answers to `BC` and `DL` is asked before `TX`, up to
/// the display.
fn asked<'a>(roles: &'a str, display: &'a str) -> Vec<(&'a str, &'a str)> {
    let control = if roles.starts_with("BC 0") {
        FQ
    } else {
        ("FQ 1", "FQ 1,0440000000\r")
    };
    let roles = ("BC", roles);
    vec![roles, control, control, roles, ("DL", display)]
}

#[tokio::test(start_paused = true)]
async fn transmit_begins_and_receive_ends() -> TestResult {
    // The answer to `TX` names the control band, whichever band transmits.
    for (roles, display, answer, band) in [
        ("BC 0,0\r", "DL 0\r", "TX 0\r", Band::A),
        ("BC 0,1\r", "DL 0\r", "TX 0\r", Band::B),
        ("BC 1,0\r", "DL 0\r", "TX 1\r", Band::A),
        ("BC 1,1\r", "DL 1\r", "TX 1\r", Band::B),
    ] {
        let mut script = asked(roles, display);
        script.extend_from_within(..2);
        script.extend([("TX", answer), ("SM 0", "SM 0,0\r"), RX]);
        let mut radio = identified(&script).await?;
        radio.transmit(band).await?;
        let _level = radio.get_smeter(Band::A).await?;
        radio.receive().await?;
        assert_all_sent(radio);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn nothing_is_transmitted_on_another_band_than_the_ptt_band() -> TestResult {
    for (roles, band, expected) in [
        ("BC 0,1\r", Band::A, Band::B),
        ("BC 1,0\r", Band::B, Band::A),
    ] {
        for display in ["DL 0\r", "DL 1\r"] {
            let mut radio = identified(&asked(roles, display)).await?;
            let refused = radio.transmit_for(band, Duration::from_secs(1)).await;
            assert!(
                matches!(refused, Err(Error::NotPttBand { band: named, ptt }) if named == band && ptt == expected),
                "{refused:?}"
            );
            assert_all_sent(radio);
        }
    }
    Ok(())
}

/// After a `TX` with a hidden PTT band the radio answers nothing until it is
/// switched off.
#[tokio::test(start_paused = true)]
async fn nothing_is_transmitted_on_a_hidden_band() -> TestResult {
    for (roles, band) in [("BC 0,1\r", Band::B), ("BC 1,0\r", Band::A)] {
        let mut radio = identified(&asked(roles, "DL 1\r")).await?;
        let refused = radio.transmit(band).await;
        assert!(
            matches!(refused, Err(Error::PttBandHidden { ptt }) if ptt == band),
            "{refused:?}"
        );
        assert_all_sent(radio);
    }
    Ok(())
}

/// Someone turns the dial, and then makes band B the PTT band. The roles are
/// read after the dial is at rest, so nothing goes out on the other band.
#[tokio::test(start_paused = true)]
async fn the_roles_are_read_when_nobody_tunes_the_radio_any_more() -> TestResult {
    let turned = ("FQ 0", "FQ 0,0145005000\r");
    let moved = ("BC", "BC 0,1\r");
    let mut radio = identified(&[BC, FQ, turned, turned, moved, DL]).await?;
    let started = Instant::now();
    let refused = radio.transmit(Band::A).await;
    assert!(
        matches!(refused, Err(Error::NotPttBand { ptt: Band::B, .. })),
        "{refused:?}"
    );
    assert_eq!(started.elapsed(), 2 * TUNING_TIME);
    assert_all_sent(radio);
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

/// How long [`slow`] takes for every answer.
const DELAY: Duration = Duration::from_millis(200);

/// A radio that can transmit on band A.
fn slow() -> Bench {
    let bench = Bench::new();
    bench.deliver(DELAY, usize::MAX);
    for (command, reply) in [
        ("BC", "BC 0,0"),
        ("FQ 0", "FQ 0,0145000000"),
        ("TX", "TX 0"),
        ("RX", "RX"),
    ] {
        bench.show(command, [reply]);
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

/// The time that the commands before `TX` take does not count.
#[tokio::test(start_paused = true)]
async fn transmit_for_lasts_as_long_as_it_says() -> TestResult {
    let bench = slow();
    let duration = Duration::from_millis(500);
    bench.connect().transmit_for(Band::A, duration).await?;
    let (began, ended) = transmitted(&bench).ok_or("nothing was transmitted")?;
    assert_eq!(ended, began + DELAY + duration);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn stop_is_first_asked_while_the_radio_transmits() -> TestResult {
    let bench = slow();
    let started = Instant::now();
    let mut stopped = None;
    let stop = async { stopped = Some(started.elapsed()) };
    bench.connect().transmit_until(Band::A, stop).await?;
    let (began, ended) = transmitted(&bench).ok_or("nothing was transmitted")?;
    assert_eq!(stopped, Some(began + DELAY));
    assert_eq!(stopped, Some(ended));
    Ok(())
}

/// The radio does not transmit, but `RX` makes sure of it.
#[tokio::test(start_paused = true)]
async fn receive_follows_a_refused_transmit_at_once() -> TestResult {
    let script = [
        &READY[..],
        &[("TX", "N\r"), ID, RX],
        &READY_AGAIN,
        &[("TX", "?\r"), ID, RX],
        &[("GW", "GW 0\r")],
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

/// The `?` was for a line of another program, or the radio has carried out `TX`
/// twice and refused it once. It does transmit.
#[tokio::test(start_paused = true)]
async fn a_refusal_in_front_of_the_answer_does_not_leave_the_radio_transmitting() -> TestResult {
    for refusal in ["?\r", "N\r"] {
        let answers = [("TX", refusal), ("ID", "TX 0\rID TM-D750\r"), RX];
        let mut radio = identified(&[&READY[..], &answers].concat()).await?;
        radio.transmit_until(Band::A, ready(())).await?;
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
        let script = [&READY[..], answers, &[RX, ("GW", "GW 0\r")]].concat();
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
        let answered_later = [TX, ("RX", ""), ID, ID, ID];
        let mut radio = identified(&[&READY[..], &answered_later].concat()).await?;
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
        let script = [&READY[..], &[TX, ("RX", "")], after_it].concat();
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
/// tries to end that before anything else.
#[tokio::test(start_paused = true)]
async fn an_unanswered_receive_is_sent_again_by_the_next_method() -> TestResult {
    let lost = ("RX", "");
    for (answers, is_transmitting) in [
        ([&[TX, lost], &SILENT[..]].concat(), true),
        ([&[("TX", "")], &SILENT[..], &[lost]].concat(), false),
    ] {
        let then = [lost, RX, ("GW", "GW 0\r")];
        let mut radio = identified(&[&READY[..], &answers, &then].concat()).await?;
        let first = radio.transmit_until(Band::A, ready(())).await;
        let Err(Error::ReleaseUnconfirmed { transmit, .. }) = &first else {
            return Err(format!("expected ReleaseUnconfirmed, got {first:?}").into());
        };
        assert_eq!(transmit.is_none(), is_transmitting, "{first:?}");
        let second = radio.get_dv_gateway_mode().await;
        assert!(
            matches!(
                second,
                Err(Error::ReleaseUnconfirmed { transmit: None, .. })
            ),
            "{second:?}"
        );
        assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
        assert_all_sent(radio);
    }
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

/// Transmit until something that never happens, and drop the future after
/// [`BEGUN`].
async fn drop_a_transmission(
    transmit: (&str, &str),
    then: Script<'_>,
) -> Result<Radio<MockTransport>, Box<dyn std::error::Error>> {
    let mut radio = identified(&[&READY[..], &[transmit], then].concat()).await?;
    let dropped = timeout(BEGUN, radio.transmit_until(Band::A, pending())).await;
    assert!(dropped.is_err(), "{dropped:?}");
    Ok(radio)
}

#[tokio::test(start_paused = true)]
async fn the_next_method_ends_a_dropped_transmission() -> TestResult {
    let mut radio = drop_a_transmission(TX, &[RX, ("SM 0", "SM 0,0\r")]).await?;
    let _level = radio.get_smeter(Band::A).await?;
    assert_all_sent(radio);

    let mut radio = drop_a_transmission(TX, &[&[RX], IDENTITY].concat()).await?;
    let _identity = radio.identify().await?;
    assert_all_sent(radio);

    let mut radio = drop_a_transmission(TX, &[RX]).await?;
    radio.receive().await?;
    assert_all_sent(radio);

    let mut radio = drop_a_transmission(TX, &[&[RX], &READY_AGAIN[..], &[TX]].concat()).await?;
    radio.transmit(Band::A).await?;
    assert_all_sent(radio);

    // Closing the connection does it too, and says so when it does not work.
    let radio = drop_a_transmission(TX, &[RX]).await?;
    radio.close().await?;
    let radio = drop_a_transmission(TX, &[&[("RX", "")], &SILENT[..]].concat()).await?;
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
    let mut radio = drop_a_transmission(("TX", ""), &[answers, ("GW", "GW 0\r")]).await?;
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);

    // Dropped before `TX` was sent, there is nothing to end.
    let mut radio = identified(&[("BC", "")]).await?;
    radio.transport.queue_read_delayed(b"BC 0,0\r", 2 * BEGUN);
    radio.transport.expect(b"GW\r", b"GW 0\r");
    let dropped = timeout(BEGUN, radio.transmit_until(Band::A, pending())).await;
    assert!(dropped.is_err(), "{dropped:?}");
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);
    Ok(())
}
