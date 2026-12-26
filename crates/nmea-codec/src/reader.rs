//! Sentences of a stream of bytes and of a file.

use std::mem;

use crate::error::NmeaError;
use crate::fix::{Fix, FixReader};
use crate::raw::MAX_LINE_LENGTH;
use crate::sentence::Sentence;

/// Reads the sentences of a stream of bytes.
///
/// A carriage return, a line feed and both together end a line. Lines that do
/// not begin with `$` are passed over, so the replies of a radio may stand
/// between the sentences. However long a line is, the reader keeps at most the
/// length of a sentence.
///
/// ```
/// use nmea_codec::SentenceReader;
///
/// let mut reader = SentenceReader::new();
/// let mut found = Vec::new();
/// for piece in b"FQ 0\r$GPGLL,4807.038,N,01131.000,E,123519,A*25\r\n".chunks(16) {
///     found.extend(reader.push(piece));
/// }
/// assert_eq!(found.len(), 1);
/// ```
#[derive(Debug, Clone, Default)]
pub struct SentenceReader {
    line: Vec<u8>,
    length: usize,
}

impl SentenceReader {
    /// A reader at the start of a line.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            line: Vec::new(),
            length: 0,
        }
    }

    /// Take the next bytes, and return each sentence that ends in them.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Result<Sentence, NmeaError>> {
        let mut sentences = Vec::new();
        for &byte in bytes {
            if matches!(byte, b'\r' | b'\n') {
                sentences.extend(self.finish());
            } else {
                self.length = self.length.saturating_add(1);
                if self.line.len() < MAX_LINE_LENGTH {
                    self.line.push(byte);
                }
            }
        }
        sentences
    }

    /// End the line. This returns the last sentence of a stream that has no line
    /// end behind it.
    pub fn finish(&mut self) -> Option<Result<Sentence, NmeaError>> {
        let line = mem::take(&mut self.line);
        let length = mem::take(&mut self.length);
        if line.first() != Some(&b'$') {
            None
        } else if length > line.len() {
            Some(Err(NmeaError::TooLong { length }))
        } else {
            Some(Sentence::parse(line))
        }
    }
}

/// Read a file of sentences, such as a log in the folder `GPS_LOG` of a radio's
/// memory card.
///
/// Every line of the file gives one result, in order. One that is no sentence,
/// an empty one too, is an error and does not end the file. [`read_track`]
/// returns the positions alone.
pub fn read_log(file: &[u8]) -> impl Iterator<Item = Result<Sentence, NmeaError>> {
    file.split_inclusive(|byte| *byte == b'\n').map(|line| {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        Sentence::parse(line.strip_suffix(b"\r").unwrap_or(line))
    })
}

/// Read where the receiver was, one [`Fix`] for each moment, from the same file
/// as [`read_log`].
///
/// Lines that cannot be read and moments without a fix are left out.
///
/// ```
/// let file = b"\
///     $GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47\r\n\
///     $GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A\r\n";
/// for fix in nmea_codec::read_track(file) {
///     println!("{} {}", fix.time(), fix.position());
/// }
/// ```
#[must_use]
pub fn read_track(file: &[u8]) -> Vec<Fix> {
    let mut reader = FixReader::new();
    let mut track: Vec<Fix> = Vec::new();
    for sentence in read_log(file).flatten() {
        reader.push(&sentence);
        // The second sentence of a moment adds to the first or takes its fix back.
        let time = reader.time();
        let _first = track.pop_if(|last| Some(last.time()) == time);
        track.extend(reader.fix());
    }
    track
}
