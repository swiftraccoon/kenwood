//! A fixed list of words, and finding the one that was typed.

use std::fmt;

use super::labels;
use super::typed::{Quantity, squeeze, thousandths};

/// The words of a setting that offers a fixed list.
///
/// [`Self::iter`] yields them; its `Display` writes them as a sentence, such
/// as `High, Medium or Low`, shortening counted runs: `Level 1 to Level 7`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choices {
    words: &'static [&'static str],
    /// The number stored for the first word.
    first: u8,
    /// A word stored under a number outside the list's run.
    extra: Option<(u8, &'static str)>,
}

impl Choices {
    /// `words`, stored as consecutive numbers from `first`.
    pub(super) const fn new(words: &'static [&'static str], first: u8) -> Self {
        Self {
            words,
            first,
            extra: None,
        }
    }

    /// The same list with one more word, stored as `code`.
    pub(super) const fn with_extra(self, code: u8, word: &'static str) -> Self {
        Self {
            extra: Some((code, word)),
            ..self
        }
    }

    /// Every word the setting accepts.
    pub fn iter(self) -> impl Iterator<Item = &'static str> {
        self.coded().map(|(_, word)| word)
    }

    /// Every stored number with its word.
    pub(super) fn coded(self) -> impl Iterator<Item = (u8, &'static str)> {
        (self.first..)
            .zip(self.words.iter().copied())
            .chain(self.extra)
    }

    /// The word stored as `code`.
    pub(super) fn word(self, code: i32) -> Option<&'static str> {
        self.coded()
            .find(|(stored, _)| i32::from(*stored) == code)
            .map(|(_, word)| word)
    }

    /// The number stored for what was typed: the whole word, the other word that
    /// the manual or the radio has for it, an unambiguous part of it (`Mode1` of
    /// `Mode1: 23 ch`, `Off` of `Off (Ignore)`), or just its number in a list
    /// where every word but one has a number.
    pub(super) fn code(self, typed: &str) -> Option<i32> {
        let wanted = squeeze(typed);
        self.listed(&wanted)
            .or_else(|| self.listed(&squeeze(labels::listed_word(typed)?)))
            .or_else(|| self.only(|word| parts(word).any(|part| squeeze(part) == wanted)))
            .or_else(|| self.numbered(Quantity::parse(typed)?))
            .map(i32::from)
    }

    /// The stored number of the word that is `wanted` once it is squeezed.
    fn listed(self, wanted: &str) -> Option<u8> {
        self.coded()
            .find(|(_, word)| squeeze(word) == wanted)
            .map(|(code, _)| code)
    }

    /// The stored number of the only word `matches` accepts.
    fn only(self, matches: impl Fn(&str) -> bool) -> Option<u8> {
        let mut matching = self.coded().filter(|(_, word)| matches(word));
        let (code, _) = matching.next()?;
        matching.next().is_none().then_some(code)
    }

    fn numbered(self, typed: Quantity) -> Option<u8> {
        if typed.unit.is_some() {
            return self.only(|word| Quantity::parse(word) == Some(typed));
        }
        let unnumbered = self.iter().filter(|word| number_in(word).is_none()).count();
        (unnumbered <= 1)
            .then(|| self.only(|word| number_in(word) == Some(typed.thousandths)))
            .flatten()
    }
}

/// The parts of a word that may stand for it.
fn parts(word: &str) -> impl Iterator<Item = &str> {
    let halves = [": ", ", "]
        .into_iter()
        .filter_map(|separator| word.split_once(separator))
        .flat_map(<[&str; 2]>::from);
    halves.chain(word.split_once(" (").map(|(name, _)| name))
}

/// The number in a word that holds exactly one, in thousandths.
fn number_in(word: &str) -> Option<i32> {
    let mut numbers = word
        .split(|character: char| !(character.is_ascii_digit() || character == '.'))
        .filter(|run| run.bytes().any(|byte| byte.is_ascii_digit()));
    let number = numbers.next()?;
    if numbers.next().is_some() {
        return None;
    }
    thousandths(number)
}

/// `prefix`, a whole number and `suffix`, for a word that counts.
fn counted(word: &str) -> Option<(&str, u32, &str)> {
    let start = word.find(|character: char| character.is_ascii_digit())?;
    let (prefix, rest) = word.split_at(start);
    let end = rest
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(rest.len());
    let (digits, suffix) = rest.split_at(end);
    Some((prefix, digits.parse().ok()?, suffix))
}

/// Whether `next` is `word` counted one further.
fn follows(word: &str, next: &str) -> bool {
    matches!(
        (counted(word), counted(next)),
        (Some((prefix, number, suffix)), Some((next_prefix, next_number, next_suffix)))
            if prefix == next_prefix && suffix == next_suffix && number + 1 == next_number
    )
}

