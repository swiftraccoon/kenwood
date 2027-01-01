//! The page with the stations and messages of APRS, as a user sees it.

use std::time::{Duration, Instant};

use aprs::{AprsData, AprsMessage, DirectMessageAddressee, MessageId, MessageText};
use aprs_station::StationEvent;
use ax25_codec::Ax25Packet;
use crossterm::event::KeyCode;
use kenwood_thd75::types::{TncDataBand, TncMode, TncState};
use ratatui::backend::TestBackend;
use ratatui::buffer::Cell;
use tokio::sync::mpsc::Receiver;

use super::tests::{command_app, heard, press, type_str};
use super::{App, MainView, Message, Pane, RadioState};
use crate::event::RadioCommand;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// An app whose APRS page is open while APRS is active.
fn aprs_app() -> Result<(App, Receiver<RadioCommand>), Box<dyn std::error::Error>> {
    let (mut app, commands) = command_app();
    start_aprs(&mut app)?;
    app.main_view = MainView::Aprs;
    app.focus = Pane::Main;
    Ok((app, commands))
}

fn start_aprs(app: &mut App) -> TestResult {
    start_aprs_after(app, None)
}

/// Start APRS on a radio that did it by itself on this band.
fn start_aprs_after(app: &mut App, own_aprs: Option<TncDataBand>) -> TestResult {
    let start = Message::AprsStarted {
        band: TncDataBand::A,
        local: "N0CALL-9".parse()?,
        own_aprs,
    };
    assert!(app.update(start), "the start of APRS");
    Ok(())
}

/// A text without its spaces, which a line break on the screen can replace.
fn packed(text: &str) -> String {
    text.split_whitespace().collect()
}

/// The left and the right half of a terminal with 80 columns and 24 lines, each
/// without the sides of its border and packed.
fn halves(app: &App) -> Result<(String, String), Box<dyn std::error::Error>> {
    let mut terminal = ratatui::Terminal::new(TestBackend::new(80, 24))?;
    let _frame = terminal.draw(|frame| crate::ui::render(app, frame))?;
    let columns = |range: std::ops::Range<usize>| {
        let rows = terminal.backend().buffer().content().chunks(80);
        let text: String = rows
            .flat_map(|row| row.get(range.clone()).unwrap_or_default())
            .map(Cell::symbol)
            .collect();
        packed(&text)
    };
    Ok((columns(1..39), columns(41..79)))
}

/// `count` stations, each heard a second after the one before.
fn hear(app: &mut App, count: u64) -> TestResult {
    let start = Instant::now();
    for index in 0..count {
        let at = start + Duration::from_secs(index);
        app.update_station(heard(&format!("W{index}AW"), at)?);
    }
    Ok(())
}

fn queued(app: &mut App, addressee: &str, id: &str) -> TestResult {
    assert!(
        app.update(Message::AprsMessageQueued {
            addressee: DirectMessageAddressee::new(addressee)?,
            text: MessageText::new("Good day")?,
            message_id: MessageId::new(id)?,
        }),
        "{addressee}"
    );
    Ok(())
}

fn receive(app: &mut App, from: &str, text: &str) -> TestResult {
    let message = format!(":N0CALL-9 :{text}");
    let event = StationEvent::MessageReceived {
        from: DirectMessageAddressee::new(from)?,
        message: AprsMessage::from_bytes(message.as_bytes())?,
    };
    let event = Box::new(event);
    let sender = None;
    assert!(app.update(Message::AprsEvent { event, sender }), "{text}");
    Ok(())
}

fn acknowledge(app: &mut App, id: &str) -> TestResult {
    let event = Box::new(StationEvent::MessageDelivered(MessageId::new(id)?));
    let sender = None;
    assert!(app.update(Message::AprsEvent { event, sender }), "{id}");
    Ok(())
}

