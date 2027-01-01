//! Stand-ins for two more parts of the main unit that this emulator does not
//! run: the radio-frequency board and the converter that measures voltages.
//! Each does what the firmware waits for and nothing more.

use kenwood_tmd750::types::{Band, Frequency};

/// Longest line that the radio-frequency board takes.
const MAX_LINE_BYTES: usize = 256;
/// Digits of a transmit frequency in such a line.
const HERTZ_DIGITS: usize = 9;

/// Where an emulated radio transmits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transmission {
    /// The band that transmits.
    pub band: Band,
    /// The frequency on which it does.
    pub frequency: Frequency,
}

impl Transmission {
    /// The one that the board is set to by these digits: nine for the frequency in
    /// hertz, and one for the band.
    fn read(place: &[u8]) -> Option<Self> {
        let (hertz, band) = place.split_at_checked(HERTZ_DIGITS)?;
        let hertz = std::str::from_utf8(hertz).ok()?.parse().ok()?;
        Some(Self {
            band: match band {
                b"0" => Band::A,
                b"1" => Band::B,
                _ => return None,
            },
            frequency: Frequency::new(hertz).ok()?,
        })
    }
}

/// The radio-frequency board. It names its market and version, reports every
/// transmit frequency as locked, and keeps whether its transmitters are on, and
/// where they were. [`converter_answer`] says what its receivers give.
#[derive(Debug, Default)]
pub(super) struct RadioBoard {
    line: Vec<u8>,
    is_transmitting: bool,
    /// The digits that say where the next transmission will be.
    place: Vec<u8>,
    /// The transmissions that have begun.
    begun: Vec<Transmission>,
}

impl RadioBoard {
    /// Take one byte of a line. The end of a line can give an answer.
    ///
    /// # Errors
    /// Returns the reason when a transmission begins and the lines before it do
    /// not say on which band and frequency.
    pub(super) fn take(&mut self, byte: u8) -> Result<Option<Vec<u8>>, String> {
        if byte != b'\r' {
            if self.line.len() < MAX_LINE_BYTES {
                self.line.push(byte);
            }
            return Ok(None);
        }
        let answer = match std::mem::take(&mut self.line).as_slice() {
            // Which board is it? Market K, version 1.00.
            b"@" => Some(b"@K100000\r".to_vec()),
            // A transmit frequency in hertz, and the band that it is for.
            [b'E', place @ ..] => {
                self.place = place.to_vec();
                match place {
                    [hertz @ .., band] if hertz.len() == HERTZ_DIGITS => {
                        Some(vec![b'"', b'0', *band, b'\r'])
                    }
                    _ => None,
                }
            }
            // What to turn on for transmitting, as bits in hexadecimal digits.
            [b'D', digits @ ..] => {
                let transmitted = self.is_transmitting;
                self.is_transmitting = digits.iter().any(|digit| *digit != b'0');
                if self.is_transmitting && !transmitted {
                    self.begun.push(self.next_transmission()?);
                }
                None
            }
            _ => None,
        };
        Ok(answer)
    }

    /// Where a transmission is that begins now.
    fn next_transmission(&self) -> Result<Transmission, String> {
        Transmission::read(&self.place).ok_or_else(|| {
            let place = self.place.escape_ascii();
            format!("a transmission begins at \"{place}\", which is no frequency with a band")
        })
    }

    /// Whether one of the transmitters is on.
    pub(super) const fn is_transmitting(&self) -> bool {
        self.is_transmitting
    }

    /// The band that transmits now, if one does. Its receiver hears nothing.
    pub(super) fn transmitting_band(&self) -> Option<Band> {
        let transmission = self.next_transmission().ok()?;
        self.is_transmitting.then_some(transmission.band)
    }

    /// Take the transmissions that have begun since the last call.
    pub(super) fn take_transmissions(&mut self) -> Vec<Transmission> {
        std::mem::take(&mut self.begun)
    }
}

/// Inputs of the converter.
const CONVERTER_INPUTS: u16 = 16;
/// The voltage at every other input: half of the converter's range.
const HALF_SCALE: u16 = 0x80;
/// The highest voltage in its range.
const FULL_SCALE: u16 = 0xFF;

/// The inputs that measure a receiver: the noise in what the band receives, and
/// the strength of its signal.
const fn receiver_inputs(band: Band) -> [u16; 2] {
    match band {
        Band::A => [2, 4],
        Band::B => [3, 5],
    }
}

/// What the converter sends back while it gets `words` words. A run that covers
/// all inputs gives their voltages in turn after the first word; any other run
/// sets the converter up and gives zeros. The band in `receiving` has a strong
/// signal without noise.
pub(super) fn converter_answer(words: usize, receiving: Option<Band>) -> Vec<u16> {
    let voltage = |input| match receiving.map(receiver_inputs) {
        Some([noise, _]) if input == noise => 0,
        Some([_, strength]) if input == strength => FULL_SCALE,
        _ => HALF_SCALE,
    };
    if words == usize::from(CONVERTER_INPUTS) + 1 {
        std::iter::once(0)
            .chain((0..CONVERTER_INPUTS).map(|input| input << 12 | voltage(input) << 4))
            .collect()
    } else {
        vec![0; words]
    }
}

