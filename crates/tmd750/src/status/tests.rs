use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use tokio::time::{Instant, advance, sleep, timeout};

use super::fixture::{Bench, READINGS, Wire};
use super::*;
use crate::PcOutput;
use crate::error::TimeoutOperation;
use crate::radio::DEFAULT_TIMEOUT;
use crate::types::{TncMode, UrCallsign};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Everything that changes within the next three seconds, as text.
async fn changes(live: &mut LiveStatus<Wire>) -> Result<Vec<String>, Error> {
    let mut texts = Vec::new();
    while let Ok(Some(event)) = timeout(Duration::from_secs(3), live.next()).await {
        texts.push(event?.to_string());
    }
    Ok(texts)
}

/// Poll `future` once and drop it, as `tokio::select!` does when another branch
/// is ready.
async fn once<F: Future>(future: F) -> Option<F::Output> {
    let mut future = pin!(future);
    std::future::poll_fn(|context| {
        Poll::Ready(match future.as_mut().poll(context) {
            Poll::Ready(output) => Some(output),
            Poll::Pending => None,
        })
    })
    .await
}

#[tokio::test(start_paused = true)]
async fn the_status_holds_every_reading() -> TestResult {
    let bench = Bench::new();
    let status = bench.connect().read_status().await?;

    let a = status.band(Band::A);
    assert_eq!(a.frequency().to_string(), "145.190000 MHz");
    assert_eq!(a.mode(), OperatingMode::Fm);
    assert_eq!(a.details().shift().to_string(), "-");
    assert_eq!((a.tuning(), a.channel()), (TuningMode::Vfo, None));
    assert_eq!((a.busy(), a.signal().as_raw()), (false, 0));
    assert_eq!((a.squelch().as_raw(), a.volume().as_raw()), (7, 40));
    assert_eq!((a.power(), a.attenuator()), (PowerLevel::High, false));

    let b = status.band(Band::B);
    assert_eq!(b.frequency().to_string(), "446.000000 MHz");
    assert_eq!(b.mode(), OperatingMode::Dv);
    assert_eq!(b.tuning(), TuningMode::Memory);
    assert_eq!(
        b.channel().map(|channel| channel.to_string()),
        Some("021".to_owned())
    );
    assert_eq!((b.busy(), b.signal().as_raw()), (true, 9));
    assert_eq!((b.squelch().as_raw(), b.volume().as_raw()), (31, 0));
    assert_eq!((b.power(), b.attenuator()), (PowerLevel::Low, true));

    assert_eq!(
        (status.control_band(), status.ptt_band()),
        (Band::B, Band::A)
    );
    assert_eq!(status.display(), BandDisplay::Dual);
    assert_eq!(
        (status.tnc().mode, status.tnc().data_band),
        (TncMode::Aprs, Band::A)
    );
    assert_eq!(status.beacon(), BeaconMethod::Auto);
    assert_eq!(status.vox(), VoxMode::Off);
    assert_eq!(status.gateway(), DvGatewayMode::Off);
    assert_eq!(
        (status.gps().gps_enabled, status.gps().pc_output),
        (true, false)
    );
    assert!(status.bluetooth(), "Bluetooth is on");
    assert!(status.memory_card_ready(), "it has a card");

    // It asks for the channel only where there is one, and sends nothing that
    // could change the radio.
    assert_eq!(
        bench.heard().join(", "),
        "VM 0, FO 0, BY 0, SM 0, PC 0, SQ 0, AG 0, RA 0, \
         VM 1, MR 1, FO 1, BY 1, SM 1, PC 1, SQ 1, AG 1, RA 1, \
         BC, DL, TN, PT, VX, GW, GP, BT, SD 0"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn the_status_is_a_few_lines_of_text() -> TestResult {
    let status = Bench::new().connect().read_status().await?;
    assert_eq!(
        status.to_string(),
        "Band A (PTT)\n  \
           145.190000 MHz FM, offset -0.600000 MHz, step 5 kHz\n  \
           VFO, squelch closed, signal S0\n  \
           power High, squelch level 7, volume 40, attenuator off\n\
         Band B (control)\n  \
           446.000000 MHz DV, simplex, step 12.5 kHz, UR CQCQCQ\n  \
           Memory 021, squelch open, signal S9\n  \
           power Low, squelch level 31, volume 0, attenuator on\n\
         Display: dual band\n\
         TNC: APRS on band A\n\
         Beacon: Auto\n\
         VOX: off\n\
         DV Gateway: Off\n\
         GPS: on, PC output off\n\
         Bluetooth: on\n\
         microSD card: ready"
    );
    Ok(())
}

/// Band A on another frequency, and the event that this makes.
const TUNED: &str = "FO 0,0146520000,0000600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00";
const TUNED_EVENT: &str = "Band A frequency: 145.190000 MHz -> 146.520000 MHz";

/// Band A on a third frequency with another step, shift and tone.
const RETUNED: &str = "FO 0,0147000000,0000600000,6,2,0,1,0,0,0,0,1,08,08,000,0,CQCQCQ,0,00";

/// Everything an operator can change, one after the other: the command, its new
/// reply and the events.
const CHANGES: [(&str, &str, &[&str]); 26] = [
    ("FO 0", TUNED, &[TUNED_EVENT]),
    (
        "FO 1",
        "FO 1,0446000000,0000000000,6,6,3,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00",
        &["Band B mode: DV -> NFM"],
    ),
    (
        "FO 0",
        RETUNED,
        &[
            "Band A frequency: 146.520000 MHz -> 147.000000 MHz",
            "Band A step: 5 kHz -> 12.5 kHz, shift: minus -> plus, tone signaling: off -> Tone",
        ],
    ),
    ("BY 0", "BY 0,1", &["Band A squelch: closed -> open"]),
    ("SM 0", "SM 0,5", &["Band A signal: S0 -> S5"]),
    ("SM 1", "SM 1,3", &["Band B signal: S9 -> S3"]),
    ("BY 1", "BY 1,0", &["Band B squelch: open -> closed"]),
    ("MR 1", "MR AP ", &["Band B channel: 021 -> APRS"]),
    ("MR 1", "MR A07", &["Band B channel: APRS -> WX 7"]),
    ("PC 0", "PC 0,1", &["Band A power: High -> Medium"]),
    ("PC 1", "PC 1,1", &["Band B power: Low -> Medium"]),
    ("SQ 0", "SQ 0,10", &["Band A squelch level: 7 -> 10"]),
    ("SQ 1", "SQ 1,0", &["Band B squelch level: 31 -> 0"]),
    ("AG 0", "AG 0,041", &["Band A volume: 40 -> 41"]),
    ("AG 1", "AG 1,200", &["Band B volume: 0 -> 200"]),
    ("RA 0", "RA 0,1", &["Band A attenuator: off -> on"]),
    ("RA 1", "RA 1,0", &["Band B attenuator: on -> off"]),
    (
        "BC",
        "BC 0,1",
        &["Control band: B -> A", "PTT band: A -> B"],
    ),
    ("DL", "DL 1", &["Display: dual band -> single band"]),
    ("TN", "TN 0,0", &["TNC: APRS on band A -> off on band A"]),
    ("PT", "PT 3", &["Beacon: Auto -> SmartBeaconing"]),
    ("VX", "VX 1", &["VOX: off -> on (AF)"]),
    ("GW", "GW 1", &["DV Gateway: Off -> Direct"]),
    (
        "GP",
        "GP 0,1",
        &["GPS: on, PC output off -> off, PC output on"],
    ),
    ("BT", "BT 0", &["Bluetooth: on -> off"]),
    ("SD 0", "SD 0,0", &["microSD card: ready -> not ready"]),
];

#[tokio::test(start_paused = true)]
async fn each_change_is_reported_once() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    assert_eq!(changes(&mut live).await?, Vec::<String>::new());
    for (command, reply, expected) in CHANGES {
        bench.show(command, [reply]);
        assert_eq!(changes(&mut live).await?, expected, "{reply}");
        // The connection of its own reads what the events have led to.
        let status = bench.connect().read_status().await?;
        assert_eq!(live.status(), &status, "{reply}");
    }
    Ok(())
}

/// An event has its band and both values, for a program that shows them its own
/// way.
#[tokio::test(start_paused = true)]
async fn an_event_has_the_band_and_both_values() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    bench.show("BY 0", ["BY 0,1"]);
    let event = live.next().await.ok_or("it ended")??;
    assert_eq!(
        event,
        StatusEvent::Busy {
            band: Band::A,
            from: false,
            to: true,
        }
    );
    assert_eq!(event.band(), Some(Band::A));
    bench.show("BT", ["BT 0"]);
    let event = live.next().await.ok_or("it ended")??;
    assert!(
        matches!(event, StatusEvent::Bluetooth { to: false, .. }),
        "{event}"
    );
    assert_eq!(event.band(), None);
    Ok(())
}

