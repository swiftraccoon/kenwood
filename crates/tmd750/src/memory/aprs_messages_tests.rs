//! Stored messages: the fields of a record, the order of the list, and what a
//! store does with a message that is being sent.

use super::super::configuration::fixture;
use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Record = [u8; APRS_MESSAGE_RECORD_SIZE];

const RECEIVED: u8 = 0x19;
const SENT: u8 = 0x1D;

/// The record of a message with this state and kind, and `parts` at their
/// offsets.
fn record(
    state: u8,
    kind: u8,
    parts: &[(usize, &[u8])],
) -> Result<Record, Box<dyn std::error::Error>> {
    let mut record = [0; APRS_MESSAGE_RECORD_SIZE];
    let (state, kind) = ([state], [kind]);
    let always: [(usize, &[u8]); 3] = [(0, &state), (18, &kind), (100, &[0xFF; 28])];
    for (offset, bytes) in always.iter().chain(parts) {
        let field = record.get_mut(*offset..offset + bytes.len());
        field.ok_or("a field of the record")?.copy_from_slice(bytes);
    }
    Ok(record)
}

fn message(state: u8, kind: u8) -> Result<AprsMessage, Box<dyn std::error::Error>> {
    Ok(AprsMessage::from_bytes(record(state, kind, &[])?))
}

/// A memory with `messages` in the first slots, the first of them on top.
fn memory(messages: &[Record]) -> Result<Configuration, Box<dyn std::error::Error>> {
    let mut memory = fixture::whole(0xFF)?;
    for (slot, message) in (0..).zip(messages) {
        memory.put(ORDER.start() + u32::from(slot), &[slot])?;
        memory.put(RECORDS.start() + 128 * u32::from(slot), message)?;
    }
    Ok(memory)
}

#[test]
fn each_field_of_a_message_is_read_from_its_place() -> TestResult {
    let bytes = record(
        RECEIVED,
        b'G',
        &[
            (1, b"W1ABC-11"),
            (10, b"12"),
            (19, &[26, 12, 25, 14, 30]),
            (24, b"QST      "),
            (33, b"net at eight"),
        ],
    )?;
    let message = AprsMessage::from_bytes(bytes);
    assert_eq!(message.state(), MessageState::Unread);
    assert_eq!(message.kind(), MessageKind::Group);
    assert_eq!(message.callsign(), "W1ABC-11");
    assert_eq!(message.number().as_deref(), Some("12"));
    assert_eq!(message.group().as_deref(), Some("QST"));
    let time = message.time().ok_or("the clock was set")?;
    assert_eq!(time.to_string(), "2026-12-25 14:30:00");
    assert_eq!(message.text(), "net at eight");
    assert_eq!(message.to_bytes(), bytes);
    Ok(())
}

#[test]
fn what_a_message_does_not_have_is_none() -> TestResult {
    let bytes = record(RECEIVED, b'M', &[(1, b"W1ABC")])?;
    let plain = AprsMessage::from_bytes(bytes);
    let fields = (plain.number(), plain.group(), plain.time());
    assert_eq!(fields, (None, None, None));
    assert_eq!(plain.text(), "");
    let query = AprsMessage::from_bytes(record(SENT, 1, &[(10, &[0xFF])])?);
    assert_eq!(query.number(), None, "a query has no number");
    let full = AprsMessage::from_bytes(record(RECEIVED, b'M', &[(33, &[b'x'; 67])])?);
    assert_eq!(full.text(), "x".repeat(67));
    Ok(())
}

#[test]
fn the_state_and_the_kind_have_names() -> TestResult {
    for (state, kind, shown) in [
        (0x19, b'M', "message, unread"),
        (0x1C, b'M', "message, read"),
        (0x19, b'B', "bulletin, unread"),
        (0x1C, b'G', "group message, read"),
        (0x19, b'!', "weather warning, unread"),
        (0x1D, 5, "message, sending, 5 left"),
        (0x1D, 0, "message, not acknowledged"),
        (0x1D, b'*', "message, acknowledged"),
        (0x20, b'Z', "kind 0x5A, state 0x20"),
    ] {
        let message = message(state, kind)?;
        let text = format!("{}, {}", message.kind(), message.state());
        assert_eq!(text, shown);
    }
    Ok(())
}

