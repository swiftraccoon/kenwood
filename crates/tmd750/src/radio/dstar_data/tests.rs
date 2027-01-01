//! Tests of exchanging data: what the radio is asked before and after it gets
//! any, and what that says about the data.

use kenwood_transport::MockTransport;

use super::*;
use crate::radio::exchange_tests::{ID, Script, assert_all_sent, identified, is_not_available};
use crate::radio::programming::TRANSMISSION_POLL_INTERVAL;
use crate::radio::roles_tests::{
    A_A, A_B, B_A, B_B, BOTH_ARE_SHOWN, ONE_IS_SHOWN, PT, SHOWS_BOTH, SHOWS_ONE, has, no,
};
use crate::radio::transmit::PACKET_LIMIT;
use crate::status::fixture::Bench;

mod channel;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A command, and what the radio answers.
type Exchange = (&'static str, &'static str);

/// Band A is in DV, and the radio has a callsign.
const CHECKED: [Exchange; 3] = [
    ("MD 0", "MD 0,1\r"),
    ("DS", "DS 1\r"),
    ("DC 1", "DC 1,W1AW,D750\r"),
];
/// The radio takes a change of the other band, so it does not transmit.
const RESTS: [Exchange; 2] = [("PC 1", "PC 1,2\r"), ("PC 1,2", "PC 1,2\r")];
/// The radio refuses the change. The `ID` shows that the `N` is the answer to
/// it.
const REFUSES: [Exchange; 3] = [("PC 1", "PC 1,2\r"), ("PC 1,2", "N\r"), ID];
/// The same for data on band B.
const RESTS_FOR_B: [Exchange; 2] = [("PC 0", "PC 0,0\r"), ("PC 0,0", "PC 0,0\r")];
const REFUSES_FOR_B: [Exchange; 3] = [("PC 0", "PC 0,0\r"), ("PC 0,0", "N\r"), ID];
/// Band A receives nothing.
const FREE: Exchange = ("BY 0", "BY 0,0\r");
/// Band A receives a call.
const BUSY: Exchange = ("BY 0", "BY 0,1\r");
/// Its squelch is closed when nothing comes in.
const CLOSED: Exchange = ("SQ 0", "SQ 0,7\r");
/// The TNC is off.
const TN: Exchange = ("TN", "TN 0,0\r");
/// Band A becomes the PTT band.
const TAKES_BAND: [Exchange; 5] = [has(A_A), BOTH_ARE_SHOWN, PT, B_B, A_A];
/// Band A becomes the PTT band after a packet on band B.
const TAKES_IT_BACK: [Exchange; 5] = [has(A_B), BOTH_ARE_SHOWN, PT, B_B, A_A];
/// What band B is tuned to.
const TUNED: Exchange = ("FQ 1", "FQ 1,0439500000\r");
/// The radio drops what it has kept for band A, and takes data again.
const DROPS_KEPT: [Exchange; 6] = [
    ("VM 1", "VM 1,1\r"),
    TUNED,
    TN,
    ("VM 1,1", "VM 1,1\r"),
    CLOSED,
    ("SQ 0,7", "SQ 0,7\r"),
];

/// What the radio is asked before it gets data for band A, with `roles` for the
/// PTT band.
fn ready_with(roles: &[Exchange]) -> Vec<Exchange> {
    [&RESTS[..], &CHECKED, &[FREE], roles, &[FREE; 2]].concat()
}

fn ready() -> Vec<Exchange> {
    ready_with(&TAKES_BAND)
}

/// The same when the radio can have kept data. The band is still tuned as
/// before.
fn ready_again() -> Vec<Exchange> {
    ready_with(&[&TAKES_BAND[..], &DROPS_KEPT, &[BOTH_ARE_SHOWN, TUNED]].concat())
}

/// The radio sends `length` bytes on band A, as fast as it can.
fn sends(length: usize) -> Vec<Exchange> {
    let least = 650_000 + 1_666 * length;
    let looks = least.saturating_sub(680_000).div_ceil(100_000);
    [
        &[FREE; 2][..],
        &REFUSES,
        &[has(A_A)],
        &REFUSES.repeat(looks),
        &RESTS,
    ]
    .concat()
}

/// The radio does not send the data, and nothing says why.
const DROPS: [Exchange; 4] = [FREE, FREE, RESTS[0], RESTS[1]];

