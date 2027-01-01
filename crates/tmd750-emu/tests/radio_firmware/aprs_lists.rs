//! The APRS stations and messages that the radio received: the firmware decodes
//! and stores the packets, and the library reads the lists and changes them.

use std::iter;
use std::time::Duration;

use ax25_codec::Ax25Packet;
use kenwood_tmd750::memory::aprs_messages::{
    APRS_MESSAGE_CAPACITY, APRS_MESSAGE_RECORD_SIZE, AprsMessage, AprsMessages, MessageState,
};
use kenwood_tmd750::memory::aprs_stations::{
    APRS_STATION_CAPACITY, APRS_STATION_RECORD_SIZE, AprsStation, AprsStations,
};
use kenwood_tmd750::memory::mic_e::{MicEFamily, MicETypeCode, MicETypeCodeTables};
use kenwood_tmd750::types::{
    AprsCallsign, Band, ClockComponents, RealTimeClock, Region, SelectableTncMode,
};
use kenwood_tmd750::{Configuration, MemoryPart};
use tmd750_emu::radio::{EmulatedRadio, Port};
use tmd750_fw::release::FirmwareVersion;

use super::support::{Failure, Findings, PORTS_VANISH, TestResult, connect, find_radio, switch_on};
use crate::checks::lists::put;

/// The radio has stored what a packet brought, and has answered it.
const STORED: Duration = Duration::from_secs(3);

/// The clock of the radio at this second.
fn clock(second: u8) -> Result<RealTimeClock, Failure> {
    let components = ClockComponents {
        year: 2026,
        month: 12,
        day: 25,
        hour: 14,
        minute: 30,
        second,
    };
    Ok(RealTimeClock::new(components)?)
}

/// Switch on a radio with the callsign `N0CALL-7`, and let it listen.
async fn listening_radio() -> Result<EmulatedRadio, Failure> {
    let emulated = switch_on()?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    let callsign = AprsCallsign::new("N0CALL-7")?;
    radio.set_aprs_callsign(&callsign).await?;
    drop(radio);
    listen(&emulated).await?;
    Ok(emulated)
}

/// Set the clock, and turn on APRS mode.
pub(crate) async fn listen(emulated: &EmulatedRadio) -> TestResult {
    let mut radio = connect(emulated, Port::PanelUsb).await?;
    radio.set_real_time_clock(clock(0)?).await?;
    radio.set_tnc_mode(SelectableTncMode::Aprs, Band::A).await?;
    Ok(())
}

/// Let the radio receive packets, one after the other.
pub(crate) async fn hear<'a>(
    emulated: &EmulatedRadio,
    packets: impl IntoIterator<Item = &'a str>,
) -> TestResult {
    for text in packets {
        let packet = Ax25Packet::from_text(text.as_bytes())?;
        emulated.receive_packet(&packet.to_bytes())?;
        tokio::time::sleep(STORED).await;
    }
    Ok(())
}

/// The packets that the radio has transmitted since the last call.
pub(crate) fn transmitted(emulated: &EmulatedRadio) -> Result<Vec<String>, Failure> {
    let packets = emulated.take_sent_packets()?;
    packets
        .iter()
        .map(|packet| Ok(Ax25Packet::from_bytes(packet)?.to_string()))
        .collect()
}

