//! What the radio sends by itself, while the library works on the same port.

use std::time::Duration;

use kenwood_tmd750::protocol::cat::Response;
use kenwood_tmd750::protocol::line::CatLine;
use kenwood_tmd750::protocol::mcp::regions;
use kenwood_tmd750::types::{
    Address, Band, Frequency, GpsSettings, NmeaSentence, NmeaSentences, SelectableTncMode,
    SquelchLevel,
};
use kenwood_tmd750::{Error, PcOutput, Radio, Setting, StatusEvent};
use nmea_codec::{NmeaError, RawSentence, Sentence, Waypoint};
use tmd750_emu::radio::{Connection, EmulatedRadio, Port};

use crate::support::{
    Failure, Findings, TestResult, change_settings, connect, find_radio, packet, switch_on,
};

/// A radio that sends GPS data and the packets of band B to the panel's USB
/// port.
async fn talkative() -> Result<(EmulatedRadio, Radio<Connection>), Failure> {
    let emulated = switch_on()?;
    let changes = [
        Setting::GpsOutputInterface.to("USB (Panel)")?,
        Setting::AprsOutputInterface.to("USB (Panel)")?,
        Setting::AprsPcOutput.to("Raw Packets")?,
    ];
    change_settings(&emulated, changes).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_tnc_mode(SelectableTncMode::Aprs, Band::B).await?;
    let gps = GpsSettings {
        gps_enabled: true,
        pc_output: true,
    };
    radio.set_gps_settings(gps).await?;
    Ok((emulated, radio))
}

/// A sentence of the GPS receiver at no real station, with `number` as its
/// time.
fn sentence(number: u32) -> Result<RawSentence, NmeaError> {
    let (minute, second) = (number / 60, number % 60);
    RawSentence::new(&format!(
        "GPGGA,12{minute:02}{second:02},0000.0000,N,00000.0000,E,1,08,1.0,0.0,M,0.0,M,,"
    ))
}