/// It sends a packet on band B, which is in FM, and drops the data.
const SENDS_PACKET: [Exchange; 7] = [
    FREE,
    FREE,
    REFUSES[0],
    REFUSES[1],
    REFUSES[2],
    has(A_B),
    ("MD 1", "MD 1,0\r"),
];

/// How often the radio is asked whether it still transmits, before data of five
/// bytes is taken to have blocked it.
const LOOKS: usize = 45;

/// The radio refuses every change for so long that it cannot be the data.
fn is_blocked() -> Vec<Exchange> {
    let looks = REFUSES.repeat(LOOKS);
    [&REFUSES[..], &[has(A_A)], &looks, &[has(A_A), CHECKED[0]]].concat()
}

/// It still does after that time.
fn is_still_blocked() -> Vec<Exchange> {
    let on_band_a = [has(A_A)];
    [
        &REFUSES[..],
        &on_band_a,
        &REFUSES,
        &on_band_a,
        &[CHECKED[0]],
    ]
    .concat()
}

/// A port that takes any data and has none.
fn quiet() -> MockTransport {
    let mut port = MockTransport::new();
    port.expect_any_write();
    port.pend_when_empty();
    port
}

/// A session with the data at `port`, and a radio that answers as in `script`.
async fn session(
    port: MockTransport,
    script: Script<'_>,
) -> Result<DataSession<MockTransport>, Error> {
    Ok(DataSession::new(port, identified(script).await?))
}

/// Check that the radio got every command of its script. Return the data that
/// it got, one entry for each write.
fn data_of(session: DataSession<MockTransport>) -> Vec<Vec<u8>> {
    let (port, radio) = session.into_parts();
    assert_all_sent(radio);
    port.writes().to_vec()
}

/// How often the radio is asked whether it transmits, until `limit` is over.
fn looks_within(limit: Duration) -> Result<usize, std::num::TryFromIntError> {
    usize::try_from(limit.as_millis() / LOOK_INTERVAL.as_millis() + 1)
}

/// How often data goes to a radio that does not send it.
fn tries() -> Result<usize, std::num::TryFromIntError> {
    let time = CALL_GAP + ON_THE_AIR;
    usize::try_from(CHANNEL_LIMIT.as_millis().div_ceil(time.as_millis()))
}

const fn is_blocked_error<V>(result: &Result<V, Error>) -> bool {
    matches!(result, Err(Error::DataBlocked { band: Band::A }))
}