#[test]
fn a_record_with_any_bytes_can_be_read() {
    for byte in [0x00, 0x19, 0x7F, 0x80, 0xFE, 0xFF] {
        let message = AprsMessage::from_bytes([byte; APRS_MESSAGE_RECORD_SIZE]);
        assert_eq!(message.to_bytes(), [byte; APRS_MESSAGE_RECORD_SIZE]);
        let shown = format!("{message:?} {} {}", message.kind(), message.state());
        assert!(!shown.is_empty(), "{byte:#04X}");
    }
}

#[test]
fn messages_come_in_the_order_of_the_list() -> TestResult {
    let first = record(RECEIVED, b'M', &[(1, b"W1ABC")])?;
    let second = record(RECEIVED, b'M', &[(1, b"W1AW-5")])?;
    let mut stored = memory(&[first, second])?;
    stored.put(ORDER.start(), &[1, 0, 1, 100])?;
    let before = stored.clone();
    let mut messages = AprsMessages::read(&stored)?;
    let callsigns: Vec<String> = messages.iter().map(AprsMessage::callsign).collect();
    assert_eq!(callsigns, ["W1AW-5", "W1ABC"]);
    let rows: Vec<String> = messages
        .unreadable()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        rows,
        [
            "row 2 names slot 1 again",
            "row 3 names slot 100, which there is not"
        ]
    );
    messages.clone().store(&mut stored)?;
    assert!(stored == before, "an unchanged list alters no byte");

    let removed = messages.remove(1).ok_or("the second message")?;
    assert_eq!(removed.callsign(), "W1ABC");
    assert_eq!(messages.remove(1), None, "one is left");
    messages.clone().store(&mut stored)?;
    let mut expected = before;
    expected.put(ORDER.start(), &[1, 0xFF, 0xFF, 0xFF])?;
    assert!(stored == expected, "only the order changes");
    messages.clear();
    messages.store(&mut stored)?;
    expected.put(ORDER.start(), &[0xFF])?;
    assert!(stored == expected, "no message is left");
    assert_eq!(AprsMessages::read(&stored)?, AprsMessages::default());
    let error = AprsMessages::read(&fixture::standard(0xFF)?);
    let region = ORDER;
    assert_eq!(error, Err(NotRead { region }), "a backup has no messages");
    Ok(())
}

#[test]
fn a_stored_message_is_not_sent_again() -> TestResult {
    let sending = record(SENT, 4, &[(1, b"W1ABC"), (10, b"7")])?;
    let acknowledged = record(SENT, b'*', &[(1, b"W1AW-5"), (10, b"6")])?;
    let received = record(RECEIVED, b'M', &[(1, b"W1ABC")])?;
    let old = memory(&[sending, acknowledged, received])?;

    // In the second memory, somebody has cleared the message that is being sent,
    // which leaves its record.
    let mut cleared = old.clone();
    cleared.put(ORDER.start(), &[1, 2, 0xFF])?;
    for mut later in [memory(&[])?, cleared] {
        AprsMessages::read(&old)?.store(&mut later)?;
        let states: Vec<MessageState> = AprsMessages::read(&later)?
            .iter()
            .map(AprsMessage::state)
            .collect();
        assert_eq!(
            states,
            [
                MessageState::NotAcknowledged,
                MessageState::Acknowledged,
                MessageState::Unread
            ],
            "no transmission is left"
        );
    }

    // Since the list was read, the radio has sent it twice more, or had an answer.
    let mut messages = AprsMessages::read(&old)?;
    let _received = messages.remove(2).ok_or("the received message")?;
    for left in [4, 2, 0, b'*'] {
        let mut later = old.clone();
        later.put(RECORDS.start() + 18, &[left])?;
        let mut expected = later.clone();
        expected.put(ORDER.start() + 2, &[0xFF])?;
        messages.clone().store(&mut later)?;
        assert!(
            later == expected,
            "{left}: the radio goes on with its message"
        );
    }

    // Another message to the same station has its slot now.
    let mut later = old;
    later.put(RECORDS.start() + 10, b"8")?;
    messages.store(&mut later)?;
    let first = AprsMessages::read(&later)?.get(0).cloned();
    let first = first.ok_or("the message with number 7")?;
    assert_eq!(first.number().as_deref(), Some("7"));
    assert_eq!(first.state(), MessageState::NotAcknowledged);
    Ok(())
}

