//! Streams, log files and the fix of a moment.

use nmea_codec::{
    FixKind, FixReader, NmeaError, RawSentence, Sentence, SentenceReader, read_log, read_track,
};
use proptest::prelude::*;
use thiserror as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const GGA: &str = "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47";
const RMC: &str = "$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A";
/// The same receiver a second later.
const NEXT_GGA: &str = "$GPGGA,123520,4807.040,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*42";
const NEXT_RMC: &str = "$GPRMC,123520,A,4807.040,N,01131.000,E,022.4,084.4,230394,003.1,W*6F";
const VOID_RMC: &str = "$GPRMC,123519,V,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*7D";

fn texts(sentences: Vec<Result<Sentence, NmeaError>>) -> Result<Vec<String>, NmeaError> {
    sentences
        .into_iter()
        .map(|sentence| sentence.map(|sentence| sentence.to_string()))
        .collect()
}

#[test]
fn a_stream_may_hold_other_lines() -> TestResult {
    let mut reader = SentenceReader::new();
    let mut sentences = reader.push(format!("ID TM-D750\r{GGA}\r\n$GPRMC,1235").as_bytes());
    let rest = RMC.strip_prefix("$GPRMC,1235").ok_or("the same line")?;
    sentences.extend(reader.push(format!("{rest}\r\nFV 1.02\rnoise {GGA}\r").as_bytes()));
    assert_eq!(texts(sentences)?, [GGA, RMC]);
    Ok(())
}

#[test]
fn a_stream_may_end_without_a_line_end() -> TestResult {
    let mut reader = SentenceReader::new();
    assert_eq!(reader.push(GGA.as_bytes()), []);
    let last = reader.finish().ok_or("a sentence")??;
    assert_eq!(last.as_str(), GGA);
    assert_eq!(reader.finish(), None, "it is given once");
    Ok(())
}

#[test]
fn a_line_that_is_too_long_ends_at_its_line_end() -> TestResult {
    let mut reader = SentenceReader::new();
    let long = format!("${}", "A".repeat(80));
    let sentences = reader.push(format!("{long}\r\n{RMC}\r\n").as_bytes());
    assert_eq!(
        sentences.first(),
        Some(&Err(NmeaError::TooLong { length: 81 }))
    );
    assert_eq!(texts(sentences.into_iter().skip(1).collect())?, [RMC]);
    assert_eq!(reader.push(&vec![b'X'; 1_000_000]), []);
    let kept = format!("{reader:?}").len();
    assert!(kept < 1_000, "the reader keeps all of the line: {kept}");
    let sentences = reader.push(format!("\n{GGA}\n").as_bytes());
    assert_eq!(texts(sentences)?, [GGA]);
    Ok(())
}

#[test]
fn a_log_gives_one_result_for_each_line() {
    let mut file = format!("{GGA}\r\n\r\nnot a sentence\n").into_bytes();
    file.extend(b"$GPTXT,\xFF*00\r\n");
    file.extend(RMC.as_bytes());
    let lines: Vec<_> = read_log(&file).collect();
    assert_eq!(lines.len(), 5);
    for (number, line) in lines.iter().enumerate() {
        let is_sentence = matches!(number, 0 | 4);
        assert_eq!(line.is_ok(), is_sentence, "line {number}: {line:?}");
    }
    assert_eq!(
        lines.get(2),
        Some(&Err(NmeaError::Framing {
            line: "not a sentence".to_owned()
        }))
    );
    assert_eq!(read_log(b"").count(), 0);
}

#[test]
fn a_track_has_one_fix_for_each_moment() {
    let file = [GGA, RMC, "broken", NEXT_GGA, NEXT_RMC, NEXT_RMC].join("\r\n");
    let track = read_track(file.as_bytes());
    let shown: Vec<String> = track
        .iter()
        .map(|fix| format!("{} {fix} {:?}", fix.time(), fix.speed_knots()))
        .collect();
    assert_eq!(
        shown,
        [
            "12:35:19 48.117300, 11.516667, 545.4 m, 8 satellites Some(22.4)",
            "12:35:20 48.117333, 11.516667, 545.4 m, 8 satellites Some(22.4)",
        ]
    );
    let void = [GGA, VOID_RMC, NEXT_GGA].join("\n");
    let track = read_track(void.as_bytes());
    assert_eq!(track.len(), 1, "{track:?}");
    assert_eq!(read_track(b"no sentence"), []);
}