/// Read these parts of the memory in a programming session of its own.
pub(crate) async fn read(
    emulated: &EmulatedRadio,
    regions: &[Region],
) -> Result<Configuration, Failure> {
    let mut radio = connect(emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let memory = session.read_regions(regions, |_progress| async {}).await?;
    session.exit().await?;
    drop(radio);
    tokio::time::sleep(PORTS_VANISH).await;
    Ok(memory)
}

/// Read both lists.
pub(crate) async fn read_lists(emulated: &EmulatedRadio) -> Result<Configuration, Failure> {
    let regions = [AprsStations::regions(), AprsMessages::regions()];
    read(emulated, &regions.concat()).await
}

/// Write what differs, check that the radio stores it like this, and let it
/// listen again.
pub(crate) async fn write(
    emulated: &EmulatedRadio,
    before: &Configuration,
    after: &Configuration,
) -> TestResult {
    let pages = before.replacements(after)?;
    assert_ne!(pages.len(), 0, "there is something to write");
    let mut radio = connect(emulated, Port::PanelUsb).await?;
    let mut session = radio.enter_mcp().await?;
    let _report = session
        .compare_exchange_pages(&pages, |_page| async { Ok(()) }, |_progress| async {})
        .await?;
    session.exit().await?;
    drop(radio);
    tokio::time::sleep(PORTS_VANISH).await;
    let regions: Vec<Region> = after.regions().collect();
    assert!(read(emulated, &regions).await? == *after, "as written");
    listen(emulated).await
}

/// What the library reads of a station, without the time. A field that is not
/// there is left out.
fn station(station: &AprsStation) -> String {
    let mut parts = vec![format!("{}: {}", station.name(), station.kind())];
    let mut add = |name: &str, value: Option<String>| {
        parts.extend(value.map(|value| format!("{name} {value}")));
    };
    let number = |value: Option<u16>| value.map(|value| value.to_string());
    add("of", station.sender());
    add("at", station.place().map(|place| place.to_string()));
    let missing = station.position_ambiguity();
    add("without digits", (missing > 0).then(|| missing.to_string()));
    add("course", number(station.course_degrees()));
    add("knots", number(station.speed_knots()));
    let altitude = station.altitude_meters();
    add("meters", altitude.map(|altitude| altitude.to_string()));
    add("symbol", station.symbol().map(|symbol| symbol.to_string()));
    let comment = station.position_comment();
    add("says", comment.map(|comment| comment.to_string()));
    if let Some(weather) = station.weather() {
        add("wind", number(weather.wind_direction_degrees));
        add("mph", number(weather.wind_speed_mph));
        let temperature = weather.temperature_fahrenheit;
        add("F", temperature.map(|value| value.to_string()));
        add("rain", number(weather.rain_hundredths_inch));
        let humidity = weather.humidity_percent;
        add("humidity", humidity.map(|value| value.to_string()));
        add("pressure", number(weather.pressure_tenths_hpa));
    }
    if let Some(antenna) = station.antenna() {
        add("watts", Some(antenna.power_watts.to_string()));
        add("feet", Some(antenna.height_feet.to_string()));
        add("dB", Some(antenna.gain_db.to_string()));
        add("toward", number(antenna.direction_degrees));
    }
    add("first", station.first_digipeater());
    add("last", station.last_digipeater());
    let text = station.text();
    add("text", (!text.is_empty()).then_some(text));
    parts.join(", ")
}

/// What the library reads of a message, without the time.
fn message(message: &AprsMessage) -> String {
    let mut parts = vec![format!(
        "{}: {} {}",
        message.callsign(),
        message.state(),
        message.kind()
    )];
    parts.extend(message.number().map(|number| format!("number {number}")));
    parts.extend(message.group().map(|group| format!("to {group}")));
    parts.push(format!("text {}", message.text()));
    parts.join(", ")
}

/// A packet, and the station that the list has after it. `None` is a packet
/// that makes no entry.
type Heard = (&'static str, Option<&'static str>);

/// Every kind of packet, each from another station.
const STATIONS: [Heard; 37] = [
    (
        "FIXED>APK005,WIDE1-1,WIDE2-2:!3407.03S/05830.50W-plain",
        Some("FIXED: Fixed, at S 34°07.0300' W 58°30.5000', symbol /-, text plain"),
    ),
    (
        "MOVING>APK005,W1ABC-1*,WIDE2-1:=4807.03N/01131.00E>090/010/A=000100abc",
        Some(
            "MOVING: Moving, at N 48°07.0300' E 11°31.0000', course 90, knots 10, meters 30, \
             symbol />, first W1ABC-1, text /A=000100abc",
        ),
    ),
    (
        "BELOW>APK005:!4903.50N/07201.75W-/A=-00100",
        Some("BELOW: Fixed, at N 49°03.5000' W 72°01.7500', meters -30, symbol /-, text /A=-00100"),
    ),
    (
        "TIMED>APK005:/092345z4903.50N/07201.75W>088/036time",
        Some(
            "TIMED: Moving, at N 49°03.5000' W 72°01.7500', course 88, knots 36, symbol />, \
             text time",
        ),
    ),
    (
        "DIGITS>APK005:!49  .  N/072  .  W-ambiguous",
        Some(
            "DIGITS: Fixed, at N 49°00.0000' W 72°00.0000', without digits 4, symbol /-, \
             text ambiguous",
        ),
    ),
    (
        "PHG>APK005:!4903.50N/07201.75W#PHG5132phg text",
        Some(
            "PHG: Fixed, at N 49°03.5000' W 72°01.7500', symbol /#, watts 25, feet 20, dB 3, \
             toward 90, text phg text",
        ),
    ),
    (
        "ALLWAY>APK005:!4903.50N/07201.75W#PHG7140",
        Some("ALLWAY: Fixed, at N 49°03.5000' W 72°01.7500', symbol /#, watts 49, feet 20, dB 4"),
    ),
    (
        "COMP>APRS:=/5L!!<*e7>7P[compressed",
        Some(
            "COMP: Compress, at N 49°30.0000' W 72°45.0002', course 88, knots 36, symbol />, \
             text compressed",
        ),
    ),
    (
        "GRID>APRS:>IO91SX/G",
        Some("GRID: GRID-SQ, at N 51°58.7500' W 0°27.5000', symbol /G"),
    ),
    (
        "MICE>T7SYWP:`(_fn\"Oj/no type",
        Some(
            "MICE: MicE, at N 47°39.7000' W 112°07.7400', course 251, knots 20, symbol /j, \
             says In Service, text no type",
        ),
    ),
    (
        "FTM400>T7SYWP:`(_fn\"Oj/`\"4T}with altitude_%",
        Some(
            "FTM400: FTM-400D, at N 47°39.7000' W 112°07.7400', course 251, knots 20, meters 61, \
             symbol /j, says In Service, text with altitude",
        ),
    ),
    (
        "HAND>T7SYWP:`(_fn\"Oj/>handheld&",
        Some(
            "HAND: TH-D75, at N 47°39.7000' W 112°07.7400', course 251, knots 20, symbol /j, \
             says In Service, text handheld",
        ),
    ),
    (
        "MOBILE>T7SYWP:`(_fn\"Oj/]mobile&",
        Some(
            "MOBILE: TM-D750, at N 47°39.7000' W 112°07.7400', course 251, knots 20, symbol /j, \
             says In Service, text mobile",
        ),
    ),
    (
        "RMC>GPSMV:$GPRMC,063909,A,3349.4302,N,11700.3721,W,43.022,89.3,291099,13.6,E*52",
        Some("RMC: GOOD/RMC, at N 33°49.4302' W 117°00.3721', course 89, knots 43, symbol />"),
    ),
    (
        "GGA>GPSMV:$GPGGA,102705,5157.9762,N,00029.3256,W,1,04,2.0,75.7,M,47.6,M,,*62",
        Some("GGA: GOOD/GGA, at N 51°57.9762' W 0°29.3256', meters 75, symbol />"),
    ),
    (
        "NOFIX>GPSMV:$GPGGA,102705,5157.9762,N,00029.3256,W,0,04,2.0,75.7,M,47.6,M,,*63",
        Some("NOFIX: LAST/GGA, at N 51°57.9762' W 0°29.3256', meters 75, symbol />"),
    ),
    (
        "GLL>GPSMV:$GPGLL,2554.459,S,08020.187,E,154027.281,A*2D",
        Some("GLL: GOOD/GLL, at S 25°54.4590' E 80°20.1870', symbol />"),
    ),
    (
        "W1AW>APRS,W1ABC-1*:;LEADER   *092345z4903.50N/07201.75W>088/036object text",
        Some(
            "LEADER: Object, of W1AW, at N 49°03.5000' W 72°01.7500', course 88, knots 36, \
             symbol />, first W1ABC-1, text object text",
        ),
    ),
    ("W1AW>APRS:;GONE     *092345z4903.50N/07201.75W-", None),
    (
        "W1AW>APRS:;GONE     _092345z4903.50N/07201.75W-",
        Some("GONE: Killed Object, of W1AW, at N 49°03.5000' W 72°01.7500', symbol /-"),
    ),
    ("W1AW>APRS:;UNKNOWN  _092345z4903.50N/07201.75W-", None),
    (
        "W1AW>APRS:)AID #2!4903.50N/07201.75WAitem text",
        Some("AID #2: Item, of W1AW, at N 49°03.5000' W 72°01.7500', symbol /A, text item text"),
    ),
    ("W1AW>APRS:)LOST!4903.50N/07201.75WA", None),
    (
        "W1AW>APRS:)LOST_4903.50N/07201.75WA",
        Some("LOST: Killed Item, of W1AW, at N 49°03.5000' W 72°01.7500', symbol /A"),
    ),
    (
        "WX>APRS:!4903.50N/07201.75W_220/004g005t077r001p002P003h50b09900wRSW",
        Some(
            "WX: WX, at N 49°03.5000' W 72°01.7500', symbol /_, wind 220, mph 4, F 77, rain 1, \
             humidity 50, pressure 9900, text p002P003h50b09900wRSW",
        ),
    ),
    (
        "WXONLY>APRS:_10090556c220s004g005t-07r001p002P003h00b10133wRSW",
        Some("WXONLY: WX, wind 220, mph 4, F -7, rain 1, humidity 100, pressure 10133"),
    ),
    (
        "FROST>APRS:!4903.50N/07201.75W_.../...g...t032",
        Some("FROST: WX, at N 49°03.5000' W 72°01.7500', symbol /_, F 32"),
    ),
    (
        "STATUS>APRS:>on the air",
        Some("STATUS: Status, text on the air"),
    ),
    (
        "IDENT>ID:IDENT/R RELAY/D",
        Some("IDENT: ID, text IDENT/R RELAY/D"),
    ),
    (
        "METER>APRS:T#005,199,000,255,073,123,01101001",
        Some("METER: Telemetry, text T#005,199,000,255,073,123,01101001"),
    ),
    (
        "GATE>APK005,W1ABC-1*:}INNER>APRS,TCPIP,GATE*:!4903.50N/07201.75W-third party",
        Some(
            "INNER: Fixed, at N 49°03.5000' W 72°01.7500', symbol /-, first TCPIP, last GATE, \
             text third party",
        ),
    ),
    (
        "TWO>APK005,W1ABC-1*,W1AW-2*,WIDE2-1:!4903.50N/07201.75W-",
        Some("TWO: Fixed, at N 49°03.5000' W 72°01.7500', symbol /-, first W1ABC-1, last W1AW-2"),
    ),
    ("ASK>APRS:?APRS?", None),
    ("OWN>APRS:{Q1qwerty", None),
    ("CAN>APRS:<IGATE,MSG_CNT=1,LOC_CNT=2", None),
    ("CHAT>CQ:plain text", None),
    ("W1AW>APRS:)AB!4903.50N/07201.75WA", None),
];

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn stations_of_each_kind_are_read_with_their_fields() -> TestResult {
    let emulated = listening_radio().await?;
    hear(&emulated, STATIONS.map(|(packet, _)| packet)).await?;
    let memory = read_lists(&emulated).await?;
    let stations = AprsStations::read(&memory)?;
    assert_eq!(stations.unreadable(), [], "each row names a station");
    let found: Vec<String> = stations.iter().rev().map(station).collect();
    let expected = STATIONS.iter().filter_map(|(_, expected)| *expected);
    let mut findings = Findings::default();
    for (found, expected) in found.iter().zip(expected.clone()) {
        findings.holds(found == expected, format!("{found}\n  not {expected}"));
    }
    findings.holds(
        found.len() == expected.count(),
        format!("{} stations", found.len()),
    );
    let first = stations.iter().next_back().ok_or("no station")?;
    let heard = first.heard().ok_or("the clock was set")?;
    findings.holds(
        (clock(0)?..clock(10)?).contains(&heard),
        format!("the first packet came at {heard}"),
    );
    findings.holds(AprsMessages::read(&memory)?.is_empty(), "none is a message");
    findings.conclude()
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_new_packet_keeps_what_it_does_not_bring() -> TestResult {
    let emulated = listening_radio().await?;
    hear(
        &emulated,
        [
            "FIRST>APRS,W1ABC-1*:!4903.50N/07201.75W_220/004g005t077r001p002P003h50b09900",
            "SECOND>T7SYWP:`(_fn\"Oj/\"4T}first text",
            "THIRD>APK005:!4903.50N/07201.75W#PHG5132first text",
            "FIRST>APRS:>a status",
            "SECOND>APK005:!3407.03S/05830.50W-",
        ],
    )
    .await?;
    let stations = AprsStations::read(&read_lists(&emulated).await?)?;
    let found: Vec<String> = stations.iter().map(station).collect();
    assert_eq!(
        found,
        [
            // The altitude and the comment on the position went, the course is old.
            "SECOND: Fixed, at S 34°07.0300' W 58°30.5000', course 251, knots 20, symbol /-, \
             text first text",
            "FIRST: Status, at N 49°03.5000' W 72°01.7500', symbol /_, wind 220, mph 4, F 77, \
             rain 1, humidity 50, pressure 9900, text a status",
            "THIRD: Fixed, at N 49°03.5000' W 72°01.7500', symbol /#, watts 25, feet 20, dB 3, \
             toward 90, text first text",
        ],
        "the last one that was heard is the first"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn own_mic_e_codes_name_the_device() -> TestResult {
    let emulated = switch_on()?;
    let memory = read(&emulated, &MicETypeCodeTables::regions()).await?;
    let mut codes = MicETypeCodeTables::read(&memory)?;
    for (family, position, code) in [
        (MicEFamily::KenwoodHandheld, 0, 'z'),
        (MicEFamily::KenwoodHandheld, 1, '^'),
        (MicEFamily::KenwoodMobile, 4, 'z'),
        (MicEFamily::Yaesu, 2, 'z'),
    ] {
        codes.set(family, position, MicETypeCode::new(code, "Own")?)?;
    }
    let mut after = memory.clone();
    codes.store(&mut after)?;
    write(&emulated, &memory, &after).await?;
    hear(
        &emulated,
        [
            "ONE>T7SYWP:`(_fn\"Oj/>textz",
            "TWO>T7SYWP:`(_fn\"Oj/>text^",
            "THREE>T7SYWP:`(_fn\"Oj/]textz",
            "FOUR>T7SYWP:`(_fn\"Oj/`text_z",
        ],
    )
    .await?;
    let stations = AprsStations::read(&read_lists(&emulated).await?)?;
    let found: Vec<String> = stations
        .iter()
        .rev()
        .map(|station| format!("{}: {}, {}", station.name(), station.kind(), station.text()))
        .collect();
    assert_eq!(
        found,
        [
            "ONE: Kenwood handheld code 0, text",
            // The radio knows this one itself.
            "TWO: TH-D74, text",
            "THREE: Kenwood mobile code 4, text",
            "FOUR: Yaesu code 2, text",
        ]
    );
    Ok(())
}

/// Messages of every kind, and what makes no entry.
const MESSAGES: [Heard; 17] = [
    (
        "FRIEND>APRS,W1ABC-1*::N0CALL-7 :hello{12",
        Some("FRIEND: unread message, number 12, text hello"),
    ),
    // Sent once more, because the acknowledgement was not heard.
    ("FRIEND>APRS::N0CALL-7 :hello{12", None),
    (
        "FRIEND>APRS::N0CALL-7 :hello again",
        Some("FRIEND: unread message, text hello again"),
    ),
    (
        "OTHER>APRS::N0CALL   :without the SSID",
        Some("OTHER: unread message, text without the SSID"),
    ),
    (
        "OTHER>APRS::N0CALL-7 :1234567890123456789012345678901234567890\
         1234567890123456789012345678",
        Some(
            "OTHER: unread message, text 1234567890123456789012345678901234567890\
             123456789012345678901234567",
        ),
    ),
    (
        "CLUB>APRS::BLN3     :a bulletin",
        Some("CLUB: unread bulletin, number 3, text a bulletin"),
    ),
    (
        "CLUB>APRS::BLNQ     :an announcement",
        Some("CLUB: unread bulletin, number Q, text an announcement"),
    ),
    (
        "CLUB>APRS::BLN4WX   :a group bulletin",
        Some("CLUB: unread bulletin, number 4, to WX, text a group bulletin"),
    ),
    (
        "CLUB>APRS::ALL      :to all{7",
        Some("CLUB: unread group message, number 7, to ALL, text to all"),
    ),
    (
        "CLUB>APRS::QST      :to a group",
        Some("CLUB: unread group message, to QST, text to a group"),
    ),
    (
        "STORM>APRS::NWS-WARN :092010z,THUNDER_STORM,AR_ASHLEY{S9JbA",
        Some("STORM: unread weather warning, to WARN, text 092010z,THUNDER_STORM,AR_ASHLEY"),
    ),
    ("FRIEND>APRS::N0CALL-7 :ack12", None),
    ("FRIEND>APRS::N0CALL-7 :rej12", None),
    ("FRIEND>APRS::N0CALL-7 :?APRSP", None),
    ("FRIEND>APRS::W1ABC    :to another station", None),
    ("FRIEND>APRS:>a status", None),
    (
        "FRIEND>APRS::N0CALL-7 :",
        Some("FRIEND: unread message, text "),
    ),
];

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn messages_are_read_with_their_kind_and_state() -> TestResult {
    let emulated = listening_radio().await?;
    hear(&emulated, MESSAGES.map(|(packet, _)| packet)).await?;
    let sent = transmitted(&emulated)?;
    let acknowledged = sent.iter().filter(|packet| packet.contains(":ack12"));
    assert_eq!(acknowledged.count(), 2, "each time: {sent:?}");

    let messages = AprsMessages::read(&read_lists(&emulated).await?)?;
    assert_eq!(messages.unreadable(), [], "each row names a message");
    let found: Vec<String> = messages.iter().rev().map(message).collect();
    let expected = MESSAGES.iter().filter_map(|(_, expected)| *expected);
    assert_eq!(found, expected.collect::<Vec<_>>(), "in this order");
    let first = messages.iter().next_back().ok_or("no message")?;
    assert_eq!(first.time(), Some(clock(0)?), "to the minute");
    Ok(())
}

/// Where the lists are.
const STATION_ORDER: u32 = 0x1_5000;
const STATION_RECORDS: u32 = 0x1_5100;
const MESSAGE_ORDER: u32 = 0x1_5080;
const MESSAGE_RECORDS: u32 = 0x1_C000;

/// The record of a message to `W1AW` that somebody has just written at the
/// radio.
fn written_message() -> Result<[u8; APRS_MESSAGE_RECORD_SIZE], Failure> {
    let mut record = [0; APRS_MESSAGE_RECORD_SIZE];
    for (offset, bytes) in [
        (0, &b"\x1DW1AW"[..]),
        (10, b"7"),
        // Five transmissions are left. The time, which has no seconds.
        (18, &[5, 26, 12, 25, 14, 30]),
        (33, b"hello"),
        (100, &[0xFF; 28]),
    ] {
        let field = record.get_mut(offset..offset + bytes.len());
        field.ok_or("a field of the record")?.copy_from_slice(bytes);
    }
    Ok(record)
}

/// What became of each message, the newest first.
fn states(messages: &AprsMessages) -> Vec<MessageState> {
    messages.iter().map(AprsMessage::state).collect()
}

/// The radio has sent a message again that nobody acknowledges.
const BETWEEN_TRANSMISSIONS: Duration = Duration::from_secs(70);

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_stored_message_is_sent_only_when_the_radio_had_it() -> TestResult {
    let emulated = listening_radio().await?;
    let empty = read_lists(&emulated).await?;
    let mut written = empty.clone();
    put(&mut written, MESSAGE_ORDER, &[0])?;
    put(&mut written, MESSAGE_RECORDS, &written_message()?)?;
    let messages = AprsMessages::read(&written)?;
    assert_eq!(states(&messages), [MessageState::Sending { left: 5 }]);

    // The library puts the message into the radio, which does not send it.
    let mut stored = empty.clone();
    messages.store(&mut stored)?;
    write(&emulated, &empty, &stored).await?;
    tokio::time::sleep(BETWEEN_TRANSMISSIONS).await;
    assert_eq!(transmitted(&emulated)?, [""; 0], "it is not sent again");
    let memory = read_lists(&emulated).await?;
    let found = AprsMessages::read(&memory)?;
    assert_eq!(states(&found), [MessageState::NotAcknowledged]);

    // With the transmissions that were left, the radio does.
    write(&emulated, &memory, &written).await?;
    tokio::time::sleep(BETWEEN_TRANSMISSIONS).await;
    let sent = transmitted(&emulated)?;
    assert!(!sent.is_empty(), "it is sent");
    let is_message = |packet: &String| packet.contains("::W1AW     :hello{7");
    assert!(sent.iter().all(is_message), "{sent:?}");
    hear(&emulated, ["W1AW>APRS::N0CALL-7 :ack7"]).await?;
    let found = AprsMessages::read(&read_lists(&emulated).await?)?;
    assert_eq!(states(&found), [MessageState::Acknowledged]);
    Ok(())
}

/// Let a program add messages to `W1AW`, each with its text and its age in
/// minutes, as the documentation of the module says.
async fn send(emulated: &EmulatedRadio, messages: &[(&'static str, i64)]) -> TestResult {
    let files = tempfile::tempdir()?;
    let mut radio = find_radio(emulated).await?;
    let now = radio.connect().await?.get_real_time_clock().await?;
    let to = AprsCallsign::new("W1AW")?;
    let messages = messages.to_vec();
    let _report = radio
        .change_memory_with(
            files.path().join("before"),
            &[MemoryPart::ReceivedLists],
            move |memory| {
                let mut list = AprsMessages::read(memory)?;
                for (text, age) in messages {
                    let written = RealTimeClock::from_unix_time(now.to_unix_time() - 60 * age)?;
                    list.send(&to, text, written)?;
                }
                Ok(list.store(memory)?)
            },
        )
        .await?;
    Ok(())
}

/// What the radio sends to `W1AW` within some minutes: each message with its
/// number, and the second in which it came.
async fn sent_within(
    emulated: &EmulatedRadio,
    minutes: u64,
) -> Result<Vec<(u64, String)>, Failure> {
    let start = tokio::time::Instant::now();
    let mut sent = Vec::new();
    while start.elapsed() < Duration::from_mins(minutes) {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let second = start.elapsed().as_secs();
        for packet in transmitted(emulated)? {
            let message = packet.split_once("::W1AW     :");
            let (_, text) = message.ok_or_else(|| format!("no message: {packet}"))?;
            sent.push((second, text.trim_end_matches("<0x0d>").to_owned()));
        }
    }
    Ok(sent)
}

/// What became of the messages that the radio has, the newest first.
async fn read_states(emulated: &EmulatedRadio) -> Result<Vec<MessageState>, Failure> {
    let memory = read_lists(emulated).await?;
    listen(emulated).await?;
    Ok(states(&AprsMessages::read(&memory)?))
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_new_message_is_sent_five_times_or_until_it_is_acknowledged() -> TestResult {
    let emulated = listening_radio().await?;
    send(&emulated, &[("hello", 0)]).await?;
    let sent = sent_within(&emulated, 7).await?;
    let texts: Vec<&str> = sent.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(texts, ["hello{0"; 5]);
    let seconds = sent.iter().map(|(second, _)| second);
    let pauses: Vec<u64> = iter::zip(seconds.clone(), seconds.skip(1))
        .map(|(sent, next)| next - sent)
        .collect();
    let is_a_minute = |pause: &u64| pause.abs_diff(60) <= 6;
    assert!(pauses.iter().all(is_a_minute), "{pauses:?}");
    assert_eq!(
        read_states(&emulated).await?,
        [MessageState::NotAcknowledged]
    );

    send(&emulated, &[("again", 0)]).await?;
    hear(&emulated, ["W1AW>APRS::N0CALL-7 :ack1"]).await?;
    let sent = sent_within(&emulated, 3).await?;
    assert_eq!(sent, [(1, "again{1".to_owned())], "with the next number");
    assert_eq!(
        read_states(&emulated).await?,
        [MessageState::Acknowledged, MessageState::NotAcknowledged]
    );

    send(&emulated, &[("?APRSP", 0)]).await?;
    let sent = sent_within(&emulated, 3).await?;
    assert_eq!(sent, [(1, "?APRSP".to_owned())], "once, without a number");
    Ok(())
}

/// Firmware 1.02 soon stops when more than one message is waiting. The next one
/// goes out when these are five minutes old.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn several_messages_are_waiting() -> TestResult {
    let emulated = listening_radio().await?;
    send(&emulated, &[("one", 0), ("two", 0), ("?APRSP", 0)]).await?;
    let sent = sent_within(&emulated, 7).await?;
    let times = ["one{0", "two{1", "?APRSP"]
        .map(|text| sent.iter().filter(|(_, sent)| sent == text).count());
    assert_eq!(
        times == [5, 5, 1],
        crate::VERSION != FirmwareVersion::V102,
        "{sent:?}"
    );

    send(&emulated, &[("three", 0)]).await?;
    let sent = sent_within(&emulated, 7).await?;
    let texts: Vec<&str> = sent.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(texts, ["three{2"; 5]);
    let states = read_states(&emulated).await?;
    assert_eq!(states, [MessageState::NotAcknowledged; 4]);
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_message_that_was_written_five_minutes_ago_is_not_sent() -> TestResult {
    for (age, is_sent) in [(5, false), (4, true), (0, true), (-1, false)] {
        let emulated = listening_radio().await?;
        send(&emulated, &[("hello", age)]).await?;
        let sent = sent_within(&emulated, 1).await?;
        assert_eq!(!sent.is_empty(), is_sent, "{age} minutes: {sent:?}");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_message_waits_for_aprs_mode() -> TestResult {
    let emulated = listening_radio().await?;
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_tnc_mode(SelectableTncMode::Off, Band::A).await?;
    drop(radio);
    send(&emulated, &[("hello", 0)]).await?;
    assert_eq!(sent_within(&emulated, 10).await?, [], "the TNC is off");
    let mut radio = connect(&emulated, Port::PanelUsb).await?;
    radio.set_tnc_mode(SelectableTncMode::Aprs, Band::A).await?;
    drop(radio);
    let sent = sent_within(&emulated, 6).await?;
    let texts: Vec<&str> = sent.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(texts, ["hello{0"; 5]);
    Ok(())
}

/// A message that was being sent when the backup was made comes back with the
/// other ones, but is not sent again. The radio goes on with its lists.
#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_restore_brings_the_lists_back_and_sends_nothing() -> TestResult {
    let parts = [MemoryPart::ReceivedLists];
    let files = tempfile::tempdir()?;
    let file = |name: &str| files.path().join(name);
    let emulated = listening_radio().await?;
    hear(&emulated, ["ONE>APRS:>", "TWO>APRS::N0CALL-7 :first"]).await?;
    let before = read_lists(&emulated).await?;
    let mut written = before.clone();
    put(&mut written, MESSAGE_ORDER, &[1, 0])?;
    put(&mut written, MESSAGE_RECORDS + 128, &written_message()?)?;
    write(&emulated, &before, &written).await?;

    let mut radio = find_radio(&emulated).await?;
    let saved = radio.back_up_with(file("saved"), &parts).await?;
    let found = states(&AprsMessages::read(&saved)?);
    assert!(
        matches!(
            found[..],
            [MessageState::Sending { .. }, MessageState::Unread]
        ),
        "{found:?}"
    );
    let _report = radio
        .change_memory_with(file("held"), &parts, |memory| {
            AprsStations::default().store(memory)?;
            AprsMessages::default().store(memory)?;
            Ok(())
        })
        .await?;
    let _sent = transmitted(&emulated)?;
    let _report = radio
        .restore_with(file("emptied"), file("saved"), &parts)
        .await?;
    listen(&emulated).await?;
    tokio::time::sleep(BETWEEN_TRANSMISSIONS).await;
    assert_eq!(transmitted(&emulated)?, [""; 0], "nothing is sent");

    let restored = read_lists(&emulated).await?;
    let stations = AprsStations::read(&restored)?;
    assert_eq!(stations, AprsStations::read(&saved)?, "the stations");
    listen(&emulated).await?;
    hear(&emulated, ["TWO>APRS::N0CALL-7 :second"]).await?;
    let messages = AprsMessages::read(&read_lists(&emulated).await?)?;
    let texts: Vec<String> = messages.iter().map(AprsMessage::text).collect();
    assert_eq!(texts, ["second", "hello", "first"]);
    assert_eq!(
        states(&messages),
        [
            MessageState::Unread,
            MessageState::NotAcknowledged,
            MessageState::Unread
        ]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn stations_and_messages_are_taken_out() -> TestResult {
    let names = |memory: &Configuration| -> Result<[Vec<String>; 2], Failure> {
        let stations = AprsStations::read(memory)?;
        let messages = AprsMessages::read(memory)?;
        Ok([
            stations.iter().map(AprsStation::name).collect(),
            messages.iter().map(AprsMessage::text).collect(),
        ])
    };
    let emulated = listening_radio().await?;
    hear(
        &emulated,
        [
            "ONE>APRS:>",
            "TWO>APRS:>",
            "THREE>APRS:>",
            "ONE>APRS::N0CALL-7 :first",
            "TWO>APRS::BLN1     :second",
            "THREE>APRS::N0CALL-7 :third",
        ],
    )
    .await?;
    let before = read_lists(&emulated).await?;
    assert_eq!(
        names(&before)?,
        [["THREE", "TWO", "ONE"], ["third", "second", "first"]]
    );

    let mut after = before.clone();
    let (mut stations, mut messages) = (AprsStations::read(&after)?, AprsMessages::read(&after)?);
    let taken = [
        stations.remove(1).map(|station| station.name()),
        messages.remove(1).map(|message| message.text()),
    ];
    assert_eq!(taken, [Some("TWO".to_owned()), Some("second".to_owned())]);
    stations.store(&mut after)?;
    messages.store(&mut after)?;
    write(&emulated, &before, &after).await?;
    hear(&emulated, ["FOUR>APRS::N0CALL-7 :fourth", "FOUR>APRS:>"]).await?;
    let before = read_lists(&emulated).await?;
    assert_eq!(
        names(&before)?,
        [["FOUR", "THREE", "ONE"], ["fourth", "third", "first"]],
        "the radio goes on with the lists"
    );

    let mut after = before.clone();
    AprsStations::default().store(&mut after)?;
    AprsMessages::default().store(&mut after)?;
    write(&emulated, &before, &after).await?;
    hear(&emulated, ["ONE>APRS:>", "ONE>APRS::N0CALL-7 :fifth"]).await?;
    let found = read_lists(&emulated).await?;
    assert_eq!(names(&found)?, [["ONE"], ["fifth"]], "after a clear one");
    Ok(())
}

#[tokio::test(start_paused = true)]
#[ignore = "requires a TM-D750 deck image"]
async fn a_new_entry_drops_the_oldest_of_a_full_list() -> TestResult {
    let emulated = listening_radio().await?;
    hear(&emulated, ["S0>APRS:>", "S0>APRS::BLN1     :M0"]).await?;
    let before = read_lists(&emulated).await?;
    let stations = AprsStations::read(&before)?;
    let messages = AprsMessages::read(&before)?;
    let station = stations.get(0).ok_or("no station")?.to_bytes();
    let bulletin = messages.get(0).ok_or("no message")?.to_bytes();

    // A hundred of each. The one with the greatest number is the oldest.
    let mut full = before.clone();
    let (stations, messages) = (APRS_STATION_CAPACITY, APRS_MESSAGE_CAPACITY);
    assert_eq!(stations, messages, "both lists have a hundred");
    for number in 0..u8::try_from(stations)? {
        let slot = u32::from(number);
        put(&mut full, STATION_ORDER + slot, &[number])?;
        put(&mut full, MESSAGE_ORDER + slot, &[number])?;
        let at = STATION_RECORDS + slot * u32::try_from(APRS_STATION_RECORD_SIZE)?;
        put(&mut full, at, &station)?;
        put(&mut full, at, format!("S{number}").as_bytes())?;
        let at = MESSAGE_RECORDS + slot * u32::try_from(APRS_MESSAGE_RECORD_SIZE)?;
        put(&mut full, at, &bulletin)?;
        put(&mut full, at + 33, format!("M{number}").as_bytes())?;
    }
    write(&emulated, &before, &full).await?;
    hear(
        &emulated,
        ["NEW>APRS:>", "S5>APRS:>", "NEW>APRS::N0CALL-7 :new"],
    )
    .await?;
    let found = read_lists(&emulated).await?;
    let stations = AprsStations::read(&found)?;
    let names: Vec<String> = stations.iter().map(AprsStation::name).collect();
    let kept = (0..99).filter(|number| *number != 5);
    let expected = ["S5".to_owned(), "NEW".to_owned()];
    let expected = expected.into_iter().chain(kept.map(|n| format!("S{n}")));
    assert_eq!(names, expected.collect::<Vec<_>>(), "the stations");
    let messages = AprsMessages::read(&found)?;
    let texts: Vec<String> = messages.iter().map(AprsMessage::text).collect();
    let expected = (0..99).map(|number| format!("M{number}"));
    let expected = iter::once("new".to_owned()).chain(expected);
    assert_eq!(texts, expected.collect::<Vec<_>>(), "the messages");

    // The oldest is a message to this station now, and nobody has read it.
    let mut unread = full.clone();
    let oldest = MESSAGE_RECORDS + 99 * u32::try_from(APRS_MESSAGE_RECORD_SIZE)?;
    put(&mut unread, oldest + 18, b"M")?;
    write(&emulated, &found, &unread).await?;
    hear(&emulated, ["NEW>APRS::N0CALL-7 :newer"]).await?;
    let found = read_lists(&emulated).await?;
    let mut messages = AprsMessages::read(&unread)?;
    assert_eq!(
        AprsMessages::read(&found)?,
        messages,
        "a new message is refused"
    );

    assert!(messages.set_read(99, true), "the oldest one");
    let mut read = found.clone();
    messages.store(&mut read)?;
    write(&emulated, &found, &read).await?;
    hear(&emulated, ["NEW>APRS::N0CALL-7 :newer"]).await?;
    let messages = AprsMessages::read(&read_lists(&emulated).await?)?;
    let newest = messages.get(0).map(AprsMessage::text);
    assert_eq!(newest.as_deref(), Some("newer"), "it is not refused now");
    Ok(())
}
