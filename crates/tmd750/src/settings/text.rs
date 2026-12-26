//! Settings that hold text: callsigns, names, addresses and messages.

use std::fmt;

use crate::memory::is_gateway_callsign_text;
use crate::types::AprsCallsign;

/// The text a setting accepts.
///
/// Its `Display` describes the text, such as `at most 16 characters`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Text {
    form: Form,
    shortest: usize,
    longest: usize,
    about: &'static str,
}

/// What a nonempty text has to look like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    /// Printable ASCII, kept exactly as typed.
    Printable,
    /// Printable ASCII without a comma, kept exactly as typed.
    Memo,
    /// Digits only.
    Digits,
    /// Capital letters and digits.
    Letters,
    /// Capital letters, digits, commas and hyphens.
    Alias,
    /// One APRS callsign, with an SSID or without.
    Callsign,
    /// An APRS callsign, or the start of one followed by `*`.
    Recipient,
    /// Up to this many comma-separated packet path names.
    Path(usize),
    /// Up to six comma-separated codes of at most this many characters.
    Codes(usize),
    /// Up to six comma-separated codes, in which `*` may stand for the rest.
    CodesOrStar(usize),
    /// A D-STAR callsign: capital letters, digits, spaces and `/`.
    DstarCallsign,
    /// An own callsign for DV Gateway modes.
    GatewayOwnCallsign,
    /// Eight characters whose last names the gateway.
    GatewayCallsign,
    /// A host name or address.
    Server,
    /// A web address.
    Url,
}

/// The most codes a message or bulletin group list holds.
const MOST_CODES: usize = 6;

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

    /// The fewest characters accepted: 0 when the setting may be empty.
    #[must_use]
    pub const fn shortest(self) -> usize {
        self.shortest
    }

    /// The most characters accepted.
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
            Form::Printable | Form::Memo => typed.to_owned(),
            Form::Digits | Form::Server | Form::Url => typed.trim().to_owned(),
            Form::Path(_) | Form::Codes(_) | Form::CodesOrStar(_) => typed
                .split_whitespace()
                .collect::<String>()
                .to_ascii_uppercase(),
            Form::Letters
            | Form::Alias
            | Form::Callsign
            | Form::Recipient
            | Form::DstarCallsign
            | Form::GatewayOwnCallsign
            | Form::GatewayCallsign => typed.trim().to_ascii_uppercase(),
        };
        let fits = (self.shortest..=self.longest).contains(&text.len());
        let printable = text.bytes().all(|byte| (b' '..=b'~').contains(&byte));
        (fits && printable && (text.is_empty() || self.form.accepts(&text))).then_some(text)
    }
}