/// The parts of a channel record that have no event of their own are named one
/// by one, and none is forgotten.
#[tokio::test(start_paused = true)]
async fn every_detail_of_the_frequency_is_named() -> TestResult {
    let bench = Bench::new();
    let before = bench.connect().read_status().await?;
    let parts: [(&str, &str); 13] = [
        (
            "0600000,3,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00",
            "step: 5 kHz -> 6.25 kHz",
        ),
        (
            "0600000,2,3,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00",
            "transmit step: 5 kHz -> 6.25 kHz",
        ),
        (
            "0600000,2,2,0,0,0,0,0,0,0,08,08,000,0,CQCQCQ,0,00",
            "shift: minus -> simplex",
        ),
        (
            "1600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,00",
            "transmit: offset 0.600000 MHz -> offset 1.600000 MHz",
        ),
        (
            "0600000,2,2,0,0,0,0,0,1,2,08,08,000,0,CQCQCQ,0,00",
            "reverse: off -> on",
        ),
        (
            "0600000,2,2,0,0,1,0,0,0,2,08,08,000,0,CQCQCQ,0,00",
            "tone signaling: off -> CTCSS",
        ),
        (
            "0600000,2,2,0,0,0,0,0,0,2,00,08,000,0,CQCQCQ,0,00",
            "tone: 88.5 Hz -> 67.0 Hz",
        ),
        (
            "0600000,2,2,0,0,0,0,0,0,2,08,00,000,0,CQCQCQ,0,00",
            "CTCSS: 88.5 Hz -> 67.0 Hz",
        ),
        (
            "0600000,2,2,0,0,0,0,0,0,2,08,08,001,0,CQCQCQ,0,00",
            "DCS: D023 -> D025",
        ),
        (
            "0600000,2,2,0,0,0,0,0,0,2,08,08,000,1,CQCQCQ,0,00",
            "cross tone: DCS/Off -> Tone/DCS",
        ),
        (
            "0600000,2,2,0,0,0,0,0,0,2,08,08,000,0,,0,00",
            "UR call: CQCQCQ -> none",
        ),
        (
            "0600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,1,00",
            "digital squelch: off -> code squelch",
        ),
        (
            "0600000,2,2,0,0,0,0,0,0,2,08,08,000,0,CQCQCQ,0,01",
            "digital code: 00 -> 01",
        ),
    ];
    for (fields, expected) in parts {
        let reply = format!("FO 0,0145190000,000{fields}");
        bench.show("FO 0", [&reply]);
        let now = bench.connect().read_status().await?;
        let events = before.differences(&now);
        let [event @ StatusEvent::Details { band: Band::A, .. }] = events.as_slice() else {
            return Err(format!("{fields}: {events:?}").into());
        };
        assert_eq!(event.to_string(), format!("Band A {expected}"));
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_channel_comes_and_goes_with_memory_mode() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    bench.show("VM 0", ["VM 0,1"]);
    bench.show("MR 0", ["MR 100"]);
    assert_eq!(
        changes(&mut live).await?,
        [
            "Band A tuning: VFO -> Memory",
            "Band A channel: none -> 100"
        ]
    );
    bench.show("VM 0", ["VM 0,3"]);
    bench.show("MR 0", ["N"]);
    assert_eq!(
        changes(&mut live).await?,
        ["Band A tuning: Memory -> DR", "Band A channel: 100 -> none"]
    );
    let _commands = bench.heard();
    assert_eq!(changes(&mut live).await?, Vec::<String>::new());
    let heard = bench.heard();
    assert!(
        !heard.iter().any(|command| command == "MR 0"),
        "band A has no channel to ask for: {heard:?}"
    );
    Ok(())
}

/// The radio refuses to name a channel when the band left Memory mode since it
/// was asked for its tuning mode.
#[tokio::test(start_paused = true)]
async fn a_band_may_leave_memory_mode_between_two_commands() -> TestResult {
    let bench = Bench::new();
    bench.show("VM 1", ["VM 1,1", "VM 1,0"]);
    bench.show("MR 1", ["N"]);
    let status = bench.connect().read_status().await?;
    let band = status.band(Band::B);
    assert_eq!((band.tuning(), band.channel()), (TuningMode::Vfo, None));
    Ok(())
}

/// Commands and events are the same whether [`LiveStatus::next`] is awaited to
/// its end or dropped at every point where it can be.
#[tokio::test(start_paused = true)]
async fn dropping_next_loses_nothing() -> TestResult {
    let mut runs = Vec::new();
    for dropped in [false, true] {
        let bench = Bench::new();
        let mut live = bench.watch().await?;
        bench.show("FO 0", [RETUNED]);
        bench.show("BT", ["BT 0"]);
        let mut events = Vec::new();
        while events.len() < 3 {
            let event = if dropped {
                let event = once(live.next()).await;
                advance(Duration::from_micros(300)).await;
                event
            } else {
                Some(live.next().await)
            };
            if let Some(event) = event {
                events.push(event.ok_or("it ended")??.to_string());
            }
        }
        runs.push((events, bench.heard()));
    }
    let [awaited, dropped] = runs.as_slice() else {
        return Err("there are two runs".into());
    };
    assert_eq!(awaited, dropped);
    Ok(())
}

/// A program that is busy with something else for longer than any deadline
/// finds the reply that came in the meantime, even when it takes several reads.
#[tokio::test(start_paused = true)]
async fn a_long_break_does_not_end_it() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    bench.show("SM 0", ["SM 0,5"]);
    bench.deliver(Duration::from_millis(1), 4);
    let event = loop {
        if let Some(event) = once(live.next()).await {
            break event.ok_or("it ended")??;
        }
        advance(Duration::from_secs(60)).await;
    };
    assert_eq!(event.to_string(), "Band A signal: S0 -> S5");
    Ok(())
}

