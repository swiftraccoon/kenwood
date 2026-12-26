//! Physical lines of a message.

use crate::Timestamp;

/// Characters of a line in the layouts that limit it.
pub(crate) const WIDTH: usize = 80;

/// Shape of the lines that a message is printed in.
///
/// Every layout starts a new line at LF and prints the other control characters
/// as visible escapes such as `\r` and `\u{1b}`. Text from a radio, a file or
/// the network can therefore not control the terminal.
///
/// ```
/// use cli_console::Layout;
/// let message = "Station: W1AW \u{e9}\u{1b}[2J";
/// assert_eq!(
///     Layout::Wrapped.render(message, None),
///     ["Station: W1AW \u{e9}\\u{1b}[2J"]
/// );
/// assert_eq!(
///     Layout::Ascii.render(message, None),
///     [r"Station: W1AW \u{e9}\u{1b}[2J"]
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Layout {
    /// Lines of any width, for output that another program may read.
    ///
    /// Tabs are printed as they are.
    #[default]
    Unwrapped,
    /// Unicode text that is wrapped between words at 80 characters.
    ///
    /// Lines break at spaces only. A longer word, such as a path, stays whole
    /// on a line of its own, so that it can be copied. The lines that follow a
    /// break repeat the indentation of the first one, up to half of the width.
    /// Spaces at a break are dropped and all others are kept.
    Wrapped,
    /// Printable ASCII in lines of at most 80 bytes, for screen readers and
    /// line-oriented terminals.
    ///
    /// Characters outside of ASCII are escaped as well. A longer line breaks
    /// between words, where the spaces are dropped, and goes on in a line that
    /// starts with `Continued: `. A word is divided only if it is longer than
    /// such a line, and never within an escape.
    Ascii,
}

impl Layout {
    /// Divide a message into physical lines without line ends.
    ///
    /// The time and a space precede every line, and the limits of the layout
    /// include them. An empty message is one empty line.
    ///
    /// ```
    /// use cli_console::Layout;
    /// let help = format!("  watch  {}", "Print every change. ".repeat(5));
    /// for line in Layout::Wrapped.render(&help, None) {
    ///     assert!(line.starts_with("  ") && line.len() <= 80);
    /// }
    /// ```
    #[must_use]
    pub fn render(self, message: &str, timestamp: Option<Timestamp>) -> Vec<String> {
        let prefix = timestamp.map_or_else(String::new, |time| format!("{time} "));
        let mut lines = Vec::new();
        for line in message.split('\n') {
            match self {
                Self::Unwrapped => lines.push(prefix.clone() + &escape(line, Some('\t'))),
                Self::Wrapped => {
                    let width = WIDTH.saturating_sub(prefix.len());
                    lines.extend(
                        wrap(&escape(line, None), width)
                            .into_iter()
                            .map(|line| format!("{prefix}{line}")),
                    );
                }
                Self::Ascii => fill_ascii(line, &prefix, &mut lines),
            }
        }
        lines
    }
}