/// A receiver that sends its data once a second, without end. Its time is odd
/// when it has a fix.
async fn gps_receiver(emulated: &EmulatedRadio) -> Result<std::convert::Infallible, Failure> {
    for second in 0..60 {
        let quality = second % 2;
        let status = if quality == 1 { "A" } else { "V" };
        let time = format!("1200{second:02}.000");
        for body in [
            format!("GNGGA,{time},4807.0380,N,01131.0000,E,{quality},08,0.9,545.4,M,46.9,M,,"),
            format!("GNRMC,{time},{status},4807.0380,N,01131.0000,E,022.4,084.4,010126,,,A"),
        ] {
            emulated.receive_gps_sentence(RawSentence::new(&body)?.as_str())?;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err("a minute is over".into())
}

/// The position comes from the receiver, and the radio is as before.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn the_position_is_read_with_one_call() -> TestResult {
    let emulated = switch_on()?;
    let mut tm_d750 = find_radio(&emulated).await?;
    let wrong_port = tm_d750
        .read_position()
        .await
        .map_err(|error| error.to_string());
    assert!(
        wrong_port
            .as_ref()
            .is_err_and(|error| error.contains("Menu 982")),
        "the data goes to the main unit's port: {wrong_port:?}"
    );
    change_settings(&emulated, [Setting::GpsOutputInterface.to("USB (Panel)")?]).await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let only_satellites = NmeaSentences::new().with(NmeaSentence::Gsv);
    radio.set_gps_sentences(only_satellites).await?;
    let readings = async {
        let mut fixes = Vec::new();
        for _ in 0..6 {
            fixes.push(radio.read_position().await?);
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        assert_eq!(radio.get_gps_sentences().await?, only_satellites);
        let gps = radio.get_gps_settings().await?;
        assert!(gps.gps_enabled && !gps.pc_output, "{gps:?}");
        Ok::<_, Failure>(fixes)
    };
    let fixes = tokio::select! {
        ended = gps_receiver(&emulated) => return Err(format!("{ended:?}").into()),
        fixes = readings => fixes?,
    };
    assert!(fixes.contains(&None), "without a fix: {fixes:?}");
    let fix = fixes.iter().flatten().next().ok_or("no fix")?;
    assert_eq!(
        fix.to_string(),
        "48.117300, 11.516667, 545.4 m, 8 satellites"
    );
    assert_eq!(fix.date().ok_or("no date")?.to_string(), "2026-01-01");
    let gps_off = GpsSettings {
        gps_enabled: false,
        pc_output: false,
    };
    radio.set_gps_settings(gps_off).await?;
    let off = radio.read_position().await;
    assert!(matches!(off, Err(Error::GpsOff)), "{off:?}");
    Ok(())
}

/// While the output is on, one call after the other returns every position of
/// the receiver, and none twice. Every second one of them is a fix.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_radio_that_moves_is_followed() -> TestResult {
    let (emulated, mut radio) = talkative().await?;
    let readings = async {
        let mut fixes = Vec::new();
        for _ in 0..20 {
            fixes.push(radio.read_position().await?);
        }
        Ok::<_, Failure>(fixes)
    };
    let fixes = tokio::select! {
        ended = gps_receiver(&emulated) => return Err(format!("{ended:?}").into()),
        fixes = readings => fixes?,
    };
    let mut neighbors = fixes.iter().zip(fixes.iter().skip(1));
    assert!(
        neighbors.all(|(one, next)| one.is_some() != next.is_some()),
        "{fixes:?}"
    );
    Ok(())
}

/// Let the radio receive GPS data and packets in turn, without end. The result
/// is what it makes of them, as `lines` gathers it.
async fn receive_all_the_time(
    emulated: &EmulatedRadio,
    lines: &mut Vec<String>,
) -> Result<std::convert::Infallible, Failure> {
    for number in 0.. {
        tokio::time::sleep(Duration::from_millis(23)).await;
        if number % 3 == 0 {
            // With bytes that are no text.
            emulated.receive_packet(&packet(
                [format!(">{number}").as_bytes(), b"\xC3\0"].concat(),
            )?)?;
            lines.push(format!(
                "W1AW-7>APK005,W1ABC-1*,WIDE2-1:>{number}<0xc3><0x00>"
            ));
        } else {
            let sentence = sentence(number)?;
            emulated.receive_gps_sentence(sentence.as_str())?;
            lines.push(sentence.to_string());
        }
    }
    Err("the numbers ended".into())
}

/// Commands that change and read something, over and over, with all that came
/// meanwhile. They tune band A, because the radio loses a packet when the band
/// is tuned that receives it.
async fn work(radio: &mut Radio<Connection>) -> Result<Vec<PcOutput>, Failure> {
    let unknown = CatLine::new("AI")?;
    let mut output = Vec::new();
    for step in 0..40 {
        let frequency = Frequency::new(145_000_000 + step * 25_000)?;
        radio.set_frequency(Band::A, frequency).await?;
        let level = SquelchLevel::new(u8::try_from(step % 32)?)?;
        radio.set_squelch(Band::B, level).await?;
        let refused = radio.send_cat_line(&unknown).await?;
        assert_eq!(refused, Response::Rejected, "the radio does not know AI");
        let tuned = radio.get_frequency(Band::A).await?;
        assert_eq!(tuned, frequency, "in round {step}");
        output.extend(std::iter::from_fn(|| radio.take_output()));
    }
    Ok(output)
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn commands_go_on_and_no_line_is_lost() -> TestResult {
    let (emulated, mut radio) = talkative().await?;
    let mut sent = Vec::new();
    let mut output = tokio::select! {
        ended = receive_all_the_time(&emulated, &mut sent) => return Err(format!("{ended:?}").into()),
        output = work(&mut radio) => output?,
    };
    let soon = Duration::from_millis(200);
    while let Ok(line) = tokio::time::timeout(soon, radio.next_output()).await {
        output.push(line?);
    }
    assert!(sent.len() > 40, "{} lines are too few", sent.len());
    let output: Vec<String> = output.iter().map(ToString::to_string).collect();
    assert_eq!(output, sent);
    Ok(())
}

/// An unread GPS line survives entry into programming mode on every restart.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn sessions_begin_and_end_among_output() -> TestResult {
    let (emulated, radio) = talkative().await?;
    drop(radio);
    let sessions = async {
        change_settings(&emulated, [Setting::Beep.to("Off")?]).await?;
        let page = regions::writable_page_for(Address::new(0x1_2000)?).ok_or("no such page")?;
        for number in 3_000..3_005 {
            let mut radio = connect(&emulated, Port::PanelUsb).await?;
            while radio.take_output().is_some() {}
            // Let the deck send a distinct line while the port is open but
            // before the library starts reading the reply to the entry command.
            let pending = sentence(number)?;
            emulated.receive_gps_sentence(pending.as_str())?;
            tokio::time::sleep(Duration::from_millis(50)).await;
            let mut session = radio.enter_mcp().await?;
            assert_eq!(session.read_page(page).await?.len(), page.len());
            session.exit().await?;
            let matched = std::iter::from_fn(|| radio.take_output())
                .filter(|line| line.to_string() == pending.as_str())
                .count();
            assert_eq!(matched, 1, "GPS sentence {number} at entry");
            drop(radio);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Ok(())
    };
    let mut sent = Vec::new();
    tokio::select! {
        ended = receive_all_the_time(&emulated, &mut sent) => Err(format!("{ended:?}").into()),
        done = sessions => done,
    }
}

/// While the radio is watched, a line is an event, and so is a change at the
/// panel.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn lines_and_changes_are_events_of_a_watched_radio() -> TestResult {
    let (emulated, radio) = talkative().await?;
    let mut live = radio.watch().await?;
    let sentence = sentence(1)?;
    emulated.receive_gps_sentence(sentence.as_str())?;
    let level = SquelchLevel::new(12)?;
    emulated.turn_squelch_knob(Band::A, level)?;
    emulated.receive_packet(&packet(">heard")?)?;
    let mut events = Vec::new();
    while let Ok(event) = tokio::time::timeout(Duration::from_secs(2), live.next()).await {
        events.push(event.ok_or("it ended")??);
    }
    let output: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            StatusEvent::Output(output) => Some(output.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(output.len(), 2, "{output:?}");
    for line in [sentence.as_str(), "W1AW-7>APK005,W1ABC-1*,WIDE2-1:>heard"] {
        assert!(output.iter().any(|output| output == line), "{output:?}");
    }
    assert!(
        events.iter().any(
            |event| matches!(event, StatusEvent::Squelch { band: Band::A, to, .. } if *to == level)
        ),
        "{events:?}"
    );
    Ok(())
}

/// The radio passes on what the GPS receiver says, also when that cannot be
/// read. Neither commands nor a watched radio stop at it.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_sentence_that_cannot_be_read_ends_nothing() -> TestResult {
    const WRONG: [&str; 2] = ["$GPGGA,120000,wrong*00", "$GPGGA,\u{1}*00"];
    let (emulated, mut radio) = talkative().await?;
    for wrong in WRONG {
        emulated.receive_gps_sentence(wrong)?;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let level = radio.get_squelch(Band::A).await?;
        assert_eq!(level, SquelchLevel::new(5)?, "after {wrong:?}");
        let output = radio.take_output();
        assert!(matches!(output, Some(PcOutput::Other(_))), "{output:?}");
    }

    let mut live = radio.watch().await?;
    for (wrong, level) in WRONG.into_iter().zip([11, 12]) {
        emulated.receive_gps_sentence(wrong)?;
        let level = SquelchLevel::new(level)?;
        emulated.turn_squelch_knob(Band::A, level)?;
        let (mut has_output, mut has_change) = (false, false);
        while let Ok(event) = tokio::time::timeout(Duration::from_secs(2), live.next()).await {
            match event.ok_or("it ended")?? {
                StatusEvent::Output(PcOutput::Other(_)) => has_output = true,
                StatusEvent::Squelch { to, .. } if to == level => has_change = true,
                event => return Err(format!("unexpected: {event:?}").into()),
            }
        }
        assert!(has_output && has_change, "{wrong:?}");
    }
    Ok(())
}

/// What a packet with a position says, and what a waypoint made of it should.
struct Heard {
    information: &'static [u8],
    name: &'static str,
    position: &'static str,
    altitude_meters: Option<f64>,
    speed_and_course: Option<(f64, f64)>,
    symbol: (char, char),
}

/// Positions with everything that is difficult about them. The one with a speed
/// is the last, because the firmware can repeat it for a later packet that has
/// none.
const HEARD: [Heard; 6] = [
    Heard {
        information: b"!3903.50N/07201.75W-at home",
        name: "W1AW-7",
        position: "39.058333, -72.029167",
        altitude_meters: None,
        speed_and_course: None,
        symbol: ('/', '-'),
    },
    Heard {
        information: b"!3903.50S/07201.75E-below the sea/A=-00098",
        name: "W1AW-7",
        position: "-39.058333, 72.029167",
        altitude_meters: Some(-30.0),
        speed_and_course: None,
        symbol: ('/', '-'),
    },
    Heard {
        information: b";te*t,6   *010000z3903.50N/07201.75W,",
        name: "te*t,6",
        position: "39.058333, -72.029167",
        altitude_meters: None,
        speed_and_course: None,
        symbol: ('/', ','),
    },
    Heard {
        information: b")HOTEL!3903.50N\\07201.75W*",
        name: "HOTEL",
        position: "39.058333, -72.029167",
        altitude_meters: None,
        speed_and_course: None,
        symbol: ('\\', '*'),
    },
    Heard {
        information: b"!39  .  N/072  .  W-somewhere",
        name: "W1AW-7",
        position: "39.000000, -72.000000",
        altitude_meters: None,
        speed_and_course: None,
        symbol: ('/', '-'),
    },
    Heard {
        information: b"!3903.50N/07201.75W>088/036/A=001234",
        name: "W1AW-7",
        position: "39.058333, -72.029167",
        altitude_meters: Some(376.0),
        speed_and_course: Some((36.0, 88.0)),
        symbol: ('/', '>'),
    },
];

/// The next waypoint that the radio sends.
async fn waypoint(radio: &mut Radio<Connection>) -> Result<Waypoint, Failure> {
    let output = tokio::time::timeout(Duration::from_secs(2), radio.next_output()).await??;
    match output {
        PcOutput::Sentence(Sentence::Waypoint(waypoint)) => Ok(waypoint),
        other => Err(format!("no waypoint: {other}").into()),
    }
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn waypoints_say_what_the_packets_said() -> TestResult {
    let mut findings = Findings::default();
    for format in ["NMEA", "MAGELLAN", "KENWOOD"] {
        let emulated = switch_on()?;
        let changes = [
            Setting::AprsOutputInterface.to("USB (Panel)")?,
            Setting::AprsPcOutput.to("Waypoint")?,
            Setting::AprsWaypointFormat.to(format)?,
            Setting::AprsWaypointLength.to("9-Char")?,
        ];
        change_settings(&emulated, changes).await?;
        let mut radio = connect(&emulated, Port::PanelUsb).await?;
        radio.set_tnc_mode(SelectableTncMode::Aprs, Band::A).await?;
        for heard in &HEARD {
            emulated.receive_packet(&packet(heard.information)?)?;
            let what = format!("{format} {}", heard.information.escape_ascii());
            let Some(waypoint) = findings.value(&what, waypoint(&mut radio).await) else {
                continue;
            };
            let what = format!("{what}: {waypoint:?}");
            findings.holds(waypoint.name() == heard.name, &what);
            findings.holds(waypoint.position().to_string() == heard.position, &what);
            let altitude_meters = heard.altitude_meters.filter(|_| format != "NMEA");
            findings.holds(waypoint.altitude_meters() == altitude_meters, &what);
            let is_kenwood = format == "KENWOOD";
            let speed_and_course = waypoint.speed_knots().zip(waypoint.course_degrees());
            findings.holds(
                speed_and_course == heard.speed_and_course.filter(|_| is_kenwood),
                &what,
            );
            findings.holds(
                waypoint.symbol() == is_kenwood.then_some(heard.symbol),
                &what,
            );
            findings.holds(waypoint.time().is_some() == is_kenwood, &what);
            findings.holds(waypoint.date().is_some() == is_kenwood, &what);
        }
    }
    findings.conclude()
}