/// The connection is lent between two readings: the simulated radio refuses a
/// command that comes before the reply to the one before was read.
#[tokio::test(start_paused = true)]
async fn commands_go_between_two_readings() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    // While the first reading is under way, which finds another tuning mode, the
    // program turns the power down.
    bench.show("VM 0", ["VM 0,2"]);
    assert!(
        once(live.next()).await.is_none(),
        "the reading takes a while"
    );
    let radio = live.radio().await;
    radio.set_power_level(Band::A, PowerLevel::Low).await?;
    assert_eq!(bench.heard(), ["VM 0", "ID", "FV", "TY", "PC 0,2", "PC 0"]);
    // What the reading found is not lost, and what the command did is seen.
    assert_eq!(
        changes(&mut live).await?,
        ["Band A tuning: VFO -> CALL", "Band A power: High -> Low"]
    );
    Ok(())
}

/// Commands of the caller take no turn away from the readings.
#[tokio::test(start_paused = true)]
async fn every_value_has_its_turn() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    let mut heard = Vec::new();
    // A round has the eight frequent readings and two of the seventeen others, and
    // band B asks for its channel too. After seventeen rounds, each of the others
    // had its turn twice.
    let commands = 17 * 11;
    while heard.len() < commands {
        let _busy = timeout(Duration::from_micros(1500), live.next()).await;
        let _radio = live.radio().await;
        heard.extend(bench.heard());
    }
    heard.truncate(commands);
    for (command, _reply) in READINGS {
        let times = heard.iter().filter(|heard| *heard == command).count();
        let expected = match command {
            "ID" | "FV" | "TY" | "MR 0" => 0,
            "FO 0" | "VM 0" | "BY 0" | "SM 0" | "FO 1" | "VM 1" | "MR 1" | "BY 1" | "SM 1" => 17,
            _ => 2,
        };
        assert_eq!(times, expected, "{command} in {heard:?}");
    }
    Ok(())
}

