//! Settings that hold text: callsigns, names, addresses and messages.

use std::fmt;

use crate::memory::encode_text;
use crate::types::{AprsCallsign, RESERVED_MODULES};

/// The text a setting accepts.
///
/// Its `Display` describes the text, such as `at most 16 characters`.
///
/// The length counts in the bytes that the radio stores. A character takes one,
/// and those after `ÿ` (U+00FF), such as `ę`, take two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Text {
    form: Form,
    shortest: usize,
    longest: usize,
    about: &'static str,
}

/// What a nonempty text has to look like.
///
/// The characters of a free text are those of the list that the radio has for
/// typing it. The first five forms keep the text exactly as typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    /// Printable ASCII and the letters and signs up to `ſ` (U+017F).
    Name,
    /// Printable ASCII and the letters and signs up to `ÿ` (U+00FF).
    Latin,
    /// Printable ASCII.
    Ascii,
    /// Printable ASCII without `{`, `|` and `~`, which an APRS message cannot
    /// hold.
    Message,
    /// Printable ASCII without a comma: the command `DC` separates the callsign
    /// and its memo with commas.
    Memo,
    /// Capital letters, digits, spaces, `-`, `/` and `@`.
    RepeaterId,
    /// Digits only.
    Digits,
    /// Capital letters and digits.
    Letters,
    /// One APRS callsign, with an SSID or without.
    Callsign,
    /// An APRS callsign, or the start of one followed by `*`.
    Recipient,
    /// Up to this many comma-separated packet path names.
    Path(usize),
    /// Up to six comma-separated codes of at most this many characters.
    Codes(usize),
    /// The same, with `*` for other characters.
    Patterns(usize),
    /// A D-STAR callsign: capital letters, digits, spaces and `/`.
    DstarCallsign,
    /// An own callsign for DV Gateway modes.
    GatewayOwnCallsign,
    /// Eight characters whose last names the gateway.
    GatewayCallsign,
    /// A host name or address.
    Server,
    /// A web address, or printable ASCII with a sign that is no
    /// [`is_address_byte`].
    Url,
}

/// The most codes a message or bulletin group list holds.
const MOST_CODES: usize = 6;

/// The most names that the menu of the radio takes in a packet path or a list
/// of aliases.
const MOST_NAMES: usize = 8;

impl Text {
    /// Texts of `shortest` to `longest` bytes in `form`; `about` describes
    /// them.
    pub(super) const fn new(
        form: Form,
        shortest: usize,
        longest: usize,
        about: &'static str,
    ) -> Self {
        Self {
            form,
            shortest,
            longest,
            about,
        }
    }

    /// The fewest bytes accepted: 0 when the setting may be empty.
    #[must_use]
    pub const fn shortest(self) -> usize {
        self.shortest
    }

    /// The most bytes accepted.
    #[must_use]
    pub const fn longest(self) -> usize {
        self.longest
    }

    /// The text to store for what was typed, `None` when it breaks the rule.
    ///
    /// Callsigns, paths and codes are stored in capitals and without needless
    /// spaces; names and messages are stored as typed.
    pub(super) fn normalize(self, typed: &str) -> Option<String> {
        let text = match self.form {
            Form::Name | Form::Latin | Form::Ascii | Form::Message | Form::Memo => typed.to_owned(),
            Form::Digits | Form::Server | Form::Url => typed.trim().to_owned(),
            Form::Path(_) | Form::Codes(_) | Form::Patterns(_) => typed
                .split_whitespace()
                .collect::<String>()
                .to_ascii_uppercase(),
            Form::RepeaterId
            | Form::Letters
            | Form::Callsign
            | Form::Recipient
            | Form::DstarCallsign
            | Form::GatewayOwnCallsign
            | Form::GatewayCallsign => typed.trim().to_ascii_uppercase(),
        };
        let accepted =
            self.is_length(self.shortest, &text) && (text.is_empty() || self.form.accepts(&text));
        accepted.then_some(text)
    }

    /// Whether the menu of the radio can have stored `text`.
    ///
    /// The menu keeps what was typed there. So it also stores texts that
    /// [`Self::normalize`] tidies up, such as a callsign with a space after it, and
    /// some that it refuses.
    pub(super) fn holds(self, text: &str) -> bool {
        let shortest = match self.form {
            // The radio obeys no code of fewer digits.
            Form::Digits => 0,
            _ => self.shortest,
        };
        self.is_length(shortest, text) && (text.is_empty() || self.form.holds(text))
    }

    /// Whether `text` can be stored in `shortest` to [`Self::longest`] bytes.
    fn is_length(self, shortest: usize, text: &str) -> bool {
        encode_text(text).is_some_and(|stored| (shortest..=self.longest).contains(&stored.len()))
    }
}