#[tokio::test(start_paused = true)]
async fn a_radio_that_is_ready_gets_the_data() -> TestResult {
    let script = [ready(), sends(5)].concat();
    let mut session = session(quiet(), &script).await?;
    let began = Instant::now();
    session.send(Band::A, b"Hello").await?;
    assert_eq!(
        began.elapsed(),
        CALL_GAP + ON_THE_AIR + LOOK_INTERVAL,
        "it loses data that comes right after a call"
    );
    assert_eq!(data_of(session), [b"Hello"]);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn long_data_goes_out_in_several_calls() -> TestResult {
    let lengths = [MAX_CALL_BYTES, MAX_CALL_BYTES, 1];
    let script = lengths.map(|length| [ready(), sends(length)].concat());
    let data = (0..=u8::MAX).cycle().take(lengths.iter().sum());
    let data: Vec<u8> = data.collect();
    let mut long = session(quiet(), &script.concat()).await?;
    long.send(Band::A, &data).await?;
    let calls = data_of(long);
    let sent: Vec<usize> = calls.iter().map(Vec::len).collect();
    assert_eq!(sent, lengths);
    assert_eq!(calls.concat(), data);

    let mut empty = session(quiet(), &[]).await?;
    empty.send(Band::A, &[]).await?;
    assert!(data_of(empty).is_empty(), "nothing to send");
    Ok(())
}

/// The radio sends the data on its PTT band, and what it names as such can be
/// wrong. The control band and the display stay.
#[tokio::test(start_paused = true)]
async fn the_band_becomes_the_ptt_band() -> TestResult {
    let [_, slot, callsign] = CHECKED;
    let on_a = CHECKED;
    let on_b = [("MD 1", "MD 1,1\r"), slot, callsign];
    let in_dr = [
        ("MD 1", "MD 1,4\r"),
        ("DS", "DS 6\r"),
        ("DC 6", "DC 6,N0CALL,\r"),
    ];
    // The keys of the radio take such a memo.
    let odd_memo = [on_a[0], slot, ("DC 1", "DC 1,W1AW,A,B\r")];
    let dl = BOTH_ARE_SHOWN;
    let one_shown = [
        &[has(B_B), ONE_IS_SHOWN][..],
        &SHOWS_BOTH,
        &[PT, A_A, B_B, BOTH_ARE_SHOWN],
        &SHOWS_ONE,
    ]
    .concat();
    for (band, checked, changes, roles) in [
        (Band::A, odd_memo, &TAKES_BAND[..], A_A),
        (Band::A, on_a, &TAKES_IT_BACK, A_A),
        (Band::A, on_a, &[has(B_B), dl, PT, A_B, B_A], B_A),
        (Band::B, on_b, &[has(A_A), dl, PT, B_A, A_B], A_B),
        (Band::B, in_dr, &[has(B_A), dl, PT, A_A, B_B], B_B),
        (Band::B, in_dr, &one_shown, B_B),
    ] {
        let (rests, refuses, free) = match band {
            Band::A => (RESTS, REFUSES, FREE),
            Band::B => (RESTS_FOR_B, REFUSES_FOR_B, ("BY 1", "BY 1,0\r")),
        };
        let script = [
            &rests[..],
            &checked,
            &[free],
            changes,
            &[free; 4],
            &refuses,
            &[has(roles)],
            &rests,
        ]
        .concat();
        let mut session = session(quiet(), &script).await?;
        session.send(band, b"Hello").await?;
        assert_eq!(data_of(session), [b"Hello"]);
    }
    Ok(())
}

/// The radio drops such data without a word, or transmits it on another band.
#[tokio::test(start_paused = true)]
async fn a_radio_that_would_drop_the_data_does_not_get_it() -> TestResult {
    let [mode, slot, callsign] = CHECKED;
    for (band, asked, expected) in [
        (
            Band::A,
            &[RESTS[0], RESTS[1], ("MD 0", "MD 0,0\r")][..],
            "band A has to be in DV or DR",
        ),
        (
            Band::B,
            &[RESTS_FOR_B[0], RESTS_FOR_B[1], ("MD 1", "MD 1,3\r")],
            "band B has to be in DV or DR",
        ),
        (
            Band::A,
            &[RESTS[0], RESTS[1], mode, slot, ("DC 1", "DC 1,,\r")],
            "the radio sends D-STAR data only with a callsign",
        ),
        (
            Band::A,
            &[
                RESTS[0],
                RESTS[1],
                mode,
                slot,
                callsign,
                FREE,
                has(B_B),
                ONE_IS_SHOWN,
            ],
            "single band display hides band A",
        ),
    ] {
        let mut session = session(quiet(), asked).await?;
        let refused = session.send(band, b"Hello").await;
        let error = refused.err().ok_or("it was sent")?;
        assert!(error.to_string().starts_with(expected), "{error}");
        assert!(data_of(session).is_empty(), "{error}");
    }
    Ok(())
}

/// It would go out on whatever frequency the scan has reached. The refusal of
/// the change ends the scan.
#[tokio::test(start_paused = true)]
async fn nothing_is_sent_while_the_radio_scans() -> TestResult {
    let dl = BOTH_ARE_SHOWN;
    let one = [
        &[has(A_A), ONE_IS_SHOWN][..],
        &SHOWS_BOTH,
        &[PT, no(B_B), ID],
    ]
    .concat();
    for (changes, as_before) in [
        (&[has(A_A), dl, PT, no(B_B), ID][..], &[][..]),
        (&[has(A_A), dl, PT, B_B, no(A_A), ID], &[dl, has(B_B), A_A]),
        (&one, &[&[dl][..], &SHOWS_ONE].concat()),
    ] {
        // It takes the power of the other band, so it does not transmit.
        let script = [&RESTS[..], &CHECKED, &[FREE], changes, &RESTS, as_before].concat();
        let mut session = session(quiet(), &script).await?;
        let refused = session.send(Band::A, b"Hello").await;
        assert!(is_not_available(&refused), "{refused:?}");
        assert!(data_of(session).is_empty(), "{refused:?}");
    }
    Ok(())
}

/// TX Inhibit is on, for example. What the radio may have kept is dropped each
/// time, so that the data does not go out twice.
#[tokio::test(start_paused = true)]
async fn data_that_the_radio_does_not_send_is_an_error() -> TestResult {
    let tries = tries()?;
    let again = [&ready_again()[..], &DROPS].concat();
    let first = [&ready()[..], &DROPS, &again.repeat(tries - 1)].concat();
    let next = [ready_again(), sends(4), ready(), sends(4)].concat();
    let mut session = session(quiet(), &[first, next].concat()).await?;
    let lost = session.send(Band::A, b"lost").await;
    assert!(matches!(lost, Err(Error::DataNotTaken)), "{lost:?}");
    session.send(Band::A, b"sent").await?;
    // The radio has sent all that it had.
    session.send(Band::A, b"next").await?;
    let data = data_of(session);
    let (lost, sent) = data.split_at_checked(tries).ok_or("too few tries")?;
    assert!(lost.iter().all(|data| data == b"lost"), "{lost:?}");
    assert_eq!(sent, [b"sent", b"next"]);
    Ok(())
}

/// The radio keeps data that comes just before a call, and shows the band as
/// free during that call. It only gives the program what comes in.
#[tokio::test(start_paused = true)]
async fn a_call_that_does_not_show_makes_the_band_busy() -> TestResult {
    let again = [&ready_again()[..], &DROPS].concat();
    let script = [&ready()[..], &DROPS, &again.repeat(tries()? - 1)].concat();
    let mut port = quiet();
    let piece = Duration::from_millis(500);
    for _ in 0..=CHANNEL_LIMIT.as_millis() / piece.as_millis() {
        port.queue_read_delayed(b"their data ", piece);
    }
    let mut session = session(port, &script).await?;
    let busy = session.send(Band::A, b"Hello").await;
    let is_busy = matches!(busy, Err(Error::ChannelBusy { band: Band::A }));
    assert!(is_busy, "{busy:?}");
    assert!(!session.receive().await?.is_empty(), "it is lost");
    Ok(())
}

/// The other band was tuned away from its channel, and one band was shown.
#[tokio::test(start_paused = true)]
async fn dropping_kept_data_changes_nothing_else() -> TestResult {
    let at_its_channel = ("FQ 1", "FQ 1,0438800000\r");
    let tuned_again = ("FQ 1,0439500000", "FQ 1,0439500000\r");
    let both = [
        &TAKES_BAND[..],
        &DROPS_KEPT,
        &[BOTH_ARE_SHOWN, at_its_channel, TN, tuned_again],
    ]
    .concat();
    let one = [
        &[has(A_A), ONE_IS_SHOWN][..],
        &SHOWS_BOTH,
        &[PT, B_B, A_A],
        &DROPS_KEPT,
        &[BOTH_ARE_SHOWN, at_its_channel, TN, tuned_again],
        &SHOWS_ONE,
    ]
    .concat();
    for changes in [both, one] {
        let script = [&ready()[..], &DROPS, &ready_with(&changes), &sends(5)].concat();
        let mut session = session(quiet(), &script).await?;
        session.send(Band::A, b"Hello").await?;
        assert_eq!(data_of(session), [b"Hello"; 2]);
    }
    Ok(())
}

/// The next command tunes it again when the future is dropped right after its
/// tuning mode was selected.
#[tokio::test(start_paused = true)]
async fn the_other_band_is_tuned_again_after_a_drop() -> TestResult {
    let radio = Bench::new();
    for (command, reply) in [&CHECKED[..], &TAKES_BAND, &DROPS_KEPT, &[FREE]].concat() {
        radio.show(command, [reply.trim_end()]);
    }
    radio.show("FQ 1", ["FQ 1,0439500000", "FQ 1,0438800000"]);
    let port = Bench::new();
    let data = port.connect().into_transport();
    let mut session = DataSession::new(data, radio.connect());
    session.may_keep_data = true;
    {
        let mut send = Box::pin(session.send(Band::A, b"Hello"));
        while !radio.heard().contains(&"VM 1,1".to_owned()) {
            let step = timeout(Duration::from_micros(200), send.as_mut()).await;
            assert!(step.is_err(), "{step:?}");
        }
    }
    let _model = session.radio().get_volume(Band::A).await?;
    let heard = radio.heard();
    assert!(heard.contains(&"FQ 1,0439500000".to_owned()), "{heard:?}");
    assert!(port.heard().is_empty(), "the radio got the data");
    Ok(())
}

/// The call begins just before the data comes, and the radio says so at the
/// first or the second question.
#[tokio::test(start_paused = true)]
async fn data_that_meets_a_call_goes_out_after_it() -> TestResult {
    let waits = [BUSY, CLOSED];
    for shows in [&[BUSY][..], &[FREE, BUSY]] {
        let script = [
            &ready()[..],
            shows,
            &RESTS,
            &RESTS,
            &CHECKED,
            &waits.repeat(3),
            &[FREE],
            &ready_again(),
            &sends(5),
        ]
        .concat();
        let mut session = session(quiet(), &script).await?;
        session.send(Band::A, b"Hello").await?;
        assert_eq!(data_of(session), [b"Hello"; 2]);
    }
    Ok(())
}

/// Another call ends that. The data has not gone out, though it looks like
/// that.
#[tokio::test(start_paused = true)]
async fn data_that_has_blocked_the_radio_goes_out_after_the_next_call() -> TestResult {
    let looks = REFUSES.repeat(LOOKS / 2);
    let script = [
        &ready()[..],
        &[BUSY],
        &REFUSES,
        &[has(A_A)],
        &looks,
        &RESTS,
        &ready_again(),
        &sends(5),
    ]
    .concat();
    let mut session = session(quiet(), &script).await?;
    session.send(Band::A, b"Hello").await?;
    assert_eq!(data_of(session), [b"Hello"; 2]);
    Ok(())
}

/// An `RX` would silence the radio, so nothing sends one.
#[tokio::test(start_paused = true)]
async fn a_blocked_radio_gets_no_end_of_transmission() -> TestResult {
    let script = [
        &ready()[..],
        &[BUSY],
        &is_blocked(),
        &is_still_blocked().repeat(6),
        // Another call ends it.
        &RESTS,
        &ready_again(),
        &sends(4),
    ]
    .concat();
    let mut session = session(quiet(), &script).await?;
    let blocked = session.send(Band::A, b"Hello").await;
    assert!(is_blocked_error(&blocked), "{blocked:?}");
    let blocked = session.send(Band::A, b"again").await;
    assert!(is_blocked_error(&blocked), "{blocked:?}");
    let blocked = session.radio().receive().await;
    assert!(is_blocked_error(&blocked), "{blocked:?}");
    let blocked = session.radio().transmit(Band::B).await;
    assert!(is_blocked_error(&blocked), "{blocked:?}");
    let blocked = session.radio().enter_mcp().await.map(drop);
    assert!(is_blocked_error(&blocked), "{blocked:?}");
    let blocked = session.finish().await;
    assert!(is_blocked_error(&blocked), "{blocked:?}");
    assert!(session.radio().given_data().is_some(), "it has to restart");

    session.send(Band::A, b"next").await?;
    assert_eq!(session.radio().given_data(), None);
    assert_eq!(data_of(session), [&b"Hello"[..], b"next"]);
    Ok(())
}

/// Nothing has shown a call, but the radio goes on refusing changes.
#[tokio::test(start_paused = true)]
async fn a_radio_that_never_takes_a_change_is_blocked() -> TestResult {
    let script = [&ready()[..], &[FREE; 2], &is_blocked()].concat();
    let mut session = session(quiet(), &script).await?;
    let blocked = session.send(Band::A, b"Hello").await;
    assert!(is_blocked_error(&blocked), "{blocked:?}");
    assert_eq!(data_of(session), [b"Hello"]);
    Ok(())
}

/// Someone transmits on band B, which is in FM, right after the data.
#[tokio::test(start_paused = true)]
async fn another_transmission_after_the_data_does_not_count() -> TestResult {
    let follows = [has(A_B), ("MD 1", "MD 1,0\r")];
    let script = [
        &ready()[..],
        &[FREE; 2],
        &REFUSES,
        &[has(A_A)],
        &REFUSES.repeat(LOOKS),
        &follows,
    ]
    .concat();
    let mut session = session(quiet(), &script).await?;
    session.send(Band::A, b"Hello").await?;
    assert_eq!(data_of(session), [b"Hello"]);
    Ok(())
}

/// So much data takes longer. What has ended was something else.
#[tokio::test(start_paused = true)]
async fn an_end_that_comes_too_early_is_not_that_of_the_data() -> TestResult {
    let data = [0x55; 100];
    let ends_early = [&[FREE; 2][..], &REFUSES, &[has(A_A)], &RESTS].concat();
    let script = [ready(), ends_early, ready_again(), sends(data.len())].concat();
    let mut session = session(quiet(), &script).await?;
    session.send(Band::A, &data).await?;
    assert_eq!(data_of(session), [&data[..]; 2]);
    Ok(())
}

/// A beacon on band B begins just before the data comes, and the radio drops
/// the data.
#[tokio::test(start_paused = true)]
async fn data_that_a_packet_has_ousted_goes_out_again() -> TestResult {
    let taken_back = [&TAKES_IT_BACK[..], &DROPS_KEPT, &[BOTH_ARE_SHOWN, TUNED]].concat();
    let script = [
        &ready()[..],
        &SENDS_PACKET,
        &REFUSES,
        &ready_with(&taken_back),
        &sends(5),
    ]
    .concat();
    let mut session = session(quiet(), &script).await?;
    session.send(Band::A, b"Hello").await?;
    assert_eq!(data_of(session), [b"Hello"; 2]);
    Ok(())
}

/// The answers come so late that the radio can have sent the data before, and
/// the next look at it shows a packet or nothing.
#[tokio::test(start_paused = true)]
async fn data_that_can_have_gone_out_is_not_sent_again() -> TestResult {
    let takes = ["PC 1,2"; 3];
    for (delay, answers, roles) in [
        // It took the change after the shortest call.
        (120, takes, "BC 0,0"),
        // It said on which band it transmits after the shortest call.
        (120, ["PC 1,2", "N", "PC 1,2"], "BC 0,1"),
        // It said too late whether it received a call.
        (200, ["PC 1,2", "N", "PC 1,2"], "BC 0,0"),
    ] {
        let radio = Bench::new();
        for (command, reply) in [&CHECKED[..], &TAKES_BAND, &[FREE]].concat() {
            radio.show(command, [reply.trim_end()]);
        }
        radio.show("MD 1", ["MD 1,0"]);
        radio.show("PC 1,2", answers);
        radio.show("BC", ["BC 0,0", roles]);
        radio.deliver(Duration::from_millis(delay), usize::MAX);
        let port = Bench::new();
        let data = port.connect().into_transport();
        let mut session = DataSession::new(data, radio.connect());
        let sent = session.send(Band::A, b"Hello").await;
        assert!(matches!(sent, Err(Error::DataNotTaken)), "{sent:?}");
        assert_eq!(port.heard(), ["Hello"], "it can go out twice");
    }
    Ok(())
}

/// Someone selects band B, which is in DV as well, just before the data comes.
#[tokio::test(start_paused = true)]
async fn data_that_has_gone_out_on_the_other_band_is_not_sent_again() -> TestResult {
    let on_b = [has(B_B), ("MD 1", "MD 1,1\r")];
    let script = [&ready()[..], &[FREE; 2], &REFUSES, &on_b, &RESTS].concat();
    let mut session = session(quiet(), &script).await?;
    let sent = session.send(Band::A, b"Hello").await;
    assert!(matches!(sent, Err(Error::TransmittedElsewhere)), "{sent:?}");
    assert_eq!(data_of(session), [b"Hello"]);
    Ok(())
}

/// A beacon begins while the band becomes the PTT band. The radio has not got
/// the data yet.
#[tokio::test(start_paused = true)]
async fn a_packet_that_begins_before_the_data_is_waited_for() -> TestResult {
    let begins = [has(A_A), BOTH_ARE_SHOWN, PT];
    let at_once = [&begins[..], &[no(B_B), ID], &REFUSES, &REFUSES, &RESTS].concat();
    // The control band is another one until the end of the beacon.
    let lent = [BOTH_ARE_SHOWN, has(B_B), no(A_A), ID];
    let later = [&begins[..], &[B_B, no(A_A), ID], &REFUSES].concat();
    let put_back = [BOTH_ARE_SHOWN, has(B_B), A_A];
    let later = [&later[..], &lent.repeat(2), &REFUSES, &RESTS, &put_back].concat();
    let then = [&CHECKED[..], &[FREE], &TAKES_IT_BACK, &[FREE; 2], &sends(5)].concat();
    for begins in [at_once, later] {
        let script = [&RESTS[..], &CHECKED, &[FREE], &begins, &then].concat();
        let mut session = session(quiet(), &script).await?;
        session.send(Band::A, b"Hello").await?;
        assert_eq!(data_of(session), [b"Hello"]);
    }
    Ok(())
}

/// Someone can select another mode meanwhile, so that is read after the wait.
#[tokio::test(start_paused = true)]
async fn another_transmission_is_waited_for() -> TestResult {
    let script = [REFUSES.repeat(2), ready(), sends(5)].concat();
    let mut patient = session(quiet(), &script).await?;
    patient.send(Band::A, b"Hello").await?;
    assert_eq!(data_of(patient), [b"Hello"]);

    let endless = REFUSES.repeat(looks_within(TRANSMISSION_LIMIT)?);
    let mut busy = session(quiet(), &endless).await?;
    let refused = busy.send(Band::A, b"Hello").await;
    assert!(
        matches!(
            refused,
            Err(Error::Timeout {
                operation: TimeoutOperation::EndOfTransmission,
                timeout: TRANSMISSION_LIMIT,
            })
        ),
        "{refused:?}"
    );
    assert!(data_of(busy).is_empty(), "it would be lost");
    Ok(())
}

/// Everything is checked once more after the call. One can also begin while the
/// band becomes the PTT band, and the first answer after that is an old one.
#[tokio::test(start_paused = true)]
async fn a_busy_band_is_waited_for() -> TestResult {
    let waits = [BUSY, CLOSED];
    let before = [&RESTS[..], &CHECKED, &waits.repeat(3), &[FREE], &ready()].concat();
    let begins = [&RESTS[..], &CHECKED, &[FREE], &TAKES_BAND].concat();
    let meanwhile = [&begins[..], &[FREE, BUSY], &ready()].concat();
    let ends = [&begins[..], &[BUSY, FREE]].concat();
    for (script, gaps, looks) in [(before, 2, 3), (meanwhile, 2, 0), (ends, 1, 0)] {
        let mut session = session(quiet(), &[script, sends(5)].concat()).await?;
        let began = Instant::now();
        session.send(Band::A, b"Hello").await?;
        let waited = CALL_GAP * gaps + LOOK_INTERVAL * looks;
        assert_eq!(began.elapsed(), waited + ON_THE_AIR + LOOK_INTERVAL);
        assert_eq!(data_of(session), [b"Hello"]);
    }
    Ok(())
}

/// With an open squelch, the end of a call would never show.
#[tokio::test(start_paused = true)]
async fn a_band_that_stays_busy_is_an_error() -> TestResult {
    let looks = looks_within(CHANNEL_LIMIT.saturating_sub(CALL_GAP))?;
    let closed = [BUSY, CLOSED].repeat(looks);
    let open = vec![BUSY, ("SQ 0", "SQ 0,0\r")];
    for (stays, limit) in [(closed, CHANNEL_LIMIT), (open, CALL_GAP)] {
        let script = [&RESTS[..], &CHECKED, &stays].concat();
        let mut session = session(quiet(), &script).await?;
        let began = Instant::now();
        let busy = session.send(Band::A, b"Hello").await;
        let is_busy = matches!(busy, Err(Error::ChannelBusy { band: Band::A }));
        assert!(is_busy, "{busy:?}");
        assert_eq!(began.elapsed(), limit);
        assert!(data_of(session).is_empty(), "it would block the radio");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_send_that_was_dropped_is_waited_for() -> TestResult {
    // It was asked once whether the band receives a call.
    let begun = [&ready()[..], &[FREE]].concat();
    let begun_time = CALL_GAP + Duration::from_millis(60);
    // The next method asks that at both times again.
    let its_end = [&[FREE; 2][..], &REFUSES, &[has(A_A)], &RESTS].concat();

    let next = [&begun[..], &its_end, &ready_again(), &sends(4)].concat();
    let mut next = session(quiet(), &next).await?;
    let dropped = timeout(begun_time, next.send(Band::A, b"dropped")).await;
    assert!(dropped.is_err(), "{dropped:?}");
    next.send(Band::A, b"next").await?;
    assert_eq!(data_of(next), [&b"dropped"[..], b"next"]);

    let end = [("RX", "RX\r")];
    let mut last = session(quiet(), &[&begun[..], &its_end, &end].concat()).await?;
    let dropped = timeout(begun_time, last.send(Band::A, b"dropped")).await;
    assert!(dropped.is_err(), "{dropped:?}");
    last.finish().await?;
    assert_eq!(data_of(last), [b"dropped"]);

    // The radio had not got it yet.
    let script = [&RESTS[..], &ready(), &sends(4), &end].concat();
    let mut early = session(quiet(), &script).await?;
    let dropped = timeout(CALL_GAP / 2, early.send(Band::A, b"dropped")).await;
    assert!(dropped.is_err(), "{dropped:?}");
    early.send(Band::A, b"next").await?;
    early.finish().await?;
    assert_eq!(data_of(early), [b"next"]);
    Ok(())
}

/// The radio goes on refusing the change. It has its own control band again
/// before the connection is given up.
#[tokio::test(start_paused = true)]
async fn the_end_puts_the_control_band_back() -> TestResult {
    let refused = [BOTH_ARE_SHOWN, has(B_B), no(A_A), ID];
    let waits = PACKET_LIMIT.as_millis() / TRANSMISSION_POLL_INTERVAL.as_millis();
    let tries = 1 + usize::try_from(waits)?;
    let script = [
        &RESTS[..],
        &CHECKED,
        &[FREE, has(A_A), BOTH_ARE_SHOWN, PT, B_B, no(A_A), ID],
        &RESTS,
        &refused,
        &[("RX", "RX\r")],
        &refused.repeat(tries),
        // The connection is closed after this, so it waits for longer.
        &refused.repeat(tries),
        &[BOTH_ARE_SHOWN, has(B_B), A_A],
    ]
    .concat();
    let mut session = session(quiet(), &script).await?;
    let stopped = session.send(Band::A, b"Hello").await;
    assert!(is_not_available(&stopped), "{stopped:?}");
    session.finish().await?;
    assert!(data_of(session).is_empty(), "{stopped:?}");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn what_comes_in_while_the_radio_sends_is_kept() -> TestResult {
    let mut port = quiet();
    for part in [&b"the "[..], b"answer"] {
        port.queue_read_delayed(part, LOOK_INTERVAL * 2 / 3);
    }
    let mut session = session(port, &[ready(), sends(10)].concat()).await?;
    session.send(Band::A, b"a question").await?;
    assert_eq!(session.receive().await?, b"the answer");
    let nothing = timeout(CHANNEL_LIMIT, session.receive()).await;
    assert!(nothing.is_err(), "it comes once: {nothing:?}");
    Ok(())
}

/// The rest waits in the system, whose memory for it has an end, too.
#[tokio::test(start_paused = true)]
async fn a_limited_part_is_kept_and_nothing_is_lost() -> TestResult {
    let coming = (0..=u8::MAX).cycle().take(MAX_KEPT + 5_000);
    let coming: Vec<u8> = coming.collect();
    let mut port = quiet();
    port.queue_read(&coming);
    let mut session = session(port, &[ready(), sends(5)].concat()).await?;
    session.send(Band::A, b"Hello").await?;
    let mut received = session.receive().await?;
    assert!(
        (MAX_KEPT..MAX_KEPT + 1_024).contains(&received.len()),
        "{} bytes",
        received.len()
    );
    while received.len() < coming.len() {
        received.extend(session.receive().await?);
    }
    assert!(received == coming, "in order");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_receive_that_was_dropped_loses_nothing() -> TestResult {
    let mut port = quiet();
    let late = Duration::from_millis(950);
    port.queue_read_delayed(b"late", late);
    let mut session = session(port, &[]).await?;
    let mut dropped = Duration::ZERO;
    let received = loop {
        match timeout(LOOK_INTERVAL, session.receive()).await {
            Ok(received) => break received?,
            Err(_elapsed) => dropped += LOOK_INTERVAL,
        }
    };
    assert_eq!(received, b"late");
    assert!(dropped + LOOK_INTERVAL > late, "{dropped:?}");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_has_failed_ends_the_exchange() -> TestResult {
    // The port has gone away. Each read fails at once.
    let mut port = MockTransport::new();
    port.expect_eof(b"Hello");
    let script = [ready(), sends(5), ready()].concat();
    let mut session = session(port, &script).await?;
    let began = Instant::now();
    session.send(Band::A, b"Hello").await?;
    let sends_for = CALL_GAP + ON_THE_AIR + LOOK_INTERVAL;
    assert_eq!(began.elapsed(), sends_for, "it takes its time");
    let failed = session.receive().await;
    assert!(matches!(failed, Err(Error::Transport(_))), "{failed:?}");
    let failed = session.send(Band::A, b"again").await;
    assert!(
        matches!(failed, Err(Error::Transport(TransportError::Write(_)))),
        "{failed:?}"
    );

    let mut port = quiet();
    port.queue_read(b"");
    let mut session = self::session(port, &[]).await?;
    let closed = session.receive().await;
    assert!(
        matches!(
            closed,
            Err(Error::Transport(TransportError::Disconnected(_)))
        ),
        "{closed:?}"
    );
    Ok(())
}