/// While another program has the radio in programming mode, `FO` and `RA` end
/// or disturb its transfer. They are sent only right after the answer to a
/// command that does not, which the radio gives only in normal operation.
#[tokio::test(start_paused = true)]
async fn a_reading_that_could_end_a_transfer_follows_an_answer() -> TestResult {
    let bench = Bench::new();
    let _status = bench.connect().read_status().await?;
    let mut heard = bench.heard_at();
    let mut live = bench.watch().await?;
    // Each reading finds something else, so that `next` returns after each. The
    // caller then does something else for a while.
    for round in 0..160 {
        sleep(Duration::from_secs(1)).await;
        for (command, one, other) in [
            ("VM 0", "VM 0,0", "VM 0,2"),
            ("FO 0", TUNED, RETUNED),
            ("BY 0", "BY 0,0", "BY 0,1"),
            ("SM 0", "SM 0,0", "SM 0,5"),
            ("VM 1", "VM 1,0", "VM 1,2"),
            ("BY 1", "BY 1,0", "BY 1,1"),
            ("SM 1", "SM 1,0", "SM 1,5"),
            ("PC 1", "PC 1,0", "PC 1,1"),
            ("RA 0", "RA 0,0", "RA 0,1"),
        ] {
            bench.show(command, [if round % 2 == 0 { one } else { other }]);
        }
        let _event = timeout(Duration::from_secs(1), live.next()).await;
    }
    heard.extend(bench.heard_at());
    let mut last = None;
    let mut checked = 0;
    for (time, command) in &heard {
        if command.starts_with("FO") || command.starts_with("RA") {
            let since = last.map(|last| time.saturating_sub(last));
            assert!(
                since.is_some_and(|since| since < Duration::from_millis(100)),
                "{command} {since:?} after the last command"
            );
            checked += 1;
        }
        last = Some(*time);
    }
    assert!(checked > 30, "{checked} in {}", heard.len());
    Ok(())
}