impl Form {
    /// Whether the menu of the radio can have stored nonempty `text` in this form.
    fn holds(self, text: &str) -> bool {
        match self {
            Self::Memo => Self::Latin.accepts(text),
            Self::Recipient => {
                self.accepts(text)
                    || text
                        .strip_suffix('*')
                        .is_some_and(|start| start.bytes().all(is_code_byte))
            }
            Self::Path(_) => {
                text.split(',').count() <= MOST_NAMES
                    && Self::Path(MOST_NAMES).accepts(text.strip_suffix(',').unwrap_or(text))
            }
            Self::Codes(_) | Self::Patterns(_) => {
                text.split(',').count() <= MOST_CODES
                    && self.accepts(text.strip_prefix(',').unwrap_or(text))
            }
            Self::GatewayOwnCallsign => self.accepts(text.trim_end_matches(' ')),
            Self::Url => Self::Ascii.accepts(text),
            _ => self.accepts(text),
        }
    }

    /// Whether nonempty `text` has this form.
    fn accepts(self, text: &str) -> bool {
        match self {
            Self::Name => text.chars().all(|sign| is_latin(sign) || is_extended(sign)),
            Self::Latin => text.chars().all(is_latin),
            Self::Ascii => text.chars().all(is_ascii),
            Self::Message => text
                .chars()
                .all(|sign| is_ascii(sign) && !matches!(sign, '{' | '|' | '~')),
            Self::Memo => text.chars().all(|sign| is_ascii(sign) && sign != ','),
            Self::RepeaterId => text
                .bytes()
                .all(|byte| is_letter_or_digit(byte) || matches!(byte, b' ' | b'-' | b'/' | b'@')),
            Self::Digits => text.bytes().all(|byte| byte.is_ascii_digit()),
            Self::Letters => text.bytes().all(is_letter_or_digit),
            Self::Callsign => is_callsign(text),
            Self::Recipient => text.strip_suffix('*').map_or_else(
                || is_callsign(text),
                |start| start.is_empty() || is_callsign(start.strip_suffix('-').unwrap_or(start)),
            ),
            Self::Path(most) => is_list(text, most, is_callsign),
            Self::Codes(longest) => is_list(text, MOST_CODES, |code| {
                (1..=longest).contains(&code.len()) && code.bytes().all(is_code_byte)
            }),
            Self::Patterns(longest) => is_list(text, MOST_CODES, |code| {
                (1..=longest).contains(&code.len())
                    && code.bytes().all(|byte| is_code_byte(byte) || byte == b'*')
            }),
            Self::DstarCallsign => text
                .bytes()
                .all(|byte| is_letter_or_digit(byte) || matches!(byte, b' ' | b'/')),
            Self::GatewayOwnCallsign => is_gateway_own_callsign(text),
            Self::GatewayCallsign => is_gateway_callsign(text),
            Self::Server => is_plain_word(text),
            Self::Url if text.bytes().all(is_address_byte) => ["http://", "https://"]
                .into_iter()
                .filter_map(|scheme| text.strip_prefix(scheme))
                .any(|rest| !rest.is_empty()),
            Self::Url => Self::Ascii.accepts(text),
        }
    }
}

/// Printable ASCII.
const fn is_ascii(sign: char) -> bool {
    matches!(sign, ' '..='~')
}

/// Printable ASCII, and what follows up to U+00FF without the no-break space
/// and the soft hyphen.
const fn is_latin(sign: char) -> bool {
    is_ascii(sign) || matches!(sign, '\u{A1}'..='\u{AC}' | '\u{AE}'..='\u{FF}')
}

/// The letters from U+0101 to U+017F, each stored in two bytes. The second byte
/// of U+0100 would be a NUL, which ends a text.
const fn is_extended(sign: char) -> bool {
    matches!(sign, '\u{101}'..='\u{17F}')
}

const fn is_letter_or_digit(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte.is_ascii_digit()
}

fn is_callsign(text: &str) -> bool {
    AprsCallsign::new(text).is_ok()
}

fn is_list(text: &str, most: usize, item: impl Fn(&str) -> bool) -> bool {
    text.split(',').count() <= most && text.split(',').all(item)
}

/// The characters of a group code.
const fn is_code_byte(byte: u8) -> bool {
    is_letter_or_digit(byte) || byte == b'-'
}

