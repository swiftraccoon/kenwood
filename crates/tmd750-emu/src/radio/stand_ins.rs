//! Stand-ins for two more parts of the main unit that this emulator does not
//! run: the radio-frequency board and the converter that measures voltages.
//! Each does what the firmware waits for and nothing more.

/// Longest line that the radio-frequency board takes.
const MAX_LINE_BYTES: usize = 256;

/// The radio-frequency board. It names its market and version, and reports
/// every transmit frequency as locked. It receives nothing.
#[derive(Debug, Default)]
pub(super) struct RadioBoard {
    line: Vec<u8>,
}

impl RadioBoard {
    /// Take one byte of a line. The end of a line can give an answer.
    pub(super) fn take(&mut self, byte: u8) -> Option<Vec<u8>> {
        if byte != b'\r' {
            if self.line.len() < MAX_LINE_BYTES {
                self.line.push(byte);
            }
            return None;
        }
        match std::mem::take(&mut self.line).as_slice() {
            // Which board is it? Market K, version 1.00.
            b"@" => Some(b"@K100000\r".to_vec()),
            // A transmit frequency in hertz, and the band that it is for.
            [b'E', digits @ .., band] if digits.len() == 9 => Some(vec![b'"', b'0', *band, b'\r']),
            _ => None,
        }
    }
}

/// Inputs of the converter.
const CONVERTER_INPUTS: u16 = 16;
/// The voltage at every input: half of the converter's range.
const HALF_SCALE: u16 = 0x80;

/// What the converter sends back while it gets `words` words. A run that covers
/// all inputs gives their voltages in turn after the first word; any other run
/// sets the converter up and gives zeros.
pub(super) fn converter_answer(words: usize) -> Vec<u16> {
    if words == usize::from(CONVERTER_INPUTS) + 1 {
        std::iter::once(0)
            .chain((0..CONVERTER_INPUTS).map(|input| input << 12 | HALF_SCALE << 4))
            .collect()
    } else {
        vec![0; words]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(line: &[u8]) -> Option<Vec<u8>> {
        let mut board = RadioBoard::default();
        line.iter().filter_map(|byte| board.take(*byte)).last()
    }

    #[test]
    fn the_radio_board_answers_two_kinds_of_line() {
        assert_eq!(answer(b"@\r").as_deref(), Some(&b"@K100000\r"[..]), "name");
        assert_eq!(
            answer(b"E1465200000\r").as_deref(),
            Some(&b"\"00\r"[..]),
            "band 0 is locked"
        );
        assert_eq!(
            answer(b"E1465200001\r").as_deref(),
            Some(&b"\"01\r"[..]),
            "band 1 is locked"
        );
        assert_eq!(answer(b"E146520000\r"), None, "without its band");
        assert_eq!(answer(b"R1465200000\r"), None, "anything else");
        assert_eq!(
            answer(b"\r@\r").as_deref(),
            Some(&b"@K100000\r"[..]),
            "next"
        );
        let long = [&[b'@'; 300][..], b"\r"].concat();
        assert_eq!(answer(&long), None, "a line without end is cut");
    }

    #[test]
    fn the_converter_gives_every_input_in_turn() {
        let answer = converter_answer(17);
        assert_eq!(answer.len(), 17, "as many words as were sent");
        assert_eq!(answer.first(), Some(&0), "nothing is ready at first");
        assert_eq!(answer.get(1), Some(&0x0800), "input 0");
        assert_eq!(answer.get(16), Some(&0xF800), "input 15");
        assert_eq!(converter_answer(5), [0; 5], "setting up");
    }
}
