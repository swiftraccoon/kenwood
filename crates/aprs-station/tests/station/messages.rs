//! Messages in both directions.

use std::num::{NonZeroU8, NonZeroU16, NonZeroUsize};
use std::time::Duration;

use aprs::{AprsData, MessengerConfig};
use aprs_station::{StationConfig, StationError, StationEvent};
use nmea_codec::Position;
use tokio::time::{Instant, advance};

use crate::{TestResult, config, message, next, packet_event, station, stays_quiet};

/// How the first message to `W1AW-3` goes out.
const HELLO: &str = "N0CALL-7>APZ001,WIDE1-1,WIDE2-1::W1AW-3   :Hello{1";

#[tokio::test(start_paused = true)]
async fn a_message_is_repeated_until_it_is_acknowledged() -> TestResult {
    let (mut station, radio) = station(config()?);
    let id = station.queue_message(&"W1AW-3".parse()?, &"Hello".parse()?)?;
    assert_eq!(id.as_str(), "1", "the first number");
    assert_eq!(station.waiting_messages(), 1, "it waits");
    assert!(radio.sent().is_empty(), "queueing sends nothing");

    let start = Instant::now();
    for (times, seconds) in [(1, 0), (2, 30)] {
        let sent = StationEvent::MessageSent {
            id: id.clone(),
            times,
        };
        assert_eq!(next(&mut station).await?, sent, "time {times}");
        assert_eq!(start.elapsed().as_secs(), seconds, "time {times}");
        assert_eq!(radio.sent(), [HELLO], "time {times}");
    }

    let ack = "W1AW-3>APZ001::N0CALL-7 :ack1";
    radio.hears(ack)?;
    let _data = packet_event(&mut station, ack).await?;
    assert_eq!(
        next(&mut station).await?,
        StationEvent::MessageDelivered(id),
        "the acknowledgement"
    );
    assert_eq!(station.waiting_messages(), 0, "nothing waits");
    stays_quiet(&mut station, Duration::from_mins(30)).await?;
    assert!(radio.sent().is_empty(), "it is not sent again");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_message_that_nobody_acknowledges_is_given_up() -> TestResult {
    let twice = MessengerConfig::default().with_retry_policy(
        NonZeroU8::new(2).ok_or("two is not zero")?,
        Duration::from_secs(10),
    )?;
    for (messages, times, seconds) in [(MessengerConfig::default(), 5, 150), (twice, 2, 20)] {
        let (mut station, radio) = station(StationConfig {
            messages,
            ..config()?
        });
        let start = Instant::now();
        let id = station.queue_message(&"W1AW-3".parse()?, &"Hello".parse()?)?;
        for times in 1..=times {
            let sent = StationEvent::MessageSent {
                id: id.clone(),
                times,
            };
            assert_eq!(next(&mut station).await?, sent, "time {times}");
        }
        assert_eq!(
            next(&mut station).await?,
            StationEvent::MessageGivenUp(id),
            "after {times} times"
        );
        assert_eq!(start.elapsed().as_secs(), seconds, "after {times} times");
        assert_eq!(radio.sent().len(), usize::from(times), "all of them");
        stays_quiet(&mut station, Duration::from_mins(30)).await?;
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn messages_go_out_a_second_apart_in_their_order() -> TestResult {
    let (mut station, radio) = station(config()?);
    let ids = [
        station.queue_message(&"W1AW-1".parse()?, &"one".parse()?)?,
        station.queue_message(&"W1AW-2".parse()?, &"two".parse()?)?,
        station.queue_message(&"W1AW-3".parse()?, &"three".parse()?)?,
    ];
    let start = Instant::now();
    for (id, seconds) in ids.iter().chain(&ids).zip([0, 1, 2, 30, 31, 32]) {
        let event = next(&mut station).await?;
        assert!(
            matches!(&event, StationEvent::MessageSent { id: sent, .. } if sent == id),
            "{id} after {seconds} s: {event:?}"
        );
        assert_eq!(start.elapsed().as_secs(), seconds, "{id}");
    }
    assert_eq!(radio.sent().len(), 6, "three messages, twice");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn only_the_receiver_can_acknowledge_a_message() -> TestResult {
    let (mut station, radio) = station(config()?);
    let id = station.queue_message(&"W1AW-3".parse()?, &"Hello".parse()?)?;
    let _sent = next(&mut station).await?;
    for (answer, reason) in [
        ("W1AW>APZ001::N0CALL-7 :ack1", "another SSID"),
        ("W1AW-3>APZ001::N0CALL   :ack1", "to another station"),
        ("W1AW-3>APZ001::N0CALL-7 :ack2", "another number"),
    ] {
        radio.hears(answer)?;
        let _data = packet_event(&mut station, answer).await?;
        stays_quiet(&mut station, Duration::from_secs(1)).await?;
        assert_eq!(station.waiting_messages(), 1, "{reason}");
    }

    let answer = "W1AW-3>APZ001::N0CALL-7 :rej1";
    radio.hears(answer)?;
    let _data = packet_event(&mut station, answer).await?;
    assert_eq!(
        next(&mut station).await?,
        StationEvent::MessageRejected(id),
        "the receiver refuses it"
    );
    assert_eq!(station.waiting_messages(), 0, "nothing waits");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_message_comes_with_its_sender_and_is_acknowledged() -> TestResult {
    for (acknowledge, sent) in [
        (
            true,
            vec!["N0CALL-7>APZ001,WIDE1-1,WIDE2-1::W1AW-3   :ack42"],
        ),
        (false, vec![]),
    ] {
        let (mut station, radio) = station(StationConfig {
            acknowledge,
            ..config()?
        });
        let packet = "W1AW-3>APZ001,WIDE1-1*::N0CALL-7 :Hello{42";
        radio.hears(packet)?;
        let _data = packet_event(&mut station, packet).await?;
        assert_eq!(radio.sent(), sent, "sent before the first event");
        assert_eq!(
            next(&mut station).await?,
            StationEvent::MessageReceived {
                from: "W1AW-3".parse()?,
                message: message(":N0CALL-7 :Hello{42")?,
            },
            "acknowledge: {acknowledge}"
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_message_to_another_station_is_only_a_packet() -> TestResult {
    let (mut station, radio) = station(config()?);
    for packet in [
        "W1AW-3>APZ001::N0CALL   :Hello{1",
        "W1AW-3>APZ001::BLN1     :Meeting tonight",
    ] {
        radio.hears(packet)?;
        let data = packet_event(&mut station, packet).await?;
        assert!(matches!(data, AprsData::Message(_)), "{data:?}");
        stays_quiet(&mut station, Duration::from_secs(1)).await?;
    }
    assert!(radio.sent().is_empty(), "nothing is acknowledged");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn every_copy_of_a_message_is_acknowledged_and_only_the_first_reported() -> TestResult {
    let (mut station, radio) = station(config()?);
    let ack = "N0CALL-7>APZ001,WIDE1-1,WIDE2-1::W1AW-3   :ack42";
    for (path, is_new) in [("WIDE1-1", true), ("WIDE1-1*", false)] {
        let packet = format!("W1AW-3>APZ001,{path}::N0CALL-7 :Hello{{42");
        radio.hears(&packet)?;
        let _data = packet_event(&mut station, &packet).await?;
        assert_eq!(radio.sent(), [ack], "{path}");
        if is_new {
            let event = next(&mut station).await?;
            assert!(
                matches!(event, StationEvent::MessageReceived { .. }),
                "{event:?}"
            );
        }
        stays_quiet(&mut station, Duration::from_secs(1)).await?;
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_copy_of_a_message_without_a_number_is_reported_once() -> TestResult {
    let (mut station, radio) = station(config()?);
    for (packet, seconds, is_new) in [
        ("W1AW-3>APZ001,WIDE1-1::N0CALL-7 :Hello", 0, true),
        ("W1AW-3>APZ001,WIDE1-1*::N0CALL-7 :Hello", 2, false),
        ("W1AW-3>APZ001,WIDE1-1::N0CALL-7 :Hello again", 2, true),
        ("W1AW-4>APZ001,WIDE1-1::N0CALL-7 :Hello", 2, true),
        ("W1AW-3>APZ001,WIDE1-1::N0CALL-7 :Hello", 23, false),
        ("W1AW-3>APZ001,WIDE1-1::N0CALL-7 :Hello", 1, true),
    ] {
        advance(Duration::from_secs(seconds)).await;
        radio.hears(packet)?;
        let _data = packet_event(&mut station, packet).await?;
        if is_new {
            let event = next(&mut station).await?;
            assert!(
                matches!(event, StationEvent::MessageReceived { .. }),
                "{packet}: {event:?}"
            );
        }
        stays_quiet(&mut station, Duration::ZERO).await?;
    }
    assert!(radio.sent().is_empty(), "nothing is acknowledged");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_message_is_reported_and_acknowledged_with_room_for_one_in_the_memory() -> TestResult {
    let messages = MessengerConfig::default()
        .with_incoming_deduplication(Duration::from_mins(5), NonZeroUsize::MIN)?;
    let (mut station, radio) = station(StationConfig {
        messages,
        ..config()?
    });
    for source in ["W1AW-1", "W1AW-2", "W1AW-3"] {
        let packet = format!("{source}>APZ001::N0CALL-7 :Hello{{42");
        radio.hears(&packet)?;
        let _data = packet_event(&mut station, &packet).await?;
        let event = next(&mut station).await?;
        assert!(
            matches!(&event, StationEvent::MessageReceived { from, .. } if from.to_string() == source),
            "{source}: {event:?}"
        );
        assert_eq!(radio.sent().len(), 1, "{source} gets its acknowledgement");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_reply_that_acknowledges_a_message_makes_two_events() -> TestResult {
    let (mut station, radio) = station(config()?);
    let id = station.queue_message(&"W1AW-3".parse()?, &"Hello".parse()?)?;
    let _sent = next(&mut station).await?;
    assert_eq!(radio.sent(), [HELLO], "the message");

    let reply = "W1AW-3>APZ001::N0CALL-7 :Hi{42}1";
    radio.hears(reply)?;
    let _data = packet_event(&mut station, reply).await?;
    assert_eq!(
        next(&mut station).await?,
        StationEvent::MessageReceived {
            from: "W1AW-3".parse()?,
            message: message(":N0CALL-7 :Hi{42}1")?,
        },
        "the reply"
    );
    assert_eq!(
        next(&mut station).await?,
        StationEvent::MessageDelivered(id),
        "the message"
    );
    assert_eq!(radio.sent().len(), 1, "the reply is acknowledged");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_station_on_the_internet_can_write_through_a_gateway() -> TestResult {
    let (mut station, radio) = station(config()?);
    let packet = "N0TEST-10>APRS:}W1AW-3>APZ001,TCPIP,N0TEST-10*::N0CALL-7 :Hello{42";
    radio.hears(packet)?;
    let data = packet_event(&mut station, packet).await?;
    assert!(matches!(data, AprsData::ThirdParty(_)), "{data:?}");
    assert_eq!(
        next(&mut station).await?,
        StationEvent::MessageReceived {
            from: "W1AW-3".parse()?,
            message: message(":N0CALL-7 :Hello{42")?,
        },
        "the writer, not the gateway"
    );
    assert_eq!(
        radio.sent(),
        ["N0CALL-7>APZ001,WIDE1-1,WIDE2-1::W1AW-3   :ack42"],
        "the acknowledgement goes to the writer"
    );

    let id = station.queue_message(&"W1AW-3".parse()?, &"Hello".parse()?)?;
    let _sent = next(&mut station).await?;
    let ack = "N0TEST-10>APRS:}W1AW-3>APZ001,TCPIP,N0TEST-10*::N0CALL-7 :ack1";
    radio.hears(ack)?;
    let _data = packet_event(&mut station, ack).await?;
    assert_eq!(
        next(&mut station).await?,
        StationEvent::MessageDelivered(id),
        "an acknowledgement through the gateway"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_writer_whose_name_is_no_radio_address_gets_answers() -> TestResult {
    // APRS 1.2, chapter 17: longer than six characters, lower case letters, or
    // an SSID that is no number.
    for writer in ["n0call-WX", "GATEWAY9", "N0TEST-99"] {
        let (mut station, radio) = station(config()?);
        let padded = format!("{writer:9}");
        let packet = format!("W1AW-10>APZ001:}}{writer}>APRS,TCPIP,W1AW-10*::N0CALL-7 :Hello{{42");
        radio.hears(&packet)?;
        let _data = packet_event(&mut station, &packet).await?;
        let event = next(&mut station).await?;
        let StationEvent::MessageReceived { from, message } = event else {
            return Err(format!("{writer}: {event:?}").into());
        };
        assert_eq!(from.as_str(), writer, "the writer");
        assert_eq!(message.text(), "Hello", "{writer}");
        assert_eq!(
            radio.sent(),
            [format!("N0CALL-7>APZ001,WIDE1-1,WIDE2-1::{padded}:ack42")],
            "the acknowledgement"
        );

        // The answer, and its acknowledgement.
        let id = station.queue_message(&from, &"Hi".parse()?)?;
        let _sent = next(&mut station).await?;
        assert_eq!(
            radio.sent(),
            [format!("N0CALL-7>APZ001,WIDE1-1,WIDE2-1::{padded}:Hi{{1")],
            "the answer"
        );
        let ack = format!("W1AW-10>APZ001:}}{writer}>APRS,TCPIP,W1AW-10*::N0CALL-7 :ack1");
        radio.hears(&ack)?;
        let _data = packet_event(&mut station, &ack).await?;
        assert_eq!(
            next(&mut station).await?,
            StationEvent::MessageDelivered(id),
            "{writer}"
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_station_with_the_name_of_a_bulletin_cannot_write_messages() -> TestResult {
    let (mut station, radio) = station(config()?);
    let packet = "BLN1>APZ001::N0CALL-7 :Hello{42";
    radio.hears(packet)?;
    let data = packet_event(&mut station, packet).await?;
    assert!(matches!(data, AprsData::Message(_)), "{data:?}");
    stays_quiet(&mut station, Duration::from_secs(1)).await?;
    assert!(radio.sent().is_empty(), "nobody can answer it");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_station_with_a_position_answers_the_question_for_it() -> TestResult {
    let (mut station, radio) = station(StationConfig {
        query_position: Some(Position::new(35.25, -97.75)?),
        comment: "Home".parse()?,
        ..config()?
    });
    let answer = "N0CALL-7>APZ001,WIDE1-1,WIDE2-1:!3515.00N/09745.00W>Home";
    let ack = "N0CALL-7>APZ001,WIDE1-1,WIDE2-1::W1AW-3   :ack5";
    for (question, sent) in [
        ("W1AW-3>APZ001,WIDE1-1::N0CALL-7 :?APRSP", vec![answer]),
        (
            "W1AW-3>APZ001,WIDE1-1::N0CALL-7 :?APRSP {5",
            vec![ack, answer],
        ),
    ] {
        radio.hears(question)?;
        let _data = packet_event(&mut station, question).await?;
        assert_eq!(radio.sent(), sent, "{question}");
        assert_eq!(
            next(&mut station).await?,
            StationEvent::QueryAnswered {
                to: "W1AW-3".parse()?
            },
            "{question}"
        );
    }
    // Copies through a digipeater.
    for question in [
        "W1AW-3>APZ001,WIDE1-1*::N0CALL-7 :?APRSP",
        "W1AW-3>APZ001,WIDE1-1*::N0CALL-7 :?APRSP {5",
    ] {
        radio.hears(question)?;
        let _data = packet_event(&mut station, question).await?;
    }
    stays_quiet(&mut station, Duration::from_secs(1)).await?;
    assert_eq!(radio.sent(), [ack], "a copy gets no other answer");

    station.set_query_position(None);
    advance(Duration::from_secs(30)).await;
    let question = "W1AW-3>APZ001::N0CALL-7 :?APRSP";
    radio.hears(question)?;
    let _data = packet_event(&mut station, question).await?;
    let event = next(&mut station).await?;
    assert!(
        matches!(event, StationEvent::MessageReceived { .. }),
        "without a position it is a message: {event:?}"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_station_takes_as_many_messages_as_configured() -> TestResult {
    let limit = NonZeroU16::new(2).ok_or("two is not zero")?;
    let (mut station, radio) = station(StationConfig {
        messages: MessengerConfig::new(limit),
        ..config()?
    });
    let (to, text) = ("W1AW-3".parse()?, "Hello".parse()?);
    let _one = station.queue_message(&to, &text)?;
    let _two = station.queue_message(&to, &text)?;
    let refused = station.queue_message(&to, &text);
    assert_eq!(refused, Err(StationError::TooManyMessages(limit)), "three");
    assert_eq!(
        StationError::TooManyMessages(limit).to_string(),
        "2 messages already wait for their acknowledgement",
        "as text"
    );

    let ack = "W1AW-3>APZ001::N0CALL-7 :ack1";
    radio.hears(ack)?;
    while !matches!(next(&mut station).await?, StationEvent::MessageDelivered(_)) {}
    let id = station.queue_message(&to, &text)?;
    assert_eq!(id.as_str(), "3", "there is room again");
    Ok(())
}