/// Whether DV Gateway takes `text`, which has no space at its end, as an own
/// callsign: one to six letters and digits, then nothing or a
/// [module](is_module) in the eighth place.
///
/// After six, a letter or digit can stand in the seventh place, too, and then
/// any of them in the eighth.
fn is_gateway_own_callsign(text: &str) -> bool {
    let (callsign, rest) = text.split_at_checked(6).unwrap_or((text, ""));
    let base = callsign.trim_end_matches(' ');
    let is_complete = match rest.as_bytes() {
        [] => true,
        [b' ', module] => is_module(*module),
        [_] | [_, _] => base.len() == callsign.len() && rest.bytes().all(is_letter_or_digit),
        _ => false,
    };
    is_complete && !base.is_empty() && base.bytes().all(is_letter_or_digit)
}

/// Whether `text` names a gateway: a callsign filled up to seven characters
/// with spaces, then a [module](is_module).
fn is_gateway_callsign(text: &str) -> bool {
    let Some((callsign, module)) = text.split_at_checked(7) else {
        return false;
    };
    let base = callsign.trim_end_matches(' ');
    matches!(module.as_bytes(), [module] if is_module(*module))
        && !base.is_empty()
        && base.bytes().all(is_letter_or_digit)
}

/// A letter that is not reserved.
fn is_module(byte: u8) -> bool {
    byte.is_ascii_uppercase() && !RESERVED_MODULES.contains(&byte)
}

/// Whether a shell takes `text` for one word, or none, and passes it on as it
/// is, and the program that gets it does not take it for an option. Spaces at
/// its end change nothing.
pub(super) fn is_plain_word(text: &str) -> bool {
    let word = text.trim_end_matches(' ');
    !word.starts_with(['-', '~']) && word.bytes().all(is_address_byte)
}

/// The characters of an address that a shell leaves as they are inside a word.
/// A `?` stays, too, unless the word fits the path of a file.
const fn is_address_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'-' | b'.' | b'_' | b'~' | b':' | b'/' | b'?' | b'=' | b'%' | b'+' | b'@' | b','
        )
}