impl Form {
    /// Whether nonempty printable `text` has this form.
    fn accepts(self, text: &str) -> bool {
        match self {
            Self::Printable => true,
            Self::Memo => !text.contains(','),
            Self::Digits => text.bytes().all(|byte| byte.is_ascii_digit()),
            Self::Letters => text.bytes().all(is_letter_or_digit),
            Self::Alias => text
                .bytes()
                .all(|byte| is_letter_or_digit(byte) || matches!(byte, b',' | b'-')),
            Self::Callsign => is_callsign(text),
            Self::Recipient => text.strip_suffix('*').map_or_else(
                || is_callsign(text),
                |start| start.is_empty() || is_callsign(start.strip_suffix('-').unwrap_or(start)),
            ),
            Self::Path(most) => is_list(text, most, is_callsign),
            Self::Codes(longest) => is_list(text, MOST_CODES, |code| is_code(code, longest)),
            Self::CodesOrStar(longest) => is_list(text, MOST_CODES, |code| {
                code == "*" || is_code(code.strip_suffix('*').unwrap_or(code), longest)
            }),
            Self::DstarCallsign => text
                .bytes()
                .all(|byte| is_letter_or_digit(byte) || matches!(byte, b' ' | b'/')),
            Self::GatewayOwnCallsign => is_gateway_callsign_text(text),
            Self::GatewayCallsign => is_gateway_callsign(text),
            Self::Server => text.bytes().all(is_address_byte),
            Self::Url => ["http://", "https://"]
                .into_iter()
                .filter_map(|scheme| text.strip_prefix(scheme))
                .any(|rest| !rest.is_empty() && rest.bytes().all(is_address_byte)),
        }
    }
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

fn is_code(code: &str, longest: usize) -> bool {
    (1..=longest).contains(&code.len())
        && code
            .bytes()
            .all(|byte| is_letter_or_digit(byte) || byte == b'-')
}

/// Whether `text` names a gateway: a callsign filled up to seven characters
/// with spaces, then a letter that is not reserved.
fn is_gateway_callsign(text: &str) -> bool {
    let Some((callsign, letter)) = text.split_at_checked(7) else {
        return false;
    };
    let base = callsign.trim_end();
    letter.len() == 1
        && letter.bytes().all(|byte| byte.is_ascii_uppercase())
        && !["G", "I", "S"].contains(&letter)
        && !base.is_empty()
        && base.bytes().all(is_letter_or_digit)
}

/// The characters of an address the radio can use without quoting it.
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
        }
        for typed in refused {
            assert_eq!(rule.normalize(typed), None, "{typed:?}");
        }
    }

    #[test]
    fn plain_text_is_kept_as_typed() {
        check(
            rule(Form::Printable, 0, 16),
            &[("  Hello, 73! ", "  Hello, 73! "), ("", "")],
            &["seventeen letters", "caf\u{e9}", "a\nb", "a\0"],
        );
        check(
            rule(Form::Printable, 1, 19),
            &[("TM-D750", "TM-D750")],
            &[""],
        );
        check(
            rule(Form::Memo, 0, 4),
            &[("D750", "D750")],
            &["a,b", "12345"],
        );
        check(
            rule(Form::Digits, 3, 3),
            &[(" 012 ", "012")],
            &["12", "1234", "12a"],
        );
        check(
            rule(Form::Letters, 0, 5),
            &[("kwd", "KWD")],
            &["K-1", "KENWOOD"],
        );
        check(
            rule(Form::Alias, 1, 5),
            &[("wide", "WIDE"), ("ca,az", "CA,AZ"), ("CA-1", "CA-1")],
            &["", "WIDE 2", "WIDE2-1", "CA/1"],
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
            &[("n0call a", "N0CALL A"), ("N0CALL", "N0CALL"), ("", "")],
            &["N0CALL G", "N0CALL 1", "N0 CALL", "N0CALL/P"],
        );
        check(
            rule(Form::GatewayCallsign, 0, 8),
            &[("n0call a", "N0CALL A"), ("K1A    B", "K1A    B"), ("", "")],
            &[
                "N0CALL", "N0CALL G", "N0CALL I", "N0CALL S", "N0CALL 1", "K1 A   B",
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
            rule(Form::CodesOrStar(9), 0, 59),
            &[
                ("all,qst,cq,kwd", "ALL,QST,CQ,KWD"),
                ("*", "*"),
                ("AR*", "AR*"),
            ],
            &["A*B", "TENLETTERS"],
        );
    }

    #[test]
    fn addresses_hold_nothing_that_needs_quoting() {
        check(
            rule(Form::Server, 0, 64),
            &[
                ("time.nist.gov", "time.nist.gov"),
                ("192.0.2.1:8080", "192.0.2.1:8080"),
            ],
            &[
                "time server",
                "a;b",
                "a|b",
                "$(a)",
                "`a`",
                "a&b",
                "'a'",
                "a>b",
            ],
        );
        check(
            rule(Form::Url, 1, 96),
            &[(
                " https://example.com/hosts.txt?v=1 ",
                "https://example.com/hosts.txt?v=1",
            )],
            &[
                "",
                "example.com",
                "ftp://example.com",
                "https://",
                "http://a/b;c",
                "http://a b",
            ],
        );
    }
}
