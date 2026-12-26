//! The same position in each form, as a test on the air sends it.
//!
//! This prints the packets, to compare them with what APRS-IS shows:
//! `cargo nextest run -p aprs --test campaign_reference --no-capture`

use aprs::{
    AprsData, AprsFrameHeader, AprsSymbol, CompressedPositionText, Course, MiceMessage, MiceReport,
    MiceSpeed, MiceStatusText, PositionReport, PositionReportText, Speed, StatusText,
};
use ax25_codec::{Ax25Address, DigipeaterPath};
use checked_newtype as _;
use nmea_codec::{CoordinateError, Position};
use proptest as _;
use thiserror as _;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const fn reference_position() -> Result<Position, CoordinateError> {
    Position::new(35.26, -97.74)
}

fn source() -> Result<Ax25Address, Box<dyn std::error::Error>> {
    Ok(Ax25Address::new("N0CALL", 7)?)
}

fn header() -> Result<AprsFrameHeader, Box<dyn std::error::Error>> {
    Ok(AprsFrameHeader::new(
        source()?,
        "APZ001".parse()?,
        DigipeaterPath::empty(),
    ))
}

fn reference_text() -> Result<PositionReportText, Box<dyn std::error::Error>> {
    Ok(PositionReportText::new("ref")?)
}

fn compressed_reference_text() -> Result<CompressedPositionText, Box<dyn std::error::Error>> {
    Ok(CompressedPositionText::new("ref")?)
}

fn mice_reference_text() -> Result<MiceStatusText, Box<dyn std::error::Error>> {
    Ok(MiceStatusText::new("ref")?)
}

#[test]
fn an_uncompressed_position_is_sent_like_this() -> TestResult {
    let pkt = header()?.position_report(&PositionReport {
        position: reference_position()?,
        symbol: AprsSymbol::CAR,
        comment: reference_text()?,
    });
    assert_eq!(
        pkt.information(),
        b"!3515.60N/09744.40W>ref".to_vec(),
        "information as it is sent"
    );
    println!(
        "uncompressed info: {}",
        String::from_utf8_lossy(pkt.information())
    );
    Ok(())
}

#[test]
fn a_compressed_position_is_sent_like_this() -> TestResult {
    let pkt = header()?.position_compressed(
        reference_position()?,
        AprsSymbol::CAR,
        &compressed_reference_text()?,
    );
    assert_eq!(
        pkt.information(),
        br"!/<^$[5hz1>   ref".to_vec(),
        "information as it is sent"
    );
    let AprsData::Position(report) = AprsData::from_bytes(pkt.information())? else {
        return Err("no position".into());
    };
    assert_eq!(
        report.position().to_string(),
        "35.260001, -97.740002",
        "position that was read back"
    );
    println!(
        "compressed info: {}",
        String::from_utf8_lossy(pkt.information())
    );
    Ok(())
}

#[test]
fn a_mice_report_is_sent_like_this() -> TestResult {
    let report = MiceReport::new(
        reference_position()?,
        MiceSpeed::new(25)?,
        Course::new(90)?,
        AprsSymbol::CAR,
        mice_reference_text()?,
    )?
    .with_message(MiceMessage::OffDuty);
    let pkt = report.to_packet(source()?, DigipeaterPath::empty());
    let dest = pkt.header.destination.to_string();
    assert_eq!(dest, "SUQU6P", "latitude and message");
    assert_eq!(
        pkt.information(),
        b"`}HD\x1eNv>/ref".to_vec(),
        "information as it is sent"
    );
    let AprsData::Position(report) =
        AprsData::from_bytes_with_destination(pkt.information(), &dest)?
    else {
        return Err("no position".into());
    };
    assert_eq!(
        report.position().to_string(),
        "35.260000, -97.740000",
        "position that was read back"
    );
    assert_eq!(
        report.speed().map(Speed::as_knots),
        Some(25.0),
        "speed that was read back"
    );
    assert_eq!(
        report.course().map(Course::as_degrees),
        Some(90),
        "course that was read back"
    );
    println!("mice destination: {dest}");
    println!("mice info: {}", String::from_utf8_lossy(pkt.information()));
    Ok(())
}

#[test]
fn a_status_is_sent_like_this() -> TestResult {
    let pkt = header()?.status(&StatusText::new("ref")?);
    assert_eq!(pkt.information(), b">ref".to_vec());
    println!(
        "status info: {}",
        String::from_utf8_lossy(pkt.information())
    );
    Ok(())
}