/// Others are heard meanwhile, in the second case so many that the station
/// leaves the list.
#[test]
fn a_message_goes_to_the_station_that_it_was_typed_for() -> TestResult {
    for (others, stays) in [(1, true), (257, false)] {
        let (mut app, mut commands) = aprs_app()?;
        app.update_station(heard("N0CALL", Instant::now())?);
        press(&mut app, KeyCode::Char('M'));
        type_str(&mut app, "Hel");
        hear(&mut app, others)?;
        let mut listed = app.aprs_stations.iter();
        let is_listed = listed.any(|station| station.address().to_string() == "N0CALL");
        assert_eq!(is_listed, stays, "the list after {others} others");
        type_str(&mut app, "lo");
        let (page, _) = halves(&app)?;
        let line = packed("Message to N0CALL: Hello_");
        assert!(page.contains(&line), "{others} others: {page}");
        press(&mut app, KeyCode::Enter);
        let sent = commands.try_recv()?;
        assert!(
            matches!(&sent, RadioCommand::SendAprsMessage { addressee, text }
                if addressee.as_str() == "N0CALL" && text.as_str() == "Hello"),
            "{others} others: {sent:?}"
        );
    }
    Ok(())
}

#[test]
fn the_selection_stays_on_its_station() -> TestResult {
    let (mut app, _commands) = aprs_app()?;
    hear(&mut app, 3)?;
    let selected = |app: &App| {
        let station = app.aprs_stations.get(app.aprs_station_index);
        station.map(|station| station.address().to_string())
    };
    assert_eq!(selected(&app).as_deref(), Some("W0AW"), "the first one");
    press(&mut app, KeyCode::Char('k'));
    assert_eq!(selected(&app).as_deref(), Some("W1AW"), "the one above");
    let later = Instant::now() + Duration::from_secs(60);
    app.update_station(heard("W0AW", later)?);
    assert_eq!(selected(&app).as_deref(), Some("W1AW"), "W0AW came again");
    app.update_station(heard("W1AW", later + Duration::from_secs(1))?);
    assert_eq!(selected(&app).as_deref(), Some("W1AW"), "it came itself");
    assert_eq!(app.aprs_station_index, 0, "it is the first one now");
    Ok(())
}

/// The newest stations are seen until the user looks at others. The selected
/// one is seen in both cases.
#[test]
fn the_list_begins_with_the_newest_station() -> TestResult {
    let (mut app, _commands) = aprs_app()?;
    hear(&mut app, 100)?;
    let seen = |app: &App| -> Result<Vec<u32>, Box<dyn std::error::Error>> {
        let (page, _) = halves(app)?;
        let before = page.split("AW");
        let numbers = before.filter_map(|text| text.rsplit_once('W')?.1.parse().ok());
        Ok(numbers.collect())
    };
    let newest = seen(&app)?;
    assert_eq!(newest.first(), Some(&99), "the newest one: {newest:?}");
    assert_eq!(newest.get(1), Some(&98), "the next one: {newest:?}");
    assert_eq!(newest.last(), Some(&0), "the selected one: {newest:?}");
    press(&mut app, KeyCode::Char('k'));
    let around = seen(&app)?;
    assert_eq!(around.len(), newest.len(), "all lines are used: {around:?}");
    assert_eq!(around.last(), Some(&1), "the selected one: {around:?}");
    assert_eq!(
        around.iter().rev().nth(1),
        Some(&2),
        "its neighbour: {around:?}"
    );
    for _ in 0..98 {
        press(&mut app, KeyCode::Char('k'));
    }
    let top = seen(&app)?;
    assert_eq!(top.first(), Some(&99), "the top: {top:?}");
    let later = Instant::now() + Duration::from_secs(200);
    app.update_station(heard("W100AW", later)?);
    let top = seen(&app)?;
    assert_eq!(top.first(), Some(&100), "a new one: {top:?}");
    Ok(())
}

/// The list may be full: what is typed, and for whom, stays on the screen.
#[test]
fn a_message_is_seen_while_it_is_typed() -> TestResult {
    let longest = "The net is on 145.240 tonight at eight, please bring the list along";
    assert_eq!(longest.len(), MessageText::MAX_LEN, "the longest text");
    for count in [1, 10, 12, 13, 14, 20, 256] {
        let (mut app, _commands) = aprs_app()?;
        hear(&mut app, count)?;
        press(&mut app, KeyCode::Char('M'));
        type_str(&mut app, longest);
        let (page, _) = halves(&app)?;
        let line = packed(&format!("Message to W0AW: {longest}_"));
        assert!(page.contains(&line), "{count} stations: {page}");
        assert!(page.contains(">W0AW"), "{count}: {page}");
        let newest = format!("W{}AW", count - 1);
        assert!(page.contains(&newest), "{count}: {page}");
        assert!(page.contains("[Enter]Send[Esc]Cancel"), "{count}: {page}");
    }
    Ok(())
}

