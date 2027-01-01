//! Text broken into lines.

use ratatui::text::Span;

/// Break a text between its words into lines of at most `width` columns. A
/// word that is too long for a line is broken, too.
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let columns = |text: &str| Span::raw(text).width();
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        if let Some(line) = lines.last_mut()
            && columns(line) + 1 + columns(word) <= width
        {
            line.push(' ');
            line.push_str(word);
            continue;
        }
        lines.extend(fill(word, width));
    }
    lines
}

/// Break a text into lines of at most `width` columns, also inside a word.
/// Every space stays, and an empty text is one empty line.
pub(crate) fn fill(text: &str, width: usize) -> Vec<String> {
    let columns = |text: &str| Span::raw(text).width();
    let mut lines = Vec::new();
    let mut line = String::new();
    for character in text.chars() {
        let wide = columns(character.encode_utf8(&mut [0; 4]));
        if !line.is_empty() && columns(&line) + wide > width {
            lines.push(std::mem::take(&mut line));
        }
        line.push(character);
    }
    lines.push(line);
    lines
}

#[cfg(test)]
mod tests {
    use super::{fill, wrap};

    #[test]
    fn a_text_is_broken_between_words() {
        assert_eq!(
            wrap("The radio  did not\nanswer.", 9),
            ["The radio", "did not", "answer."],
            "one space separates the words, and none stands at an end"
        );
        assert_eq!(wrap("", 9), [""; 0], "no words need no line");
    }

    #[test]
    fn a_long_word_goes_on_in_the_next_line() {
        assert_eq!(
            wrap("open /dev/cu.usbmodem101 first", 10),
            ["open", "/dev/cu.us", "bmodem101", "first"],
            "the word begins a line, and its last part ends one"
        );
        assert_eq!(wrap("abc", 0), ["a", "b", "c"], "each line has a letter");
    }

    #[test]
    fn a_line_that_is_typed_keeps_its_spaces() {
        assert_eq!(
            fill("two  words ", 5),
            ["two  ", "words", " "],
            "the last space is the last thing that was typed"
        );
        assert_eq!(fill("", 5), [""], "nothing is typed yet");
    }

    #[test]
    fn a_wide_letter_takes_two_columns() {
        assert_eq!(wrap("東京都 A", 5), ["東京", "都 A"]);
        assert_eq!(wrap("東京 都", 6), ["東京", "都"]);
    }
}