/// The radio refuses the command before such a reading. That is an answer, too,
/// and comes only in normal operation.
#[tokio::test(start_paused = true)]
async fn a_refusal_before_a_reading_does_not_hide_it() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    // It returns before the frequency of band A.
    bench.show("VM 0", ["VM 0,2"]);
    let _tuning = live.next().await.ok_or("it ended")??;
    sleep(Duration::from_secs(1)).await;
    bench.show("BY 0", ["N", "BY 0,0"]);
    bench.show("FO 0", [RETUNED]);
    let event = live.next().await.ok_or("it ended")??;
    assert_eq!(
        event.to_string(),
        "Band A frequency: 145.190000 MHz -> 147.000000 MHz"
    );
    Ok(())
}

/// Only `ID` is sent after a command that gets no answer.
#[tokio::test(start_paused = true)]
async fn a_radio_that_does_not_answer_hears_no_more_readings() -> TestResult {
    // It returns before the frequency of band A, of band B, and before the tuning
    // mode of band B, which needs no other command first.
    for (command, reply, silent) in [
        ("VM 0", "VM 0,2", "BY 0"),
        ("VM 1", "VM 1,2", "BY 0"),
        ("SM 0", "SM 0,3", "VM 1"),
    ] {
        let bench = Bench::new();
        let mut live = bench.watch().await?;
        bench.show(command, [reply]);
        let found = live.next().await.ok_or("it ended")??;
        sleep(Duration::from_secs(1)).await;
        bench.ignore(silent);
        bench.ignore("ID");
        let _commands = bench.heard();
        let mut ended = live.next().await;
        while let Some(Ok(_second_event)) = ended {
            ended = live.next().await;
        }
        assert!(
            matches!(ended, Some(Err(Error::Timeout { .. }))),
            "after {found}: {ended:?}"
        );
        assert!(live.next().await.is_none(), "it is over after {found}");
        // Three follow the reading, and one looks whether the radio is there.
        let heard = bench.heard();
        assert_eq!(heard, [silent, "ID", "ID", "ID", "ID"], "after {found}");
    }
    Ok(())
}

