//! Exact fragments of encoded slow data.
//!
//! The expected bytes were computed by hand from the block layout of
//! `ircDDBGateway/Common/SlowDataEncoder.cpp`: a type byte, five bytes of
//! payload, and each half combined with `70 4F 93`.

use checked_newtype as _;
use proptest as _;
use thiserror as _;
use tracing as _;
use trybuild as _;

use dstar_gateway_core::{GpsLine, SlowDataBlock, SlowDataTextMessage, TextFieldError};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The second half of a text block that ends in three spaces.
const SPACES: [u8; 3] = [0x50, 0x6F, 0xB3];

fn text(text: &str) -> Result<[[[u8; 3]; 2]; 4], TextFieldError> {
    Ok(text
        .parse::<SlowDataTextMessage>()?
        .blocks()
        .map(SlowDataBlock::fragments))
}

fn line(text: &str) -> Result<Vec<[[u8; 3]; 2]>, Box<dyn std::error::Error>> {
    Ok(text
        .parse::<GpsLine>()?
        .blocks()
        .into_iter()
        .map(SlowDataBlock::fragments)
        .collect())
}

#[test]
fn a_short_text_is_filled_with_spaces() -> TestResult {
    assert_eq!(
        text("Hi")?,
        [
            [[0x30, 0x07, 0xFA], SPACES], // 40 'H' 'i'
            [[0x31, 0x6F, 0xB3], SPACES], // 41 ' ' ' '
            [[0x32, 0x6F, 0xB3], SPACES], // 42 ' ' ' '
            [[0x33, 0x6F, 0xB3], SPACES], // 43 ' ' ' '
        ],
        "four blocks of \"Hi\""
    );
    Ok(())
}

#[test]
fn an_empty_text_is_a_message_of_spaces() -> TestResult {
    assert_eq!(
        text("")?,
        [
            [[0x30, 0x6F, 0xB3], SPACES],
            [[0x31, 0x6F, 0xB3], SPACES],
            [[0x32, 0x6F, 0xB3], SPACES],
            [[0x33, 0x6F, 0xB3], SPACES],
        ],
        "four blocks of an empty text"
    );
    Ok(())
}

#[test]
fn a_text_of_20_bytes_fills_the_message() -> TestResult {
    const LETTERS: [u8; 3] = [0x31, 0x0E, 0xD2]; // 'A' 'A' 'A'
    assert_eq!(
        text("AAAAAAAAAAAAAAAAAAAA")?,
        [
            [[0x30, 0x0E, 0xD2], LETTERS], // 40 'A' 'A'
            [[0x31, 0x0E, 0xD2], LETTERS],
            [[0x32, 0x0E, 0xD2], LETTERS],
            [[0x33, 0x0E, 0xD2], LETTERS],
        ],
        "four blocks of 20 letters"
    );
    Ok(())
}

#[test]
fn each_part_carries_its_five_bytes() -> TestResult {
    assert_eq!(
        text("HELLO WORLD")?,
        [
            [[0x30, 0x07, 0xD6], [0x3C, 0x03, 0xDC]], // 40 'H' 'E', 'L' 'L' 'O'
            [[0x31, 0x6F, 0xC4], [0x3F, 0x1D, 0xDF]], // 41 ' ' 'W', 'O' 'R' 'L'
            [[0x32, 0x0B, 0xB3], SPACES],             // 42 'D' ' '
            [[0x33, 0x6F, 0xB3], SPACES],             // 43 ' ' ' '
        ],
        "four blocks of \"HELLO WORLD\""
    );
    Ok(())
}

#[test]
fn a_text_over_20_bytes_is_rejected() {
    assert_eq!(
        "1234567890ABCDEFGHIJKLMN".parse::<SlowDataTextMessage>(),
        Err(TextFieldError::TooLong { got: 24, max: 20 }),
        "24 bytes"
    );
}

#[test]
fn an_nmea_line_ends_with_two_bytes() -> TestResult {
    assert_eq!(
        line("$GPGGA,1")?,
        [
            [[0x45, 0x6B, 0xD4], [0x20, 0x08, 0xD4]], // 35 '$' 'G', 'P' 'G' 'G'
            [[0x45, 0x0E, 0xBF], [0x41, 0x42, 0x99]], // 35 'A' ',', '1' CR LF
        ],
        "two full blocks"
    );
    Ok(())
}

#[test]
fn a_dprs_line_ends_with_one_byte_and_zeros_fill_its_last_block() -> TestResult {
    assert_eq!(
        line("$$CRC8FF2,W")?,
        [
            [[0x45, 0x6B, 0xB7], [0x33, 0x1D, 0xD0]], // 35 '$' '$', 'C' 'R' 'C'
            [[0x45, 0x77, 0xD5], [0x36, 0x7D, 0xBF]], // 35 '8' 'F', 'F' '2' ','
            [[0x42, 0x18, 0x9E], [0x70, 0x4F, 0x93]], // 32 'W' CR, 00 00 00
        ],
        "two full blocks and one of two bytes"
    );
    Ok(())
}