impl fmt::Display for Choices {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let words: Vec<&str> = self.iter().collect();
        // Runs of at least four counted words are written as `first to last`.
        let mut phrases = Vec::new();
        for run in words.chunk_by(|word, next| follows(word, next)) {
            match run {
                [first, _, .., _, last] => phrases.push(format!("{first} to {last}")),
                short => phrases.extend(short.iter().map(ToString::to_string)),
            }
        }
        match phrases.as_slice() {
            [] => Ok(()),
            [only] => formatter.write_str(only),
            [listed @ .., last] => write!(formatter, "{} or {last}", listed.join(", ")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_found_by_what_people_type() {
        let levels = Choices::new(labels::levels(7), 0);
        assert_eq!(levels.code("Level 3"), Some(2));
        assert_eq!(levels.code("level3"), Some(2));
        assert_eq!(levels.code("3"), Some(2));
        assert_eq!(levels.code("8"), None);
        assert_eq!(levels.code("0"), None);
        let scans = Choices::new(labels::VISUAL_SCANS, 0);
        assert_eq!(scans.code("Mode2"), Some(1));
        assert_eq!(scans.code("115 ch"), Some(3));
        assert_eq!(scans.code("2"), None);
        let intervals = Choices::new(labels::BEACON_INTERVALS, 0);
        assert_eq!(intervals.code("5"), Some(5));
        assert_eq!(intervals.code("5 minutes"), Some(5));
        assert_eq!(intervals.code("5 sec"), None);
        assert_eq!(intervals.code("0.50"), Some(1));
        let modes = Choices::new(labels::VOX_MODES, 0);
        assert_eq!(modes.code("off"), Some(0));
        assert_eq!(modes.code("on data"), Some(2));
        assert_eq!(modes.code("On"), None, "two words start with On");
        let lengths = Choices::new(labels::WAYPOINT_LENGTHS, 6);
        assert_eq!(lengths.code("9-Char"), Some(9));
        assert_eq!(lengths.word(6), Some("6-Char"));
        assert_eq!(lengths.word(5), None);
        let comments = Choices::new(labels::POSITION_COMMENTS, 0);
        assert_eq!(comments.code("0"), None, "a stored number is no shorthand");
        assert_eq!(comments.code("custom 0"), Some(7));
        let sizes = Choices::new(labels::SPEED_DISTANCE_UNITS, 0);
        assert_eq!(sizes.code("km"), Some(1));
        assert_eq!(sizes.code("knots"), Some(2));
    }

    #[test]
    fn a_value_is_found_by_the_words_of_the_manual_and_of_the_radio() {
        let code = |words, typed| Choices::new(words, 0).code(typed);
        for word in ["My Station Only", "Mine", "mine"] {
            assert_eq!(code(labels::DISPLAY_METHODS, word), Some(3), "{word}");
            assert_eq!(code(labels::CALLSIGN_ANNOUNCES, word), Some(3), "{word}");
        }
        for word in ["Terminal Mode", "TERM Mode"] {
            assert_eq!(code(labels::GATEWAY_MODES, word), Some(2), "{word}");
        }
        assert_eq!(code(labels::PACKET_OUTPUTS, "Waypoints"), Some(2));
        assert_eq!(
            code(labels::RX_BEEPS, "Mine"),
            Some(2),
            "a listed word stands for itself"
        );
        assert_eq!(code(labels::VOX_MODES, "Mine"), None);
    }

    #[test]
    fn a_word_outside_the_run_keeps_its_own_number() {
        let links = Choices::new(labels::GROUPS, 0).with_extra(255, "Not Linked");
        assert_eq!(links.code("Not Linked"), Some(255));
        assert_eq!(links.code("29"), Some(29));
        assert_eq!(links.word(255), Some("Not Linked"));
        assert_eq!(links.word(30), None);
        assert_eq!(links.iter().count(), 31);
    }

    #[test]
    fn a_list_reads_as_a_sentence() {
        let sentence = |words| Choices::new(words, 0).to_string();
        assert_eq!(sentence(labels::levels(7)), "Level 1 to Level 7");
        assert_eq!(sentence(labels::HIGH_MEDIUM_LOW), "High, Medium or Low");
        assert_eq!(sentence(labels::AMBIGUITIES), "Off or 1-Digit to 4-Digit");
        assert_eq!(sentence(labels::METER_TYPES), "Type 1, Type 2 or Type 3");
        assert_eq!(
            sentence(labels::SMETER_HANGUP_TIMES),
            "Off, 125 ms, 250 ms or 500 ms"
        );
    }
}