#[cfg(test)]
mod tests {
    use kenwood_tmd750::error::ValidationError;

    use super::*;

    /// Give the board lines, and return its last answer.
    fn answer(board: &mut RadioBoard, lines: &[u8]) -> Result<Option<Vec<u8>>, String> {
        let mut last = None;
        for byte in lines {
            last = board.take(*byte)?.or(last);
        }
        Ok(last)
    }

    #[test]
    fn the_radio_board_answers_two_kinds_of_line() {
        let name = &b"@K100000\r"[..];
        let long = [&[b'@'; 300][..], b"\r"].concat();
        for (lines, expected, what) in [
            (&b"@\r"[..], Some(name), "name"),
            (b"E1465200000\r", Some(b"\"00\r"), "band 0 is locked"),
            (b"E1465200001\r", Some(b"\"01\r"), "band 1 is locked"),
            (b"E146520000\r", None, "without its band"),
            (b"R1465200000\r", None, "anything else"),
            (b"\r@\r", Some(name), "next"),
            (&long, None, "a line without end is cut"),
        ] {
            let answer = answer(&mut RadioBoard::default(), lines);
            assert_eq!(answer, Ok(expected.map(<[u8]>::to_vec)), "{what}");
        }
    }

    #[test]
    fn the_radio_board_keeps_whether_it_transmits() -> Result<(), String> {
        let mut board = RadioBoard::default();
        assert!(!board.is_transmitting(), "when it starts");
        for (line, transmits) in [
            (&b"E1465200000\r"[..], false),
            (b"D88\r", true),
            (b"@\r", true),
            (b"D80\r", true),
            (b"D00\r", false),
            (b"D12", false),
            (b"\r", true),
            (b"D02\r", true),
            (b"D00\r", false),
        ] {
            let _answer = answer(&mut board, line)?;
            let line = line.escape_ascii();
            assert_eq!(board.is_transmitting(), transmits, "after {line}");
            let band = transmits.then_some(Band::A);
            assert_eq!(board.transmitting_band(), band, "after {line}");
        }
        let _answer = answer(&mut board, b"E1465200001\r")?;
        assert_eq!(board.transmitting_band(), None, "only set");
        let _answer = answer(&mut board, b"D88\r")?;
        assert_eq!(board.transmitting_band(), Some(Band::B), "the other band");
        Ok(())
    }

    #[test]
    fn a_transmission_in_an_unknown_place_is_an_error() {
        for lines in [
            &b"D88\r"[..],
            b"E1465200002\rD88\r",
            b"E146520000\rD88\r",
            b"E14652000001\rD88\r",
            b"E0000000000\rD88\r",
            b"E14652O0000\rD88\r",
            // The one before was at a known place.
            b"E1465200000\rD88\rD00\rE1465200002\rD88\r",
        ] {
            let mut board = RadioBoard::default();
            let result = answer(&mut board, lines);
            let lines = lines.escape_ascii();
            assert!(result.is_err(), "{lines}: {result:?}");
            assert!(board.is_transmitting(), "{lines}: it is on the air");
        }
    }

    #[test]
    fn the_radio_board_keeps_where_it_transmitted() -> Result<(), ValidationError> {
        let mut board = RadioBoard::default();
        let mut begun_after = |lines: &[u8]| {
            let answer = answer(&mut board, lines);
            assert!(answer.is_ok(), "{answer:?}");
            board.take_transmissions()
        };
        let at =
            |band, hertz| Frequency::new(hertz).map(|frequency| Transmission { band, frequency });
        assert_eq!(begun_after(b"E1465200000\r"), [], "only set");
        let first = begun_after(b"D88\rD80\r");
        assert_eq!(first, [at(Band::A, 146_520_000)?], "once");
        assert_eq!(begun_after(b"D00\r"), [], "the end");
        let two = begun_after(b"D88\rD00\rE4400000001\rD88\r");
        let expected = [at(Band::A, 146_520_000)?, at(Band::B, 440_000_000)?];
        assert_eq!(two, expected, "both, in their order");
        Ok(())
    }

    #[test]
    fn the_converter_gives_every_input_in_turn() {
        let answer = converter_answer(17, None);
        assert_eq!(answer.len(), 17, "as many words as were sent");
        assert_eq!(answer.first(), Some(&0), "nothing is ready at first");
        assert_eq!(answer.get(1), Some(&0x0800), "input 0");
        assert_eq!(answer.get(16), Some(&0xF800), "input 15");
        assert_eq!(converter_answer(5, None), [0; 5], "setting up");
    }

    #[test]
    fn a_band_that_receives_has_a_strong_signal_without_noise() {
        let quiet = converter_answer(17, None);
        for (band, changed) in [
            (Band::A, [(3, 0x2000), (5, 0x4FF0)]),
            (Band::B, [(4, 0x3000), (6, 0x5FF0)]),
        ] {
            let answer = converter_answer(17, Some(band));
            let differences: Vec<_> = (0..)
                .zip(answer.iter().zip(&quiet))
                .filter(|(_word, (now, before))| now != before)
                .map(|(word, (now, _before))| (word, *now))
                .collect();
            assert_eq!(differences, changed, "{band:?}: noise and strength");
        }
    }
}