/// The clock of the radio in these tests.
fn now() -> Result<RealTimeClock, Box<dyn std::error::Error>> {
    Ok(RealTimeClock::from_wire_str("261225143059")?)
}

#[test]
fn a_new_message_is_stored_as_the_radio_stores_one() -> TestResult {
    let received = record(RECEIVED, b'M', &[(1, b"W1ABC")])?;
    let before = memory(&[received])?;
    // The number that the radio has for the next message, the one that this
    // message gets, and the one that is stored then.
    let numbers: [(u8, &[u8], u8); 5] = [
        (0xFF, b"0", 1),
        (0, b"0", 1),
        (9, b"9", 10),
        (42, b"42", 43),
        (99, b"99", 0),
    ];
    for (next, number, after) in numbers {
        let mut stored = before.clone();
        stored.put(ORDER.start() + 100, &[next])?;
        let mut expected = stored.clone();
        let mut messages = AprsMessages::read(&stored)?;
        messages.send(&AprsCallsign::new("W1AW-15")?, "hello", now()?)?;
        messages.store(&mut stored)?;

        let mut sent = [0; APRS_MESSAGE_RECORD_SIZE];
        for (offset, bytes) in [
            (0, &b"\x1DW1AW-15"[..]),
            (10, number),
            (18, &[5, 26, 12, 25, 14, 30]),
            (33, b"hello"),
        ] {
            put(&mut sent, offset, bytes);
        }
        expected.put(ORDER.start(), &[1, 0])?;
        expected.put(ORDER.start() + 100, &[after])?;
        expected.put(RECORDS.start() + 128, &sent)?;
        assert!(stored == expected, "after number {next}");
    }
    Ok(())
}

#[test]
fn a_query_is_sent_once_and_takes_no_number() -> TestResult {
    let mut stored = memory(&[])?;
    stored.put(ORDER.start() + 100, &[7])?;
    let mut messages = AprsMessages::read(&stored)?;
    let to = AprsCallsign::new("W1AW")?;
    for query in ["?APRSP", "?APRSD more", "?APRS?"] {
        messages.send(&to, query, now()?)?;
        let newest = messages.get(0).ok_or("the query")?;
        assert_eq!(newest.state(), MessageState::Sending { left: 1 }, "{query}");
        assert_eq!(newest.number(), None, "{query}");
    }
    messages.send(&to, "?APRS", now()?)?;
    let newest = messages.get(0).ok_or("the message")?;
    assert_eq!(newest.state(), MessageState::Sending { left: 5 });
    assert_eq!(newest.number().as_deref(), Some("7"), "it is no query");
    Ok(())
}

#[test]
fn a_store_sends_the_new_message_only() -> TestResult {
    let mut stored = memory(&[record(SENT, 3, &[(1, b"W1ABC")])?])?;
    // The list is from another time, when the radio had not sent this one.
    let mut messages = AprsMessages::read(&memory(&[record(SENT, 5, &[(1, b"W1ABC-1")])?])?)?;
    messages.send(&AprsCallsign::new("W1AW")?, "hello", now()?)?;
    messages.store(&mut stored)?;
    let states: Vec<MessageState> = AprsMessages::read(&stored)?
        .iter()
        .map(AprsMessage::state)
        .collect();
    let sending = MessageState::Sending { left: 5 };
    assert_eq!(states, [sending, MessageState::NotAcknowledged]);
    Ok(())
}