/// A text that is longer than a message can be: its end stays on the screen.
#[test]
fn the_end_of_a_long_text_is_seen() -> TestResult {
    let (mut app, _commands) = aprs_app()?;
    hear(&mut app, 20)?;
    press(&mut app, KeyCode::Char('M'));
    type_str(&mut app, &"so on and ".repeat(100));
    type_str(&mut app, "the end");
    let (page, _) = halves(&app)?;
    assert!(page.contains("theend_"), "the last words: {page}");
    assert!(page.contains("MessagetoW0AW:"), "for whom: {page}");
    assert!(page.contains(">W0AW"), "the station: {page}");
    Ok(())
}

#[test]
fn a_message_that_is_typed_ends_with_aprs_and_says_so() -> TestResult {
    let ends: [fn() -> Message; 3] = [
        || Message::Disconnected,
        || Message::AprsStopped,
        || Message::AprsRecoveryFailed("no answer".into()),
    ];
    for end in ends {
        let (mut app, _commands) = aprs_app()?;
        hear(&mut app, 1)?;
        press(&mut app, KeyCode::Char('M'));
        type_str(&mut app, "Hello");
        assert!(app.update(end()), "{:?}", end());
        let line = app.status_message.clone().unwrap_or_default();
        press(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit, "q was typed into the message: {line}");
        assert!(line.contains("The message to W0AW was not sent."), "{line}");
    }
    Ok(())
}

/// The numbers of the messages begin at 1 in every session.
#[test]
fn an_answer_belongs_to_a_message_of_its_session() -> TestResult {
    let (mut app, _commands) = aprs_app()?;
    hear(&mut app, 1)?;
    queued(&mut app, "W1AW", "1")?;
    assert!(app.update(Message::AprsStopped), "the first session ends");
    start_aprs(&mut app)?;
    queued(&mut app, "N0CALL", "1")?;
    acknowledge(&mut app, "1")?;
    let (_, page) = halves(&app)?;
    let of = |station: &str| {
        let (_, after) = page.split_once(&format!("->{station}"))?;
        let (_, after) = after.split_once('[')?;
        after.split_once(']').map(|(state, _)| state)
    };
    assert_eq!(of("N0CALL"), Some("ack"), "it was answered: {page}");
    assert_eq!(of("W1AW"), Some("end"), "nobody answered it: {page}");
    Ok(())
}

/// The program tells it at its end, unless the radio does APRS by itself again.
#[test]
fn the_app_remembers_the_aprs_of_the_radio_until_it_is_on_again() -> TestResult {
    let poll = |mode| {
        let data_band = TncDataBand::B;
        Message::RadioUpdate(RadioState {
            tnc: Some(TncState { mode, data_band }),
            ..RadioState::default()
        })
    };
    let (mut app, _commands) = command_app();
    assert_eq!(app.own_aprs_note(), None, "before APRS");
    start_aprs_after(&mut app, Some(TncDataBand::B))?;
    assert!(app.update(Message::AprsStopped), "the first session ends");
    start_aprs(&mut app)?;
    assert!(app.update(Message::AprsStopped), "the second session ends");
    assert!(app.update(poll(TncMode::Off)), "the radio tells its mode");
    let note = app.own_aprs_note().ok_or("it was forgotten")?;
    assert!(note.contains("tnc aprs b."), "the command: {note}");
    assert!(app.update(poll(TncMode::Aprs)), "somebody turned it on");
    assert_eq!(app.own_aprs_note(), None, "after that");
    Ok(())
}

