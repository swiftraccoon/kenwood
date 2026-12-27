//! Tests of transmitting: when `TX` is sent, and that `RX` always follows.

use std::future::{pending, ready};

use kenwood_transport::MockTransport;
use tokio::time::{Instant, timeout};

use super::exchange_tests::{
    IDENTITY, Script, assert_all_sent, connected, identified, is_not_available, is_rejected,
};
use super::*;
use crate::status::fixture::Bench;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Band A is the control and PTT band, and both bands are shown.
const ROLES: [(&str, &str); 2] = [("BC", "BC 0,0\r"), ("DL", "DL 0\r")];

const TX: (&str, &str) = ("TX", "TX 0\r");
const RX: (&str, &str) = ("RX", "RX\r");

#[tokio::test(start_paused = true)]
async fn transmit_begins_and_receive_ends() -> TestResult {
    // The answer to `TX` names the control band, whichever band transmits.
    for (roles, display, answer, band) in [
        ("BC 0,0\r", "DL 0\r", "TX 0\r", Band::A),
        ("BC 0,1\r", "DL 0\r", "TX 0\r", Band::B),
        ("BC 1,0\r", "DL 0\r", "TX 1\r", Band::A),
        ("BC 1,1\r", "DL 1\r", "TX 1\r", Band::B),
    ] {
        let mut radio = identified(&[
            ("BC", roles),
            ("DL", display),
            ("TX", answer),
            ("SM 0", "SM 0,0\r"),
            RX,
        ])
        .await?;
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
            let mut radio = identified(&[("BC", roles), ("DL", display)]).await?;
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
        let mut radio = identified(&[("BC", roles), ("DL", "DL 1\r")]).await?;
        let refused = radio.transmit(band).await;
        assert!(
            matches!(refused, Err(Error::PttBandHidden { ptt }) if ptt == band),
            "{refused:?}"
        );
        assert_all_sent(radio);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn nothing_is_transmitted_with_unknown_firmware() -> TestResult {
    let mut radio = connected(&[
        ("ID", "ID TM-D750\r"),
        ("FV", "FV 1.00\r"),
        ("TY", "TY K,2,1\r"),
    ]);
    let refused = radio.transmit(Band::A).await;
    assert!(
        matches!(refused, Err(Error::UnsupportedWriteTarget { .. })),
        "{refused:?}"
    );
    assert_all_sent(radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn transmit_for_lasts_as_long_as_it_says() -> TestResult {
    let mut radio = identified(&[&ROLES[..], &[TX, RX]].concat()).await?;
    let duration = Duration::from_millis(2300);
    let started = Instant::now();
    radio.transmit_for(Band::A, duration).await?;
    assert_eq!(started.elapsed(), duration);
    assert_all_sent(radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn stop_is_first_asked_while_the_radio_transmits() -> TestResult {
    let delay = Duration::from_millis(400);
    let bench = Bench::new();
    bench.deliver(delay, usize::MAX);
    for (command, reply) in [("BC", "BC 0,0"), ("TX", "TX 0"), ("RX", "RX")] {
        bench.show(command, [reply]);
    }
    let started = Instant::now();
    let mut stopped = None;
    let stop = async { stopped = Some(started.elapsed()) };
    bench.connect().transmit_until(Band::A, stop).await?;
    let heard = bench.heard_at();
    let sent = |command: &str| {
        let mut times = heard.iter().filter(|(_, heard)| heard == command);
        times.next().map(|(time, _)| *time)
    };
    assert_eq!(sent("TX").map(|time| time + delay), stopped);
    assert_eq!(sent("RX"), stopped);
    Ok(())
}

/// The radio does not transmit, but `RX` makes sure of it.
#[tokio::test(start_paused = true)]
async fn receive_follows_a_refused_transmit_at_once() -> TestResult {
    let script = [
        &ROLES[..],
        &[("TX", "N\r"), RX],
        &ROLES,
        &[("TX", "?\r"), ("ID", "ID TM-D750\r"), RX],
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

/// The `?` was for a line of another program, and the radio does transmit.
#[tokio::test(start_paused = true)]
async fn a_question_mark_for_another_line_does_not_leave_the_radio_transmitting() -> TestResult {
    let script = [
        &ROLES[..],
        &[("TX", "?\r"), ("ID", "TX 0\rID TM-D750\r"), RX],
    ]
    .concat();
    let mut radio = identified(&script).await?;
    radio.transmit_until(Band::A, ready(())).await?;
    assert_all_sent(radio);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn receive_follows_a_transmit_whose_answer_is_unknown() -> TestResult {
    for answer in ["", "TX 2\r"] {
        let script = [&ROLES[..], &[("TX", answer), RX, ("GW", "GW 0\r")]].concat();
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
        let mut radio = identified(&[&ROLES[..], &[TX, ("RX", "")]].concat()).await?;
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

/// Only this error says that the radio may transmit, and then the next method
/// tries to end that before anything else.
#[tokio::test(start_paused = true)]
async fn an_unanswered_receive_is_sent_again_by_the_next_method() -> TestResult {
    for answer in ["TX 0\r", ""] {
        let script = [
            &ROLES[..],
            &[("TX", answer), ("RX", ""), ("RX", ""), RX, ("GW", "GW 0\r")],
        ]
        .concat();
        let mut radio = identified(&script).await?;
        let first = radio.transmit_until(Band::A, ready(())).await;
        let Err(Error::ReleaseUnconfirmed { transmit, .. }) = &first else {
            return Err(format!("expected ReleaseUnconfirmed, got {first:?}").into());
        };
        assert_eq!(transmit.is_none(), !answer.is_empty(), "{first:?}");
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
        ("ID", "ID TM-D750\r"),
        RX,
        ("RX", "N\r"),
        RX,
        ("RX", "N\r"),
        ("RX", "N\r"),
    ]);
    radio.receive().await?;
    radio.receive().await?;
    let refused = radio.receive().await;
    assert!(is_not_available(&refused), "{refused:?}");
    assert_all_sent(radio);
    Ok(())
}

/// Transmit until something that never happens, and drop the future after
/// `after`.
async fn drop_a_transmission(
    transmit: (&str, &str),
    after: Duration,
    then: Script<'_>,
) -> Result<Radio<MockTransport>, Box<dyn std::error::Error>> {
    let mut radio = identified(&[&ROLES[..], &[transmit], then].concat()).await?;
    let dropped = timeout(after, radio.transmit_until(Band::A, pending())).await;
    assert!(dropped.is_err(), "{dropped:?}");
    Ok(radio)
}

#[tokio::test(start_paused = true)]
async fn the_next_method_ends_a_dropped_transmission() -> TestResult {
    let after = Duration::from_millis(50);
    let mut radio = drop_a_transmission(TX, after, &[RX, ("SM 0", "SM 0,0\r")]).await?;
    let _level = radio.get_smeter(Band::A).await?;
    assert_all_sent(radio);

    let mut radio = drop_a_transmission(TX, after, &[&[RX], IDENTITY].concat()).await?;
    let _identity = radio.identify().await?;
    assert_all_sent(radio);

    let mut radio = drop_a_transmission(TX, after, &[RX]).await?;
    radio.receive().await?;
    assert_all_sent(radio);

    // Closing the connection does it too, and says so when it does not work.
    let radio = drop_a_transmission(TX, after, &[RX]).await?;
    radio.close().await?;
    let radio = drop_a_transmission(TX, after, &[("RX", "")]).await?;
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
    let after = Duration::from_millis(50);
    let answers = ("RX", "TX 0\rRX\r");
    let mut radio = drop_a_transmission(("TX", ""), after, &[answers, ("GW", "GW 0\r")]).await?;
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);

    // Dropped before `TX` was sent, there is nothing to end.
    let mut radio = identified(&[("BC", "")]).await?;
    radio.transport.queue_read_delayed(b"BC 0,0\r", 2 * after);
    radio.transport.expect(b"GW\r", b"GW 0\r");
    let dropped = timeout(after, radio.transmit_until(Band::A, pending())).await;
    assert!(dropped.is_err(), "{dropped:?}");
    assert_eq!(radio.get_dv_gateway_mode().await?, DvGatewayMode::Off);
    assert_all_sent(radio);
    Ok(())
}