/// Replace every control character but `kept` with a visible escape.
fn escape(line: &str, kept: Option<char>) -> String {
    let mut escaped = String::with_capacity(line.len());
    for character in line.chars() {
        if character.is_control() && Some(character) != kept {
            escaped.extend(character.escape_default());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

/// Wrap a line between its words; see [`Layout::Wrapped`].
fn wrap(line: &str, width: usize) -> Vec<String> {
    if line.chars().count() <= width {
        return vec![line.to_owned()];
    }
    let text = line.trim_start_matches(' ');
    let indentation = " ".repeat((line.len() - text.len()).min(width / 2));
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut length = 0;
    let mut spaces = 0;
    // Two adjacent spaces enclose an empty word.
    for word in text.split(' ') {
        if word.is_empty() {
            spaces += 1;
            continue;
        }
        let word_length = word.chars().count();
        if !current.is_empty() && length + spaces + word_length > width {
            lines.push(std::mem::take(&mut current));
        }
        if current.is_empty() {
            current.push_str(&indentation);
            length = indentation.len();
        } else {
            current.extend(std::iter::repeat_n(' ', spaces));
            length += spaces;
        }
        current.push_str(word);
        length += word_length;
        spaces = 1;
    }
    lines.push(current);
    lines
}

/// Append the lines of [`Layout::Ascii`], each with the prefix.
fn fill_ascii(line: &str, prefix: &str, lines: &mut Vec<String>) {
    let continued = format!("{prefix}Continued: ");
    let mut current = prefix.to_owned();
    let mut spaces = 0;
    for (index, word) in line.split(' ').enumerate() {
        spaces += usize::from(index > 0);
        // Two adjacent spaces enclose an empty word.
        if word.is_empty() {
            continue;
        }
        let characters: Vec<String> = word.chars().map(printable).collect();
        let length: usize = characters.iter().map(String::len).sum();
        if current.len() == prefix.len() {
            // These spaces are the indentation.
            spaces = spaces.min((WIDTH - prefix.len()) / 2);
        } else if current.len() + spaces + length > WIDTH {
            lines.push(std::mem::replace(&mut current, continued.clone()));
            spaces = 0;
        }
        current.extend(std::iter::repeat_n(' ', spaces));
        for character in characters {
            if current.len() + character.len() > WIDTH {
                lines.push(std::mem::replace(&mut current, continued.clone()));
            }
            current.push_str(&character);
        }
        spaces = 0;
    }
    if current.len() + spaces <= WIDTH {
        current.extend(std::iter::repeat_n(' ', spaces));
    }
    lines.push(current);
}

/// A character of printable ASCII, or the escape that stands for another one.
fn printable(character: char) -> String {
    if matches!(character, ' '..='~') {
        character.to_string()
    } else {
        character.escape_default().to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use proptest::prelude::*;

    use super::*;
    use crate::UtcOffset;

    fn time(seconds: u64) -> Timestamp {
        let time = UNIX_EPOCH + Duration::from_secs(seconds);
        Timestamp::new(time, UtcOffset::UTC)
    }

    #[test]
    fn unwrapped_lines_keep_width_tabs_and_unicode() {
        let long = "word ".repeat(40);
        assert_eq!(
            Layout::Unwrapped.render(&long, None),
            [long.as_str()],
            "a long line stays one line"
        );
        assert_eq!(
            Layout::Unwrapped.render("name\tvalue \u{3a9}\r\u{1b}[2J\nnext", Some(time(0))),
            [
                "[00:00:00] name\tvalue \u{3a9}\\r\\u{1b}[2J",
                "[00:00:00] next"
            ],
            "only the tab and the line end keep their effect"
        );
    }

    #[test]
    fn a_message_without_a_clock_is_plain() {
        for layout in [Layout::Unwrapped, Layout::Wrapped, Layout::Ascii] {
            assert_eq!(layout.render("hello 7", None), ["hello 7"], "{layout:?}");
            assert_eq!(layout.render("", None), [""], "{layout:?}");
            assert_eq!(layout.render("a\n\nb", None), ["a", "", "b"], "{layout:?}");
        }
    }

    #[test]
    fn every_line_of_a_message_shows_the_time() {
        for layout in [Layout::Unwrapped, Layout::Wrapped, Layout::Ascii] {
            assert_eq!(
                layout.render("First step.\nSecond step.", Some(time(3_723))),
                ["[01:02:03] First step.", "[01:02:03] Second step."],
                "{layout:?}"
            );
        }
    }

    #[test]
    fn dynamic_controls_are_escaped_before_timestamping_and_wrapping() {
        let rendered = Layout::Wrapped.render("radio\r\u{1b}[2J\0\tΩ\u{85}\nnext", Some(time(0)));
        assert_eq!(
            rendered,
            [
                "[00:00:00] radio\\r\\u{1b}[2J\\u{0}\\tΩ\\u{85}",
                "[00:00:00] next"
            ],
            "only the line end keeps its effect"
        );
        let long = Layout::Wrapped.render(&format!("{}\r end", "word ".repeat(30)), Some(time(0)));
        assert!(long.len() > 1, "the line is long enough to wrap: {long:?}");
        assert!(
            long.iter().all(|line| line.starts_with("[00:00:00] ")),
            "{long:?}"
        );
        assert!(long.concat().contains("\\r"), "{long:?}");
        assert!(!long.concat().contains('\r'), "{long:?}");
    }

    #[test]
    fn long_prose_wraps_within_eighty_columns_including_timestamps() {
        let body = "Readable radio setup instructions. ".repeat(10);
        let rendered = Layout::Wrapped.render(&body, Some(time(0)));
        assert!(
            rendered.iter().all(|line| line.chars().count() <= WIDTH),
            "{rendered:?}"
        );
        let words: Vec<_> = rendered
            .iter()
            .filter_map(|line| line.strip_prefix("[00:00:00] "))
            .flat_map(str::split_whitespace)
            .collect();
        let original: Vec<_> = body.split_whitespace().collect();
        assert_eq!(words, original, "every word is printed once");
    }

    #[test]
    fn wrapping_preserves_unicode_and_does_not_split_long_paths() {
        assert_eq!(
            wrap("éé éé éé", 5),
            ["éé éé", "éé"],
            "the width counts characters and not bytes"
        );
        let path = format!("/{}", "endpoint".repeat(12));
        assert_eq!(wrap(&path, WIDTH), [path.as_str()], "one long word");
        assert_eq!(
            wrap(&format!("Saved to {path} now."), WIDTH),
            ["Saved to", path.as_str(), "now."],
            "a long word has a line of its own"
        );
    }

    #[test]
    fn wrapped_lines_keep_their_indentation_and_columns() {
        assert_eq!(
            wrap("  mode [a|b]    Read or set the mode", 24),
            ["  mode [a|b]    Read or", "  set the mode"],
            "columns within a line stay, too"
        );
        assert_eq!(
            wrap("    endpoint endpoint", 10),
            ["    endpoint", "    endpoint"],
            "a word that does not fit beside the indentation stays whole"
        );
        assert_eq!(
            wrap(&format!("{}end of it", " ".repeat(90)), 10),
            ["     end", "     of it"],
            "an indentation is limited to half of the width"
        );
    }

    #[test]
    fn spaces_around_a_break_are_dropped() {
        for (text, width, lines) in [
            ("one   two   ", 8, &["one", "two"][..]),
            ("one   two   ", 9, &["one   two"]),
            ("                    ", 10, &[""]),
        ] {
            assert_eq!(wrap(text, width), lines, "{text:?} in {width} columns");
        }
    }

    #[test]
    fn only_a_space_is_a_place_to_break() {
        let joined = "145.190\u{a0}MHz\u{3000}FM";
        assert_eq!(wrap(joined, 8), [joined], "other white space joins words");
    }

    #[test]
    fn controls_unicode_and_long_text_remain_visible_bounded_lines() {
        let text = format!("Error: {}\r\u{1b}é", "x".repeat(200));
        let lines = Layout::Ascii.render(&text, Some(time(45_296)));
        assert!(lines.len() > 1, "the text is longer than a line");
        for line in &lines {
            assert!(line.starts_with("[12:34:56] "), "{line:?}");
        }
        for line in lines.iter().skip(1) {
            assert!(line.starts_with("[12:34:56] Continued: "), "{line:?}");
        }
        let joined = lines.concat();
        assert!(joined.contains(r"\r"), "{joined}");
        assert!(joined.contains(r"\u{1b}"), "{joined}");
        assert!(joined.contains(r"\u{e9}"), "{joined}");
    }

    #[test]
    fn an_escape_is_not_divided_between_ascii_lines() {
        let lines = Layout::Ascii.render(&format!("{}\u{1b}", "x".repeat(77)), None);
        assert_eq!(
            lines,
            ["x".repeat(77), r"Continued: \u{1b}".to_owned()],
            "three bytes are left, and the escape needs six"
        );
        let lines = Layout::Ascii.render(&"x".repeat(81), None);
        assert_eq!(
            lines,
            ["x".repeat(80), "Continued: x".to_owned()],
            "a line without escapes is filled"
        );
    }

    #[test]
    fn an_ascii_line_breaks_between_words() {
        let path = "p".repeat(60);
        assert_eq!(
            Layout::Ascii.render(&format!("Log file of this session:  {path}  (new)"), None),
            [
                "Log file of this session:".to_owned(),
                format!("Continued: {path}  (new)"),
            ],
            "only the spaces at a break are dropped"
        );
        assert_eq!(
            Layout::Ascii.render(&format!("  {path}  {}  ", "q".repeat(14)), None),
            [format!("  {path}  {}  ", "q".repeat(14))],
            "80 bytes fit in one line with all of their spaces"
        );
        assert_eq!(
            Layout::Ascii.render(&format!("{path} {} next", "q".repeat(19)), None),
            [
                format!("{path} {}", "q".repeat(19)),
                "Continued: next".to_owned(),
            ],
            "a word may end with the line"
        );
        assert_eq!(
            Layout::Ascii.render(&format!("{}{}", " ".repeat(90), "x".repeat(50)), None),
            [
                format!("{}{}", " ".repeat(40), "x".repeat(40)),
                format!("Continued: {}", "x".repeat(10)),
            ],
            "an indentation is limited to half of the width"
        );
    }

    /// Characters that the layouts treat differently, beside arbitrary ones.
    fn message() -> impl Strategy<Value = String> {
        let character = prop_oneof![
            4 => Just(' '),
            8 => proptest::char::range('!', '~'),
            1 => Just('\n'),
            1 => proptest::char::range('\0', '\u{ff}'),
            1 => any::<char>(),
        ];
        proptest::collection::vec(character, 0..400)
            .prop_map(|characters| characters.into_iter().collect())
    }

    proptest! {
        #[test]
        fn ascii_lines_are_printable_and_at_most_80_bytes(
            text in message(),
            seconds in proptest::option::of(0_u64..200_000),
        ) {
            for line in Layout::Ascii.render(&text, seconds.map(time)) {
                prop_assert!(line.len() <= WIDTH, "{line:?}");
                prop_assert!(line.bytes().all(|byte| matches!(byte, b' '..=b'~')), "{line:?}");
            }
        }

        #[test]
        fn ascii_lines_divide_no_word_that_fits_in_a_line(
            text in "[ a-z]{0,300}",
        ) {
            let lines = Layout::Ascii.render(&text, None);
            let printed: Vec<_> = lines
                .iter()
                .enumerate()
                .map(|(index, line)| if index == 0 {
                    line.as_str()
                } else {
                    line.strip_prefix("Continued: ").unwrap_or("no continued line")
                })
                .collect();
            let letters = |text: &str| text.replace(' ', "");
            prop_assert_eq!(letters(&printed.concat()), letters(&text));
            if text.split(' ').all(|word| word.len() <= WIDTH - "Continued: ".len()) {
                let words: Vec<_> = printed.iter().flat_map(|line| line.split_whitespace()).collect();
                prop_assert_eq!(words, text.split_whitespace().collect::<Vec<_>>());
            }
        }

        #[test]
        fn no_layout_prints_a_control_character(text in message()) {
            for layout in [Layout::Unwrapped, Layout::Wrapped, Layout::Ascii] {
                for line in layout.render(&text, None) {
                    let line = if layout == Layout::Unwrapped {
                        line.replace('\t', "")
                    } else {
                        line
                    };
                    prop_assert!(!line.chars().any(char::is_control), "{layout:?} {line:?}");
                }
            }
        }

        #[test]
        fn wrapping_keeps_every_word_and_exceeds_the_width_for_one_word_only(
            text in "[ a-z\u{e9}]{0,300}",
            width in 2_usize..90,
        ) {
            let lines = wrap(&text, width);
            let words = |text: &str| -> Vec<String> {
                text.split(' ').filter(|word| !word.is_empty()).map(str::to_owned).collect()
            };
            let printed: Vec<_> = lines.iter().flat_map(|line| words(line)).collect();
            prop_assert_eq!(printed, words(&text), "every word is printed once");
            for line in &lines {
                prop_assert!(
                    line.chars().count() <= width || words(line).len() == 1,
                    "{line:?} is wider than {width}"
                );
            }
        }
    }
}