#[test]
fn received_messages_stay_on_the_page_with_their_sender() -> TestResult {
    let (mut app, _commands) = aprs_app()?;
    receive(&mut app, "W1AW-3", "The net begins at eight{1")?;
    receive(&mut app, "N0CALL-1", "Bring the list{2")?;
    hear(&mut app, 1)?;
    queued(&mut app, "W1AW", "4")?;
    acknowledge(&mut app, "4")?;
    let shown = |app: &App| -> TestResult {
        let (_, page) = halves(app)?;
        for (sender, text) in [
            ("<-W1AW-3", "The net begins at eight"),
            ("<-N0CALL-1", "Bring the list"),
        ] {
            assert!(page.contains(sender), "{sender}: {page}");
            assert!(page.contains(&packed(text)), "{text}: {page}");
        }
        Ok(())
    };
    shown(&app)?;
    assert!(app.update(Message::AprsStopped), "the end of APRS");
    shown(&app)
}

/// The list of messages can be longer than its place on the screen.
#[test]
fn older_messages_stay_in_place_while_new_ones_come() -> TestResult {
    let (mut app, _commands) = aprs_app()?;
    for number in 1..=20 {
        receive(&mut app, "W1AW", &format!("Text {number}!{{{number}"))?;
    }
    let first = |app: &App| -> Result<String, Box<dyn std::error::Error>> {
        let (_, page) = halves(app)?;
        let (_, text) = page.split_once("ago:").ok_or("no message")?;
        let (text, _) = text.split_once('!').ok_or("no end")?;
        Ok(text.to_owned())
    };
    assert_eq!(first(&app)?, "Text20", "the newest one");
    receive(&mut app, "W1AW", "Text 21!{21")?;
    assert_eq!(first(&app)?, "Text21", "the newest one");
    for _ in 0..3 {
        press(&mut app, KeyCode::PageDown);
    }
    assert_eq!(first(&app)?, "Text18", "an older one");
    receive(&mut app, "W1AW", "Text 22!{22")?;
    assert_eq!(first(&app)?, "Text18", "it stays");
    for _ in 0..100 {
        press(&mut app, KeyCode::PageDown);
    }
    assert_eq!(first(&app)?, "Text1", "the oldest one");
    receive(&mut app, "W1AW", "Text 23!{23")?;
    assert_eq!(first(&app)?, "Text1", "it stays");
    for _ in 0..22 {
        press(&mut app, KeyCode::PageUp);
    }
    assert_eq!(first(&app)?, "Text23", "the newest one again");
    Ok(())
}

/// The same holds for the positions beside the map.
#[test]
fn older_positions_stay_in_place_while_new_ones_come() -> TestResult {
    let (mut app, _commands) = aprs_app()?;
    let hear_position = |app: &mut App, callsign: &str| -> TestResult {
        let text = format!("{callsign}>APZ001:!3515.00N/09745.00W>");
        let packet = Ax25Packet::from_text(text.as_bytes())?;
        let data = AprsData::from_bytes(packet.information());
        let event = Box::new(StationEvent::PacketReceived { packet, data });
        let sender = None;
        assert!(app.update(Message::AprsEvent { event, sender }), "packet");
        Ok(())
    };
    let first = |app: &App| -> Result<String, Box<dyn std::error::Error>> {
        let mut terminal = ratatui::Terminal::new(TestBackend::new(80, 24))?;
        let _frame = terminal.draw(|frame| crate::ui::render(app, frame))?;
        let cells = terminal.backend().buffer().content().iter();
        let page = packed(&cells.map(Cell::symbol).collect::<String>());
        let (_, page) = page.split_once("PgUp/Dn").ok_or("no list")?;
        let (line, _) = page.split_once("0sago").ok_or("no position")?;
        let (_, callsign) = line.rsplit_once('│').ok_or("no line")?;
        Ok(callsign.to_owned())
    };
    press(&mut app, KeyCode::Char('z'));
    for callsign in ["W1AW", "W2AW", "W3AW"] {
        hear_position(&mut app, callsign)?;
    }
    assert_eq!(first(&app)?, "W3AW", "the newest one");
    press(&mut app, KeyCode::PageDown);
    assert_eq!(first(&app)?, "W2AW", "an older one");
    hear_position(&mut app, "W4AW")?;
    assert_eq!(first(&app)?, "W2AW", "it stays");
    for _ in 0..2 {
        press(&mut app, KeyCode::PageUp);
    }
    assert_eq!(first(&app)?, "W4AW", "the newest one again");
    Ok(())
}