/// A clone of the list stores a new message once more.
#[test]
fn a_new_message_that_a_radio_has_already_is_not_sent_again() -> TestResult {
    let empty = memory(&[])?;
    let mut messages = AprsMessages::read(&empty)?;
    messages.send(&AprsCallsign::new("W1AW")?, "hello", now()?)?;
    let mut sending = empty.clone();
    messages.clone().store(&mut sending)?;
    // The radio has sent it by now, or the other station has acknowledged it.
    for state in [3, 0, b'*'] {
        let mut later = sending.clone();
        later.put(RECORDS.start() + 18, &[state])?;
        let expected = later.clone();
        messages.clone().store(&mut later)?;
        assert!(later == expected, "{state}: the radio goes on with it");
    }

    let mut other = empty;
    messages.store(&mut other)?;
    assert!(other == sending, "a radio that does not have it sends it");
    Ok(())
}

#[test]
fn a_text_that_no_message_can_hold_is_refused() -> TestResult {
    let mut messages = AprsMessages::default();
    let to = AprsCallsign::new("W1AW")?;
    let long = "x".repeat(68);
    for text in ["", &long, "a{b", "a|b", "a~b", "a\nb", "caf\u{E9}"] {
        let refused = Err(SendMessageError::InvalidText {
            text: text.to_owned(),
        });
        assert_eq!(messages.send(&to, text, now()?), refused);
    }
    assert_eq!(messages, AprsMessages::default(), "nothing was added");
    messages.send(&to, &"}".repeat(67), now()?)?;
    let longest = messages.get(0).ok_or("the longest text")?;
    assert_eq!(longest.text(), "}".repeat(67));
    Ok(())
}

#[test]
fn a_full_list_drops_its_oldest_message_unless_it_is_an_unread_one_to_the_radio() -> TestResult {
    let to = AprsCallsign::new("W1AW")?;
    let unread = record(RECEIVED, b'M', &[(1, b"W1ABC")])?;
    for (oldest, may_go) in [
        (unread, false),
        (record(0x1C, b'M', &[(1, b"W1ABC")])?, true),
        (record(RECEIVED, b'B', &[(1, b"W1ABC")])?, true),
        (record(SENT, 5, &[(1, b"W1ABC")])?, true),
    ] {
        let mut full = memory(&[unread; APRS_MESSAGE_CAPACITY])?;
        full.put(RECORDS.start() + 128 * 99, &oldest)?;
        let mut messages = AprsMessages::read(&full)?;
        let before = messages.clone();
        let sent = messages.send(&to, "hello", now()?);
        if may_go {
            sent?;
            messages.store(&mut full)?;
            let order = full.bytes(ORDER)?.iter().take(100).copied();
            assert!(order.eq(std::iter::once(99).chain(0..99)), "{oldest:?}");
        } else {
            assert_eq!(sent, Err(SendMessageError::Full));
            assert_eq!(messages, before, "nothing was changed");
        }
    }
    Ok(())
}

#[test]
fn a_received_message_is_marked_as_read_and_as_unread() -> TestResult {
    let received = record(RECEIVED, b'M', &[(1, b"W1ABC")])?;
    let sent = record(SENT, b'*', &[(1, b"W1AW-5")])?;
    let mut stored = memory(&[received, sent])?;
    let before = stored.clone();
    let mut messages = AprsMessages::read(&stored)?;
    assert!(messages.set_read(0, true), "a received one");
    assert!(!messages.set_read(1, true), "a sent one");
    assert!(!messages.set_read(2, true), "past the last one");
    messages.store(&mut stored)?;
    let mut expected = before.clone();
    expected.put(RECORDS.start(), &[0x1C])?;
    assert!(stored == expected, "one byte changes");
    let mut messages = AprsMessages::read(&stored)?;
    assert!(messages.set_read(0, false), "back again");
    messages.store(&mut stored)?;
    assert!(stored == before, "as before");
    Ok(())
}