/// The reply to one reading is lost, for example in the data of a D-STAR call.
/// The answer to an `ID` shows that the radio is still there.
#[tokio::test(start_paused = true)]
async fn a_lost_reply_does_not_end_it() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    bench.show("SM 0", ["", "SM 0,5"]);
    assert_eq!(
        live.next().await.ok_or("it ended")??.to_string(),
        "Band A signal: S0 -> S5"
    );
    let heard = bench.heard();
    let asked = ["SM 0", "ID", "SM 0"];
    assert!(heard.windows(3).any(|three| three == asked), "{heard:?}");

    // A reading that is never answered is an error once, and the others go on.
    bench.show("SM 0", [""]);
    let error = live.next().await.ok_or("it ended")?;
    assert!(matches!(error, Err(Error::Timeout { .. })), "{error:?}");
    bench.show("SM 1", ["SM 1,3"]);
    assert_eq!(
        live.next().await.ok_or("it ended")??.to_string(),
        "Band B signal: S9 -> S3"
    );
    Ok(())
}

/// The times at which a round began, from the commands of some seconds.
async fn rounds(bench: &Bench, live: &mut LiveStatus<Wire>) -> Result<Vec<Duration>, Error> {
    let _commands = bench.heard();
    assert_eq!(changes(live).await?, Vec::<String>::new());
    let heard = bench.heard_at().into_iter();
    let first = heard.filter(|(_time, command)| command == "VM 0");
    Ok(first.map(|(time, _command)| time).collect())
}

#[tokio::test(start_paused = true)]
async fn a_pause_follows_each_round() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    for pause in [ROUND_PAUSE, Duration::from_millis(500), Duration::ZERO] {
        live.set_pause(pause);
        // The pause that was set before may still be under way.
        let _rounds = rounds(&bench, &mut live).await?;
        let rounds = rounds(&bench, &mut live).await?;
        // Eleven commands of a millisecond each.
        let expected = pause + Duration::from_millis(11);
        for pair in rounds.windows(2) {
            let [one, next] = pair else {
                return Err("a window holds two".into());
            };
            let apart = next.saturating_sub(*one);
            assert!(
                apart >= expected && apart < expected + Duration::from_millis(3),
                "{apart:?} apart with a pause of {pause:?}"
            );
        }
        assert!(rounds.len() > 4, "{rounds:?}");
    }
    Ok(())
}

/// A program that set something need not wait for the pause to see it.
#[tokio::test(start_paused = true)]
async fn the_next_round_follows_a_command_at_once() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    live.set_pause(Duration::from_secs(600));
    // The first round, and the beginning of the pause after it.
    assert_eq!(changes(&mut live).await?, Vec::<String>::new());
    let start = Instant::now();
    bench.show("FO 0", [TUNED]);
    let _radio = live.radio().await;
    let event = live.next().await.ok_or("it ended")??;
    assert_eq!(event.to_string(), TUNED_EVENT);
    assert!(
        start.elapsed() < Duration::from_millis(20),
        "{:?}",
        start.elapsed()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn stop_gives_the_connection_back() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    assert!(
        once(live.next()).await.is_none(),
        "the reading takes a while"
    );
    let mut radio = live.stop().await;
    assert_eq!(radio.timeout(), DEFAULT_TIMEOUT);
    assert_eq!(radio.get_power_level(Band::A).await?, PowerLevel::High);
    Ok(())
}