impl fmt::Display for Text {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.about)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn rule(form: Form, shortest: usize, longest: usize) -> Text {
        Text::new(form, shortest, longest, "")
    }

    #[track_caller]
    fn check(rule: Text, accepted: &[(&str, &str)], refused: &[&str]) {
        for (typed, stored) in accepted {
            assert_eq!(rule.normalize(typed).as_deref(), Some(*stored), "{typed:?}");
            assert_eq!(
                rule.normalize(stored).as_deref(),
                Some(*stored),
                "{stored:?}"
            );
            assert!(rule.holds(stored), "{stored:?} can be stored");
        }
        for typed in refused {
            assert_eq!(rule.normalize(typed), None, "{typed:?}");
        }
    }

    #[test]
    fn free_text_is_kept_as_typed() {
        check(
            rule(Form::Ascii, 0, 16),
            &[("  Hello, 73! ", "  Hello, 73! "), ("", "")],
            &["seventeen letters", "caf\u{e9}", "a\nb", "a\0"],
        );
        check(rule(Form::Ascii, 1, 19), &[("TM-D750", "TM-D750")], &[""]);
        check(
            rule(Form::Message, 0, 32),
            &[("At 5 & [home], ok?", "At 5 & [home], ok?")],
            &["a{b", "a|b", "a~b", "caf\u{e9}"],
        );
        check(
            rule(Form::Memo, 0, 4),
            &[("D750", "D750")],
            &["a,b", "12345", "\u{e9}"],
        );
    }

    #[test]
    fn a_letter_after_u_00ff_counts_twice() {
        let z_caron = "\u{17e}".repeat(8);
        check(
            rule(Form::Name, 0, 16),
            &[
                ("Z\u{fc}rich \u{119}", "Z\u{fc}rich \u{119}"),
                (&z_caron, &z_caron),
                (&"\u{ff}".repeat(16), &"\u{ff}".repeat(16)),
                ("\u{101}\u{17f}", "\u{101}\u{17f}"),
            ],
            &[
                &(z_caron.clone() + "a"),
                &"\u{ff}".repeat(17),
                "\u{100}",
                "\u{180}",
                "\u{a0}",
                "\u{ad}",
                "e\u{301}",
                "\u{20ac}",
            ],
        );
        check(
            rule(Form::Latin, 0, 4),
            &[("\u{a1}\u{e9}\u{ff},", "\u{a1}\u{e9}\u{ff},")],
            &["\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}", "\u{119}", "\u{a0}"],
        );
    }

    #[test]
    fn identifications_and_codes_take_few_characters() {
        check(
            rule(Form::RepeaterId, 0, 12),
            &[("n0call/r 1-@", "N0CALL/R 1-@"), (" N0CALL ", "N0CALL")],
            &["N0CALL,R", "N0CALL.R", "THIRTEENCHARS", "\u{c9}"],
        );
        check(
            rule(Form::Digits, 3, 3),
            &[(" 012 ", "012")],
            &["12", "1234", "12a"],
        );
        check(
            rule(Form::Letters, 0, 5),
            &[("kwd", "KWD")],
            &["K-1", "K,1", "KENWOOD"],
        );
    }

    #[test]
    fn callsigns_are_stored_in_capitals() {
        check(
            rule(Form::Callsign, 1, 9),
            &[("n0call-9", "N0CALL-9"), (" NOCALL ", "NOCALL")],
            &["", "N0CALL-16", "N0CALL-0", "N0CALLS", "N0 CALL"],
        );
        check(
            rule(Form::Callsign, 0, 6),
            &[("test-1", "TEST-1"), ("ABCDEF", "ABCDEF"), ("", "")],
            &["TESTS-1", "TEST,1"],
        );
        check(
            rule(Form::Recipient, 1, 9),
            &[
                ("*", "*"),
                ("n0*", "N0*"),
                ("N0CALL-*", "N0CALL-*"),
                ("N0CALL-1*", "N0CALL-1*"),
            ],
            &["", "*A", "N0*1", "N0CALL-15*", "-*"],
        );
        check(
            rule(Form::DstarCallsign, 0, 8),
            &[("n0call a", "N0CALL A"), ("N0CALL/P", "N0CALL/P"), ("", "")],
            &["N0CALL-9", "N0CALL PP"],
        );
        check(
            rule(Form::GatewayOwnCallsign, 0, 8),
            &[
                ("n0call a", "N0CALL A"),
                ("N0CALL", "N0CALL"),
                ("K1A", "K1A"),
                ("K1A    C", "K1A    C"),
                ("N0CALLZ", "N0CALLZ"),
                ("N0CALLZ9", "N0CALLZ9"),
                ("N0CALLZG", "N0CALLZG"),
                ("", ""),
            ],
            &[
                "N0CALL G",
                "N0CALL I",
                "N0CALL S",
                "N0CALL 1",
                "N0CALL\tA",
                "N0 CALL",
                "N0CALL/",
                "N0CALL/P",
                "N0CALLZ/",
                "K1A   Z",
                "K1A   ZA",
                "K1A\u{a0}  A",
                "N0CALLABC",
                "\u{c9}",
            ],
        );
        check(
            rule(Form::GatewayCallsign, 0, 8),
            &[("n0call a", "N0CALL A"), ("K1A    B", "K1A    B"), ("", "")],
            &[
                "N0CALL",
                "N0CALL G",
                "N0CALL I",
                "N0CALL S",
                "N0CALL 1",
                "N0CALL\tA",
                "K1 A   B",
                "K1A\u{a0}  B",
            ],
        );
    }

    #[test]
    fn lists_are_separated_by_commas() {
        check(
            rule(Form::Path(8), 0, 79),
            &[
                ("n0call, n0call-1, wide1-1", "N0CALL,N0CALL-1,WIDE1-1"),
                ("WIDE1-1,WIDE2-1", "WIDE1-1,WIDE2-1"),
                ("A,B,C,D,E,F,G,H", "A,B,C,D,E,F,G,H"),
                ("", ""),
            ],
            &["A,B,C,D,E,F,G,H,I", "WIDE1-1,", "WIDE11-1-1", "WIDE1;WIDE2"],
        );
        check(
            rule(Form::Codes(5), 0, 35),
            &[("arrl, kwd-1", "ARRL,KWD-1")],
            &["KENWOOD", "A,B,C,D,E,F,G", "AR*", ","],
        );
        check(
            rule(Form::Patterns(9), 0, 59),
            &[
                ("all,qst,cq,kwd", "ALL,QST,CQ,KWD"),
                ("*", "*"),
                ("AR*,a*b", "AR*,A*B"),
                ("EIGHT-LE*", "EIGHT-LE*"),
            ],
            &["TENLETTERS", "NINELETTE*", ",ALL", "A,B,C,D,E,F,G"],
        );
    }

    /// The radio has a list of characters for each text, and its menu checks what
    /// was typed. These are the texts for which that differs from
    /// [`Text::normalize`], and the next ones that it does not take.
    #[test]
    fn a_text_that_the_menu_of_the_radio_stores_is_held() {
        let of_the_radio: [(Text, &[&str], &[&str]); 14] = [
            (
                rule(Form::RepeaterId, 0, 12),
                &[" N0CALL ", "    "],
                &["n0call"],
            ),
            (rule(Form::Digits, 3, 3), &["", "0", "01"], &["0123", "1 "]),
            (
                rule(Form::Memo, 0, 4),
                &["a,\u{e9}", ",,,,"],
                &["\u{119}", "a\u{ad}"],
            ),
            (
                rule(Form::Recipient, 0, 9),
                &["", "N0CALLS*", "-*", "N0CALL-0*"],
                &["N0CALLS", "N0*1", "**", "N0 *"],
            ),
            (
                rule(Form::Path(4), 0, 39),
                &["A,B,C,D,E,F,G,H", "A,B,C,D,E,F,G,", "WIDE1-1,"],
                &["A,B,C,D,E,F,G,H,", "A,B,C,D,E,F,G,H,I", ",A", "A,,B", ","],
            ),
            (
                rule(Form::Codes(5), 0, 35),
                &[",A", ",A,B,C,D,E"],
                &[",A,B,C,D,E,F", "A,", "A,,B", "*", ","],
            ),
            (
                rule(Form::Patterns(9), 0, 59),
                &[",ALL", ",A*,*B,**"],
                &["ALL,", "NINELETTE*", ",A,B,C,D,E,F"],
            ),
            (
                rule(Form::DstarCallsign, 0, 8),
                &[" N0CALL ", "        "],
                &["n0call"],
            ),
            (
                rule(Form::GatewayOwnCallsign, 0, 8),
                &["N0CALL  ", "K1A "],
                &["  ", " N0CALL", "N0CALL G", "N0 CALL "],
            ),
            (
                rule(Form::GatewayCallsign, 0, 8),
                &[""],
                &["N0CALL  ", "N0CALL"],
            ),
            (
                rule(Form::Server, 0, 50),
                &["time.nist.gov ", "  "],
                &["time server", "a;b", "a.b $(c)"],
            ),
            (
                rule(Form::Url, 0, 96),
                &[
                    "example.com/hosts.txt",
                    "http://",
                    "http://a/b;c ",
                    "a -O b",
                ],
                &["http://a/\u{e9}", "http://a\nb"],
            ),
            (rule(Form::Callsign, 1, 9), &[], &["", "N0CALL ", "N0CALLS"]),
            (rule(Form::Name, 0, 8), &[" \u{fc} "], &["a\u{fffd}b"]),
        ];
        for (rule, held, not_held) in of_the_radio {
            for text in held {
                assert!(rule.holds(text), "{rule:?} holds {text:?}");
            }
            for text in not_held {
                assert!(!rule.holds(text), "{rule:?} does not hold {text:?}");
            }
        }
    }

    /// Texts with a sign that means something else to a shell.
    const SHELL_TEXTS: [&str; 11] = [
        "time server",
        "a;b",
        "a|b",
        "$(a)",
        "`a`",
        "a&b",
        "'a'",
        "\"a\"",
        "a>b",
        "a\\b",
        "a*",
    ];

    /// Texts with a sign that means something else at their beginning.
    const LEADING: [&str; 2] = ["-Ka", "~a"];

    #[test]
    fn a_plain_word_means_nothing_else_to_a_shell() {
        let no_ascii = ["a\u{e9}", "a\u{fffd}", "a\nb"];
        let others = SHELL_TEXTS.into_iter().chain(LEADING).chain(no_ascii);
        for text in others.chain([" a"]) {
            assert!(!is_plain_word(text), "{text:?}");
        }
        for text in ["", "  ", "a ", "https://a.b/c?d=e%20f,g+h@i", "a_b-c~d"] {
            assert!(is_plain_word(text), "{text:?}");
        }
    }

    #[test]
    fn a_server_is_a_plain_word() {
        let servers = ["time.nist.gov", "192.0.2.1:8080"].map(|text| (text, text));
        let refused = [&SHELL_TEXTS[..], &LEADING].concat();
        check(rule(Form::Server, 0, 64), &servers, &refused);
    }

    /// An address without its scheme is a mistake. A text with other signs than
    /// an address has can only be meant for a shell.
    #[test]
    fn a_web_address_begins_with_its_scheme() {
        let shell_texts = SHELL_TEXTS.map(|text| (text, text));
        check(rule(Form::Url, 1, 96), &shell_texts, &LEADING);
        check(
            rule(Form::Url, 1, 96),
            &[
                (
                    " https://example.com/hosts.txt?v=1 ",
                    "https://example.com/hosts.txt?v=1",
                ),
                (" 'http://a/b?c&d' ", "'http://a/b?c&d'"),
            ],
            &[
                "",
                "example.com",
                "ftp://example.com",
                "https://",
                "http://a/\u{e9}",
                "'http://a\n'",
            ],
        );
    }
}