#[test]
fn both_sentences_of_a_moment_make_a_fix() -> TestResult {
    let mut reader = FixReader::new();
    assert!(reader.is_empty() && reader.fix().is_none(), "{reader:?}");
    reader.push(&Sentence::parse(RMC)?);
    let half = reader.fix().ok_or("RMC has a fix")?;
    assert!(!reader.is_complete(), "GGA is missing");
    assert_eq!(half.to_string(), "48.117300, 11.516667");
    assert_eq!((half.kind(), half.altitude_meters()), (None, None));
    let newer = RawSentence::new("GPRMC,123518,A,4807.038,N,01131.000,E,,,230394,,,D")?;
    reader.push(&Sentence::try_from(newer)?);
    let kind = reader.fix().ok_or("RMC has a fix")?.kind();
    assert_eq!(kind, Some(FixKind::Differential));
    reader.push(&Sentence::parse(RMC)?);
    reader.push(&Sentence::parse("$GPGSV,1,1,00*79")?);
    reader.push(&Sentence::parse(GGA)?);
    assert!(reader.is_complete(), "{reader:?}");
    let fix = reader.fix().ok_or("both have a fix")?;
    assert_eq!(fix.time().to_string(), "12:35:19");
    assert_eq!(fix.date().ok_or("a date")?.to_string(), "1994-03-23");
    assert_eq!(fix.kind(), Some(FixKind::Autonomous));
    assert_eq!(fix.altitude_meters(), Some(545.4));
    assert_eq!(fix.speed_knots(), Some(22.4));
    assert_eq!(fix.course_degrees(), Some(84.4));
    assert_eq!((fix.satellites(), fix.hdop()), (Some(8), Some(0.9)));
    Ok(())
}

#[test]
fn another_time_begins_a_new_moment() -> TestResult {
    let mut reader = FixReader::new();
    for line in [GGA, RMC, NEXT_RMC] {
        reader.push(&Sentence::parse(line)?);
    }
    assert!(!reader.is_complete(), "the GGA sentence is old");
    let fix = reader.fix().ok_or("RMC has a fix")?;
    assert_eq!(fix.time().to_string(), "12:35:20");
    assert_eq!(fix.satellites(), None, "they belong to the old moment");
    for line in [GGA, NEXT_RMC, NEXT_GGA] {
        reader.push(&Sentence::parse(line)?);
    }
    assert!(reader.is_complete(), "both are of 12:35:20");
    reader.clear();
    assert_eq!((reader.time(), reader.fix()), (None, None));
    Ok(())
}

#[test]
fn a_sentence_without_a_fix_or_with_another_position_takes_the_fix_back() -> TestResult {
    let elsewhere = RawSentence::new("GPRMC,123519,A,4807.038,S,01131.000,E,022.4,084.4,230394,,")?;
    let invalid = GGA.replace(",E,1,", ",E,0,").replace("*47", "*46");
    for (first, second) in [
        (GGA, VOID_RMC),
        (RMC, invalid.as_str()),
        (GGA, elsewhere.as_str()),
        ("$GNGGA,,,,,,0,00,99.99,,,,,,*56", "$GNRMC,,V,,,,,,,,,,N*4D"),
    ] {
        let mut reader = FixReader::new();
        reader.push(&Sentence::parse(first)?);
        reader.push(&Sentence::parse(second)?);
        assert!(reader.is_complete(), "{first} {second}");
        assert_eq!(reader.fix(), None, "{first} {second}");
    }
    Ok(())
}

proptest! {
    #[test]
    fn where_a_stream_is_cut_does_not_matter(
        lines in prop::collection::vec(
            prop_oneof![
                Just(GGA.to_owned()),
                Just(RMC.to_owned()),
                "[ -~]{0,90}",
                "\\$[ -~]{0,90}",
            ],
            0..6,
        ),
        end in prop_oneof![Just("\r"), Just("\n"), Just("\r\n")],
        at in any::<prop::sample::Index>(),
    ) {
        let stream = lines.join(end);
        let (front, back) = stream.split_at(at.index(stream.len() + 1));
        let mut cut = SentenceReader::new();
        let mut sentences = cut.push(front.as_bytes());
        sentences.extend(cut.push(back.as_bytes()));
        let mut whole = SentenceReader::new();
        prop_assert_eq!(sentences, whole.push(stream.as_bytes()));
        prop_assert_eq!(cut.finish(), whole.finish());
    }

    #[test]
    fn a_sentence_is_read_as_it_was_made(
        address in "[A-OQ-Z][A-Z]{4}",
        fields in prop::collection::vec("[ !-)+--.-~]{0,12}", 0..5),
    ) {
        let body = [vec![address], fields].concat().join(",");
        let made = RawSentence::new(&body);
        prop_assume!(!matches!(made, Err(NmeaError::TooLong { .. })));
        let made = made.map_err(|error| TestCaseError::fail(error.to_string()))?;
        let read = RawSentence::parse(made.as_str());
        prop_assert_eq!(read.as_ref(), Ok(&made));
        prop_assert_eq!(made.body(), body.as_str());
        prop_assert_eq!(made.fields().count(), body.matches(',').count());
    }
}