/// A value that this crate does not know is an error of that value only.
#[tokio::test(start_paused = true)]
async fn a_value_that_cannot_be_read_does_not_end_it() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    bench.show("VM 0", ["VM 0,9"]);
    bench.show("SM 0", ["SM 0,5"]);
    let error = live.next().await.ok_or("it ended")?;
    assert!(matches!(error, Err(Error::Protocol(_))), "{error:?}");
    let event = live.next().await.ok_or("it ended")??;
    assert_eq!(event.to_string(), "Band A signal: S0 -> S5");
    assert_eq!(live.status().band(Band::A).tuning(), TuningMode::Vfo);
    // It is said once and not in every round, but again after the value was read.
    assert!(changes(&mut live).await?.is_empty(), "nothing more to say");
    bench.show("VM 0", ["VM 0,2"]);
    assert_eq!(changes(&mut live).await?, ["Band A tuning: VFO -> CALL"]);
    bench.show("VM 0", ["VM 0,9"]);
    let error = timeout(Duration::from_secs(3), live.next()).await?;
    assert!(matches!(error, Some(Err(Error::Protocol(_)))), "{error:?}");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_lost_connection_ends_it() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    bench.show("FO 0", [TUNED]);
    let event = live.next().await.ok_or("it ended")??;
    assert_eq!(event.to_string(), TUNED_EVENT);
    bench.unplug();
    let error = live.next().await;
    assert!(matches!(error, Some(Err(Error::Transport(_)))), "{error:?}");
    let _commands = bench.heard();
    for _ in 0..3 {
        let end = live.next().await;
        assert!(end.is_none(), "{end:?}");
    }
    assert_eq!(bench.heard(), Vec::<String>::new());
    // The status stays, and tells after a new connection what changed meanwhile.
    let old = live.status().clone();
    assert_eq!(old.band(Band::A).frequency().to_string(), "146.520000 MHz");
    let bench = Bench::new();
    let mut live = LiveStatus::new(bench.connect(), old);
    assert_eq!(
        changes(&mut live).await?,
        ["Band A frequency: 146.520000 MHz -> 145.190000 MHz"]
    );
    Ok(())
}

const SENTENCE: &str = "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47";
const PACKET: &str = "N0CALL-7>APRS,WIDE1-1*:>on the air";

/// What the radio sends by itself is reported when it comes: during a reading,
/// in the pause after a round, and during a command of the caller.
#[tokio::test(start_paused = true)]
async fn output_is_reported_as_it_comes() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    live.set_pause(Duration::from_secs(3600));
    bench.show("FO 0", [TUNED]);
    bench.send_after(Duration::ZERO, SENTENCE);
    bench.send_after(Duration::ZERO, PACKET);
    let first = live.next().await.ok_or("it ended")??;
    assert!(
        matches!(first, StatusEvent::Output(PcOutput::Sentence(_))),
        "{first:?}"
    );
    assert_eq!((first.band(), first.to_string().as_str()), (None, SENTENCE));
    assert_eq!(changes(&mut live).await?, [PACKET, TUNED_EVENT]);

    let _commands = bench.heard();
    let begin = Instant::now();
    bench.send_after(Duration::from_secs(60), PACKET);
    let event = live.next().await.ok_or("it ended")??;
    assert_eq!(event.to_string(), PACKET);
    assert_eq!(begin.elapsed(), Duration::from_secs(60));
    assert_eq!(bench.heard(), Vec::<String>::new(), "the pause goes on");

    bench.send_after(Duration::ZERO, SENTENCE);
    let radio = live.radio().await;
    assert_eq!(radio.get_smeter(Band::A).await?.as_raw(), 0);
    assert_eq!(changes(&mut live).await?, [SENTENCE]);
    Ok(())
}

/// Lines that come all through the pause do not make it longer.
#[tokio::test(start_paused = true)]
async fn readings_go_on_among_output() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    for number in 0..5000 {
        bench.send_after(Duration::from_millis(number), SENTENCE);
    }
    for _ in 0..40 {
        let event = live.next().await.ok_or("it ended")??;
        assert_eq!(event.to_string(), SENTENCE);
    }
    bench.show("FO 0", [TUNED]);
    let begin = Instant::now();
    let mut lines = 0;
    while live.next().await.ok_or("it ended")??.to_string() != TUNED_EVENT {
        lines += 1;
    }
    let needed = begin.elapsed();
    assert!(
        needed < ROUND_PAUSE + Duration::from_millis(20),
        "{needed:?}"
    );
    assert!(lines > 50, "{lines}");
    Ok(())
}

/// The radio is slow at times, and then gets the time that the caller has set.
#[tokio::test(start_paused = true)]
async fn a_slow_reply_is_waited_for() -> TestResult {
    for (delay, own, answered) in [
        (3000, None, true),
        (6000, None, false),
        (6000, Some(Duration::from_secs(8)), true),
        (3000, Some(Duration::from_secs(2)), false),
    ] {
        let bench = Bench::new();
        let mut radio = bench.connect();
        if let Some(own) = own {
            radio.set_timeout(own);
        }
        let mut live = radio.watch().await?;
        bench.show("SM 0", ["SM 0,5"]);
        bench.deliver(Duration::from_millis(delay), usize::MAX);
        let event = live.next().await.ok_or("it ended")?;
        if answered {
            assert_eq!(event?.to_string(), "Band A signal: S0 -> S5");
        } else {
            assert!(
                matches!(
                    event,
                    Err(Error::Timeout {
                        operation: TimeoutOperation::Command(_),
                        ..
                    })
                ),
                "{event:?}"
            );
            assert!(live.next().await.is_none(), "the radio is not asked again");
        }
    }
    Ok(())
}

/// A command of the caller that gets no answer ends it only if the radio
/// answers nothing else either.
#[tokio::test(start_paused = true)]
async fn an_unanswered_command_does_not_end_it() -> TestResult {
    for answers_id in [true, false] {
        let bench = Bench::new();
        let mut live = bench.watch().await?;
        bench.ignore("PC 0");
        if !answers_id {
            bench.ignore("ID");
        }
        bench.show("SM 0", ["SM 0,5"]);
        let level = live.radio().await.get_power_level(Band::A).await;
        assert!(matches!(level, Err(Error::Timeout { .. })), "{level:?}");
        let next = live.next().await.ok_or("it ended")?;
        if answers_id {
            assert_eq!(next?.to_string(), "Band A signal: S0 -> S5");
        } else {
            assert!(matches!(next, Err(Error::Timeout { .. })), "{next:?}");
            assert!(live.next().await.is_none(), "it has ended");
        }
    }
    Ok(())
}

/// The caller gives up a command of its own while the radio still works on it.
#[tokio::test(start_paused = true)]
async fn a_dropped_command_does_not_end_it() -> TestResult {
    let bench = Bench::new();
    let mut live = bench.watch().await?;
    bench.deliver(Duration::from_millis(300), usize::MAX);
    let radio = live.radio().await;
    let dropped = timeout(Duration::from_millis(10), radio.get_power_level(Band::A)).await;
    assert!(dropped.is_err(), "{dropped:?}");
    bench.show("SM 0", ["SM 0,5"]);
    let event = live.next().await.ok_or("it ended")??;
    assert_eq!(event.to_string(), "Band A signal: S0 -> S5");
    Ok(())
}

/// A program can follow the radio in a task of its own.
#[tokio::test(start_paused = true)]
async fn it_runs_in_a_task_of_its_own() -> TestResult {
    let bench = Bench::new();
    let radio = bench.connect();
    bench.show("BY 0", ["BY 0,0", "BY 0,1"]);
    let task = tokio::spawn(async move {
        let mut live = radio.watch().await?;
        let event = live.next().await.transpose()?;
        Ok::<_, Error>((event, live.stop().await))
    });
    let (event, radio) = task.await??;
    assert_eq!(
        event.map(|event| event.to_string()),
        Some("Band A squelch: closed -> open".to_owned())
    );
    drop(radio);
    Ok(())
}

/// The UR callsign stands in the text of a band on D-STAR only.
#[tokio::test(start_paused = true)]
async fn a_band_on_dstar_shows_whom_it_calls() -> TestResult {
    for (mode, call, shown) in [
        (0, "W1AW", false),
        (1, "W1AW", true),
        (4, "W1AW", true),
        (1, "", false),
    ] {
        let bench = Bench::new();
        let reply =
            format!("FO 0,0145190000,0000600000,2,2,{mode},0,0,0,0,0,2,08,08,000,0,{call},0,00");
        bench.show("FO 0", [&reply]);
        let status = bench.connect().read_status().await?;
        let band = status.band(Band::A);
        assert_eq!(band.details().ur_call, UrCallsign::new(call)?);
        assert_eq!(band.to_string().contains(", UR "), shown, "{band}");
    }
    Ok(())
}
